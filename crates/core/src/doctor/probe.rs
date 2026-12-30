use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::doctor::ToolCapabilities;
use crate::dto::{AppError, EncoderCheck, ErrorCode, ToolId, ToolStatus};
use crate::engine::ffmpeg::Encoder;
use crate::process::{CancelToken, Running};

pub const MIN_DENO_VERSION: (u32, u32, u32) = (2, 3, 0);
pub const MIN_NODE_VERSION: (u32, u32, u32) = (22, 0, 0);

pub const REQUIRED_YTDLP_FLAGS: [&str; 7] = [
    "--js-runtimes",
    "--download-sections",
    "--downloader-args",
    "--format-sort",
    "--ignore-config",
    "--no-plugin-dirs",
    "--no-remote-components",
];

pub const REQUIRED_FFMPEG_FILTERS: [&str; 20] = [
    "scale",
    "pad",
    "crop",
    "boxblur",
    "overlay",
    "fps",
    "split",
    "setsar",
    "setparams",
    "format",
    "tpad",
    "trim",
    "aresample",
    "aformat",
    "apad",
    "atrim",
    "anullsrc",
    "setpts",
    "asetpts",
    "atempo",
];

pub const HDR_FILTERS: [&str; 2] = ["zscale", "tonemap"];

pub const QC_FILTERS: [&str; 4] = ["freezedetect", "blackdetect", "astats", "silencedetect"];

pub const LOUDNORM_FILTERS: [&str; 2] = ["loudnorm", "alimiter"];

#[derive(Debug, Clone, Copy)]
pub struct ProbeTimeouts {
    pub command: Duration,
    pub encoder: Duration,
}

impl Default for ProbeTimeouts {
    fn default() -> Self {
        Self {
            command: Duration::from_secs(15),
            encoder: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub status: ToolStatus,
    pub version: Option<String>,
    pub missing_features: Vec<String>,
    pub encoders: Option<Vec<EncoderCheck>>,
    pub capabilities: ToolCapabilities,
}

pub fn probe_tool(
    tool: ToolId,
    program: &Path,
    workspace_dir: &Path,
    timeouts: &ProbeTimeouts,
) -> ProbeOutcome {
    match tool {
        ToolId::YtDlp => probe_yt_dlp(program, workspace_dir, timeouts),
        ToolId::Ffmpeg => probe_ffmpeg(program, workspace_dir, timeouts),
        ToolId::Ffprobe => probe_ffprobe(program, workspace_dir, timeouts),
        ToolId::Deno => probe_js_runtime(program, workspace_dir, timeouts, MIN_DENO_VERSION),
        ToolId::Node => probe_js_runtime(program, workspace_dir, timeouts, MIN_NODE_VERSION),
    }
}

fn run_capture(
    program: &Path,
    args: impl IntoIterator<Item = OsString>,
    workspace_dir: &Path,
    timeout: Duration,
) -> Result<(bool, String), AppError> {
    let running = Running::start(program, args, workspace_dir)?;
    let finished = running.wait_for_output(&CancelToken::default(), Some(timeout))?;
    let stdout = String::from_utf8_lossy(&finished.stdout).into_owned();
    let combined = if stdout.trim().is_empty() {
        finished.log
    } else {
        stdout
    };
    Ok((finished.status.success(), combined))
}

fn unknown_outcome(reason: &str) -> ProbeOutcome {
    ProbeOutcome {
        status: ToolStatus::Unknown,
        version: None,
        missing_features: vec![reason.into()],
        encoders: None,
        capabilities: ToolCapabilities::default(),
    }
}

fn map_probe_error(error: &AppError) -> ProbeOutcome {
    match error.code {
        ErrorCode::RequestTimedOut => unknown_outcome("probe_timed_out"),
        ErrorCode::ToolRejectedShim => ProbeOutcome {
            status: ToolStatus::Rejected,
            version: None,
            missing_features: vec!["rejected_shim".into()],
            encoders: None,
            capabilities: ToolCapabilities::default(),
        },
        _ => unknown_outcome("probe_failed"),
    }
}

fn probe_yt_dlp(program: &Path, workspace_dir: &Path, timeouts: &ProbeTimeouts) -> ProbeOutcome {
    let (ok, version_out) = match run_capture(
        program,
        [OsString::from("--version")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !ok {
        return unknown_outcome("version_command_failed");
    }
    let version = first_nonempty_line(&version_out).map(ToOwned::to_owned);
    if version.is_none() {
        return ProbeOutcome {
            status: ToolStatus::UnsupportedVersion,
            version: None,
            missing_features: vec!["version_unreadable".into()],
            encoders: None,
            capabilities: ToolCapabilities::default(),
        };
    }

    let (help_ok, help_out) = match run_capture(
        program,
        [OsString::from("--help")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !help_ok {
        return unknown_outcome("help_command_failed");
    }
    let missing: Vec<String> = REQUIRED_YTDLP_FLAGS
        .iter()
        .filter(|&&flag| !has_flag(&help_out, flag))
        .map(|&flag| flag.to_owned())
        .collect();
    let status = if missing.is_empty() {
        ToolStatus::Ready
    } else {
        ToolStatus::UnsupportedVersion
    };
    ProbeOutcome {
        status,
        version,
        missing_features: missing,
        encoders: None,
        capabilities: ToolCapabilities::default(),
    }
}

fn probe_ffprobe(program: &Path, workspace_dir: &Path, timeouts: &ProbeTimeouts) -> ProbeOutcome {
    let (ok, out) = match run_capture(
        program,
        [OsString::from("-version")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !ok {
        return unknown_outcome("version_command_failed");
    }
    let version = parse_ffmpeg_version(&out);
    let status = if version.is_some() {
        ToolStatus::Ready
    } else {
        ToolStatus::UnsupportedVersion
    };
    ProbeOutcome {
        status,
        version: version.clone(),
        missing_features: if status == ToolStatus::Ready {
            Vec::new()
        } else {
            vec!["version_unreadable".into()]
        },
        encoders: None,
        capabilities: ToolCapabilities {
            version_ok: version.is_some(),
            ..Default::default()
        },
    }
}

fn probe_ffmpeg(program: &Path, workspace_dir: &Path, timeouts: &ProbeTimeouts) -> ProbeOutcome {
    let (ok, ver_out) = match run_capture(
        program,
        [OsString::from("-version")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !ok {
        return unknown_outcome("version_command_failed");
    }
    let version = parse_ffmpeg_version(&ver_out);
    if version.is_none() {
        return ProbeOutcome {
            status: ToolStatus::UnsupportedVersion,
            version: None,
            missing_features: vec!["version_unreadable".into()],
            encoders: Some(Vec::new()),
            capabilities: ToolCapabilities::default(),
        };
    }

    let (filters_ok, filters_out) = match run_capture(
        program,
        [OsString::from("-hide_banner"), OsString::from("-filters")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !filters_ok {
        return unknown_outcome("filters_command_failed");
    }
    let present_filters = parse_ffmpeg_table_names(&filters_out);

    let mut missing_features: Vec<String> = REQUIRED_FFMPEG_FILTERS
        .iter()
        .filter(|&&name| !present_filters.contains(name))
        .map(|&name| name.to_owned())
        .collect();
    let has_all_composite_filters = missing_features.is_empty();

    let missing_hdr: Vec<String> = HDR_FILTERS
        .iter()
        .filter(|&&name| !present_filters.contains(name))
        .map(|&name| name.to_owned())
        .collect();
    let has_hdr_filters = missing_hdr.is_empty();

    let missing_qc_filters: Vec<String> = QC_FILTERS
        .iter()
        .filter(|&&name| !present_filters.contains(name))
        .map(|&name| name.to_owned())
        .collect();

    let has_loudnorm_filters = LOUDNORM_FILTERS
        .iter()
        .all(|&name| present_filters.contains(name));

    let (enc_ok, enc_out) = match run_capture(
        program,
        [OsString::from("-hide_banner"), OsString::from("-encoders")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !enc_ok {
        return unknown_outcome("encoders_command_failed");
    }
    let listed_encoders = parse_ffmpeg_table_names(&enc_out);

    // An FFmpeg that cannot answer this still works, just without faster sections.
    let has_bounded_requests = run_capture(
        program,
        ["-hide_banner", "-h", "protocol=http"].map(OsString::from),
        workspace_dir,
        timeouts.command,
    )
    .is_ok_and(|(ok, out)| {
        ok && out
            .lines()
            .any(|line| line.trim_start().starts_with("-request_size "))
    });

    let mut checks = Vec::new();
    let mut working_encoders = Vec::new();
    for encoder in Encoder::ALL {
        if !listed_encoders.contains(encoder.name()) {
            continue;
        }
        let test_output = workspace_dir.join(format!("probe_{}.mp4", encoder.name()));
        let _ = std::fs::remove_file(&test_output);
        let ok = match run_capture(
            program,
            encoder.probe_args(&test_output),
            workspace_dir,
            timeouts.encoder,
        ) {
            Ok((success, _)) => success && test_output.metadata().is_ok_and(|meta| meta.len() > 0),
            Err(_) => false,
        };
        let _ = std::fs::remove_file(&test_output);
        if ok {
            working_encoders.push(encoder.name().to_owned());
        }
        checks.push(EncoderCheck {
            name: encoder.name().to_owned(),
            ok,
        });
    }

    if working_encoders.is_empty() {
        missing_features.push("h264_encoder".into());
    }
    for hdr in &missing_hdr {
        missing_features.push(format!("hdr:{hdr}"));
    }

    let status = if !has_all_composite_filters {
        ToolStatus::UnsupportedVersion
    } else if working_encoders.is_empty() {
        ToolStatus::Degraded
    } else {
        ToolStatus::Ready
    };

    ProbeOutcome {
        status,
        version,
        missing_features,
        encoders: Some(checks),
        capabilities: ToolCapabilities {
            version_ok: true,
            has_all_composite_filters,
            has_hdr_filters,
            has_loudnorm_filters,
            has_bounded_requests,
            missing_qc_filters,
            working_encoders,
        },
    }
}

fn probe_js_runtime(
    program: &Path,
    workspace_dir: &Path,
    timeouts: &ProbeTimeouts,
    min_version: (u32, u32, u32),
) -> ProbeOutcome {
    let (ok, out) = match run_capture(
        program,
        [OsString::from("--version")],
        workspace_dir,
        timeouts.command,
    ) {
        Ok(result) => result,
        Err(error) => return map_probe_error(&error),
    };
    if !ok {
        return unknown_outcome("version_command_failed");
    }
    let Some((ver_str, semver)) = parse_semver(&out) else {
        return ProbeOutcome {
            status: ToolStatus::UnsupportedVersion,
            version: first_nonempty_line(&out).map(ToOwned::to_owned),
            missing_features: vec!["version_unreadable".into()],
            encoders: None,
            capabilities: ToolCapabilities::default(),
        };
    };
    if semver < min_version {
        return ProbeOutcome {
            status: ToolStatus::UnsupportedVersion,
            version: Some(ver_str),
            missing_features: vec![format!(
                "min_version:{}.{}.{}",
                min_version.0, min_version.1, min_version.2
            )],
            encoders: None,
            capabilities: ToolCapabilities::default(),
        };
    }
    ProbeOutcome {
        status: ToolStatus::Ready,
        version: Some(ver_str),
        missing_features: Vec::new(),
        encoders: None,
        capabilities: ToolCapabilities::default(),
    }
}

fn first_nonempty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn has_flag(help: &str, flag: &str) -> bool {
    let mut rest = help;
    while let Some(pos) = rest.find(flag) {
        let before_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
        let after = &rest[pos + flag.len()..];
        let after_ok = after
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_');
        if before_ok && after_ok {
            return true;
        }
        rest = &rest[pos + flag.len()..];
    }
    false
}

pub fn parse_ffmpeg_version(text: &str) -> Option<String> {
    let first = first_nonempty_line(text)?;
    let rest = first.split_once("version ")?.1;
    let token = rest.split_whitespace().next()?;
    (!token.is_empty()).then(|| token.to_owned())
}

pub fn parse_ffmpeg_table_names(text: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(flags) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if flags.len() >= 2
            && flags.bytes().all(|b| b.is_ascii_alphabetic() || b == b'.')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            names.insert(name.to_owned());
        }
    }
    names
}

pub fn parse_semver(text: &str) -> Option<(String, (u32, u32, u32))> {
    let line = first_nonempty_line(text)?;
    for token in line.split_whitespace() {
        let cleaned = token.trim_start_matches(['v', 'V']);
        let core = cleaned.split(['-', '+']).next().unwrap_or(cleaned);
        let mut nums = core.split('.');
        let (Some(a), Some(b)) = (nums.next(), nums.next()) else {
            continue;
        };
        let c = nums.next().unwrap_or("0");
        if let (Ok(major), Ok(minor), Ok(patch)) =
            (a.parse::<u32>(), b.parse::<u32>(), c.parse::<u32>())
        {
            return Some((cleaned.to_owned(), (major, minor, patch)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions_flags_and_ffmpeg_tables() {
        assert_eq!(
            parse_ffmpeg_version("ffmpeg version 9.1 Copyright (c) 2000-2026"),
            Some("9.1".into())
        );
        assert_eq!(
            parse_semver("deno 2.3.1 (release, aarch64-apple-darwin)"),
            Some(("2.3.1".into(), (2, 3, 1)))
        );
        assert_eq!(
            parse_semver("v24.18.0\n"),
            Some(("24.18.0".into(), (24, 18, 0)))
        );
        assert!(has_flag("  --js-runtimes RUNTIMES", "--js-runtimes"));
        assert!(!has_flag("  --js-runtimes-extra", "--js-runtimes"));

        let filters = parse_ffmpeg_table_names(
            "Filters:\n T.. = Timeline\n ... scale V->V Scale\n T.C zscale V->V Zscale\n",
        );
        assert!(filters.contains("scale"));
        assert!(filters.contains("zscale"));
        assert!(!filters.contains("Timeline"));
    }
}
