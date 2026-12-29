use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::dto::{
    AppError, Cut, ErrorCode, JobState, QcCheck, QcCheckId, QcReceipt, QcResult, Quality,
};
use crate::edl::{ClipEdl, Composite, ExportMode, Fit, Fps, Frame};
use crate::engine::failure::{Private, Stage, ffmpeg_error};
use crate::engine::ffmpeg::{self, Canvas, ClipLength, Color, Fades};
use crate::engine::ffprobe::MediaInfo;
use crate::engine::ytdlp::Pick;
use crate::geometry::{display_ratio, output_size};
use crate::jobs::{ItemContext, ItemOutcome, SlotKind, composite_output_name};
use crate::look_ahead::{Ahead, LookAhead, Request};
use crate::media_pipeline::{
    EncodeClock, SourceDescriptor, ToolRuntime, list_video_frames, measure_and_build_loudnorm,
    probe_media_info, probe_video_frames, run_ffmpeg, verify_stream_coverage,
};
use crate::qc::{ExtendedQcInput, evaluate_fps, evaluate_stream_start, run_extended_qc};
use crate::storage::cache::CacheStore;
use crate::storage::{StoragePaths, now_utc_secs};
use crate::time::{FrameRate, PreciseCut, precise_cut};

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedCompositeSpec {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub fit: Fit,
}

#[derive(Debug, Clone)]
pub struct CompositeClipInput {
    pub clip_id: String,
    pub source: SourceDescriptor,
    pub in_ms: u64,
    pub out_ms: u64,
    pub cookie_file: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CompositeExportParams {
    pub edl: ClipEdl,
    pub clips: Vec<CompositeClipInput>,
    pub output_dir: PathBuf,
    pub tools: ToolRuntime,
    pub paths: StoragePaths,
}

const MAX_CHAPTER_TITLE_CHARS: usize = 120;
/// The second chapter table of an MP4, which FFmpeg writes too, cuts a title after these bytes.
const MAX_CHAPTER_TITLE_BYTES: usize = 255;

/// One clip of a joined video, as the chapter marks need it.
#[derive(Debug, Clone, Copy)]
pub struct ChapterClip<'a> {
    pub label: &'a str,
    pub source_title: &'a str,
    pub source_key: &'a str,
    pub in_ms: u64,
    pub out_ms: u64,
    /// The frames that the clip has in the output.
    pub frames: u64,
}

/// The chapter marks of a joined video as an FFmpeg metadata file: one per clip, and one for clips
/// that simply go on. `None` if there would be only one.
pub fn chapter_metadata(rate: FrameRate, clips: &[ChapterClip<'_>]) -> Option<String> {
    // The title, the first frame, the end and the last clip of each chapter.
    let mut chapters: Vec<(&str, u64, u64, ChapterClip<'_>)> = Vec::new();
    let mut total = 0;
    for clip in clips {
        let title = match clip.label.trim() {
            "" => clip.source_title.trim(),
            label => label,
        };
        let end = total + clip.frames;
        match chapters.last_mut() {
            Some((last_title, _, last_end, last))
                if *last_title == title
                    && last.source_key == clip.source_key
                    && last.out_ms == clip.in_ms =>
            {
                *last_end = end;
                *last = *clip;
            }
            _ => chapters.push((title, total, end, *clip)),
        }
        total = end;
    }
    if chapters.len() < 2 {
        return None;
    }
    let mut text = String::from(";FFMETADATA1\n");
    for (title, start, end, _) in chapters {
        text += &format!(
            "[CHAPTER]\nTIMEBASE={}/{}\nSTART={start}\nEND={end}\ntitle={}\n",
            rate.den(),
            rate.num(),
            chapter_title(title)
        );
    }
    Some(text)
}

/// Cut to length, then escaped as the metadata format of FFmpeg asks.
fn chapter_title(title: &str) -> String {
    let lines = title.replace("\r\n", "\n").replace('\r', "\n");
    let mut escaped = String::new();
    let mut bytes = 0;
    for c in lines
        .chars()
        .filter(|&c| c != '\0')
        .take(MAX_CHAPTER_TITLE_CHARS)
    {
        bytes += c.len_utf8();
        if bytes > MAX_CHAPTER_TITLE_BYTES {
            break;
        }
        if matches!(c, '=' | ';' | '#' | '\\' | '\n') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

pub fn resolve_canvas(
    composite: &Composite,
    first_info: &MediaInfo,
) -> Result<(Canvas, ResolvedCompositeSpec), AppError> {
    let first_video = first_info.video.first().ok_or_else(|| AppError {
        code: ErrorCode::SourceFormatUnavailable,
        retryable: false,
        detail_redacted: "first clip has no video stream".into(),
    })?;

    let (width, height) = match composite.frame {
        Frame::Fixed { width, height, .. } => (width, height),
        Frame::MatchFirstClip { short_edge } => {
            let ratio = display_ratio(
                first_video.size,
                first_video.pixel_ratio,
                first_video.rotation,
            )
            .ok_or_else(|| AppError {
                code: ErrorCode::EdlInvalid,
                retryable: false,
                detail_redacted: "first clip display ratio is invalid".into(),
            })?;
            output_size(ratio, u32::from(short_edge)).ok_or_else(|| AppError {
                code: ErrorCode::EdlInvalid,
                retryable: false,
                detail_redacted: "computed canvas size is below 144px minimum".into(),
            })?
        }
    };

    let rate = match composite.fps {
        Fps::Fixed { num, den } => FrameRate::new(num, den).ok_or_else(|| AppError {
            code: ErrorCode::EdlInvalid,
            retryable: false,
            detail_redacted: "unsupported composite frame rate".into(),
        })?,
        Fps::MatchFirstClip => {
            let (n, d) = first_video.average_rate;
            FrameRate::nearest(n, d).unwrap_or_else(|| FrameRate::new(30, 1).unwrap())
        }
    };

    let canvas = Canvas {
        size: (width, height),
        fit: composite.fit,
        rate,
    };
    let resolved = ResolvedCompositeSpec {
        width,
        height,
        fps_num: rate.num(),
        fps_den: rate.den(),
        fit: composite.fit,
    };
    Ok((canvas, resolved))
}

pub fn run_composite_export(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &CompositeExportParams,
) -> Result<ItemOutcome, AppError> {
    if params.edl.export.mode != ExportMode::Composite || params.clips.is_empty() {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "composite export requires composite mode and at least one clip"
                .into(),
        });
    }
    let composite = params
        .edl
        .export
        .composite
        .as_ref()
        .ok_or_else(|| AppError {
            code: ErrorCode::EdlInvalid,
            retryable: false,
            detail_redacted: "missing composite settings".into(),
        })?;
    if params.tools.preferred_encoder.is_none() {
        return Err(AppError {
            code: ErrorCode::EncoderUnavailable,
            retryable: false,
            detail_redacted: "no working H.264 encoder available".into(),
        });
    }

    let private = Private::default();
    let pick = Pick::Encode(params.edl.export.quality);

    ctx.set_stage(JobState::Fetching)?;
    let mut stage_a: Vec<(PathBuf, MediaInfo, u64, u64, bool)> =
        Vec::with_capacity(params.clips.len());
    let mut protected_inputs: Vec<PathBuf> = Vec::new();
    let mut _sources = Vec::new();
    let requests: Vec<Request> = params
        .clips
        .iter()
        .map(|clip| Request {
            source: clip.source.clone(),
            range: Some((clip.in_ms, clip.out_ms)),
            cut: Cut::Precise,
            pick,
            cookie_file: clip.cookie_file.clone(),
            tools: params.tools.clone(),
            paths: params.paths.clone(),
        })
        .collect();
    // Nothing is fetched early with cookies.
    let early: Vec<Option<Request>> = requests
        .iter()
        .map(|request| (!request.source.login_required).then(|| request.clone()))
        .collect();
    let mut look_ahead = LookAhead::default();

    for (idx, (clip, request)) in params.clips.iter().zip(&requests).enumerate() {
        ctx.check_cancelled()?;
        let is_needed_again = requests[idx + 1..]
            .iter()
            .any(|later| later.is_same_file(request));
        let fetched = look_ahead.fetch(
            ctx,
            cache,
            request,
            &early[idx + 1..],
            Ahead::Joined,
            is_needed_again,
        )?;
        let mut path = fetched.0.clone();
        if let Some(lease) = &fetched.1 {
            protected_inputs.push(lease.path().to_path_buf());
        }
        _sources.push(fetched);
        let mut info = probe_media_info(
            &params.tools.ffprobe,
            &path,
            ctx.workspace_dir(),
            ctx.cancel_token(),
        )?;
        if info.is_mpeg_ts {
            let remuxed = ctx.workspace_dir().join(format!("remux_{idx:03}.mp4"));
            let res = run_ffmpeg(
                ctx,
                &params.tools.ffmpeg,
                ffmpeg::copy(&path, &remuxed),
                |_| {},
            )?;
            if !res.status.success() {
                return Err(ffmpeg_error(&res.log, Stage::Write, &private));
            }
            path = remuxed;
            info = probe_media_info(
                &params.tools.ffprobe,
                &path,
                ctx.workspace_dir(),
                ctx.cancel_token(),
            )?;
        }

        let cov = verify_stream_coverage(
            &info,
            &params.tools.ffprobe,
            &path,
            ctx.workspace_dir(),
            ctx.cancel_token(),
            clip.in_ms,
            clip.out_ms,
            clip.source.duration_ms,
            clip.source.duration_precision,
        )?;
        stage_a.push((
            path,
            info,
            clip.in_ms,
            cov.effective_out_ms,
            cov.eof_adjusted,
        ));
    }

    let (canvas, resolved) = resolve_canvas(composite, &stage_a[0].1)?;
    let mut frame_counts: Vec<u64> = Vec::with_capacity(stage_a.len());
    let mut sample_counts: Vec<u64> = Vec::with_capacity(stage_a.len());
    let mut cum_frames = 0u64;
    let mut any_eof_adjusted = false;
    for (_, _, in_ms, eff_out_ms, eof_adj) in &stage_a {
        if *eof_adj {
            any_eof_adjusted = true;
        }
        let n = canvas.rate.frames(eff_out_ms.saturating_sub(*in_ms));
        let s0 = canvas.rate.sample_at(cum_frames);
        let s1 = canvas.rate.sample_at(cum_frames.saturating_add(n));
        frame_counts.push(n);
        sample_counts.push(s1.saturating_sub(s0));
        cum_frames = cum_frames.saturating_add(n);
    }

    ctx.set_stage(JobState::Processing)?;
    let _enc_slot = ctx.acquire_slot(SlotKind::ExportEncode)?;

    let (width, height) = canvas.size;
    let pixels = u64::from(width) * u64::from(height) * cum_frames;
    let encoders = params.tools.encoders_for(pixels);
    let mut stage_b_done = false;
    let mut total_cloned_frames = 0u64;
    let any_source_has_audio = stage_a
        .iter()
        .any(|(_, info, _, _, _)| !info.audio.is_empty());
    // By frames, so that the share, and the time left with it, is right for clips of any length.
    let all_frames = cum_frames.max(1) as f64;
    for (attempt, &encoder) in encoders.iter().enumerate() {
        let can_retry = attempt + 1 < encoders.len();
        let mut has_failed = false;
        total_cloned_frames = 0;
        let clock = EncodeClock::start();
        let mut done_frames = 0u64;
        for (idx, (path, info, in_ms, eff_out_ms, _)) in stage_a.iter().enumerate() {
            ctx.check_cancelled()?;
            let src = ffmpeg::Source::new(path, info).ok_or_else(|| AppError {
                code: ErrorCode::HdrConversionUnavailable,
                retryable: false,
                detail_redacted: "unsupported color metadata in composite clip".into(),
            })?;
            if src.color == Color::Hdr && !params.tools.hdr_available {
                return Err(AppError {
                    code: ErrorCode::HdrConversionUnavailable,
                    retryable: false,
                    detail_redacted: "FFmpeg lacks zscale/tonemap filters for HDR to SDR".into(),
                });
            }
            let video = info.video.first().ok_or_else(|| AppError {
                code: ErrorCode::SourceFormatUnavailable,
                retryable: false,
                detail_redacted: "composite clip missing video stream".into(),
            })?;
            let frames = probe_video_frames(
                &params.tools.ffprobe,
                path,
                ctx.workspace_dir(),
                video.time_base,
                *in_ms,
                *eff_out_ms,
                ctx.cancel_token(),
            )?;
            let cut_plan = precise_cut(
                frames,
                video.time_base,
                info.start_us.unwrap_or(0),
                video.average_rate,
                (*in_ms, *eff_out_ms),
            )
            .ok_or_else(|| AppError {
                code: ErrorCode::RangeInvalid,
                retryable: false,
                detail_redacted: "no frames in composite clip range".into(),
            })?;
            total_cloned_frames = total_cloned_frames.saturating_add(missing_frames(
                canvas.rate,
                &cut_plan,
                frame_counts[idx],
            ));

            let norm_filter = if params.edl.export.normalize_loudness.unwrap_or(false)
                && src.has_audio
                && params.tools.loudnorm_available
            {
                let audio_seek_us = cut_plan
                    .seek_us
                    .saturating_add(cut_plan.held.map_or(0, |h| h.skip_us));
                measure_and_build_loudnorm(
                    &params.tools.ffmpeg,
                    path,
                    audio_seek_us,
                    cut_plan.length_us,
                    ctx.workspace_dir(),
                    ctx.cancel_token(),
                )
            } else {
                None
            };

            let clip_out = ctx.workspace_dir().join(ffmpeg::clip_name(idx));
            let args = ffmpeg::composite_clip_with_audio(
                &src,
                &cut_plan,
                ClipLength {
                    frames: frame_counts[idx],
                    samples: sample_counts[idx],
                    fades: fades_of(&params.clips, idx),
                },
                &canvas,
                encoder,
                norm_filter.as_deref(),
                &clip_out,
            )
            .ok_or_else(|| AppError {
                code: ErrorCode::EdlInvalid,
                retryable: false,
                detail_redacted: "cannot fit clip onto composite canvas".into(),
            })?;
            let planned_us = cut_plan.length_us;
            let reporter = ctx.progress_reporter();
            let timing = clock.clone();
            let (before, frames) = (done_frames as f64, frame_counts[idx] as f64);
            let res = run_ffmpeg(ctx, &params.tools.ffmpeg, args, move |enc| {
                let overall = ((before + frames * enc.share(planned_us)) / all_frames).min(1.0);
                reporter.report(
                    JobState::Processing,
                    Some(overall),
                    Some(enc.total_size),
                    timing.seconds_left(overall),
                );
            });
            let failure = match res {
                Ok(res) if res.status.success() => None,
                Ok(res) => Some(ffmpeg_error(&res.log, Stage::Write, &private)),
                Err(error) if error.code == ErrorCode::JobCancelled => return Err(error),
                Err(error) => Some(error),
            };
            if let Some(error) = failure {
                if can_retry {
                    has_failed = true;
                    break;
                }
                return Err(error);
            }
            done_frames = done_frames.saturating_add(frame_counts[idx]);
            let overall = done_frames as f64 / all_frames;
            ctx.report_progress(
                JobState::Processing,
                Some(overall),
                None,
                clock.seconds_left(overall),
            );
        }
        if !has_failed {
            stage_b_done = true;
            break;
        }
    }
    if !stage_b_done {
        return Err(AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "Stage B clip normalization failed".into(),
        });
    }

    ctx.set_stage(JobState::Concatenating)?;
    let list_path = ctx.workspace_dir().join("list.txt");
    let list_content = ffmpeg::clip_list(canvas.rate, &frame_counts);
    fs::write(&list_path, list_content).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to write concat list".into(),
    })?;

    let label_of = |clip_id: &str| {
        let clip = params.edl.clips.iter().find(|c| c.clip_id == clip_id);
        clip.map_or("", |clip| clip.label.as_str())
    };
    let chapter_clips: Vec<ChapterClip<'_>> = params
        .clips
        .iter()
        .zip(&frame_counts)
        .map(|(clip, &frames)| ChapterClip {
            label: label_of(&clip.clip_id),
            source_title: &clip.source.title,
            source_key: &clip.source.source_key,
            in_ms: clip.in_ms,
            out_ms: clip.out_ms,
            frames,
        })
        .collect();
    let chapters_path = match chapter_metadata(canvas.rate, &chapter_clips) {
        Some(text) => {
            let path = ctx.workspace_dir().join("chapters.txt");
            fs::write(&path, text).map_err(|_| AppError {
                code: ErrorCode::OutputWriteFailed,
                retryable: true,
                detail_redacted: "failed to write chapter list".into(),
            })?;
            Some(path)
        }
        None => None,
    };

    let staged = ctx.workspace_dir().join("composite_staged.mp4");
    let join_res = run_ffmpeg(
        ctx,
        &params.tools.ffmpeg,
        ffmpeg::join_clips(&list_path, chapters_path.as_deref(), &staged),
        |_| {},
    )?;
    if !join_res.status.success() {
        return Err(ffmpeg_error(&join_res.log, Stage::Write, &private));
    }

    let decode_res = run_ffmpeg(
        ctx,
        &params.tools.ffmpeg,
        ffmpeg::decode_check(&staged),
        |_| {},
    )?;
    if !decode_res.status.success() {
        return Err(ffmpeg_error(&decode_res.log, Stage::Verify, &private));
    }

    let out_info = probe_media_info(
        &params.tools.ffprobe,
        &staged,
        ctx.workspace_dir(),
        ctx.cancel_token(),
    )?;
    let qc = build_composite_qc(
        &out_info,
        &resolved,
        cum_frames,
        any_eof_adjusted,
        total_cloned_frames,
        any_source_has_audio,
        &params.tools,
        &staged,
        ctx.workspace_dir(),
        ctx.cancel_token(),
    );
    if qc.checks.iter().any(|c| c.result == QcResult::Fail) {
        return Err(AppError {
            code: ErrorCode::OutputVerifyFailed,
            retryable: true,
            detail_redacted: "composite output failed QC verification".into(),
        });
    }

    let final_name = composite_output_name(now_utc_secs());
    let committed =
        ctx.commit_output(&staged, &params.output_dir, &final_name, &protected_inputs)?;

    let total_dur_ms = out_info
        .duration_us
        .map(|us| u64::try_from(us.max(0)).unwrap_or(0) / 1000);
    Ok(ItemOutcome {
        output_name: Some(committed.file_name),
        actual_in_ms: Some(0),
        actual_out_ms: total_dur_ms,
        qc: Some(qc),
    })
}

/// Two clips of one source that touch each other sound like one.
fn fades_of(clips: &[CompositeClipInput], index: usize) -> Fades {
    let is_cut = |left: Option<&CompositeClipInput>, right: Option<&CompositeClipInput>| {
        !matches!((left, right), (Some(left), Some(right))
            if left.source.source_key == right.source.source_key && left.out_ms == right.in_ms)
    };
    let before = index.checked_sub(1).and_then(|before| clips.get(before));
    let clip = clips.get(index);
    Fades {
        start: is_cut(before, clip),
        end: is_cut(clip, clips.get(index + 1)),
    }
}

fn missing_frames(rate: FrameRate, cut: &PreciseCut, expected: u64) -> u64 {
    expected.saturating_sub(rate.frames(cut.length_us.div_ceil(1000)))
}

#[allow(clippy::too_many_arguments)]
fn build_composite_qc(
    out: &MediaInfo,
    spec: &ResolvedCompositeSpec,
    expected_frames: u64,
    any_eof_adjusted: bool,
    cloned_frames: u64,
    any_source_has_audio: bool,
    tools: &ToolRuntime,
    staged: &Path,
    workspace: &Path,
    cancel: &crate::process::CancelToken,
) -> QcReceipt {
    let mut checks = vec![
        QcCheck {
            id: QcCheckId::Opens,
            result: QcResult::Pass,
            reason: None,
            measured: None,
        },
        QcCheck {
            id: QcCheckId::Decode,
            result: QcResult::Pass,
            reason: None,
            measured: None,
        },
    ];

    let stream_ok = out.video.len() == 1 && out.audio.len() == 1;
    checks.push(QcCheck {
        id: QcCheckId::StreamCount,
        result: if stream_ok {
            QcResult::Pass
        } else {
            QcResult::Fail
        },
        reason: (!stream_ok).then(|| "composite must have 1 video and 1 audio stream".into()),
        measured: Some((out.video.len() + out.audio.len()) as f64),
    });

    if let Some(v) = out.video.first() {
        let geom_ok = v.size == (spec.width, spec.height);
        checks.push(QcCheck {
            id: QcCheckId::Geometry,
            result: if geom_ok {
                QcResult::Pass
            } else {
                QcResult::Fail
            },
            reason: (!geom_ok).then(|| "composite output dimensions mismatch".into()),
            measured: Some(v.size.0 as f64),
        });
        let pix_ok = v.pixel_format.as_deref() == Some("yuv420p");
        checks.push(QcCheck {
            id: QcCheckId::PixelFormat,
            result: if pix_ok {
                QcResult::Pass
            } else {
                QcResult::Fail
            },
            reason: (!pix_ok).then(|| "composite pixel format is not yuv420p".into()),
            measured: None,
        });
        let color_ok = v.colors.matrix.as_deref() == Some("bt709")
            && v.colors.transfer.as_deref() == Some("bt709")
            && v.colors.primaries.as_deref() == Some("bt709");
        checks.push(QcCheck {
            id: QcCheckId::ColorTags,
            result: if color_ok {
                QcResult::Pass
            } else {
                QcResult::Warn
            },
            reason: (!color_ok).then(|| "BT.709 color tags incomplete".into()),
            measured: None,
        });

        checks.push(evaluate_fps(v.average_rate, spec.fps_num, spec.fps_den));

        if let Ok(frames) = list_video_frames(&tools.ffprobe, staged, workspace, None, cancel) {
            let count_ok = frames.len() as u64 == expected_frames;
            checks.push(QcCheck {
                id: QcCheckId::FrameCount,
                result: if count_ok {
                    QcResult::Pass
                } else {
                    QcResult::Fail
                },
                reason: (!count_ok)
                    .then(|| format!("expected {expected_frames} frames, got {}", frames.len())),
                measured: Some(frames.len() as f64),
            });
        }
    }

    if let Some(a) = out.audio.first() {
        let audio_ok = a.sample_rate == Some(48_000) && a.channels == Some(2);
        checks.push(QcCheck {
            id: QcCheckId::AudioFormat,
            result: if audio_ok {
                QcResult::Pass
            } else {
                QcResult::Fail
            },
            reason: (!audio_ok).then(|| "composite audio must be 48kHz stereo".into()),
            measured: a.sample_rate.map(f64::from),
        });
    }

    if let (Some(v_dur), Some(a_dur)) = (
        out.video.first().and_then(|v| v.duration_us),
        out.audio.first().and_then(|a| a.duration_us),
    ) {
        let diff_ms = (v_dur - a_dur).unsigned_abs() as f64 / 1000.0;
        checks.push(QcCheck {
            id: QcCheckId::AvLength,
            result: if diff_ms <= 50.0 {
                QcResult::Pass
            } else {
                QcResult::Warn
            },
            reason: (diff_ms > 50.0).then(|| "A/V duration mismatch exceeds 50ms".into()),
            measured: Some(diff_ms),
        });
    }

    if any_eof_adjusted {
        checks.push(QcCheck {
            id: QcCheckId::EofAdjusted,
            result: QcResult::Warn,
            reason: Some("one or more clips adjusted to approx stream end".into()),
            measured: None,
        });
    }

    checks.push(evaluate_stream_start(
        out.video.first().and_then(|v| v.start_us),
        out.audio.first().and_then(|a| a.start_us),
    ));

    checks.push(QcCheck {
        id: QcCheckId::ClonedFrames,
        result: if cloned_frames > 0 {
            QcResult::Warn
        } else {
            QcResult::Pass
        },
        reason: (cloned_frames > 0).then(|| format!("cloned {cloned_frames} trailing frame(s)")),
        measured: Some(cloned_frames as f64),
    });

    if let Some(dur_us) = out.duration_us.and_then(|d| u64::try_from(d).ok())
        && dur_us > 0
    {
        checks.extend(run_extended_qc(&ExtendedQcInput {
            ffmpeg_path: &tools.ffmpeg,
            media_path: staged,
            workspace_dir: workspace,
            cancel,
            duration_us: dur_us,
            has_audio: !out.audio.is_empty(),
            source_has_audio: any_source_has_audio,
            missing_qc_filters: &tools.missing_qc_filters,
            check_video_anomalies: true,
        }));
    }

    QcReceipt { checks }
}

pub fn quality_for_edl(quality: Quality) -> Quality {
    quality
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::ShortEdge;
    use crate::edl::{AudioCodec, Container, VideoCodec};
    use crate::engine::ffprobe;
    use crate::time::TimeBase;

    #[test]
    fn missing_frames_ignores_a_higher_output_rate() {
        let rate = FrameRate::new(60, 1).unwrap();
        let cut = |frames, length_us| PreciseCut {
            seek_us: 0,
            frames,
            length_us,
            held: None,
        };
        assert_eq!(missing_frames(rate, &cut(194, 8_083_333), 485), 0);
        assert_eq!(missing_frames(rate, &cut(168, 7_000_000), 480), 60);
    }

    #[test]
    fn only_a_real_cut_is_faded() {
        let clip = |media_id: &str, in_ms, out_ms| CompositeClipInput {
            clip_id: "clip".into(),
            source: SourceDescriptor {
                source_key: format!("youtube:{media_id}"),
                ..crate::media_pipeline::tests::long_source()
            },
            in_ms,
            out_ms,
            cookie_file: None,
        };
        let clips = [
            clip("a", 1000, 2000),
            clip("a", 2000, 3000),
            clip("a", 3500, 4000),
            clip("b", 4000, 5000),
        ];
        let fades: Vec<_> = (0..clips.len())
            .map(|index| fades_of(&clips, index))
            .map(|fades| (fades.start, fades.end))
            .collect();
        assert_eq!(
            fades,
            [(true, false), (false, true), (true, true), (true, true)]
        );
    }

    #[test]
    fn resolves_match_first_clip_canvas_and_fps() {
        let comp = Composite {
            frame: Frame::MatchFirstClip {
                short_edge: ShortEdge::P720,
            },
            fps: Fps::MatchFirstClip,
            fit: Fit::BlurPad,
            video_codec: VideoCodec::H264,
            audio_codec: AudioCodec::Aac,
            container: Container::Mp4,
        };
        let info = MediaInfo {
            is_mpeg_ts: false,
            is_matroska: false,
            start_us: Some(0),
            duration_us: Some(10_000_000),
            video: vec![ffprobe::VideoStream {
                codec: "h264".into(),
                size: (1920, 1080),
                pixel_ratio: (1, 1),
                rotation: 90,
                time_base: TimeBase { num: 1, den: 30000 },
                average_rate: (30000, 1001),
                pixel_format: Some("yuv420p".into()),
                colors: ffprobe::ColorTags::default(),
                start_us: Some(0),
                duration_us: Some(10_000_000),
            }],
            audio: vec![],
        };
        let (canvas, spec) = resolve_canvas(&comp, &info).unwrap();
        assert_eq!(canvas.size, (720, 1280));
        assert_eq!((spec.fps_num, spec.fps_den), (30000, 1001));
    }

    fn chapter<'a>(
        label: &'a str,
        key: &'a str,
        range: (u64, u64),
        frames: u64,
    ) -> ChapterClip<'a> {
        ChapterClip {
            label,
            source_title: "Lecture",
            source_key: key,
            in_ms: range.0,
            out_ms: range.1,
            frames,
        }
    }

    #[test]
    fn chapters_start_on_the_frames_of_the_output() {
        let rate = FrameRate::new(30_000, 1001).unwrap();
        let clips = [
            chapter("Intro", "youtube:a", (0, 1000), 30),
            chapter("", "youtube:b", (5000, 6500), 45),
            chapter("End", "youtube:a", (9000, 10_000), 30),
        ];
        assert_eq!(
            chapter_metadata(rate, &clips).unwrap(),
            ";FFMETADATA1\n\
             [CHAPTER]\nTIMEBASE=1001/30000\nSTART=0\nEND=30\ntitle=Intro\n\
             [CHAPTER]\nTIMEBASE=1001/30000\nSTART=30\nEND=75\ntitle=Lecture\n\
             [CHAPTER]\nTIMEBASE=1001/30000\nSTART=75\nEND=105\ntitle=End\n"
        );
    }

    #[test]
    fn a_video_that_goes_on_without_a_gap_is_one_chapter() {
        let rate = FrameRate::new(30, 1).unwrap();
        let first = chapter("", "youtube:a", (0, 1000), 30);
        let goes_on = chapter("", "youtube:a", (1000, 2000), 30);
        let other = chapter("", "youtube:b", (2000, 3000), 30);
        let text = chapter_metadata(rate, &[first, goes_on, other]).unwrap();
        assert_eq!(text.matches("[CHAPTER]").count(), 2);
        assert!(text.contains("START=0\nEND=60\n"), "{text}");
        assert!(text.contains("START=60\nEND=90\n"), "{text}");

        // A single chapter says nothing, so none is written.
        assert_eq!(chapter_metadata(rate, &[first, goes_on]), None);
        assert_eq!(chapter_metadata(rate, &[first]), None);
        assert_eq!(chapter_metadata(rate, &[]), None);

        for next in [
            chapter("", "youtube:a", (1001, 2000), 30),
            chapter("Named", "youtube:a", (1000, 2000), 30),
            chapter("", "youtube:b", (1000, 2000), 30),
        ] {
            let text = chapter_metadata(rate, &[first, next]).unwrap();
            assert_eq!(text.matches("[CHAPTER]").count(), 2);
        }
    }

    #[test]
    fn chapter_titles_are_escaped_and_cut() {
        let rate = FrameRate::new(30, 1).unwrap();
        let odd = "a=b;c#d\\e\r\nf\0";
        let long = "x".repeat(200);
        // Three bytes each: the second chapter table of an MP4 holds 255 bytes of a title.
        let wide = "\u{ac00}".repeat(120);
        let text = chapter_metadata(
            rate,
            &[
                chapter(odd, "youtube:a", (0, 1000), 30),
                chapter(&long, "youtube:b", (0, 1000), 30),
                chapter(&wide, "youtube:c", (0, 1000), 30),
            ],
        )
        .unwrap();
        assert!(text.contains("title=a\\=b\\;c\\#d\\\\e\\\nf\n"), "{text}");
        assert!(text.contains(&format!("title={}\n", "x".repeat(120))));
        assert!(text.contains(&format!("title={}\n", "\u{ac00}".repeat(85))));
    }
}
