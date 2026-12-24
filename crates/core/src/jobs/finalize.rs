use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;
use std::time::Duration;

use crate::dto::{AppError, ErrorCode};
use crate::jobs::filename::{numbered_candidate, partial_path};
use crate::storage::atomic::rename_no_replace;
use crate::storage::safe_fs::{
    create_new_file_no_follow, is_inside_or_same, open_file_no_follow, same_path,
};

const MAX_NAME_ATTEMPTS: u32 = 9_999;

const GATE_OPEN: u8 = 0;
const GATE_COMMITTING: u8 = 1;
const GATE_COMMITTED: u8 = 2;
const GATE_CANCELLED: u8 = 3;

#[derive(Debug, Clone, Default)]
pub struct CommitGate(Arc<AtomicU8>);

impl CommitGate {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU8::new(GATE_OPEN)))
    }

    pub fn try_begin_commit(&self) -> bool {
        self.0
            .compare_exchange(
                GATE_OPEN,
                GATE_COMMITTING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub fn mark_committed(&self) {
        self.0.store(GATE_COMMITTED, Ordering::Release);
    }

    pub fn abort_commit(&self) {
        let _ = self.0.compare_exchange(
            GATE_COMMITTING,
            GATE_OPEN,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn request_cancel(&self) -> bool {
        loop {
            match self.0.load(Ordering::Acquire) {
                GATE_OPEN => {
                    if self
                        .0
                        .compare_exchange(
                            GATE_OPEN,
                            GATE_CANCELLED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return true;
                    }
                }
                GATE_COMMITTING => thread::sleep(Duration::from_millis(1)),
                GATE_COMMITTED => return false,
                GATE_CANCELLED => return true,
                _ => return false,
            }
        }
    }

    pub fn is_committed(&self) -> bool {
        self.0.load(Ordering::Acquire) == GATE_COMMITTED
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == GATE_CANCELLED
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedOutput {
    pub final_path: PathBuf,
    pub file_name: String,
    pub partial_path: PathBuf,
}

#[derive(Debug)]
pub struct FinalizeError {
    pub error: AppError,
    pub remaining_partial: Option<PathBuf>,
}

pub struct FinalizeRequest<'a> {
    pub staged_source: &'a Path,
    pub output_dir: &'a Path,
    pub final_name: &'a str,
    pub job_id: &'a str,
    pub protected_files: &'a [PathBuf],
    pub protected_dirs: &'a [PathBuf],
    pub gate: &'a CommitGate,
}

pub struct Finalizer;

impl Finalizer {
    pub fn commit_file(
        request: &FinalizeRequest<'_>,
        mut on_partial_planned: impl FnMut(&Path) -> Result<(), AppError>,
    ) -> Result<CommittedOutput, FinalizeError> {
        let partial = partial_path(request.output_dir, request.final_name, request.job_id);
        validate_output_target(&partial, request.protected_files, request.protected_dirs).map_err(
            |error| FinalizeError {
                error,
                remaining_partial: None,
            },
        )?;
        let first_candidate = numbered_candidate(request.output_dir, request.final_name, 1);
        validate_output_target(
            &first_candidate,
            request.protected_files,
            request.protected_dirs,
        )
        .map_err(|error| FinalizeError {
            error,
            remaining_partial: None,
        })?;

        fs::create_dir_all(request.output_dir).map_err(|_| FinalizeError {
            error: write_err("failed to create output directory"),
            remaining_partial: None,
        })?;

        on_partial_planned(&partial).map_err(|error| FinalizeError {
            error,
            remaining_partial: None,
        })?;

        if let Err(error) = copy_to_new_partial(request.staged_source, &partial) {
            let remaining = cleanup_partial(&partial);
            return Err(FinalizeError {
                error: write_err(&format!("failed to write partial output: {error}")),
                remaining_partial: remaining,
            });
        }

        if !request.gate.try_begin_commit() {
            let remaining = cleanup_partial(&partial);
            return Err(FinalizeError {
                error: AppError {
                    code: ErrorCode::JobCancelled,
                    retryable: false,
                    detail_redacted: "cancelled before finalize commit".into(),
                },
                remaining_partial: remaining,
            });
        }

        for index in 1..=MAX_NAME_ATTEMPTS {
            let candidate = numbered_candidate(request.output_dir, request.final_name, index);
            if let Err(error) =
                validate_output_target(&candidate, request.protected_files, request.protected_dirs)
            {
                request.gate.abort_commit();
                let remaining = cleanup_partial(&partial);
                return Err(FinalizeError {
                    error,
                    remaining_partial: remaining,
                });
            }
            match rename_no_replace(&partial, &candidate) {
                Ok(()) => {
                    request.gate.mark_committed();
                    let file_name = candidate
                        .file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or(request.final_name)
                        .to_owned();
                    return Ok(CommittedOutput {
                        final_path: candidate,
                        file_name,
                        partial_path: partial,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => {
                    request.gate.abort_commit();
                    let remaining = cleanup_partial(&partial);
                    return Err(FinalizeError {
                        error: write_err("failed to rename finalized output"),
                        remaining_partial: remaining,
                    });
                }
            }
        }

        request.gate.abort_commit();
        let remaining = cleanup_partial(&partial);
        Err(FinalizeError {
            error: write_err("could not find an unused output file name"),
            remaining_partial: remaining,
        })
    }
}

fn validate_output_target(
    candidate: &Path,
    protected_files: &[PathBuf],
    protected_dirs: &[PathBuf],
) -> Result<(), AppError> {
    for file in protected_files {
        if same_path(candidate, file) {
            return Err(write_err("output path matches input path"));
        }
    }
    for dir in protected_dirs {
        if is_inside_or_same(candidate, dir) {
            return Err(write_err("output path is inside protected cache directory"));
        }
    }
    Ok(())
}

fn copy_to_new_partial(source: &Path, partial: &Path) -> io::Result<()> {
    let mut input = open_file_no_follow(source)?;
    let mut output = create_new_file_no_follow(partial)?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buf)?;
        if read == 0 {
            break;
        }
        output.write_all(&buf[..read])?;
    }
    output.sync_all()?;
    Ok(())
}

fn cleanup_partial(partial: &Path) -> Option<PathBuf> {
    match fs::remove_file(partial) {
        Ok(()) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(partial.to_path_buf()),
    }
}

fn write_err(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ask2clip-finalize-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn commit_never_overwrites_existing_files_or_conflicts_with_stale_partials() {
        let dir = test_dir("no_overwrite");
        let work = dir.join("work");
        let out = dir.join("out");
        let cache = dir.join("cache");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::create_dir_all(&cache).unwrap();

        fs::write(out.join("clip.mp4"), b"existing-1").unwrap();
        fs::write(out.join("clip (2).mp4"), b"existing-2").unwrap();
        fs::write(
            out.join("clip.mp4.01JOLD00000000000000000000.ask2clip-partial"),
            b"stale",
        )
        .unwrap();

        let staged = work.join("staged.mp4");
        fs::write(&staged, b"new-video").unwrap();

        let gate = CommitGate::new();
        let mut recorded_partial = None;
        let committed = Finalizer::commit_file(
            &FinalizeRequest {
                staged_source: &staged,
                output_dir: &out,
                final_name: "clip.mp4",
                job_id: "01JNEW00000000000000000000",
                protected_files: std::slice::from_ref(&staged),
                protected_dirs: std::slice::from_ref(&cache),
                gate: &gate,
            },
            |path| {
                recorded_partial = Some(path.to_path_buf());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(committed.file_name, "clip (3).mp4");
        assert_eq!(fs::read(&committed.final_path).unwrap(), b"new-video");
        assert_eq!(fs::read(out.join("clip.mp4")).unwrap(), b"existing-1");
        assert_eq!(fs::read(out.join("clip (2).mp4")).unwrap(), b"existing-2");
        assert!(!recorded_partial.unwrap().exists());
        assert!(!gate.request_cancel());

        let same_err = Finalizer::commit_file(
            &FinalizeRequest {
                staged_source: &staged,
                output_dir: &work,
                final_name: "staged.mp4",
                job_id: "01JNEW00000000000000000001",
                protected_files: std::slice::from_ref(&staged),
                protected_dirs: std::slice::from_ref(&cache),
                gate: &CommitGate::new(),
            },
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(same_err.error.code, ErrorCode::OutputWriteFailed);

        let cache_err = Finalizer::commit_file(
            &FinalizeRequest {
                staged_source: &staged,
                output_dir: &cache,
                final_name: "clip.mp4",
                job_id: "01JNEW00000000000000000002",
                protected_files: std::slice::from_ref(&staged),
                protected_dirs: std::slice::from_ref(&cache),
                gate: &CommitGate::new(),
            },
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(cache_err.error.code, ErrorCode::OutputWriteFailed);

        let _ = fs::remove_dir_all(&dir);
    }
}
