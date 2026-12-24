use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use ulid::Ulid;

use crate::storage::safe_fs::create_dir_owner_only;

const RENAME_RETRIES: usize = 3;
const REMOVE_RETRY_INTERVAL: Duration = Duration::from_millis(50);
const REMOVE_RETRY_LIMIT: Duration = Duration::from_secs(2);

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    create_dir_owner_only(parent)?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let temp = parent.join(format!(".{name}.{}.tmp", Ulid::generate()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write_result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok::<(), io::Error>(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(error) = rename_with_retry(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_dir(parent)?;
    Ok(())
}

pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error)
                if cfg!(windows)
                    && is_transient_rename_error(&error)
                    && attempt < RENAME_RETRIES =>
            {
                attempt += 1;
                thread::sleep(Duration::from_millis(20 * (1u64 << (attempt - 1))));
            }
            Err(error) => return Err(error),
        }
    }
}

pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match rename_no_replace_once(from, to) {
            Ok(()) => {
                if let Some(parent) = to.parent() {
                    let _ = sync_dir(parent);
                }
                return Ok(());
            }
            Err(error)
                if cfg!(windows)
                    && is_transient_rename_error(&error)
                    && attempt < RENAME_RETRIES =>
            {
                attempt += 1;
                thread::sleep(Duration::from_millis(20 * (1u64 << (attempt - 1))));
            }
            Err(error) => return Err(error),
        }
    }
}

pub fn quarantine_corrupt(path: &Path, timestamp: &str) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"))?;
    for index in 0..1000u32 {
        let candidate_name = if index == 0 {
            format!("{name}.corrupt.{timestamp}")
        } else {
            format!("{name}.corrupt.{timestamp}.{index}")
        };
        let candidate = parent.join(candidate_name);
        match rename_no_replace(path, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate quarantine file name",
    ))
}

pub fn remove_dir_with_retry(path: &Path) -> io::Result<()> {
    remove_dir_with_budget(path, REMOVE_RETRY_INTERVAL, REMOVE_RETRY_LIMIT)
}

pub fn remove_dir_with_budget(path: &Path, interval: Duration, limit: Duration) -> io::Result<()> {
    let began = Instant::now();
    loop {
        match fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if began.elapsed() < limit => {
                let _ = error;
                thread::sleep(interval);
            }
            Err(error) => return Err(error),
        }
    }
}

pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

fn is_transient_rename_error(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(target_os = "macos")]
fn rename_no_replace_once(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    const RENAME_EXCL: u32 = 0x0000_0004;
    const ENOTSUP: i32 = 45;
    const EINVAL: i32 = 22;
    unsafe extern "C" {
        fn renamex_np(from: *const i8, to: *const i8, flags: u32) -> i32;
    }
    let from_c = CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior nul byte"))?;
    let to_c = CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior nul byte"))?;
    let result = unsafe { renamex_np(from_c.as_ptr(), to_c.as_ptr(), RENAME_EXCL) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(ENOTSUP | EINVAL)) {
        return rename_no_replace_via_placeholder(from, to);
    }
    Err(error)
}

#[cfg(unix)]
fn rename_no_replace_via_placeholder(from: &Path, to: &Path) -> io::Result<()> {
    use crate::storage::safe_fs::create_new_file_no_follow;

    let placeholder = create_new_file_no_follow(to)?;
    drop(placeholder);
    if let Err(error) = fs::rename(from, to) {
        let _ = fs::remove_file(to);
        return Err(error);
    }
    Ok(())
}

#[cfg(windows)]
fn rename_no_replace_once(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::{HRESULT, PCWSTR};

    const ERROR_FILE_EXISTS: u32 = 80;
    const ERROR_ALREADY_EXISTS: u32 = 183;

    let from_w: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to_w: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    let result = unsafe {
        MoveFileExW(
            PCWSTR(from_w.as_ptr()),
            PCWSTR(to_w.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            if error.code() == HRESULT::from_win32(ERROR_ALREADY_EXISTS)
                || error.code() == HRESULT::from_win32(ERROR_FILE_EXISTS)
            {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    error.to_string(),
                ))
            } else {
                Err(io::Error::from(error))
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn rename_no_replace_once(from: &Path, to: &Path) -> io::Result<()> {
    rename_no_replace_via_placeholder(from, to)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn placeholder_rename_never_overwrites_existing_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ask2clip-atomic-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let existing = dir.join("existing.mp4");
        let src1 = dir.join("src1.partial");
        let src2 = dir.join("src2.partial");
        let target = dir.join("fresh.mp4");
        fs::write(&existing, b"keep-me").unwrap();
        fs::write(&src1, b"incoming-1").unwrap();
        fs::write(&src2, b"incoming-2").unwrap();

        let err = rename_no_replace_via_placeholder(&src1, &existing).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&existing).unwrap(), b"keep-me");
        assert!(src1.exists());

        rename_no_replace_via_placeholder(&src2, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"incoming-2");
        assert!(!src2.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
