use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::dto::{
    AppError, Cut, DurationPrecision, ErrorCode, JobState, Platform, PreviewTier, QcCheck,
    QcCheckId, QcReceipt, QcResult, Quality,
};
use crate::engine::failure::{Private, Stage, ffmpeg_error, is_address_refused, ytdlp_error};
use crate::engine::ffmpeg::{self, Color, Encoder};
use crate::engine::ffprobe::{self, MediaInfo, StreamKind};
use crate::engine::progress::{DownloadLine, DownloadProgress, EncodeProgress};
use crate::engine::ytdlp::{Fetch, Pick, YtDlp};
use crate::jobs::engine::DEFAULT_STALL_TIMEOUT;
use crate::jobs::{ItemContext, ItemOutcome, SlotKind};
use crate::loudness;
use crate::preview::{CodecSupport, PreviewPath, decide_preview_path, preview_mime_for_ext};
use crate::process::{CancelToken, Running, StallMonitor};
use crate::qc::{ExtendedQcInput, evaluate_stream_start, run_extended_qc};
use crate::source::SourceUrl;
use crate::storage::cache::{CacheKey, CacheKind, CacheLease, CacheLookup, CacheStore};
use crate::storage::{StoragePaths, now_utc_secs};
use crate::time::{SourceFrame, TimeBase, precise_cut};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const LOUDNESS_MEASURE_TIMEOUT: Duration = Duration::from_secs(60);
const ENCODE_TIMEOUT: Duration = Duration::from_secs(600);
const FAST_CUT_PRE_MARGIN_MS: u64 = 10_000;
const PRECISE_CUT_MARGIN_MS: u64 = 2_000;
const L_PREVIEW_WINDOW_MS: u64 = 60_000;
const AUDIO_COVERAGE_TOLERANCE_MS: u64 = 100;
const APPROX_EOF_TOLERANCE_MS: u64 = 1_000;

static DOWNLOAD_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn allocate_download_dir(workspace_dir: &Path) -> Result<PathBuf, AppError> {
    fs::create_dir_all(workspace_dir).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to prepare download workspace".into(),
    })?;
    for _ in 0..1024 {
        let seq = DOWNLOAD_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = workspace_dir.join(format!("dl_{seq:04}"));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                return Err(AppError {
                    code: ErrorCode::OutputWriteFailed,
                    retryable: true,
                    detail_redacted: "failed to create download subdirectory".into(),
                });
            }
        }
    }
    Err(AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "exhausted download subdirectory allocation attempts".into(),
    })
}

#[derive(Debug, Clone)]
pub struct ToolRuntime {
    pub yt_dlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub js_runtime: Option<(crate::dto::JsRuntime, PathBuf)>,
    pub allow_remote_components: bool,
    pub preferred_encoder: Option<Encoder>,
    pub hdr_available: bool,
    pub loudnorm_available: bool,
    pub missing_qc_filters: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SourceDescriptor {
    pub source_key: String,
    pub platform: Platform,
    pub media_id: String,
    pub canonical_url: String,
    pub title: String,
    pub duration_ms: u64,
    pub duration_precision: DurationPrecision,
    pub preview_tier: PreviewTier,
    pub login_required: bool,
    pub has_hdr: Option<bool>,
    pub raw_lookup_json: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct QuickExportParams {
    pub source: SourceDescriptor,
    pub range: Option<(u64, u64)>,
    pub cut: Cut,
    pub quality: Quality,
    pub normalize_loudness: bool,
    pub cookie_file: Option<PathBuf>,
    pub output_dir: PathBuf,
    pub output_name: String,
    pub tools: ToolRuntime,
    pub paths: StoragePaths,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewReadyPath {
    Native,
    Proxy,
}

#[derive(Debug, Clone)]
pub struct PreviewParams {
    pub source: SourceDescriptor,
    pub window: Option<(u64, u64)>,
    pub force_proxy: bool,
    pub codec_support: CodecSupport,
    pub tools: ToolRuntime,
    pub paths: StoragePaths,
}

#[derive(Debug, Clone)]
pub struct PreparedPreview {
    pub file_path: PathBuf,
    pub mime: &'static str,
    pub ready_path: PreviewReadyPath,
    pub media_origin_ms: u64,
    pub window: Option<(u64, u64)>,
}

pub fn quality_format_key(pick: Pick) -> String {
    match pick {
        Pick::Copy(Quality::Original) => "copy:original".into(),
        Pick::Copy(Quality::MaxShortEdge(edge)) => format!("copy:{}", u32::from(edge)),
        Pick::Encode(Quality::Original) => "encode:original".into(),
        Pick::Encode(Quality::MaxShortEdge(edge)) => format!("encode:{}", u32::from(edge)),
        Pick::Preview => "preview:480".into(),
    }
}

pub fn clamp_l_preview_window(
    requested: Option<(u64, u64)>,
    duration_ms: u64,
) -> Option<(u64, u64)> {
    if duration_ms == 0 {
        return None;
    }
    let (raw_start, raw_end) = match requested {
        Some((s, e)) if e > s => (s, e.min(s.saturating_add(L_PREVIEW_WINDOW_MS))),
        Some((s, _)) => (s, s.saturating_add(L_PREVIEW_WINDOW_MS)),
        None => (0, L_PREVIEW_WINDOW_MS),
    };
    let start = raw_start.min(duration_ms.saturating_sub(1_000));
    let end = raw_end
        .min(duration_ms)
        .max(start.saturating_add(1_000).min(duration_ms));
    (end > start).then_some((start, end))
}

pub fn run_quick_export(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &QuickExportParams,
) -> Result<ItemOutcome, AppError> {
    if params.source.login_required && params.cookie_file.is_none() {
        return Err(AppError {
            code: ErrorCode::SourceLoginRequired,
            retryable: false,
            detail_redacted: "login-required source needs a platform cookie file".into(),
        });
    }

    if let Some((in_ms, out_ms)) = params.range
        && (in_ms >= out_ms
            || out_ms.saturating_sub(in_ms) < 500
            || out_ms > params.source.duration_ms)
    {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "export range is outside valid bounds".into(),
        });
    }

    let encoder = if params.range.is_some() && params.cut == Cut::Precise {
        Some(params.tools.preferred_encoder.ok_or_else(|| AppError {
            code: ErrorCode::EncoderUnavailable,
            retryable: false,
            detail_redacted: "no working H.264 encoder available".into(),
        })?)
    } else {
        None
    };

    let pick = if params.range.is_some() && params.cut == Cut::Precise {
        Pick::Encode(params.quality)
    } else {
        Pick::Copy(params.quality)
    };

    ctx.set_stage(JobState::Fetching)?;
    let _net_permit = ctx.acquire_slot(SlotKind::Download)?;

    let mut protected_inputs: Vec<PathBuf> = Vec::new();
    let (downloaded_path, _lease_guard) = acquire_source_for_cut(
        ctx,
        cache,
        &params.source,
        params.range,
        params.cut,
        pick,
        params.cookie_file.as_deref(),
        &params.tools,
        &params.paths,
    )?;
    if let Some(ref lease) = _lease_guard {
        protected_inputs.push(lease.path().to_path_buf());
    }
    drop(_net_permit);

    ctx.set_stage(JobState::Processing)?;
    let _encode_permit = ctx.acquire_slot(SlotKind::ExportEncode)?;

    let private = Private::default();
    let mut working_source = downloaded_path;
    let mut info = probe_media_info(
        &params.tools.ffprobe,
        &working_source,
        ctx.workspace_dir(),
        ctx.cancel_token(),
    )?;

    let source_has_audio = !info.audio.is_empty();
    let mut checks: Vec<QcCheck> = Vec::new();
    let mut expected_precise_frames: Option<u64> = None;
    let (actual_in_ms, mut actual_out_ms, staged, final_name) = match params.range {
        None => {
            let ext = working_source
                .extension()
                .and_then(|s| s.to_str())
                .filter(|s| matches!(*s, "mp4" | "mkv" | "webm"))
                .unwrap_or("mp4");
            let staged = ctx.workspace_dir().join(format!("staged.{ext}"));
            let res = ctx.run_process(
                &params.tools.ffmpeg,
                ffmpeg::copy(&working_source, &staged),
                Some(ENCODE_TIMEOUT),
                None,
                |_| {},
            )?;
            if !res.status.success() {
                return Err(ffmpeg_error(&res.log, Stage::Write, &private));
            }
            let out_name = replace_extension(&params.output_name, ext);
            (0, params.source.duration_ms, staged, out_name)
        }
        Some((in_ms, out_ms)) => {
            let cov = verify_stream_coverage(
                &info,
                &params.tools.ffprobe,
                &working_source,
                ctx.workspace_dir(),
                ctx.cancel_token(),
                in_ms,
                out_ms,
                params.source.duration_ms,
                params.source.duration_precision,
            )?;
            let eff_out_ms = cov.effective_out_ms;
            if cov.eof_adjusted {
                checks.push(QcCheck {
                    id: QcCheckId::EofAdjusted,
                    result: QcResult::Warn,
                    reason: Some(
                        "adjusted end to actual stream end within 1s approx tolerance".into(),
                    ),
                    measured: Some(eff_out_ms as f64),
                });
            }
            if let Some(gap_ms) = cov.audio_lead_gap_ms
                && gap_ms > AUDIO_COVERAGE_TOLERANCE_MS
            {
                checks.push(QcCheck {
                    id: QcCheckId::AudioLeadGap,
                    result: QcResult::Warn,
                    reason: Some("audio starts after video keyframe".into()),
                    measured: Some(gap_ms as f64 / 1000.0),
                });
            }

            match params.cut {
                Cut::Fast => {
                    let ext = working_source
                        .extension()
                        .and_then(|s| s.to_str())
                        .filter(|s| matches!(*s, "mp4" | "mkv" | "webm"))
                        .unwrap_or("mp4");
                    let staged = ctx.workspace_dir().join(format!("staged.{ext}"));
                    let start_us = info.start_us.unwrap_or(0);
                    let in_us = i128::from(in_ms) * 1000;
                    let from_us = u64::try_from((in_us - i128::from(start_us)).max(0)).unwrap_or(0);
                    let length_us = eff_out_ms.saturating_sub(in_ms) * 1000;
                    let res = ctx.run_process(
                        &params.tools.ffmpeg,
                        ffmpeg::fast_cut(&working_source, from_us, length_us, &staged),
                        Some(ENCODE_TIMEOUT),
                        None,
                        |_| {},
                    )?;
                    if !res.status.success() {
                        return Err(ffmpeg_error(&res.log, Stage::Write, &private));
                    }
                    let kf_ms = info.video.first().and_then(|video| {
                        probe_keyframe_before_ms(
                            &params.tools.ffprobe,
                            &working_source,
                            ctx.workspace_dir(),
                            video.time_base,
                            in_ms,
                            ctx.cancel_token(),
                        )
                    });
                    let real_in_ms = kf_ms.map_or(in_ms, |kf| kf.min(in_ms));
                    let shift_ms = in_ms.saturating_sub(real_in_ms);
                    if shift_ms > 50 {
                        checks.push(QcCheck {
                            id: QcCheckId::StartShift,
                            result: QcResult::Warn,
                            reason: Some(format!(
                                "fast cut started {:.2}s earlier at keyframe",
                                shift_ms as f64 / 1000.0
                            )),
                            measured: Some((shift_ms as f64 / 10.0).round() / 100.0),
                        });
                    }
                    let out_name = replace_extension(&params.output_name, ext);
                    (real_in_ms, eff_out_ms, staged, out_name)
                }
                Cut::Precise => {
                    if info.is_mpeg_ts {
                        let remuxed = ctx.workspace_dir().join("remuxed.mp4");
                        let res = ctx.run_process(
                            &params.tools.ffmpeg,
                            ffmpeg::copy(&working_source, &remuxed),
                            Some(ENCODE_TIMEOUT),
                            None,
                            |_| {},
                        )?;
                        if !res.status.success() {
                            return Err(ffmpeg_error(&res.log, Stage::Write, &private));
                        }
                        working_source = remuxed;
                        info = probe_media_info(
                            &params.tools.ffprobe,
                            &working_source,
                            ctx.workspace_dir(),
                            ctx.cancel_token(),
                        )?;
                    }

                    let src =
                        ffmpeg::Source::new(&working_source, &info).ok_or_else(|| AppError {
                            code: ErrorCode::HdrConversionUnavailable,
                            retryable: false,
                            detail_redacted: "source color metadata cannot be safely converted"
                                .into(),
                        })?;
                    if src.color == Color::Hdr && !params.tools.hdr_available {
                        return Err(AppError {
                            code: ErrorCode::HdrConversionUnavailable,
                            retryable: false,
                            detail_redacted: "FFmpeg lacks zscale/tonemap filters for HDR to SDR"
                                .into(),
                        });
                    }

                    let video = info.video.first().ok_or_else(|| AppError {
                        code: ErrorCode::SourceFormatUnavailable,
                        retryable: false,
                        detail_redacted: "source has no video stream".into(),
                    })?;
                    let frames = probe_video_frames(
                        &params.tools.ffprobe,
                        &working_source,
                        ctx.workspace_dir(),
                        video.time_base,
                        in_ms,
                        eff_out_ms,
                        ctx.cancel_token(),
                    )?;
                    let cut_plan = precise_cut(
                        frames,
                        video.time_base,
                        info.start_us.unwrap_or(0),
                        video.average_rate,
                        (in_ms, eff_out_ms),
                    )
                    .ok_or_else(|| AppError {
                        code: ErrorCode::RangeInvalid,
                        retryable: false,
                        detail_redacted: "no displayable video frames in requested range".into(),
                    })?;

                    expected_precise_frames = Some(cut_plan.frames);
                    let norm_filter = if params.normalize_loudness
                        && src.has_audio
                        && params.tools.loudnorm_available
                    {
                        let audio_seek_us = cut_plan
                            .seek_us
                            .saturating_add(cut_plan.held.map_or(0, |h| h.skip_us));
                        measure_and_build_loudnorm(
                            &params.tools.ffmpeg,
                            &working_source,
                            audio_seek_us,
                            cut_plan.length_us,
                            ctx.workspace_dir(),
                            ctx.cancel_token(),
                        )
                    } else {
                        None
                    };

                    let staged = ctx.workspace_dir().join("staged.mp4");
                    let planned_us = cut_plan.length_us;
                    let enc_progress = Arc::new(Mutex::new(EncodeProgress::default()));
                    let enc_clone = Arc::clone(&enc_progress);
                    let reporter = ctx.progress_reporter();
                    let res = ctx.run_process(
                        &params.tools.ffmpeg,
                        ffmpeg::precise_cut_with_audio(
                            &src,
                            &cut_plan,
                            encoder.unwrap(),
                            norm_filter.as_deref(),
                            &staged,
                        ),
                        Some(ENCODE_TIMEOUT),
                        None,
                        move |line| {
                            if let Ok(mut guard) = enc_clone.lock()
                                && let Some(enc) = guard.line(line)
                            {
                                reporter.report(
                                    JobState::Processing,
                                    Some(enc.share(planned_us)),
                                    Some(enc.total_size),
                                    None,
                                );
                            }
                        },
                    )?;
                    if !res.status.success() {
                        return Err(ffmpeg_error(&res.log, Stage::Write, &private));
                    }

                    let verify = ctx.run_process(
                        &params.tools.ffmpeg,
                        ffmpeg::decode_check(&staged),
                        Some(ENCODE_TIMEOUT),
                        None,
                        |_| {},
                    )?;
                    if !verify.status.success() {
                        return Err(ffmpeg_error(&verify.log, Stage::Verify, &private));
                    }
                    checks.push(QcCheck {
                        id: QcCheckId::Decode,
                        result: QcResult::Pass,
                        reason: None,
                        measured: None,
                    });

                    let out_name = replace_extension(&params.output_name, "mp4");
                    (in_ms, eff_out_ms, staged, out_name)
                }
            }
        }
    };

    let out_info = probe_media_info(
        &params.tools.ffprobe,
        &staged,
        ctx.workspace_dir(),
        ctx.cancel_token(),
    )?;
    if params.range.is_some()
        && params.cut == Cut::Fast
        && let Some(out_dur_us) = out_info.duration_us
        && out_dur_us > 0
    {
        let out_dur_ms = u64::try_from(out_dur_us).unwrap_or(0) / 1000;
        let inferred_end = actual_in_ms
            .saturating_add(out_dur_ms)
            .min(params.source.duration_ms);
        if inferred_end > actual_in_ms {
            actual_out_ms = inferred_end;
        }
    }
    let is_precise_cut = params.cut == Cut::Precise && params.range.is_some();
    append_output_qc_checks(&mut checks, &out_info, is_precise_cut);

    if is_precise_cut {
        checks.push(evaluate_stream_start(
            out_info.video.first().and_then(|v| v.start_us),
            out_info.audio.first().and_then(|a| a.start_us),
        ));
        if let Some(expected_frames) = expected_precise_frames
            && let Some(video) = out_info.video.first()
            && let Ok(out_frames) = probe_video_frames(
                &params.tools.ffprobe,
                &staged,
                ctx.workspace_dir(),
                video.time_base,
                0,
                u64::MAX / 2,
                ctx.cancel_token(),
            )
        {
            let count_ok = out_frames.len() as u64 == expected_frames;
            checks.push(QcCheck {
                id: QcCheckId::FrameCount,
                result: if count_ok {
                    QcResult::Pass
                } else {
                    QcResult::Fail
                },
                reason: (!count_ok).then(|| {
                    format!(
                        "expected {expected_frames} frames, got {}",
                        out_frames.len()
                    )
                }),
                measured: Some(out_frames.len() as f64),
            });
        }
        if let Some(dur_us) = out_info.duration_us.and_then(|d| u64::try_from(d).ok())
            && dur_us > 0
        {
            checks.extend(run_extended_qc(&ExtendedQcInput {
                ffmpeg_path: &params.tools.ffmpeg,
                media_path: &staged,
                workspace_dir: ctx.workspace_dir(),
                cancel: ctx.cancel_token(),
                duration_us: dur_us,
                has_audio: !out_info.audio.is_empty(),
                source_has_audio,
                missing_qc_filters: &params.tools.missing_qc_filters,
                check_video_anomalies: true,
            }));
        }
    }

    if checks.iter().any(|c| c.result == QcResult::Fail) {
        return Err(AppError {
            code: ErrorCode::OutputVerifyFailed,
            retryable: true,
            detail_redacted: "exported output failed QC verification".into(),
        });
    }

    let committed =
        ctx.commit_output(&staged, &params.output_dir, &final_name, &protected_inputs)?;

    Ok(ItemOutcome {
        output_name: Some(committed.file_name),
        actual_in_ms: Some(actual_in_ms),
        actual_out_ms: Some(actual_out_ms),
        qc: Some(QcReceipt { checks }),
    })
}

pub fn run_prepare_preview(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &PreviewParams,
) -> Result<PreparedPreview, AppError> {
    let source_url = SourceUrl::new(
        params.source.platform,
        &params.source.media_id,
        &params.source.canonical_url,
    )
    .ok_or_else(|| AppError {
        code: ErrorCode::UrlUnsupported,
        retryable: false,
        detail_redacted: "source URL failed canonical validation".into(),
    })?;

    let private = Private::default();
    let now = now_utc_secs();

    match params.source.preview_tier {
        PreviewTier::S => {
            let source_key = CacheKey {
                platform: params.source.platform,
                media_id: params.source.media_id.clone(),
                format_key: quality_format_key(Pick::Copy(Quality::Original)),
                range_ms: None,
            };
            ctx.set_stage(JobState::Fetching)?;
            let _net = ctx.acquire_slot(SlotKind::Download)?;
            let (source_path, ext, _raw_lease) =
                match cache.lookup(CacheKind::Sources, &source_key, now) {
                    CacheLookup::Hit(hit) => {
                        let ext = hit.meta.ext.clone().unwrap_or_else(|| "mp4".into());
                        (hit.lease.path().to_path_buf(), ext, Some(hit.lease))
                    }
                    CacheLookup::Changed(err) => return Err(err),
                    CacheLookup::Miss => {
                        let (dl_path, fmt_id, ext) = download_source(
                            ctx,
                            &params.tools,
                            &params.paths,
                            &source_url,
                            Pick::Copy(Quality::Original),
                            DownloadRange::Whole,
                            params.source.raw_lookup_json.as_deref(),
                        )?;
                        let _ = cache.put(
                            CacheKind::Sources,
                            source_key.clone(),
                            Some(fmt_id),
                            Some(ext.clone()),
                            &dl_path,
                            now_utc_secs(),
                        );
                        if let CacheLookup::Hit(hit) =
                            cache.lookup(CacheKind::Sources, &source_key, now_utc_secs())
                        {
                            (hit.lease.path().to_path_buf(), ext, Some(hit.lease))
                        } else {
                            (dl_path, ext, None)
                        }
                    }
                };
            drop(_net);

            prepare_playable_file(ctx, cache, &source_path, &ext, params, None, 0, &private)
        }
        PreviewTier::L => {
            let window = clamp_l_preview_window(params.window, params.source.duration_ms)
                .ok_or_else(|| AppError {
                    code: ErrorCode::RangeInvalid,
                    retryable: false,
                    detail_redacted: "invalid preview window".into(),
                })?;
            let format_key = quality_format_key(Pick::Preview);
            let raw_key = CacheKey {
                platform: params.source.platform,
                media_id: params.source.media_id.clone(),
                format_key: format_key.clone(),
                range_ms: Some(window),
            };
            let lookup_res = match cache.lookup(CacheKind::Proxies, &raw_key, now) {
                CacheLookup::Miss => cache.lookup_covering(
                    CacheKind::Proxies,
                    params.source.platform,
                    &params.source.media_id,
                    &format_key,
                    window,
                    now,
                ),
                other => other,
            };
            let (raw_path, ext, effective_window, _raw_lease) = match lookup_res {
                CacheLookup::Hit(hit) => {
                    let ext = hit.meta.ext.clone().unwrap_or_else(|| "mp4".into());
                    let win = hit.meta.range_ms.unwrap_or(window);
                    (hit.lease.path().to_path_buf(), ext, win, Some(hit.lease))
                }
                CacheLookup::Changed(err) => return Err(err),
                CacheLookup::Miss => {
                    ctx.set_stage(JobState::Fetching)?;
                    let _net = ctx.acquire_slot(SlotKind::Download)?;
                    let (dl_path, fmt_id, ext) = download_source(
                        ctx,
                        &params.tools,
                        &params.paths,
                        &source_url,
                        Pick::Preview,
                        DownloadRange::Section(window.0, window.1),
                        params.source.raw_lookup_json.as_deref(),
                    )?;
                    drop(_net);

                    let _ = cache.put(
                        CacheKind::Proxies,
                        raw_key.clone(),
                        Some(fmt_id),
                        Some(ext.clone()),
                        &dl_path,
                        now_utc_secs(),
                    );
                    match cache.lookup(CacheKind::Proxies, &raw_key, now_utc_secs()) {
                        CacheLookup::Hit(hit) => {
                            (hit.lease.path().to_path_buf(), ext, window, Some(hit.lease))
                        }
                        _ => (dl_path, ext, window, None),
                    }
                }
            };

            let info = probe_media_info(
                &params.tools.ffprobe,
                &raw_path,
                ctx.workspace_dir(),
                ctx.cancel_token(),
            )?;
            let origin_ms = info
                .start_us
                .map(|us| u64::try_from(us.max(0)).unwrap_or(0) / 1000)
                .unwrap_or(effective_window.0);

            prepare_playable_file(
                ctx,
                cache,
                &raw_path,
                &ext,
                params,
                Some(effective_window),
                origin_ms,
                &private,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_playable_file(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    input_path: &Path,
    ext: &str,
    params: &PreviewParams,
    window: Option<(u64, u64)>,
    media_origin_ms: u64,
    private: &Private<'_>,
) -> Result<PreparedPreview, AppError> {
    let info = probe_media_info(
        &params.tools.ffprobe,
        input_path,
        ctx.workspace_dir(),
        ctx.cancel_token(),
    )?;
    let video = info.video.first().ok_or_else(|| AppError {
        code: ErrorCode::PreviewCodecUnsupported,
        retryable: false,
        detail_redacted: "preview source has no video stream".into(),
    })?;
    let acodec = info.audio.first().map(|a| a.codec.as_str());
    let plan = if params.force_proxy {
        PreviewPath::ProxyH264
    } else {
        decide_preview_path(ext, &video.codec, acodec, &params.codec_support)
    };

    match plan {
        PreviewPath::Native => {
            let mime = preview_mime_for_ext(ext).ok_or_else(|| AppError {
                code: ErrorCode::PreviewCodecUnsupported,
                retryable: false,
                detail_redacted: "unsupported native preview container".into(),
            })?;
            Ok(PreparedPreview {
                file_path: input_path.to_path_buf(),
                mime,
                ready_path: PreviewReadyPath::Native,
                media_origin_ms,
                window,
            })
        }
        PreviewPath::RemuxWebm => {
            ctx.set_stage(JobState::Processing)?;
            let _enc = ctx.acquire_slot(SlotKind::PreviewProxy)?;
            let key = CacheKey {
                platform: params.source.platform,
                media_id: params.source.media_id.clone(),
                format_key: "preview:remux:webm".into(),
                range_ms: window,
            };
            let remux_lookup = match cache.lookup(CacheKind::Proxies, &key, now_utc_secs()) {
                CacheLookup::Miss if window.is_some() => cache.lookup_covering(
                    CacheKind::Proxies,
                    params.source.platform,
                    &params.source.media_id,
                    "preview:remux:webm",
                    window.unwrap(),
                    now_utc_secs(),
                ),
                other => other,
            };
            if let CacheLookup::Hit(hit) = remux_lookup {
                return Ok(PreparedPreview {
                    file_path: hit.lease.path().to_path_buf(),
                    mime: "video/webm",
                    ready_path: PreviewReadyPath::Native,
                    media_origin_ms,
                    window: hit.meta.range_ms.or(window),
                });
            }
            let staged = ctx.workspace_dir().join("preview.webm");
            let res = ctx.run_process(
                &params.tools.ffmpeg,
                ffmpeg::copy(input_path, &staged),
                Some(ENCODE_TIMEOUT),
                None,
                |_| {},
            )?;
            if !res.status.success() {
                return Err(ffmpeg_error(&res.log, Stage::Write, private));
            }
            let _ = cache.put(
                CacheKind::Proxies,
                key.clone(),
                None,
                Some("webm".into()),
                &staged,
                now_utc_secs(),
            );
            let final_path = match cache.lookup(CacheKind::Proxies, &key, now_utc_secs()) {
                CacheLookup::Hit(hit) => hit.lease.path().to_path_buf(),
                _ => staged,
            };
            Ok(PreparedPreview {
                file_path: final_path,
                mime: "video/webm",
                ready_path: PreviewReadyPath::Native,
                media_origin_ms,
                window,
            })
        }
        PreviewPath::ProxyH264 => {
            ctx.set_stage(JobState::Processing)?;
            let _enc = ctx.acquire_slot(SlotKind::PreviewProxy)?;
            let key = CacheKey {
                platform: params.source.platform,
                media_id: params.source.media_id.clone(),
                format_key: "preview:proxy:h264".into(),
                range_ms: window,
            };
            let proxy_lookup = match cache.lookup(CacheKind::Proxies, &key, now_utc_secs()) {
                CacheLookup::Miss if window.is_some() => cache.lookup_covering(
                    CacheKind::Proxies,
                    params.source.platform,
                    &params.source.media_id,
                    "preview:proxy:h264",
                    window.unwrap(),
                    now_utc_secs(),
                ),
                other => other,
            };
            if let CacheLookup::Hit(hit) = proxy_lookup {
                return Ok(PreparedPreview {
                    file_path: hit.lease.path().to_path_buf(),
                    mime: "video/mp4",
                    ready_path: PreviewReadyPath::Proxy,
                    media_origin_ms,
                    window: hit.meta.range_ms.or(window),
                });
            }
            let encoder = params.tools.preferred_encoder.ok_or_else(|| AppError {
                code: ErrorCode::PreviewCodecUnsupported,
                retryable: false,
                detail_redacted: "no H.264 encoder available for preview proxy".into(),
            })?;
            let src = ffmpeg::Source::new(input_path, &info).ok_or_else(|| AppError {
                code: ErrorCode::PreviewCodecUnsupported,
                retryable: false,
                detail_redacted: "source color tags unsupported for proxy".into(),
            })?;
            let staged = ctx.workspace_dir().join("preview.mp4");
            let args = ffmpeg::proxy(&src, encoder, &staged).ok_or_else(|| AppError {
                code: ErrorCode::PreviewCodecUnsupported,
                retryable: false,
                detail_redacted: "source geometry unsupported for proxy".into(),
            })?;
            let res = ctx.run_process(
                &params.tools.ffmpeg,
                args,
                Some(ENCODE_TIMEOUT),
                None,
                |_| {},
            )?;
            if !res.status.success() {
                return Err(AppError {
                    code: ErrorCode::PreviewCodecUnsupported,
                    retryable: false,
                    detail_redacted: "preview proxy transcode failed".into(),
                });
            }
            let _ = cache.put(
                CacheKind::Proxies,
                key.clone(),
                None,
                Some("mp4".into()),
                &staged,
                now_utc_secs(),
            );
            let final_path = match cache.lookup(CacheKind::Proxies, &key, now_utc_secs()) {
                CacheLookup::Hit(hit) => hit.lease.path().to_path_buf(),
                _ => staged,
            };
            Ok(PreparedPreview {
                file_path: final_path,
                mime: "video/mp4",
                ready_path: PreviewReadyPath::Proxy,
                media_origin_ms,
                window,
            })
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum DownloadRange<'a> {
    Whole,
    Section(u64, u64),
    WithCookies(&'a Path),
}

#[allow(clippy::too_many_arguments)]
pub fn acquire_source_for_cut(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    source: &SourceDescriptor,
    range: Option<(u64, u64)>,
    cut: Cut,
    pick: Pick,
    cookie_file: Option<&Path>,
    tools: &ToolRuntime,
    paths: &StoragePaths,
) -> Result<(PathBuf, Option<CacheLease>), AppError> {
    let source_url = SourceUrl::new(source.platform, &source.media_id, &source.canonical_url)
        .ok_or_else(|| AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "source URL failed canonical validation".into(),
        })?;

    if source.login_required {
        let cookie = cookie_file.ok_or_else(|| AppError {
            code: ErrorCode::SourceLoginRequired,
            retryable: false,
            detail_redacted: "login-required source needs a platform cookie file".into(),
        })?;
        let job_cookie =
            crate::cookies::stage_job_cookie_copy(cookie, source.platform, ctx.workspace_dir())?;
        let (dl_path, _, _) = download_source(
            ctx,
            tools,
            paths,
            &source_url,
            pick,
            DownloadRange::WithCookies(&job_cookie),
            None,
        )?;
        let _ = fs::remove_file(&job_cookie);
        return Ok((dl_path, None));
    }

    let format_key = quality_format_key(pick);
    match (source.preview_tier, range) {
        (PreviewTier::S, _) | (PreviewTier::L, None) => {
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key,
                range_ms: None,
            };
            let now = now_utc_secs();
            let hit_direct = cache.lookup(CacheKind::Sources, &key, now);
            let effective_lookup = match hit_direct {
                CacheLookup::Miss if source.has_hdr == Some(false) => {
                    if let Pick::Encode(q) = pick {
                        let copy_key = CacheKey {
                            platform: source.platform,
                            media_id: source.media_id.clone(),
                            format_key: quality_format_key(Pick::Copy(q)),
                            range_ms: None,
                        };
                        cache.lookup(CacheKind::Sources, &copy_key, now)
                    } else {
                        CacheLookup::Miss
                    }
                }
                other => other,
            };
            match effective_lookup {
                CacheLookup::Hit(hit) => Ok((hit.lease.path().to_path_buf(), Some(hit.lease))),
                CacheLookup::Changed(err) => Err(err),
                CacheLookup::Miss => {
                    let (dl_path, fmt_id, ext) = download_source(
                        ctx,
                        tools,
                        paths,
                        &source_url,
                        pick,
                        DownloadRange::Whole,
                        source.raw_lookup_json.as_deref(),
                    )?;
                    if source.preview_tier == PreviewTier::S {
                        let _ = cache.put(
                            CacheKind::Sources,
                            key.clone(),
                            Some(fmt_id),
                            Some(ext),
                            &dl_path,
                            now_utc_secs(),
                        );
                        if let CacheLookup::Hit(hit) =
                            cache.lookup(CacheKind::Sources, &key, now_utc_secs())
                        {
                            return Ok((hit.lease.path().to_path_buf(), Some(hit.lease)));
                        }
                    }
                    Ok((dl_path, None))
                }
            }
        }
        (PreviewTier::L, Some((in_ms, out_ms))) => {
            let (sec_from, sec_to) = match cut {
                Cut::Fast => (in_ms.saturating_sub(FAST_CUT_PRE_MARGIN_MS), out_ms),
                Cut::Precise => (
                    in_ms.saturating_sub(PRECISE_CUT_MARGIN_MS),
                    out_ms
                        .saturating_add(PRECISE_CUT_MARGIN_MS)
                        .min(source.duration_ms),
                ),
            };
            let (dl_path, _, _) = download_source(
                ctx,
                tools,
                paths,
                &source_url,
                pick,
                DownloadRange::Section(sec_from, sec_to),
                source.raw_lookup_json.as_deref(),
            )?;
            Ok((dl_path, None))
        }
    }
}

fn download_source(
    ctx: &mut ItemContext<'_>,
    tools: &ToolRuntime,
    paths: &StoragePaths,
    source_url: &SourceUrl,
    pick: Pick,
    range: DownloadRange<'_>,
    raw_lookup_json: Option<&[u8]>,
) -> Result<(PathBuf, String, String), AppError> {
    let private = Private::default();
    let ytdlp_cache = paths.ytdlp_cache_dir();
    let js_ref = tools
        .js_runtime
        .as_ref()
        .map(|(kind, path)| (*kind, path.as_path()));
    let ffmpeg_dir = tools.ffmpeg.parent();

    for attempt in 0..2 {
        let dl_dir = allocate_download_dir(ctx.workspace_dir())?;
        let ytdlp = YtDlp {
            js_runtime: js_ref,
            allow_remote_components: tools.allow_remote_components,
            ffmpeg_dir,
            cache_dir: &ytdlp_cache,
            job_dir: &dl_dir,
            paced: false,
        };
        let lookup_file = if attempt == 0 {
            raw_lookup_json.and_then(|raw| {
                let p = dl_dir.join("lookup.info.json");
                fs::write(&p, raw).ok().map(|()| p)
            })
        } else {
            None
        };
        let fetch = match range {
            DownloadRange::Whole => Fetch::Whole {
                lookup: lookup_file.as_deref(),
            },
            DownloadRange::Section(from_ms, to_ms) => Fetch::Section {
                from_ms,
                to_ms,
                lookup: lookup_file.as_deref(),
            },
            DownloadRange::WithCookies(cookie) => Fetch::WithCookies(cookie),
        };
        let args = ytdlp.download(source_url, pick, fetch);
        let is_section = matches!(range, DownloadRange::Section(_, _));
        let finished_line: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let fin_clone = Arc::clone(&finished_line);
        let progress_tracker = Arc::new(Mutex::new(DownloadProgress::new(vec![None, None])));
        let prog_clone = Arc::clone(&progress_tracker);
        let reporter = ctx.progress_reporter();
        let res = ctx.run_process(
            &tools.yt_dlp,
            args,
            None,
            Some(StallMonitor::new(DEFAULT_STALL_TIMEOUT)),
            move |line| {
                if let Some(parsed) = DownloadLine::parse(line) {
                    match parsed {
                        DownloadLine::Received(rec) => {
                            if is_section {
                                reporter.report(JobState::Fetching, None, Some(rec.bytes), None);
                            } else if let Ok(mut guard) = prog_clone.lock() {
                                let pct = guard.update(&rec);
                                let eta = rec
                                    .seconds_left
                                    .filter(|s| s.is_finite() && *s >= 0.0)
                                    .map(|s| s.round() as u64);
                                reporter.report(JobState::Fetching, pct, Some(rec.bytes), eta);
                            }
                        }
                        DownloadLine::Finished {
                            format_id,
                            extension,
                        } => {
                            if let Ok(mut guard) = fin_clone.lock() {
                                *guard = Some((format_id, extension));
                            }
                        }
                    }
                }
            },
        )?;
        if let Some(ref p) = lookup_file {
            let _ = fs::remove_file(p);
        }

        if !res.status.success() {
            if attempt == 0 && is_address_refused(&res.log) {
                let _ = fs::remove_dir_all(&dl_dir);
                continue;
            }
            return Err(ytdlp_error(&res.log, &private));
        }

        let marker = finished_line
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| AppError {
                code: ErrorCode::ToolOutputInvalid,
                retryable: true,
                detail_redacted: "download ended without A2CF completion marker".into(),
            })?;
        let candidate = dl_dir.join(format!("source.{}", marker.1));
        if !candidate.is_file() {
            return Err(AppError {
                code: ErrorCode::ToolOutputInvalid,
                retryable: true,
                detail_redacted: "downloaded source file missing after completion".into(),
            });
        }
        return Ok((candidate, marker.0, marker.1));
    }

    Err(AppError {
        code: ErrorCode::ExtractorFailed,
        retryable: true,
        detail_redacted: "download failed after refused-address retry".into(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverageCheck {
    pub effective_out_ms: u64,
    pub eof_adjusted: bool,
    pub audio_lead_gap_ms: Option<u64>,
}

#[allow(clippy::too_many_arguments)]
pub fn verify_stream_coverage(
    info: &MediaInfo,
    ffprobe_path: &Path,
    media_path: &Path,
    workspace: &Path,
    cancel: &CancelToken,
    in_ms: u64,
    out_ms: u64,
    metadata_duration_ms: u64,
    duration_precision: DurationPrecision,
) -> Result<CoverageCheck, AppError> {
    let video = info.video.first().ok_or_else(|| AppError {
        code: ErrorCode::SourceFormatUnavailable,
        retryable: false,
        detail_redacted: "media missing video stream".into(),
    })?;
    let (v_start_ms, v_end_ms) = stream_bounds_ms(
        video.start_us.or(info.start_us),
        video.duration_us.or(info.duration_us),
        ffprobe_path,
        media_path,
        StreamKind::Video,
        video.time_base,
        workspace,
        cancel,
    )
    .ok_or_else(|| AppError {
        code: ErrorCode::ToolOutputInvalid,
        retryable: true,
        detail_redacted: "cannot determine video stream time bounds".into(),
    })?;

    if v_start_ms > in_ms.saturating_add(100) {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: true,
            detail_redacted: "downloaded video starts after requested in_ms".into(),
        });
    }

    let mut effective_out_ms = out_ms;
    let mut eof_adjusted = false;
    if v_end_ms < out_ms {
        let near_metadata_end = out_ms
            >= metadata_duration_ms.saturating_sub(APPROX_EOF_TOLERANCE_MS)
            && out_ms <= metadata_duration_ms;
        let shortfall = out_ms.saturating_sub(v_end_ms);
        if duration_precision == DurationPrecision::Approx
            && near_metadata_end
            && shortfall <= APPROX_EOF_TOLERANCE_MS
            && v_end_ms > in_ms.saturating_add(500)
        {
            effective_out_ms = v_end_ms;
            eof_adjusted = true;
        } else {
            return Err(AppError {
                code: ErrorCode::OutputVerifyFailed,
                retryable: true,
                detail_redacted: "downloaded video does not cover requested out_ms".into(),
            });
        }
    }

    let audio_lead_gap_ms = if let Some(audio) = info.audio.first() {
        let a_start_ms = audio
            .start_us
            .or(info.start_us)
            .map(|us| u64::try_from(us.max(0)).unwrap_or(0) / 1000);
        a_start_ms.map(|a_s| a_s.saturating_sub(v_start_ms))
    } else {
        None
    };

    Ok(CoverageCheck {
        effective_out_ms,
        eof_adjusted,
        audio_lead_gap_ms,
    })
}

#[allow(clippy::too_many_arguments)]
fn stream_bounds_ms(
    start_us: Option<i64>,
    duration_us: Option<i64>,
    ffprobe_path: &Path,
    media_path: &Path,
    kind: StreamKind,
    time_base: TimeBase,
    workspace: &Path,
    cancel: &CancelToken,
) -> Option<(u64, u64)> {
    if let (Some(s), Some(d)) = (start_us, duration_us)
        && d > 0
    {
        let start_ms = u64::try_from(s.max(0)).ok()? / 1000;
        let end_ms = u64::try_from(s.saturating_add(d).max(0)).ok()? / 1000;
        return Some((start_ms, end_ms));
    }
    let finished = Running::start(ffprobe_path, ffprobe::span(media_path, kind), workspace)
        .ok()?
        .wait_for_output(cancel, Some(PROBE_TIMEOUT))
        .ok()?;
    if !finished.status.success() || time_base.den == 0 {
        return None;
    }
    let text = String::from_utf8_lossy(&finished.stdout);
    let (min_pts, max_pts) = ffprobe::read_span(&text)?;
    let to_ms = |pts: i64| -> Option<u64> {
        let ms = (i128::from(pts) * i128::from(time_base.num) * 1000) / i128::from(time_base.den);
        u64::try_from(ms.max(0)).ok()
    };
    Some((to_ms(min_pts)?, to_ms(max_pts)?))
}

pub fn probe_media_info(
    ffprobe_path: &Path,
    media: &Path,
    workspace: &Path,
    cancel: &CancelToken,
) -> Result<MediaInfo, AppError> {
    let finished = Running::start(ffprobe_path, ffprobe::info(media), workspace)?
        .wait_for_output(cancel, Some(PROBE_TIMEOUT))?;
    if !finished.status.success() {
        return Err(AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: true,
            detail_redacted: "ffprobe failed reading media metadata".into(),
        });
    }
    ffprobe::read_info(&finished.stdout).ok_or_else(|| AppError {
        code: ErrorCode::ToolOutputInvalid,
        retryable: true,
        detail_redacted: "unreadable ffprobe JSON".into(),
    })
}

pub fn probe_video_frames(
    ffprobe_path: &Path,
    media: &Path,
    workspace: &Path,
    time_base: TimeBase,
    in_ms: u64,
    out_ms: u64,
    cancel: &CancelToken,
) -> Result<Vec<SourceFrame>, AppError> {
    let run = |around: Option<(u64, u64)>| -> Result<Vec<SourceFrame>, AppError> {
        let finished = Running::start(ffprobe_path, ffprobe::frames(media, around), workspace)?
            .wait_for_output(cancel, Some(PROBE_TIMEOUT))?;
        if !finished.status.success() {
            return Err(AppError {
                code: ErrorCode::ToolOutputInvalid,
                retryable: true,
                detail_redacted: "ffprobe packet listing failed".into(),
            });
        }
        let text = String::from_utf8_lossy(&finished.stdout);
        ffprobe::read_frames(&text).ok_or_else(|| AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: true,
            detail_redacted: "invalid ffprobe packet CSV".into(),
        })
    };

    let windowed = run(Some((in_ms, out_ms)))?;
    let has_preceding = windowed.iter().any(|frame| {
        i128::from(frame.pts) * i128::from(time_base.num) * 1000
            <= i128::from(in_ms) * i128::from(time_base.den)
    });
    if has_preceding || in_ms == 0 {
        Ok(windowed)
    } else {
        run(None)
    }
}

fn append_output_qc_checks(checks: &mut Vec<QcCheck>, out: &MediaInfo, is_precise: bool) {
    checks.push(QcCheck {
        id: QcCheckId::Opens,
        result: QcResult::Pass,
        reason: None,
        measured: None,
    });
    let stream_ok = out.video.len() == 1 && out.audio.len() <= 1;
    checks.push(QcCheck {
        id: QcCheckId::StreamCount,
        result: if stream_ok {
            QcResult::Pass
        } else {
            QcResult::Fail
        },
        reason: (!stream_ok).then(|| "unexpected output stream count".into()),
        measured: Some((out.video.len() + out.audio.len()) as f64),
    });
    let dur_ok = out.duration_us.is_some_and(|d| d > 0);
    checks.push(QcCheck {
        id: QcCheckId::Duration,
        result: if dur_ok {
            QcResult::Pass
        } else {
            QcResult::Fail
        },
        reason: (!dur_ok).then(|| "output duration is zero or missing".into()),
        measured: out.duration_us.map(|d| d as f64 / 1_000_000.0),
    });

    if is_precise && let Some(v) = out.video.first() {
        let pix_ok = v.pixel_format.as_deref() == Some("yuv420p");
        checks.push(QcCheck {
            id: QcCheckId::PixelFormat,
            result: if pix_ok {
                QcResult::Pass
            } else {
                QcResult::Fail
            },
            reason: (!pix_ok).then(|| "precise cut output is not yuv420p".into()),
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
            reason: (!color_ok).then(|| "BT.709 color tags not fully present".into()),
            measured: None,
        });
    }
}

pub fn measure_and_build_loudnorm(
    ffmpeg_path: &Path,
    source: &Path,
    seek_us: u64,
    duration_us: u64,
    workspace: &Path,
    cancel: &CancelToken,
) -> Option<String> {
    let stats = Running::start(
        ffmpeg_path,
        loudness::measure_args(source, seek_us, duration_us),
        workspace,
    )
    .and_then(|r| r.wait_for_output(cancel, Some(LOUDNESS_MEASURE_TIMEOUT)))
    .ok()
    .filter(|fin| fin.status.success())
    .and_then(|fin| loudness::parse_stats(&fin.log));
    loudness::build_filter(stats.as_ref())
}

pub fn probe_keyframe_before_ms(
    ffprobe_path: &Path,
    media: &Path,
    workspace: &Path,
    time_base: TimeBase,
    in_ms: u64,
    cancel: &CancelToken,
) -> Option<u64> {
    let run = |around: Option<(u64, u64)>| -> Option<u64> {
        let finished = Running::start(ffprobe_path, ffprobe::frames(media, around), workspace)
            .ok()?
            .wait_for_output(cancel, Some(PROBE_TIMEOUT))
            .ok()?;
        if !finished.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&finished.stdout);
        ffprobe::read_keyframe_before_ms(&text, time_base, in_ms)
    };
    run(Some((in_ms, in_ms.saturating_add(1_000)))).or_else(|| run(None))
}

fn replace_extension(name: &str, ext: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => format!("{stem}.{ext}"),
        _ => format!("{name}.{ext}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_l_preview_window_to_60s_and_duration() {
        assert_eq!(clamp_l_preview_window(None, 3_600_000), Some((0, 60_000)));
        assert_eq!(
            clamp_l_preview_window(Some((120_000, 300_000)), 3_600_000),
            Some((120_000, 180_000))
        );
        assert_eq!(
            clamp_l_preview_window(Some((3_590_000, 3_700_000)), 3_600_000),
            Some((3_590_000, 3_600_000))
        );
        assert_eq!(clamp_l_preview_window(None, 0), None);
    }

    #[test]
    fn approx_eof_adjustment_only_triggers_within_one_second_near_end() {
        let info = MediaInfo {
            is_mpeg_ts: false,
            start_us: Some(0),
            duration_us: Some(59_400_000),
            video: vec![ffprobe::VideoStream {
                codec: "h264".into(),
                size: (1280, 720),
                pixel_ratio: (1, 1),
                rotation: 0,
                time_base: TimeBase { num: 1, den: 30 },
                average_rate: (30, 1),
                pixel_format: Some("yuv420p".into()),
                colors: ffprobe::ColorTags::default(),
                start_us: Some(0),
                duration_us: Some(59_400_000),
            }],
            audio: vec![],
        };
        let cancel = CancelToken::default();
        let dummy = Path::new("ffprobe");

        let adjusted = verify_stream_coverage(
            &info,
            dummy,
            dummy,
            dummy,
            &cancel,
            10_000,
            60_000,
            60_000,
            DurationPrecision::Approx,
        )
        .unwrap();
        assert!(adjusted.eof_adjusted);
        assert_eq!(adjusted.effective_out_ms, 59_400);

        // Exact duration does not silently adjust.
        let exact_err = verify_stream_coverage(
            &info,
            dummy,
            dummy,
            dummy,
            &cancel,
            10_000,
            60_000,
            60_000,
            DurationPrecision::Exact,
        );
        assert_eq!(exact_err.unwrap_err().code, ErrorCode::OutputVerifyFailed);
    }

    #[test]
    fn allocate_download_dir_isolates_multiple_clip_downloads() {
        let root =
            std::env::temp_dir().join(format!("ask2clip_dl_iso_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let next_seq = DOWNLOAD_DIR_SEQ.load(Ordering::Relaxed);
        let occupied = root.join(format!("dl_{next_seq:04}"));
        fs::create_dir(&occupied).unwrap();

        let d1 = allocate_download_dir(&root).unwrap();
        let d2 = allocate_download_dir(&root).unwrap();
        assert_ne!(d1, occupied);
        assert_ne!(d1, d2);

        let f1 = d1.join("source.mp4");
        let f2 = d2.join("source.mp4");
        fs::write(&f1, b"clip-one").unwrap();
        fs::write(&f2, b"clip-two").unwrap();
        assert_eq!(fs::read(&f1).unwrap(), b"clip-one");
        assert_eq!(fs::read(&f2).unwrap(), b"clip-two");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cached_l_tier_download_applies_playback_preparation_for_force_proxy() {
        use crate::dto::JobKind;
        use crate::jobs::{JobEngine, JobRequest, JobSnapshot, JobSnapshotItem, is_terminal};
        use crate::storage::log::{LogRing, RedactionConfig};
        use std::process::Command;

        fn find_tool(name: &str) -> PathBuf {
            let paths = std::env::var_os("PATH").unwrap();
            std::env::split_paths(&paths)
                .map(|dir| {
                    dir.join(name)
                        .with_extension(std::env::consts::EXE_EXTENSION)
                })
                .find(|p| p.is_file())
                .unwrap_or_else(|| panic!("{name} not found on PATH"))
        }

        let ffmpeg = find_tool("ffmpeg");
        let ffprobe = find_tool("ffprobe");

        let root = std::env::temp_dir().join(format!(
            "ask2clip_l_cache_proxy_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = StoragePaths::under_root(&root);
        let cache = CacheStore::new(paths.clone());
        let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));

        let raw_mkv = root.join("raw_sample.mkv");
        fs::create_dir_all(&root).unwrap();
        let status = Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x180:d=0.4:r=25",
                "-c:v",
                "mpeg4",
                raw_mkv.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(status.success());

        let window = (0, 60_000);
        let raw_key = CacheKey {
            platform: Platform::Youtube,
            media_id: "dQw4w9WgXcQ".into(),
            format_key: quality_format_key(Pick::Preview),
            range_ms: Some(window),
        };
        cache
            .put(
                CacheKind::Proxies,
                raw_key.clone(),
                Some("fmt1".into()),
                Some("mkv".into()),
                &raw_mkv,
                now_utc_secs(),
            )
            .unwrap();
        let cached_raw_path = match cache.lookup(CacheKind::Proxies, &raw_key, now_utc_secs()) {
            CacheLookup::Hit(hit) => hit.lease.path().to_path_buf(),
            _ => panic!("expected raw cache hit"),
        };

        let params = PreviewParams {
            source: SourceDescriptor {
                source_key: "youtube:dQw4w9WgXcQ".into(),
                platform: Platform::Youtube,
                media_id: "dQw4w9WgXcQ".into(),
                canonical_url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into(),
                title: "Test".into(),
                duration_ms: 120_000,
                duration_precision: DurationPrecision::Exact,
                preview_tier: PreviewTier::L,
                login_required: false,
                has_hdr: Some(false),
                raw_lookup_json: None,
            },
            window: Some(window),
            force_proxy: true,
            codec_support: CodecSupport::default(),
            tools: ToolRuntime {
                yt_dlp: PathBuf::from("yt-dlp-unused"),
                ffmpeg: ffmpeg.clone(),
                ffprobe: ffprobe.clone(),
                js_runtime: None,
                allow_remote_components: false,
                preferred_encoder: Some(Encoder::Libx264),
                hdr_available: false,
                loudnorm_available: false,
                missing_qc_filters: Vec::new(),
            },
            paths: paths.clone(),
        };

        let request = JobRequest {
            idempotency_key: None,
            parent_job_id: None,
            snapshot: JobSnapshot {
                kind: JobKind::Preview,
                edl_rev: None,
                items: vec![JobSnapshotItem {
                    index: 0,
                    clip_id: None,
                    source_key: Some(params.source.source_key.clone()),
                    output_dir: paths.proxies_cache_dir(),
                    output_name: "preview.mp4".into(),
                    estimated_bytes: None,
                    payload: "{}".into(),
                }],
            },
            available_space_override: Some(1024 * 1024 * 1024),
        };
        let (job_id, _) = engine.register(&request).unwrap();
        let result_holder: Arc<Mutex<Option<PreparedPreview>>> = Arc::new(Mutex::new(None));
        let holder_clone = Arc::clone(&result_holder);
        let summary = engine.execute_registered(&job_id, None, |ctx, _| {
            let prepared = run_prepare_preview(ctx, &cache, &params)?;
            *holder_clone.lock().unwrap() = Some(prepared);
            Ok(ItemOutcome {
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });
        assert_eq!(summary.state, JobState::Completed);
        let active = engine
            .list()
            .iter()
            .filter(|job| !is_terminal(job.state))
            .count();
        assert_eq!(active, 0);

        let prepared = result_holder.lock().unwrap().take().unwrap();
        assert_eq!(prepared.ready_path, PreviewReadyPath::Proxy);
        assert_eq!(prepared.mime, "video/mp4");
        assert_ne!(prepared.file_path, cached_raw_path);

        let info = probe_media_info(
            &ffprobe,
            &prepared.file_path,
            &root,
            &CancelToken::default(),
        )
        .unwrap();
        assert_eq!(info.video[0].codec, "h264");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extended_qc_and_loudness_measure_run_on_real_ffmpeg_media() {
        use std::process::Command;

        fn find_tool(name: &str) -> PathBuf {
            let paths = std::env::var_os("PATH").unwrap();
            std::env::split_paths(&paths)
                .map(|dir| {
                    dir.join(name)
                        .with_extension(std::env::consts::EXE_EXTENSION)
                })
                .find(|p| p.is_file())
                .unwrap_or_else(|| panic!("{name} not found on PATH"))
        }

        let ffmpeg = find_tool("ffmpeg");
        let ffprobe = find_tool("ffprobe");
        let root =
            std::env::temp_dir().join(format!("ask2clip_qc_loudness_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let loud_clip = root.join("loud_tone.mp4");
        let st1 = Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                loud_clip.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st1.success());

        let cancel = CancelToken::default();
        let norm_filter =
            measure_and_build_loudnorm(&ffmpeg, &loud_clip, 0, 2_000_000, &root, &cancel)
                .expect("audible tone should yield loudness filter");
        assert!(
            norm_filter.contains("loudnorm=") || norm_filter.contains("alimiter="),
            "unexpected filter: {norm_filter}"
        );

        let info = probe_media_info(&ffprobe, &loud_clip, &root, &cancel).unwrap();
        let src = ffmpeg::Source::new(&loud_clip, &info).unwrap();
        let frames = probe_video_frames(
            &ffprobe,
            &loud_clip,
            &root,
            info.video[0].time_base,
            0,
            2_000_000,
            &cancel,
        )
        .unwrap();
        let plan = precise_cut(
            frames,
            info.video[0].time_base,
            info.start_us.unwrap_or(0),
            info.video[0].average_rate,
            (0, 1_500),
        )
        .unwrap();
        let plain_out = root.join("plain_short.mp4");
        assert_eq!(
            ffmpeg::precise_cut(&src, &plan, Encoder::Libx264, &plain_out),
            ffmpeg::precise_cut_with_audio(&src, &plan, Encoder::Libx264, None, &plain_out)
        );
        let norm_out = root.join("norm_short.mp4");
        let norm_run = Running::start(
            &ffmpeg,
            ffmpeg::precise_cut_with_audio(
                &src,
                &plan,
                Encoder::Libx264,
                Some(&norm_filter),
                &norm_out,
            ),
            &root,
        )
        .unwrap()
        .wait_for_output(&cancel, Some(ENCODE_TIMEOUT))
        .unwrap();
        assert!(
            norm_run.status.success(),
            "norm encode failed: {}",
            norm_run.log
        );
        let norm_info = probe_media_info(&ffprobe, &norm_out, &root, &cancel).unwrap();
        assert_eq!(
            evaluate_stream_start(
                norm_info.video.first().and_then(|v| v.start_us),
                norm_info.audio.first().and_then(|a| a.start_us),
            )
            .result,
            QcResult::Pass
        );

        let dur_us = u64::try_from(info.duration_us.unwrap()).unwrap();
        let checks = run_extended_qc(&ExtendedQcInput {
            ffmpeg_path: &ffmpeg,
            media_path: &loud_clip,
            workspace_dir: &root,
            cancel: &cancel,
            duration_us: dur_us,
            has_audio: true,
            source_has_audio: true,
            missing_qc_filters: &[],
            check_video_anomalies: true,
        });
        let rms_check = checks
            .iter()
            .find(|c| c.id == QcCheckId::BoundaryRms)
            .expect("BoundaryRms check missing");
        assert_eq!(rms_check.result, QcResult::Warn);

        let black_silent = root.join("black_silent.mp4");
        let st2 = Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=320x180:r=25:d=4",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=channel_layout=stereo:sample_rate=48000",
                "-t",
                "4",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                black_silent.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st2.success());
        assert!(
            measure_and_build_loudnorm(&ffmpeg, &black_silent, 0, 4_000_000, &root, &cancel)
                .is_none(),
            "silent clip must skip loudness normalization"
        );
        let checks2 = run_extended_qc(&ExtendedQcInput {
            ffmpeg_path: &ffmpeg,
            media_path: &black_silent,
            workspace_dir: &root,
            cancel: &cancel,
            duration_us: 4_000_000,
            has_audio: true,
            source_has_audio: true,
            missing_qc_filters: &[],
            check_video_anomalies: true,
        });
        assert_eq!(
            checks2
                .iter()
                .find(|c| c.id == QcCheckId::BlackOrFreeze)
                .unwrap()
                .result,
            QcResult::Warn
        );
        assert_eq!(
            checks2
                .iter()
                .find(|c| c.id == QcCheckId::SilentOutput)
                .unwrap()
                .result,
            QcResult::Warn
        );
        assert_eq!(
            checks2
                .iter()
                .find(|c| c.id == QcCheckId::DeadTail)
                .unwrap()
                .result,
            QcResult::Warn
        );

        let _ = fs::remove_dir_all(&root);
    }
}
