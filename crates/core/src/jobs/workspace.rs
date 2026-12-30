use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use ulid::Ulid;

use crate::dto::{AppError, ErrorCode};
use crate::storage::StoragePaths;
use crate::storage::atomic::remove_dir_with_retry;
use crate::storage::safe_fs::{create_dir_owner_only, is_symlink_or_reparse};

pub const OWNER_LOCK_NAME: &str = ".owner.lock";
pub const DEFAULT_MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug)]
pub struct JobWorkspace {
    dir: PathBuf,
    temp_dir: PathBuf,
    _lock_file: File,
}

impl JobWorkspace {
    pub fn create(paths: &StoragePaths, job_id: &str) -> Result<Self, AppError> {
        let dir = paths.job_dir(job_id);
        Self::create_at(dir)
    }

    pub fn create_unique(paths: &StoragePaths, prefix: &str) -> Result<Self, AppError> {
        Self::create(paths, &format!("{prefix}-{}", Ulid::generate()))
    }

    pub fn create_at(dir: PathBuf) -> Result<Self, AppError> {
        create_dir_owner_only(&dir).map_err(|_| workspace_err("failed to create job workspace"))?;
        let temp_dir = dir.join("temp");
        create_dir_owner_only(&temp_dir)
            .map_err(|_| workspace_err("failed to create job temp dir"))?;
        let lock_path = dir.join(OWNER_LOCK_NAME);
        let lock_file = acquire_owner_lock(&lock_path)?;
        Ok(Self {
            dir,
            temp_dir,
            _lock_file: lock_file,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir
    }

    pub fn total_bytes(&self) -> u64 {
        dir_size_bytes(&self.dir)
    }

    pub fn cleanup(self) -> io::Result<()> {
        let dir = self.dir;
        drop(self._lock_file);
        remove_dir_with_retry(&dir)
    }
}

#[derive(Debug)]
pub struct SessionWorkspace {
    dir: PathBuf,
    _lock_file: File,
}

impl SessionWorkspace {
    pub fn create(paths: &StoragePaths, session_id: &str) -> Result<Self, AppError> {
        let dir = paths.session_dir(session_id);
        create_dir_owner_only(&dir)
            .map_err(|_| workspace_err("failed to create session workspace"))?;
        let lock_path = dir.join(OWNER_LOCK_NAME);
        let lock_file = acquire_owner_lock(&lock_path)?;
        Ok(Self {
            dir,
            _lock_file: lock_file,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn cleanup(self) -> io::Result<()> {
        let dir = self.dir;
        drop(self._lock_file);
        remove_dir_with_retry(&dir)
    }
}

pub fn acquire_owner_lock(lock_path: &Path) -> Result<File, AppError> {
    if lock_path.exists() && is_symlink_or_reparse(lock_path).unwrap_or(true) {
        return Err(workspace_err("refusing symlink owner lock"));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(lock_path)
        .map_err(|_| workspace_err("failed to open owner lock"))?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => workspace_err("workspace is already owned"),
        TryLockError::Error(_) => workspace_err("failed to lock workspace"),
    })?;
    Ok(file)
}

pub fn is_workspace_actively_locked(dir: &Path) -> bool {
    let lock_path = dir.join(OWNER_LOCK_NAME);
    if !lock_path.exists() || is_symlink_or_reparse(&lock_path).unwrap_or(true) {
        return false;
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&lock_path) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

pub fn required_free_bytes(estimated_bytes: Option<u64>) -> u64 {
    match estimated_bytes {
        Some(est) => {
            let scaled = (u128::from(est) * 5).div_ceil(2);
            u64::try_from(scaled).unwrap_or(u64::MAX)
        }
        None => DEFAULT_MIN_FREE_BYTES,
    }
}

pub fn nearest_existing_dir(path: &Path) -> Option<PathBuf> {
    let mut cursor = Some(path);
    while let Some(current) = cursor {
        if current.is_dir() {
            return Some(current.to_path_buf());
        }
        cursor = current.parent();
    }
    None
}

/// The free bytes of the drive that `path` is on, also before the folder has been made. `None` if
/// the system does not say.
pub fn free_space(path: &Path) -> Option<u64> {
    fs4::available_space(nearest_existing_dir(path)?).ok()
}

pub fn check_disk_space(
    path: &Path,
    estimated_bytes: Option<u64>,
    available_override: Option<u64>,
) -> Result<u64, AppError> {
    let required = required_free_bytes(estimated_bytes);
    let available = match available_override {
        Some(value) => value,
        None => fs4::available_space(path).map_err(|_| AppError {
            code: ErrorCode::DiskSpaceLow,
            retryable: true,
            detail_redacted: "failed to query available disk space".into(),
        })?,
    };
    if available < required {
        return Err(AppError {
            code: ErrorCode::DiskSpaceLow,
            retryable: true,
            detail_redacted: format!(
                "available {available} bytes is below required {required} bytes"
            ),
        });
    }
    Ok(available)
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size_bytes(&path));
        }
    }
    total
}

fn workspace_err(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_space_formula() {
        assert_eq!(required_free_bytes(None), DEFAULT_MIN_FREE_BYTES);
        assert_eq!(required_free_bytes(Some(100)), 250);
        assert_eq!(required_free_bytes(Some(101)), 253);
        assert_eq!(required_free_bytes(Some(0)), 0);
    }

    #[test]
    fn free_space_is_known_also_for_a_folder_that_does_not_exist_yet() {
        let here = std::env::temp_dir();
        let missing = here.join(format!("ask2clip_missing_{}/not/made", std::process::id()));
        assert!(!missing.exists());
        assert_eq!(nearest_existing_dir(&missing), Some(here.clone()));
        for path in [&here, &missing] {
            assert!(free_space(path).is_some_and(|bytes| bytes > 0), "{path:?}");
        }
        assert!(!missing.exists());
        assert_eq!(free_space(Path::new("")), None);
    }

    #[test]
    fn disk_space_check_enforces_threshold() {
        assert!(check_disk_space(Path::new("."), Some(100), Some(250)).is_ok());
        let err = check_disk_space(Path::new("."), Some(100), Some(249)).unwrap_err();
        assert_eq!(err.code, ErrorCode::DiskSpaceLow);
        let err =
            check_disk_space(Path::new("."), None, Some(DEFAULT_MIN_FREE_BYTES - 1)).unwrap_err();
        assert_eq!(err.code, ErrorCode::DiskSpaceLow);
    }

    #[test]
    fn unique_workspaces_do_not_collide() {
        let root = std::env::temp_dir().join(format!("ask2clip-workspace-{}", Ulid::generate()));
        let paths = StoragePaths::under_root(&root);
        let first = JobWorkspace::create_unique(&paths, "probe").unwrap();
        let second = JobWorkspace::create_unique(&paths, "probe").unwrap();
        assert_ne!(first.dir(), second.dir());
        for workspace in [first, second] {
            let name = workspace.dir().file_name().unwrap().to_str().unwrap();
            assert!(
                name.strip_prefix("probe-")
                    .unwrap()
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric())
            );
            workspace.cleanup().unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
