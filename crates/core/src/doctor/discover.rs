use std::collections::{BTreeMap, HashSet};
use std::env;
use std::path::{Path, PathBuf};

use crate::dto::{FoundBy, Settings, ToolId, ToolManager};
use crate::storage::safe_fs::normalize_for_compare;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePath {
    pub path: PathBuf,
    pub found_by: FoundBy,
    pub manager: ToolManager,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegPairCandidate {
    pub ffmpeg: CandidatePath,
    pub ffprobe: Option<CandidatePath>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchEnv {
    pub pinned_paths: BTreeMap<ToolId, PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    pub known_dirs: Vec<PathBuf>,
    pub excluded_dirs: Vec<PathBuf>,
    pub home: Option<PathBuf>,
}

impl SearchEnv {
    pub fn from_system(settings: &Settings, refresh_registry_path: bool) -> Self {
        let pinned_paths = settings
            .tools
            .pinned_paths
            .iter()
            .map(|(&tool, path)| (tool, PathBuf::from(path)))
            .collect();

        let mut path_dirs = Vec::new();
        if let Some(raw) = env::var_os("PATH") {
            path_dirs.extend(env::split_paths(&raw));
        }
        if refresh_registry_path {
            path_dirs.extend(read_windows_registry_path());
        }

        let mut excluded_dirs = Vec::new();
        if let Ok(cwd) = env::current_dir() {
            excluded_dirs.push(cwd);
        }
        if let Ok(exe) = env::current_exe()
            && let Some(dir) = exe.parent()
        {
            excluded_dirs.push(dir.to_path_buf());
        }

        let home = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from);

        Self {
            pinned_paths,
            path_dirs,
            known_dirs: default_known_dirs(),
            excluded_dirs,
            home,
        }
    }
}

pub fn executable_names(tool: ToolId) -> &'static [&'static str] {
    if cfg!(windows) {
        match tool {
            ToolId::YtDlp => &["yt-dlp.exe", "yt-dlp.cmd", "yt-dlp.bat", "yt-dlp.ps1"],
            ToolId::Ffmpeg => &["ffmpeg.exe", "ffmpeg.cmd", "ffmpeg.bat", "ffmpeg.ps1"],
            ToolId::Ffprobe => &["ffprobe.exe", "ffprobe.cmd", "ffprobe.bat", "ffprobe.ps1"],
            ToolId::Deno => &["deno.exe", "deno.cmd", "deno.bat", "deno.ps1"],
            ToolId::Node => &["node.exe", "node.cmd", "node.bat", "node.ps1"],
        }
    } else {
        match tool {
            ToolId::YtDlp => &["yt-dlp"],
            ToolId::Ffmpeg => &["ffmpeg"],
            ToolId::Ffprobe => &["ffprobe"],
            ToolId::Deno => &["deno"],
            ToolId::Node => &["node"],
        }
    }
}

pub fn find_candidates(tool: ToolId, env: &SearchEnv) -> Vec<CandidatePath> {
    if let Some(pinned) = env.pinned_paths.get(&tool) {
        return vec![CandidatePath {
            path: pinned.clone(),
            found_by: FoundBy::Pinned,
            manager: detect_manager(tool, pinned),
        }];
    }

    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let excluded: Vec<PathBuf> = env
        .excluded_dirs
        .iter()
        .map(|dir| normalize_for_compare(dir))
        .collect();

    for (dirs, found_by) in [
        (&env.path_dirs, FoundBy::Path),
        (&env.known_dirs, FoundBy::KnownDir),
    ] {
        for dir in dirs {
            if !is_searchable_dir(dir, &excluded) {
                continue;
            }
            for name in executable_names(tool) {
                let candidate = dir.join(name);
                if candidate.exists() {
                    let norm = normalize_for_compare(&candidate);
                    if seen.insert(norm) {
                        found.push(CandidatePath {
                            manager: detect_manager(tool, &candidate),
                            path: candidate,
                            found_by,
                        });
                    }
                    break;
                }
            }
        }
    }
    found
}

pub fn find_ffmpeg_candidates(env: &SearchEnv) -> Vec<FfmpegPairCandidate> {
    let ffmpegs = find_candidates(ToolId::Ffmpeg, env);
    let mut pairs = Vec::new();
    for ffmpeg in ffmpegs {
        let ffprobe = if let Some(pinned_fp) = env.pinned_paths.get(&ToolId::Ffprobe) {
            let same_parent = ffmpeg
                .path
                .parent()
                .zip(pinned_fp.parent())
                .is_some_and(|(a, b)| normalize_for_compare(a) == normalize_for_compare(b));
            if same_parent {
                Some(CandidatePath {
                    path: pinned_fp.clone(),
                    found_by: FoundBy::Pinned,
                    manager: detect_manager(ToolId::Ffprobe, pinned_fp),
                })
            } else {
                None
            }
        } else {
            find_sibling_ffprobe(&ffmpeg)
        };
        pairs.push(FfmpegPairCandidate { ffmpeg, ffprobe });
    }
    pairs
}

fn find_sibling_ffprobe(ffmpeg: &CandidatePath) -> Option<CandidatePath> {
    let dir = ffmpeg.path.parent()?;
    for name in executable_names(ToolId::Ffprobe) {
        let candidate = dir.join(name);
        if candidate.exists() {
            return Some(CandidatePath {
                manager: detect_manager(ToolId::Ffprobe, &candidate),
                path: candidate,
                found_by: ffmpeg.found_by,
            });
        }
    }
    None
}

fn is_searchable_dir(dir: &Path, excluded: &[PathBuf]) -> bool {
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return false;
    }
    let norm = normalize_for_compare(dir);
    !excluded.contains(&norm)
}

pub fn detect_manager(tool: ToolId, path: &Path) -> ToolManager {
    let raw = path.to_string_lossy();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("\\microsoft\\winget\\") || lower.contains("/microsoft/winget/") {
        return ToolManager::Winget;
    }
    if lower.starts_with("/opt/homebrew/")
        || lower.starts_with("/usr/local/cellar/")
        || lower.starts_with("/usr/local/opt/")
    {
        return ToolManager::Brew;
    }
    if let Ok(resolved) = path.canonicalize() {
        let res_lower = resolved.to_string_lossy().to_ascii_lowercase();
        if res_lower.contains("\\microsoft\\winget\\") || res_lower.contains("/microsoft/winget/") {
            return ToolManager::Winget;
        }
        if res_lower.starts_with("/opt/homebrew/")
            || res_lower.starts_with("/usr/local/cellar/")
            || res_lower.starts_with("/usr/local/opt/")
        {
            return ToolManager::Brew;
        }
    }
    if tool == ToolId::YtDlp {
        ToolManager::Standalone
    } else {
        ToolManager::Unknown
    }
}

fn default_known_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut dirs = vec![
            PathBuf::from("/opt/homebrew/opt/ffmpeg-full/bin"),
            PathBuf::from("/usr/local/opt/ffmpeg-full/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ];
        if let Some(home) = env::var_os("HOME") {
            let home_path = PathBuf::from(home);
            dirs.push(home_path.join(".deno").join("bin"));
            dirs.push(home_path.join(".local").join("bin"));
        }
        dirs
    }
    #[cfg(windows)]
    {
        let mut dirs = Vec::new();
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links"),
            );
        }
        dirs
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]
    }
}

#[cfg(windows)]
fn read_windows_registry_path() -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ,
        REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::PCWSTR;

    fn read_value(root: HKEY, subkey: &str, name: &str) -> Option<String> {
        let subkey_w: Vec<u16> = std::ffi::OsStr::new(subkey)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let name_w: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut key = HKEY::default();
        let open =
            unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), Some(0), KEY_READ, &mut key) };
        if open.0 != 0 {
            return None;
        }
        let mut kind = REG_VALUE_TYPE(0);
        let mut len = 0u32;
        let query_len = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut len),
            )
        };
        if query_len.0 != 0 || len == 0 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
            unsafe {
                let _ = RegCloseKey(key);
            }
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let query = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
        unsafe {
            let _ = RegCloseKey(key);
        }
        if query.0 != 0 {
            return None;
        }
        let words: Vec<u16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&chunk| u16::from_le_bytes(chunk))
            .collect();
        let end = words.iter().position(|&c| c == 0).unwrap_or(words.len());
        Some(String::from_utf16_lossy(&words[..end]))
    }

    let mut out = Vec::new();
    for (root, subkey) in [
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        (HKEY_CURRENT_USER, "Environment"),
    ] {
        if let Some(raw) = read_value(root, subkey, "Path") {
            let expanded = expand_percent_vars(&raw);
            out.extend(env::split_paths(&expanded));
        }
    }
    out
}

#[cfg(windows)]
fn expand_percent_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find('%') {
            let var = &after_start[..end];
            if !var.is_empty()
                && let Ok(val) = env::var(var)
            {
                out.push_str(&val);
            } else {
                out.push('%');
                out.push_str(var);
                out.push('%');
            }
            rest = &after_start[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(not(windows))]
fn read_windows_registry_path() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_brew_vs_standalone_manager_for_yt_dlp() {
        assert_eq!(
            detect_manager(ToolId::YtDlp, Path::new("/opt/homebrew/bin/yt-dlp")),
            ToolManager::Brew
        );
        assert_eq!(
            detect_manager(
                ToolId::YtDlp,
                Path::new("/usr/local/Cellar/yt-dlp/2026.12.12/bin/yt-dlp")
            ),
            ToolManager::Brew
        );
        assert_eq!(
            detect_manager(ToolId::YtDlp, Path::new("/tmp/custom-tools/yt-dlp")),
            ToolManager::Standalone
        );
        assert_eq!(
            detect_manager(ToolId::Ffmpeg, Path::new("/tmp/custom-tools/ffmpeg")),
            ToolManager::Unknown
        );
    }
}
