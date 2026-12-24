use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryCheck {
    Valid(PathBuf),
    Missing,
    Rejected(String),
}

pub fn verify_executable(path: &Path) -> BinaryCheck {
    if !path.is_absolute() {
        return BinaryCheck::Rejected("not_absolute".into());
    }
    if !path.exists() {
        return BinaryCheck::Missing;
    }
    let resolved = match path.canonicalize() {
        Ok(resolved) => resolved,
        Err(_) => return BinaryCheck::Missing,
    };
    let Ok(meta) = fs::metadata(&resolved) else {
        return BinaryCheck::Missing;
    };
    if !meta.is_file() {
        return BinaryCheck::Rejected("not_regular_file".into());
    }

    #[cfg(windows)]
    {
        verify_windows(path, &resolved)
    }
    #[cfg(unix)]
    {
        verify_unix(path, &resolved, &meta)
    }
    #[cfg(not(any(windows, unix)))]
    {
        BinaryCheck::Valid(resolved)
    }
}

#[cfg(windows)]
fn verify_windows(original: &Path, resolved: &Path) -> BinaryCheck {
    for candidate in [original, resolved] {
        let is_exe = candidate
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
        if !is_exe {
            return BinaryCheck::Rejected("rejected_shim".into());
        }
    }
    let mut header = [0u8; 2];
    let Ok(mut file) = File::open(resolved) else {
        return BinaryCheck::Rejected("unreadable_binary".into());
    };
    if file.read_exact(&mut header).is_err() || &header != b"MZ" {
        return BinaryCheck::Rejected("invalid_binary".into());
    }
    BinaryCheck::Valid(resolved.to_path_buf())
}

#[cfg(unix)]
fn verify_unix(original: &Path, resolved: &Path, meta: &fs::Metadata) -> BinaryCheck {
    use std::os::unix::fs::PermissionsExt;

    let mode = meta.permissions().mode();
    if mode & 0o111 == 0 {
        return BinaryCheck::Rejected("not_executable".into());
    }
    if mode & 0o002 != 0 {
        return BinaryCheck::Rejected("world_writable_binary".into());
    }
    for candidate in [original, resolved] {
        if let Some(parent) = candidate.parent()
            && let Ok(parent_meta) = fs::metadata(parent)
        {
            let pmode = parent_meta.permissions().mode();
            if pmode & 0o002 != 0 && pmode & 0o1000 == 0 {
                return BinaryCheck::Rejected("world_writable_parent".into());
            }
        }
    }
    let mut header = [0u8; 4];
    let Ok(mut file) = File::open(resolved) else {
        return BinaryCheck::Rejected("unreadable_binary".into());
    };
    let read = file.read(&mut header).unwrap_or(0);
    if read < 2 {
        return BinaryCheck::Rejected("invalid_binary".into());
    }
    let is_shebang = &header[..2] == b"#!";
    let is_macho = read >= 4 && is_macho_magic(header);
    let is_elf = read >= 4 && header == *b"\x7fELF";
    if !(is_shebang || is_macho || is_elf) {
        return BinaryCheck::Rejected("invalid_binary".into());
    }
    BinaryCheck::Valid(resolved.to_path_buf())
}

#[cfg(unix)]
fn is_macho_magic(header: [u8; 4]) -> bool {
    let val = u32::from_be_bytes(header);
    matches!(
        val,
        0xFEED_FACE
            | 0xCEFA_EDFE
            | 0xFEED_FACF
            | 0xCFFA_EDFE
            | 0xCAFE_BABE
            | 0xBEBA_FECA
            | 0xCAFE_BABF
            | 0xBFBA_FECA
    )
}
