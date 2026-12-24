use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use ask2clip_core::doctor::{Doctor, SearchEnv};
use ask2clip_core::dto::{AppError, Cut, ErrorCode, JobKind, JobState, Settings};
use ask2clip_core::engine::failure::{Private, Stage, ffmpeg_error};
use ask2clip_core::engine::ffmpeg::{self, Encoder};
use ask2clip_core::engine::ffprobe;
use ask2clip_core::jobs::{ItemOutcome, JobEngine, JobRequest, JobSnapshot, JobSnapshotItem};
use ask2clip_core::process::{CancelToken, Running};
use ask2clip_core::storage::StoragePaths;
use ask2clip_core::storage::log::{LogRing, RedactionConfig};
use ask2clip_core::time::precise_cut;

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const ENCODE_TIMEOUT: Duration = Duration::from_secs(120);

pub fn run(args: &[&str]) -> ExitCode {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut in_ms: Option<u64> = None;
    let mut out_ms: Option<u64> = None;
    let mut mode = Cut::Precise;
    let mut encoder_name: Option<String> = None;
    let mut data_dir: Option<PathBuf> = None;

    let mut index = 0;
    while index < args.len() {
        let Some(&flag) = args.get(index) else {
            break;
        };
        let Some(&value) = args.get(index + 1) else {
            eprintln!("missing value for {flag}");
            return ExitCode::from(2);
        };
        match flag {
            "--input" => input = Some(PathBuf::from(value)),
            "--output" => output = Some(PathBuf::from(value)),
            "--in-ms" => in_ms = value.parse().ok(),
            "--out-ms" => out_ms = value.parse().ok(),
            "--mode" => {
                mode = match value {
                    "fast" => Cut::Fast,
                    "precise" => Cut::Precise,
                    _ => {
                        eprintln!("invalid --mode: {value}");
                        return ExitCode::from(2);
                    }
                };
            }
            "--encoder" => encoder_name = Some(value.to_owned()),
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            _ => {
                eprintln!("unknown option: {flag}");
                return ExitCode::from(2);
            }
        }
        index += 2;
    }

    let (Some(input), Some(output), Some(in_ms), Some(out_ms)) = (input, output, in_ms, out_ms)
    else {
        eprintln!(
            "usage: ask2clip-harness cut --input <file> --output <file> --in-ms <ms> --out-ms <ms> [--mode fast|precise] [--encoder <name>] [--data-dir <dir>]"
        );
        return ExitCode::from(2);
    };
    if in_ms >= out_ms {
        eprintln!("RANGE_INVALID: in-ms must be less than out-ms");
        return ExitCode::from(2);
    }

    let root = data_dir.unwrap_or_else(|| std::env::temp_dir().join("ask2clip-harness-cut"));
    let paths = StoragePaths::under_root(&root);
    let settings = Settings::default();
    let env = SearchEnv::from_system(&settings, true);
    let scan = Doctor::new(paths.clone()).scan(&settings, &env);

    let (Some(ffmpeg_path), Some(ffprobe_path)) =
        (scan.resolved.ffmpeg.clone(), scan.resolved.ffprobe.clone())
    else {
        eprintln!("TOOL_NOT_FOUND: ffmpeg and ffprobe pair not available");
        return ExitCode::from(1);
    };

    let encoder = if mode == Cut::Precise {
        match encoder_name {
            Some(name) => match Encoder::from_name(&name) {
                Some(enc) => Some(enc),
                None => {
                    eprintln!("ENCODER_UNAVAILABLE: unknown encoder {name}");
                    return ExitCode::from(1);
                }
            },
            None => scan.preferred_encoder(),
        }
    } else {
        None
    };
    if mode == Cut::Precise && encoder.is_none() {
        eprintln!("ENCODER_UNAVAILABLE: no working H.264 encoder");
        return ExitCode::from(1);
    }

    let output_dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let output_name = output
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("clip.mp4")
        .to_owned();

    let engine = JobEngine::new(paths, LogRing::new(RedactionConfig::default()));
    let request = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::QuickExport,
            edl_rev: None,
            items: vec![JobSnapshotItem {
                index: 0,
                clip_id: None,
                source_key: None,
                output_dir: output_dir.clone(),
                output_name: output_name.clone(),
                estimated_bytes: input.metadata().ok().map(|meta| meta.len()),
                payload: String::new(),
            }],
        },
        available_space_override: None,
    };
    let (job_id, _) = match engine.register(&request) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };

    let summary = engine.execute_registered(&job_id, None, |ctx, item| {
        ctx.set_stage(JobState::Processing)?;
        let private = Private::default();
        let mut source_path = input.canonicalize().unwrap_or_else(|_| input.clone());
        let mut info = probe_info(&ffprobe_path, &source_path, ctx.workspace_dir())?;

        if mode == Cut::Precise && info.is_mpeg_ts {
            let remuxed = ctx.workspace_dir().join("remuxed.mp4");
            let res = ctx.run_process(
                &ffmpeg_path,
                ffmpeg::copy(&source_path, &remuxed),
                Some(ENCODE_TIMEOUT),
                None,
                |_| {},
            )?;
            if !res.status.success() {
                return Err(ffmpeg_error(&res.log, Stage::Write, &private));
            }
            source_path = remuxed;
            info = probe_info(&ffprobe_path, &source_path, ctx.workspace_dir())?;
        }

        let ext = Path::new(&item.output_name)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("mp4");
        let staged = ctx.workspace_dir().join(format!("staged.{ext}"));

        match mode {
            Cut::Fast => {
                let start_us = info.start_us.unwrap_or(0);
                let in_us = i128::from(in_ms) * 1000;
                if in_us < i128::from(start_us) {
                    return Err(AppError {
                        code: ErrorCode::RangeInvalid,
                        retryable: false,
                        detail_redacted: "requested start precedes media start".into(),
                    });
                }
                let from_us = u64::try_from(in_us - i128::from(start_us)).unwrap_or(0);
                let length_us = (out_ms - in_ms) * 1000;
                let res = ctx.run_process(
                    &ffmpeg_path,
                    ffmpeg::fast_cut(&source_path, from_us, length_us, &staged),
                    Some(ENCODE_TIMEOUT),
                    None,
                    |_| {},
                )?;
                if !res.status.success() {
                    return Err(ffmpeg_error(&res.log, Stage::Write, &private));
                }
            }
            Cut::Precise => {
                let video = info.video.first().ok_or_else(|| AppError {
                    code: ErrorCode::SourceFormatUnavailable,
                    retryable: false,
                    detail_redacted: "no video stream".into(),
                })?;
                let frames = probe_frames(
                    &ffprobe_path,
                    &source_path,
                    ctx.workspace_dir(),
                    video.time_base,
                    in_ms,
                    out_ms,
                )?;
                let cut_plan = precise_cut(
                    frames,
                    video.time_base,
                    info.start_us.unwrap_or(0),
                    video.average_rate,
                    (in_ms, out_ms),
                )
                .ok_or_else(|| AppError {
                    code: ErrorCode::RangeInvalid,
                    retryable: false,
                    detail_redacted: "no frames in requested range".into(),
                })?;
                let src = ffmpeg::Source::new(&source_path, &info).ok_or_else(|| AppError {
                    code: ErrorCode::HdrConversionUnavailable,
                    retryable: false,
                    detail_redacted: "unsupported color tags".into(),
                })?;
                let res = ctx.run_process(
                    &ffmpeg_path,
                    ffmpeg::precise_cut(&src, &cut_plan, encoder.unwrap(), &staged),
                    Some(ENCODE_TIMEOUT),
                    None,
                    |_| {},
                )?;
                if !res.status.success() {
                    return Err(ffmpeg_error(&res.log, Stage::Write, &private));
                }
                let verify = ctx.run_process(
                    &ffmpeg_path,
                    ffmpeg::decode_check(&staged),
                    Some(ENCODE_TIMEOUT),
                    None,
                    |_| {},
                )?;
                if !verify.status.success() {
                    return Err(ffmpeg_error(&verify.log, Stage::Verify, &private));
                }
            }
        }

        let committed = ctx.commit_output(
            &staged,
            &item.output_dir,
            &item.output_name,
            std::slice::from_ref(&input),
        )?;
        Ok(ItemOutcome {
            output_name: Some(committed.file_name),
            actual_in_ms: Some(in_ms),
            actual_out_ms: Some(out_ms),
            qc: None,
        })
    });

    if summary.state == JobState::Completed {
        println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        ExitCode::SUCCESS
    } else {
        eprintln!("{}", serde_json::to_string_pretty(&summary).unwrap());
        ExitCode::from(1)
    }
}

fn probe_info(
    ffprobe_path: &Path,
    media: &Path,
    workspace: &Path,
) -> Result<ffprobe::MediaInfo, AppError> {
    let finished = Running::start(ffprobe_path, ffprobe::info(media), workspace)?
        .wait_for_output(&CancelToken::default(), Some(PROBE_TIMEOUT))?;
    if !finished.status.success() {
        return Err(AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: false,
            detail_redacted: "ffprobe failed".into(),
        });
    }
    ffprobe::read_info(&finished.stdout).ok_or_else(|| AppError {
        code: ErrorCode::ToolOutputInvalid,
        retryable: false,
        detail_redacted: "unreadable ffprobe output".into(),
    })
}

fn probe_frames(
    ffprobe_path: &Path,
    media: &Path,
    workspace: &Path,
    time_base: ask2clip_core::time::TimeBase,
    in_ms: u64,
    out_ms: u64,
) -> Result<Vec<ask2clip_core::time::SourceFrame>, AppError> {
    let run = |around| -> Result<Vec<ask2clip_core::time::SourceFrame>, AppError> {
        let finished = Running::start(ffprobe_path, ffprobe::frames(media, around), workspace)?
            .wait_for_output(&CancelToken::default(), Some(PROBE_TIMEOUT))?;
        if !finished.status.success() {
            return Err(AppError {
                code: ErrorCode::ToolOutputInvalid,
                retryable: false,
                detail_redacted: "ffprobe frame listing failed".into(),
            });
        }
        let text = String::from_utf8_lossy(&finished.stdout);
        ffprobe::read_frames(&text).ok_or_else(|| AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: false,
            detail_redacted: "invalid frame list".into(),
        })
    };
    let narrow = run(Some((in_ms, out_ms)))?;
    let has_at_or_before_in = time_base.den > 0
        && narrow.iter().any(|frame| {
            i128::from(frame.pts) * i128::from(time_base.num) * 1000
                <= i128::from(in_ms) * i128::from(time_base.den)
        });
    if has_at_or_before_in {
        return Ok(narrow);
    }
    run(None)
}
