use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::dto::{AppError, ErrorCode, Platform};
use crate::storage::StoragePaths;
use crate::storage::atomic::write_atomic;
use crate::storage::safe_fs::{create_dir_owner_only, open_file_no_follow};

pub const MAX_COOKIE_FILE_BYTES: u64 = 5 * 1024 * 1024;

pub fn cookie_copy_path(paths: &StoragePaths, platform: Platform) -> Option<PathBuf> {
    let name = match platform {
        Platform::Youtube => "youtube.txt",
        Platform::Tiktok => "tiktok.txt",
        Platform::X => "x.txt",
        Platform::Threads => return None,
    };
    Some(paths.data_dir.join("cookies").join(name))
}

pub fn allowed_cookie_domains(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Youtube => &["youtube.com"],
        Platform::Tiktok => &["tiktok.com"],
        Platform::X => &["x.com", "twitter.com"],
        Platform::Threads => &[],
    }
}

pub fn domain_matches_platform(raw_domain: &str, platform: Platform) -> bool {
    let domain = raw_domain
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if domain.is_empty() {
        return false;
    }
    allowed_cookie_domains(platform).iter().any(|allowed| {
        domain == *allowed
            || domain
                .strip_suffix(allowed)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

pub fn install_isolated_cookie_file(
    paths: &StoragePaths,
    platform: Platform,
    source_path: &Path,
) -> Result<PathBuf, AppError> {
    let dest = cookie_copy_path(paths, platform).ok_or_else(|| AppError {
        code: ErrorCode::CookieFileInvalid,
        retryable: false,
        detail_redacted: "cookies are not supported for this platform".into(),
    })?;
    let filtered = read_and_filter_cookies(source_path, platform)?;
    if let Some(parent) = dest.parent() {
        create_dir_owner_only(parent).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to create isolated cookies directory".into(),
        })?;
    }
    write_atomic(&dest, filtered.as_bytes()).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to write isolated cookie copy".into(),
    })?;
    restrict_file_permissions(&dest);
    Ok(dest)
}

pub fn stage_job_cookie_copy(
    stored_cookie: &Path,
    platform: Platform,
    job_workspace_dir: &Path,
) -> Result<PathBuf, AppError> {
    let filtered = read_and_filter_cookies(stored_cookie, platform)?;
    let job_copy = job_workspace_dir.join("cookies.job.txt");
    write_atomic(&job_copy, filtered.as_bytes()).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to stage per-job cookie copy".into(),
    })?;
    restrict_file_permissions(&job_copy);
    Ok(job_copy)
}

pub fn remove_isolated_cookie_file(
    paths: &StoragePaths,
    platform: Platform,
) -> Result<(), AppError> {
    if let Some(dest) = cookie_copy_path(paths, platform)
        && dest.exists()
    {
        fs::remove_file(dest).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to delete isolated cookie copy".into(),
        })?;
    }
    Ok(())
}

fn read_and_filter_cookies(source_path: &Path, platform: Platform) -> Result<String, AppError> {
    let mut file = open_file_no_follow(source_path).map_err(|_| AppError {
        code: ErrorCode::CookieFileInvalid,
        retryable: false,
        detail_redacted: "cookie file could not be opened safely".into(),
    })?;
    let meta = file.metadata().map_err(|_| AppError {
        code: ErrorCode::CookieFileInvalid,
        retryable: false,
        detail_redacted: "cookie file metadata unavailable".into(),
    })?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COOKIE_FILE_BYTES {
        return Err(AppError {
            code: ErrorCode::CookieFileInvalid,
            retryable: false,
            detail_redacted: "cookie file size out of allowed range".into(),
        });
    }

    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut bytes).map_err(|_| AppError {
        code: ErrorCode::CookieFileInvalid,
        retryable: false,
        detail_redacted: "failed reading cookie file".into(),
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| AppError {
        code: ErrorCode::CookieFileInvalid,
        retryable: false,
        detail_redacted: "cookie file must be UTF-8".into(),
    })?;
    filter_netscape_cookies(text, platform)
}

pub fn filter_netscape_cookies(text: &str, platform: Platform) -> Result<String, AppError> {
    let mut kept = String::from("# Netscape HTTP Cookie File\n");
    let mut matched_rows = 0usize;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let body = if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            rest
        } else if line.starts_with('#') {
            continue;
        } else {
            line
        };
        let cols: Vec<&str> = body.split('\t').collect();
        if cols.len() != 7 {
            return Err(AppError {
                code: ErrorCode::CookieFileInvalid,
                retryable: false,
                detail_redacted: "cookie file does not match Netscape 7-column format".into(),
            });
        }
        if !matches!(cols[1], "TRUE" | "FALSE") || !matches!(cols[3], "TRUE" | "FALSE") {
            return Err(AppError {
                code: ErrorCode::CookieFileInvalid,
                retryable: false,
                detail_redacted: "invalid boolean flag in cookie row".into(),
            });
        }
        if cols[4].parse::<u64>().is_err() {
            return Err(AppError {
                code: ErrorCode::CookieFileInvalid,
                retryable: false,
                detail_redacted: "invalid expiration timestamp in cookie row".into(),
            });
        }
        if domain_matches_platform(cols[0], platform) {
            kept.push_str(line);
            kept.push('\n');
            matched_rows += 1;
        }
    }
    if matched_rows == 0 {
        return Err(AppError {
            code: ErrorCode::CookieFileInvalid,
            retryable: false,
            detail_redacted: "cookie file contains no cookies for the allowed platform domain"
                .into(),
        });
    }
    Ok(kept)
}

#[cfg(unix)]
fn restrict_file_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_file_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn filters_cookies_strictly_to_allowed_platform_domains_and_stages_job_copy() {
        let mixed = "# Netscape HTTP Cookie File\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1800000000\tHSID\tkeep_httponly\n\
            .youtube.com\tTRUE\t/\tTRUE\t1800000000\tSID\tkeep\n\
            .evilyoutube.com\tTRUE\t/\tTRUE\t1800000000\tSID\tdrop1\n\
            .youtube.com.evil.com\tTRUE\t/\tTRUE\t1800000000\tSID\tdrop2\n\
            .evil-youtube.com\tTRUE\t/\tTRUE\t1800000000\tSID\tdrop3\n\
            .example.com\tTRUE\t/\tTRUE\t1800000000\tOTHER\tdrop4\n";
        let filtered = filter_netscape_cookies(mixed, Platform::Youtube).unwrap();
        assert!(filtered.contains("#HttpOnly_.youtube.com"));
        assert!(filtered.contains("keep_httponly"));
        assert!(filtered.contains(".youtube.com"));
        assert!(!filtered.contains("evilyoutube.com"));
        assert!(!filtered.contains("youtube.com.evil.com"));
        assert!(!filtered.contains("evil-youtube.com"));
        assert!(!filtered.contains("example.com"));

        assert!(filter_netscape_cookies(mixed, Platform::Tiktok).is_err());

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ask2clip-cookies-{nanos}"));
        fs::create_dir_all(&root).unwrap();
        let paths = StoragePaths::under_root(&root);
        let src = root.join("src.txt");
        fs::write(&src, mixed).unwrap();

        let copied = install_isolated_cookie_file(&paths, Platform::Youtube, &src).unwrap();
        let job_dir = root.join("job");
        fs::create_dir_all(&job_dir).unwrap();
        let staged = stage_job_cookie_copy(&copied, Platform::Youtube, &job_dir).unwrap();
        assert!(staged.is_file());
        assert_eq!(fs::read_to_string(&staged).unwrap(), filtered);
        remove_isolated_cookie_file(&paths, Platform::Youtube).unwrap();
        assert!(!copied.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_cookie_install_rejects_ancestor_symlink_directory() {
        use std::os::unix::fs::symlink;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ask2clip-cookies-sym-{nanos}"));
        let real_dir = root.join("real");
        let link_dir = root.join("linked");
        fs::create_dir_all(&real_dir).unwrap();
        symlink(&real_dir, &link_dir).unwrap();
        let real_cookie = real_dir.join("cookies.txt");
        fs::write(
            &real_cookie,
            "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1800000000\tSID\tval\n",
        )
        .unwrap();

        let paths = StoragePaths::under_root(&root);
        let err =
            install_isolated_cookie_file(&paths, Platform::Youtube, &link_dir.join("cookies.txt"))
                .unwrap_err();
        assert_eq!(err.code, ErrorCode::CookieFileInvalid);
        let _ = fs::remove_dir_all(&root);
    }
}
