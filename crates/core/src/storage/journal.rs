use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dto::{AppError, ErrorCode, JobKind, JobState};
use crate::process::ProcessRecord;
use crate::storage::atomic::write_atomic;
use crate::storage::safe_fs::{is_symlink_or_reparse_meta, open_file_no_follow};

pub const JOURNAL_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobJournal {
    pub schema_version: u32,
    pub job_id: String,
    pub parent_job_id: Option<String>,
    pub kind: JobKind,
    pub state: JobState,
    pub created_at: String,
    pub processes: Vec<ProcessRecord>,
    pub targets: Vec<JournalTarget>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remaining_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalTarget {
    pub item: u32,
    pub partial_path: String,
    pub final_path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct JournalListing {
    pub journals: Vec<JobJournal>,
    pub invalid_files: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct JournalStore {
    dir: PathBuf,
}

impl JournalStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, job_id: &str) -> PathBuf {
        self.dir.join(format!("{job_id}.json"))
    }

    pub fn write(&self, journal: &JobJournal) -> Result<(), AppError> {
        let mut bytes = serde_json::to_vec_pretty(journal).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to serialize job journal".into(),
        })?;
        bytes.push(b'\n');
        write_atomic(&self.path_for(&journal.job_id), &bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to write job journal".into(),
        })
    }

    pub fn read(&self, job_id: &str) -> io::Result<JobJournal> {
        read_journal_file(&self.path_for(job_id))
    }

    pub fn remove(&self, job_id: &str) -> io::Result<()> {
        match fs::remove_file(self.path_for(job_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub fn list(&self) -> io::Result<JournalListing> {
        let mut listing = JournalListing::default();
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(listing),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !name_str.ends_with(".json") || name_str.starts_with('.') {
                continue;
            }
            let meta = fs::symlink_metadata(&path)?;
            if is_symlink_or_reparse_meta(&meta) || !meta.is_file() {
                listing.invalid_files.push(path);
                continue;
            }
            match read_journal_file(&path) {
                Ok(journal) if journal.schema_version == JOURNAL_SCHEMA_VERSION => {
                    listing.journals.push(journal);
                }
                _ => listing.invalid_files.push(path),
            }
        }
        Ok(listing)
    }
}

fn read_journal_file(path: &Path) -> io::Result<JobJournal> {
    let mut file = open_file_no_follow(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
