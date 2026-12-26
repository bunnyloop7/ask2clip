#[cfg(not(target_os = "macos"))]
use std::fs::OpenOptions;
use std::fs::{self, File, Metadata};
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
    #[cfg(target_os = "macos")]
    let file = macos_open_no_follow(path, write)?;
    #[cfg(not(target_os = "macos"))]
    let file = {
        let mut options = OpenOptions::new();
        options.read(true).write(write);
        #[cfg(unix)]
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
        options.open(path)?
    };
    verify_open_regular_file(&file)?;
    Ok(file)
}

pub fn create_new_file_no_follow(path: &Path) -> io::Result<File> {
    #[cfg(target_os = "macos")]
    {
        macos_create_new_no_follow(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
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
}

#[cfg(target_os = "macos")]
mod macos_openat {
    use std::ffi::{CString, OsString, c_char, c_int, c_uint};
    use std::fs::{self, File};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path};

    const O_RDONLY: c_int = 0x0000;
    const O_WRONLY: c_int = 0x0001;
    const O_RDWR: c_int = 0x0002;
    const O_CREAT: c_int = 0x0200;
    const O_EXCL: c_int = 0x0800;
    const O_NOFOLLOW: c_int = 0x0100;
    const O_DIRECTORY: c_int = 0x0010_0000;
    const O_CLOEXEC: c_int = 0x0100_0000;

    unsafe extern "C" {
        fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
        fn openat(dirfd: c_int, path: *const c_char, oflag: c_int, ...) -> c_int;
    }

    fn is_system_root_alias(name: &str) -> bool {
        if !matches!(name, "var" | "tmp" | "etc") {
            return false;
        }
        let Ok(target) = fs::read_link(Path::new("/").join(name)) else {
            return false;
        };
        target == Path::new("private").join(name) || target == Path::new("/private").join(name)
    }

    fn open_parent_no_follow(path: &Path) -> io::Result<(OwnedFd, CString)> {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let mut parts: Vec<OsString> = Vec::new();
        let mut saw_root = false;
        for comp in abs.components() {
            match comp {
                Component::RootDir => saw_root = true,
                Component::CurDir => {}
                Component::ParentDir => parts.push(OsString::from("..")),
                Component::Normal(name) => parts.push(name.to_os_string()),
                Component::Prefix(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unsupported path prefix",
                    ));
                }
            }
        }
        if !saw_root || parts.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must name a file",
            ));
        }

        if let Some(first) = parts.first().and_then(|s| s.to_str())
            && is_system_root_alias(first)
        {
            parts.insert(0, OsString::from("private"));
        }

        let leaf_os = parts.pop().unwrap();
        if leaf_os == ".." {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "target path cannot end with parent directory",
            ));
        }
        let leaf = CString::new(leaf_os.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior nul byte"))?;

        let root_fd = unsafe { open(c"/".as_ptr(), O_RDONLY | O_DIRECTORY | O_CLOEXEC) };
        if root_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut dirfd = unsafe { OwnedFd::from_raw_fd(root_fd) };

        for part in parts {
            let name = CString::new(part.as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior nul byte"))?;
            let next_fd = unsafe {
                openat(
                    dirfd.as_raw_fd(),
                    name.as_ptr(),
                    O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC,
                )
            };
            if next_fd < 0 {
                return Err(io::Error::last_os_error());
            }
            dirfd = unsafe { OwnedFd::from_raw_fd(next_fd) };
        }

        Ok((dirfd, leaf))
    }

    pub(super) fn macos_open_no_follow(path: &Path, write: bool) -> io::Result<File> {
        let (parent_fd, leaf) = open_parent_no_follow(path)?;
        let flags = (if write { O_RDWR } else { O_RDONLY }) | O_NOFOLLOW | O_CLOEXEC;
        let fd = unsafe { openat(parent_fd.as_raw_fd(), leaf.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(super) fn macos_create_new_no_follow(path: &Path) -> io::Result<File> {
        let (parent_fd, leaf) = open_parent_no_follow(path)?;
        let flags = O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC;
        let mode: c_uint = 0o600;
        let fd = unsafe { openat(parent_fd.as_raw_fd(), leaf.as_ptr(), flags, mode) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "macos")]
use macos_openat::{macos_create_new_no_follow, macos_open_no_follow};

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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn macos_openat_rejects_leaf_and_ancestor_symlinks_and_enforces_mode() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ask2clip-safefs-{nanos}"));
        let real_dir = root.join("real");
        let link_dir = root.join("link_dir");
        fs::create_dir_all(&real_dir).unwrap();
        symlink(&real_dir, &link_dir).unwrap();

        let target = real_dir.join("data.txt");
        let mut created = create_new_file_no_follow(&target).unwrap();
        created.write_all(b"hello").unwrap();
        drop(created);

        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        assert!(open_file_no_follow(&target).is_ok());
        assert!(open_file_no_follow(&real_dir.join("..").join("real").join("data.txt")).is_ok());
        assert!(open_file_no_follow(&link_dir.join("data.txt")).is_err());
        assert!(open_file_no_follow(&link_dir.join("..").join("real").join("data.txt")).is_err());
        assert!(create_new_file_no_follow(&link_dir.join("new.txt")).is_err());

        let leaf_link = real_dir.join("leaf.txt");
        symlink(&target, &leaf_link).unwrap();
        assert!(open_file_no_follow(&leaf_link).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
