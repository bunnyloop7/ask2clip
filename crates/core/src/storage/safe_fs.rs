use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::dto::{AppError, ErrorCode};
use crate::storage::encode_hex;

const SAMPLE_LEN: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFingerprint {
    pub size: u64,
    pub modified_secs: u64,
    pub modified_nanos: u32,
    pub sample_sha256: String,
    pub full_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FingerprintStatus {
    MatchedFast,
    MatchedAfterFullHash,
    Changed,
}

pub fn create_dir_owner_only(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn is_symlink_or_reparse(path: &Path) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    Ok(is_symlink_or_reparse_meta(&metadata))
}

pub fn is_symlink_or_reparse_meta(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub fn is_cloud_placeholder_meta(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_UNPINNED,
        };
        let mask = FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_UNPINNED.0;
        metadata.file_attributes() & mask != 0
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        metadata.st_flags() & SF_DATALESS != 0
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = metadata;
        false
    }
}

pub fn open_file_no_follow(path: &Path) -> io::Result<File> {
    open_existing_no_follow(path, false)
}

pub fn open_file_rw_no_follow(path: &Path) -> io::Result<File> {
    open_existing_no_follow(path, true)
}

fn open_existing_no_follow(path: &Path, write: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x0000_0100;
        options.custom_flags(O_NOFOLLOW);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if is_symlink_or_reparse(path)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing symbolic link",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_OPEN_NO_RECALL.0);
    }
    let file = options.open(path)?;
    verify_open_regular_file(&file)?;
    Ok(file)
}

pub fn create_new_file_no_follow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x0000_0100;
        options.custom_flags(O_NOFOLLOW).mode(0o600);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    options.open(path)
}

fn verify_open_regular_file(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if is_cloud_placeholder_meta(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cloud placeholder file",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_UNPINNED, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::from)?;
        let forbidden = FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_UNPINNED.0;
        if info.dwFileAttributes & forbidden != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "reparse or cloud placeholder file",
            ));
        }
    }
    Ok(())
}

pub fn compute_fingerprint(path: &Path) -> io::Result<FileFingerprint> {
    let mut file = open_file_no_follow(path)?;
    compute_fingerprint_from_file(&mut file)
}

pub fn compute_fingerprint_from_file(file: &mut File) -> io::Result<FileFingerprint> {
    let metadata = file.metadata()?;
    let size = metadata.len();
    let (modified_secs, modified_nanos) = modified_parts(&metadata);
    let sample_sha256 = sample_hash(file, size)?;
    let full_sha256 = full_hash(file)?;
    Ok(FileFingerprint {
        size,
        modified_secs,
        modified_nanos,
        sample_sha256,
        full_sha256,
    })
}

pub fn verify_fingerprint(
    path: &Path,
    expected: &FileFingerprint,
) -> Result<FingerprintStatus, AppError> {
    let mut file = open_file_no_follow(path).map_err(|error| AppError {
        code: ErrorCode::InputChangedDuringJob,
        retryable: true,
        detail_redacted: error.to_string(),
    })?;
    verify_fingerprint_on_file(&mut file, expected)
}

pub fn verify_fingerprint_on_file(
    file: &mut File,
    expected: &FileFingerprint,
) -> Result<FingerprintStatus, AppError> {
    let metadata = file.metadata().map_err(|error| AppError {
        code: ErrorCode::InputChangedDuringJob,
        retryable: true,
        detail_redacted: error.to_string(),
    })?;
    let size = metadata.len();
    let (modified_secs, modified_nanos) = modified_parts(&metadata);
    let sample = sample_hash(file, size).map_err(|error| AppError {
        code: ErrorCode::InputChangedDuringJob,
        retryable: true,
        detail_redacted: error.to_string(),
    })?;
    if size == expected.size
        && modified_secs == expected.modified_secs
        && modified_nanos == expected.modified_nanos
        && sample == expected.sample_sha256
    {
        return Ok(FingerprintStatus::MatchedFast);
    }
    let full = full_hash(file).map_err(|error| AppError {
        code: ErrorCode::InputChangedDuringJob,
        retryable: true,
        detail_redacted: error.to_string(),
    })?;
    if full == expected.full_sha256 {
        Ok(FingerprintStatus::MatchedAfterFullHash)
    } else {
        Ok(FingerprintStatus::Changed)
    }
}

fn modified_parts(metadata: &Metadata) -> (u64, u32) {
    let Ok(modified) = metadata.modified() else {
        return (0, 0);
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(duration) => (duration.as_secs(), duration.subsec_nanos()),
        Err(_) => (0, 0),
    }
}

fn sample_hash(file: &mut File, size: u64) -> io::Result<String> {
    let mut hasher = Sha256::new();
    file.seek(SeekFrom::Start(0))?;
    if size <= (SAMPLE_LEN as u64) * 2 {
        let mut buf = vec![0u8; size as usize];
        file.read_exact(&mut buf)?;
        hasher.update(&buf);
    } else {
        let mut head = [0u8; SAMPLE_LEN];
        file.read_exact(&mut head)?;
        hasher.update(head);
        file.seek(SeekFrom::Start(size - SAMPLE_LEN as u64))?;
        let mut tail = [0u8; SAMPLE_LEN];
        file.read_exact(&mut tail)?;
        hasher.update(tail);
    }
    Ok(encode_hex(&hasher.finalize()))
}

fn full_hash(file: &mut File) -> io::Result<String> {
    let mut hasher = Sha256::new();
    file.seek(SeekFrom::Start(0))?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(encode_hex(&hasher.finalize()))
}

pub fn normalize_for_compare(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return normalize_case(canonical);
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canonical_parent) = parent.canonicalize()
    {
        return normalize_case(canonical_parent.join(name));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalize_case(normalized)
}

fn normalize_case(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        let stripped = text.strip_prefix(r"\\?\").unwrap_or(&text);
        PathBuf::from(stripped.to_lowercase())
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        path
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    normalize_for_compare(a) == normalize_for_compare(b)
}

pub fn is_inside_or_same(path: &Path, dir: &Path) -> bool {
    let path = normalize_for_compare(path);
    let dir = normalize_for_compare(dir);
    path == dir || path.starts_with(&dir)
}
