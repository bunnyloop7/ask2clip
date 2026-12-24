use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::jobs::filename::PARTIAL_SUFFIX;
use crate::jobs::workspace::{OWNER_LOCK_NAME, is_workspace_actively_locked};
use crate::process::{GroupCleanup, terminate_verified_group};
use crate::storage::StoragePaths;
use crate::storage::atomic::remove_dir_with_retry;
use crate::storage::journal::JournalStore;
use crate::storage::safe_fs::{is_inside_or_same, is_symlink_or_reparse_meta};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub terminated_groups: Vec<u32>,
    pub skipped_mismatched_processes: Vec<u32>,
    pub removed_partials: Vec<PathBuf>,
    pub removed_job_dirs: Vec<PathBuf>,
    pub removed_session_dirs: Vec<PathBuf>,
    pub skipped_unowned_dirs: Vec<PathBuf>,
    pub skipped_symlinks: Vec<PathBuf>,
    pub skipped_active_dirs: Vec<PathBuf>,
    pub removed_journals: Vec<String>,
    pub invalid_journals: Vec<PathBuf>,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct StartupCleaner {
    paths: StoragePaths,
}

impl StartupCleaner {
    pub fn new(paths: StoragePaths) -> Self {
        Self { paths }
    }

    pub fn run(&self) -> CleanupReport {
        let mut report = CleanupReport::default();
        self.clean_journals(&mut report);
        self.clean_owned_dir_set(&self.paths.jobs_dir(), true, &mut report);
        self.clean_owned_dir_set(&self.paths.sessions_dir(), false, &mut report);
        report
    }

    fn clean_journals(&self, report: &mut CleanupReport) {
        let store = JournalStore::new(self.paths.journal_dir());
        let listing = match store.list() {
            Ok(listing) => listing,
            Err(error) => {
                report
                    .failures
                    .push(format!("failed to list journals: {error}"));
                return;
            }
        };
        report.invalid_journals.extend(listing.invalid_files);

        for journal in listing.journals {
            let job_dir = self.paths.job_dir(&journal.job_id);
            if job_dir.exists() && is_workspace_actively_locked(&job_dir) {
                report.skipped_active_dirs.push(job_dir);
                continue;
            }

            let mut all_clean = true;

            for process in &journal.processes {
                match terminate_verified_group(process) {
                    GroupCleanup::Terminated => {
                        report.terminated_groups.push(process.group_id);
                    }
                    GroupCleanup::SkippedMismatch => {
                        tracing::warn!(
                            job_id = %journal.job_id,
                            group_id = process.group_id,
                            "skipping process group with mismatched identity"
                        );
                        report.skipped_mismatched_processes.push(process.group_id);
                    }
                    GroupCleanup::KillFailed => {
                        all_clean = false;
                        report.failures.push(format!(
                            "failed to terminate group {} for job {}",
                            process.group_id, journal.job_id
                        ));
                    }
                    GroupCleanup::NotRunning | GroupCleanup::NotApplicable => {}
                }
            }

            for target in &journal.targets {
                if target.final_path.is_some() {
                    continue;
                }
                let partial = PathBuf::from(&target.partial_path);
                if !remove_exact_partial(&partial, report) {
                    all_clean = false;
                }
            }

            for remaining in &journal.remaining_paths {
                let path = PathBuf::from(remaining);
                if !self.remove_remaining_path(&path, report) {
                    all_clean = false;
                }
            }

            if job_dir.exists() {
                match self.try_remove_owned_dir(&job_dir, true, report) {
                    DirOutcome::Removed => {}
                    DirOutcome::Skipped => {}
                    DirOutcome::Failed => all_clean = false,
                }
            }

            if all_clean {
                match store.remove(&journal.job_id) {
                    Ok(()) => report.removed_journals.push(journal.job_id),
                    Err(error) => report.failures.push(format!(
                        "failed to remove journal {}: {error}",
                        journal.job_id
                    )),
                }
            }
        }
    }

    fn clean_owned_dir_set(&self, root: &Path, is_job: bool, report: &mut CleanupReport) {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                report
                    .failures
                    .push(format!("failed to read workspace directory: {error}"));
                return;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let _ = self.try_remove_owned_dir(&path, is_job, report);
        }
    }

    fn try_remove_owned_dir(
        &self,
        path: &Path,
        is_job: bool,
        report: &mut CleanupReport,
    ) -> DirOutcome {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return DirOutcome::Removed,
            Err(error) => {
                report.failures.push(format!("metadata failed: {error}"));
                return DirOutcome::Failed;
            }
        };
        if is_symlink_or_reparse_meta(&meta) {
            tracing::warn!("skipping symbolic link or junction during cleanup");
            report.skipped_symlinks.push(path.to_path_buf());
            return DirOutcome::Skipped;
        }
        if !meta.is_dir() {
            return DirOutcome::Skipped;
        }
        let lock_path = path.join(OWNER_LOCK_NAME);
        let lock_meta = match fs::symlink_metadata(&lock_path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tracing::warn!("skipping directory without owner lock");
                report.skipped_unowned_dirs.push(path.to_path_buf());
                return DirOutcome::Skipped;
            }
            Err(error) => {
                report
                    .failures
                    .push(format!("owner lock metadata failed: {error}"));
                return DirOutcome::Failed;
            }
        };
        if is_symlink_or_reparse_meta(&lock_meta) || !lock_meta.is_file() {
            report.skipped_symlinks.push(lock_path);
            return DirOutcome::Skipped;
        }
        let lock_file = match OpenOptions::new().read(true).write(true).open(&lock_path) {
            Ok(file) => file,
            Err(error) => {
                report
                    .failures
                    .push(format!("failed to open owner lock: {error}"));
                return DirOutcome::Failed;
            }
        };
        match lock_file.try_lock() {
            Ok(()) => {
                drop(lock_file);
                match remove_dir_with_retry(path) {
                    Ok(()) => {
                        if is_job {
                            report.removed_job_dirs.push(path.to_path_buf());
                        } else {
                            report.removed_session_dirs.push(path.to_path_buf());
                        }
                        DirOutcome::Removed
                    }
                    Err(error) => {
                        report
                            .failures
                            .push(format!("failed to remove orphan workspace: {error}"));
                        DirOutcome::Failed
                    }
                }
            }
            Err(TryLockError::WouldBlock) => {
                report.skipped_active_dirs.push(path.to_path_buf());
                DirOutcome::Skipped
            }
            Err(TryLockError::Error(error)) => {
                report
                    .failures
                    .push(format!("failed to lock owner lock: {error}"));
                DirOutcome::Failed
            }
        }
    }

    fn remove_remaining_path(&self, path: &Path, report: &mut CleanupReport) -> bool {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        };
        if is_symlink_or_reparse_meta(&meta) {
            report.skipped_symlinks.push(path.to_path_buf());
            return true;
        }
        if meta.is_file() {
            return remove_exact_partial(path, report);
        }
        if meta.is_dir() && is_inside_or_same(path, &self.paths.jobs_dir()) {
            return remove_dir_with_retry(path).is_ok();
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirOutcome {
    Removed,
    Skipped,
    Failed,
}

fn remove_exact_partial(path: &Path, report: &mut CleanupReport) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return true;
    };
    if !name.ends_with(PARTIAL_SUFFIX) {
        return true;
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(error) => {
            report
                .failures
                .push(format!("partial metadata check failed: {error}"));
            return false;
        }
    };
    if is_symlink_or_reparse_meta(&meta) || !meta.is_file() {
        report.skipped_symlinks.push(path.to_path_buf());
        return true;
    }
    match fs::remove_file(path) {
        Ok(()) => {
            report.removed_partials.push(path.to_path_buf());
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => {
            report
                .failures
                .push(format!("failed to remove partial file: {error}"));
            false
        }
    }
}
