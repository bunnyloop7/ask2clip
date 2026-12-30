use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use crate::dto::{
    AppError, Crop, Cut, DurationPrecision, ErrorCode, ExportFormat, JobState, Platform,
    PreviewTier, QcCheck, QcCheckId, QcReceipt, QcResult, Quality, TargetSize,
};
use crate::engine::Args;
use crate::engine::failure::{Private, Stage, ffmpeg_error, is_address_refused, ytdlp_error};
use crate::engine::ffmpeg::{self, BudgetPass, Color, Encoder};
use crate::engine::ffprobe::{self, MediaInfo, StreamKind};
use crate::engine::progress::{
    DownloadLine, DownloadProgress, EncodeProgress, Encoded, ExpectedSize, RemainingTime,
};
use crate::engine::ytdlp::{Fetch, Pick, YtDlp};
use crate::jobs::engine::DEFAULT_STALL_TIMEOUT;
use crate::jobs::{ItemContext, ItemOutcome, SlotKind};
use crate::look_ahead::{Ahead, CLIPS_AHEAD, LookAhead, Request};
use crate::loudness;
use crate::preview::{
    CodecSupport, MediaFile, PreviewPath, decide_preview_path, preview_mime_for_ext,
};
use crate::process::{CancelToken, Finished, Running, STALL_SAMPLE, StallMonitor};
use crate::qc::{ExtendedQcInput, evaluate_stream_start, run_extended_qc};
use crate::remote_media::{RemoteMedia, single_file_address};
use crate::sound_and_gif;
use crate::source::SourceUrl;
use crate::still;
use crate::storage::cache::{CacheKey, CacheKind, CacheLease, CacheLookup, CacheStore};
use crate::storage::{StoragePaths, now_utc_secs};
use crate::target_size;
use crate::time::{Fade, PreciseCut, SourceFrame, Speed, TimeBase, precise_cut};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const LOUDNESS_MEASURE_TIMEOUT: Duration = Duration::from_secs(60);
const WAVEFORM_TIMEOUT: Duration = Duration::from_secs(8);
const WAVEFORM_SAMPLE_RATE: u32 = 8_000;
const WAVEFORM_MAX_SECS: u32 = 600;
const WAVEFORM_BUCKETS: usize = 200;
const WAVEFORM_SILENCE_FLOOR: u16 = 64;
const SILENCE_WINDOW_MS: u64 = 10;
const MIN_SILENCE_MS: u64 = 250;
const MAX_SILENCES: usize = 2_000;
/// How far below the mean level a pause lies, and the range that this may give, in dBFS.
const SILENCE_BELOW_MEAN_DB: f64 = 12.0;
const SILENCE_THRESHOLD_DB: (f64, f64) = (-50.0, -28.0);
/// Also has to cover the start of a file and the last pass over it, which show no progress.
const FFMPEG_STALL_TIMEOUT: Duration = Duration::from_secs(300);
/// About one minute of libx264 on a common desktop processor.
const SOFTWARE_ENCODE_PIXELS: u64 = 8_000_000_000;
/// Sections are hashed when they enter the cache, so very large ones stay out of it.
const CACHED_SECTION_MAX_BYTES: u64 = 1 << 30;
/// How far a cached section has to go beyond a precise cut.
const REUSED_SECTION_TAIL_MS: u64 = 500;
const FAST_CUT_PRE_MARGIN_MS: u64 = 10_000;
const PRECISE_CUT_MARGIN_MS: u64 = 2_000;
const L_PREVIEW_WINDOW_MS: u64 = 60_000;
const AUDIO_COVERAGE_TOLERANCE_MS: u64 = 100;
const APPROX_EOF_TOLERANCE_MS: u64 = 1_000;
/// Metadata may round the length up, so only a larger gap means that a section was cut off.
const SECTION_END_TOLERANCE_MS: u64 = 1_000;
const MIN_PREVIEW_MS: u64 = 1_000;
const NETWORK_RETRY_PAUSE: Duration = Duration::from_secs(2);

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
    pub hardware_encoder: Option<Encoder>,
    pub hdr_available: bool,
    pub loudnorm_available: bool,
    pub missing_qc_filters: Vec<String>,
    pub bounded_requests: bool,
}

impl ToolRuntime {
    /// The encoders to try, one after the other. Long work goes to the video chip first.
    pub fn encoders_for(&self, pixels: u64) -> Vec<Encoder> {
        let hardware = self
            .hardware_encoder
            .filter(|_| pixels > SOFTWARE_ENCODE_PIXELS);
        let mut encoders: Vec<_> = hardware.into_iter().chain(self.preferred_encoder).collect();
        encoders.dedup();
        encoders
    }
}

/// Runs FFmpeg for as long as it gets further. It prints its state even while it hangs, so only
/// changes of the state count.
pub(crate) fn run_ffmpeg(
    ctx: &mut ItemContext<'_>,
    program: &Path,
    args: Args,
    mut on_progress: impl FnMut(Encoded) + Send + 'static,
) -> Result<Finished, AppError> {
    let changes = Arc::new(AtomicU64::new(0));
    let seen = Arc::clone(&changes);
    let stall =
        StallMonitor::probe_only(FFMPEG_STALL_TIMEOUT, move || seen.load(Ordering::Relaxed));
    let mut progress = EncodeProgress::default();
    let mut last = Encoded::default();
    ctx.run_process(program, args, None, Some(stall), move |line| {
        if let Some(state) = progress.line(line) {
            if state != last {
                last = state;
                changes.fetch_add(1, Ordering::Relaxed);
            }
            on_progress(state);
        }
    })
}

/// The bytes that a download has written so far. The saved lookup next to them does not count.
fn written_bytes(folder: &Path) -> u64 {
    // The folder listing of Windows shows old sizes of open files, so every file is asked itself.
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_none_or(|extension| extension != "json"))
        .filter_map(|path| fs::metadata(path).ok())
        .filter(fs::Metadata::is_file)
        .map(|file| file.len())
        .sum()
}

pub type RenewLookup = Arc<dyn Fn(&CancelToken) -> Result<Vec<u8>, AppError> + Send + Sync>;
pub type IsLookupFresh = Arc<dyn Fn() -> bool + Send + Sync>;

/// The output of an earlier lookup, which spares a download its own.
#[derive(Clone, Default)]
pub enum SavedLookup {
    #[default]
    Missing,
    /// Read, and renewed if it has expired, only when something has to be downloaded. A job may
    /// have waited in the queue until then.
    Known {
        renew: RenewLookup,
        is_fresh: IsLookupFresh,
    },
}

impl fmt::Debug for SavedLookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "Missing",
            Self::Known { .. } => "Known",
        })
    }
}

impl SavedLookup {
    /// Whether a download can use it as it is, so that nothing is asked of the platform.
    pub(crate) fn is_fresh(&self) -> bool {
        match self {
            Self::Missing => false,
            Self::Known { is_fresh, .. } => is_fresh(),
        }
    }

    /// Without a result the download looks the video up itself.
    fn load(&self, cancel: &CancelToken) -> Result<Option<Vec<u8>>, AppError> {
        match self {
            Self::Missing => Ok(None),
            Self::Known { renew, .. } => match renew(cancel) {
                Ok(raw) => Ok(Some(raw)),
                Err(error)
                    if cancel.is_cancelled() || error.code == ErrorCode::SourceRateLimited =>
                {
                    Err(error)
                }
                Err(error) => {
                    tracing::warn!(code = ?error.code, "could not renew the lookup");
                    Ok(None)
                }
            },
        }
    }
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
    pub saved_lookup: SavedLookup,
}

#[derive(Debug, Clone)]
pub struct QuickExportParams {
    pub source: SourceDescriptor,
    pub range: Option<(u64, u64)>,
    /// The time of a picture. Only for `Png`, which has no range.
    pub at_ms: Option<u64>,
    pub cut: Cut,
    pub quality: Quality,
    /// `cut` and `target_size` only matter for `Video`, `quality` also for `Png`.
    pub format: ExportFormat,
    /// Only for precise cuts.
    pub target_size: Option<TargetSize>,
    /// Only for precise cuts.
    pub crop: Option<Crop>,
    /// Only for precise cuts, GIFs and sound.
    pub speed: Speed,
    /// Only for precise cuts and sound.
    pub fade: Fade,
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
    /// All of a long video, fetched as it plays.
    Stream,
}

#[derive(Debug, Clone)]
pub struct PreviewParams {
    pub source: SourceDescriptor,
    pub window: Option<(u64, u64)>,
    pub force_proxy: bool,
    /// Set if a long video may be shown without a download. Fetches its parts.
    pub stream_on: Option<Handle>,
    pub codec_support: CodecSupport,
    pub tools: ToolRuntime,
    pub paths: StoragePaths,
}

#[derive(Debug, Clone)]
pub struct PreparedPreview {
    pub file: MediaFile,
    pub mime: &'static str,
    pub ready_path: PreviewReadyPath,
    pub media_origin_ms: u64,
    pub window: Option<(u64, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaveformData {
    pub start_ms: u64,
    pub end_ms: u64,
    pub peaks: Vec<u16>,
    pub silences: Vec<SilentSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SilentSpan {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Downsamples signed 16-bit little-endian mono PCM into normalized `0..=1000` peaks.
pub fn bucket_pcm_s16le(pcm: &[u8], buckets: usize) -> Vec<u16> {
    let sample_count = pcm.len() / 2;
    if sample_count == 0 || buckets == 0 {
        return Vec::new();
    }
    let count = buckets.min(sample_count);
    let mut raw = Vec::with_capacity(count);
    let mut max_peak = 0u16;
    for i in 0..count {
        let start = i * sample_count / count;
        let end = ((i + 1) * sample_count / count).max(start + 1);
        let mut bucket_peak = 0u16;
        for idx in start..end {
            let offset = idx * 2;
            let sample = i16::from_le_bytes([pcm[offset], pcm[offset + 1]]);
            let amp = sample.unsigned_abs();
            if amp > bucket_peak {
                bucket_peak = amp;
            }
        }
        if bucket_peak > max_peak {
            max_peak = bucket_peak;
        }
        raw.push(bucket_peak);
    }
    if max_peak < WAVEFORM_SILENCE_FLOOR {
        return Vec::new();
    }
    raw.into_iter()
        .map(|peak| ((u32::from(peak) * 1000) / u32::from(max_peak)).min(1000) as u16)
        .collect()
}

/// Pauses in signed 16-bit little-endian mono PCM, on the clock that starts at `start_ms`. The
/// threshold follows the mean level, because loudness differs a lot between videos.
fn find_silences(pcm: &[u8], sample_rate: u32, start_ms: u64) -> Vec<SilentSpan> {
    let window = (u64::from(sample_rate) * SILENCE_WINDOW_MS / 1_000).max(1) as usize;
    let energies: Vec<(f64, usize)> = pcm
        .chunks(window * 2)
        .map(|chunk| {
            let squares = chunk.as_chunks::<2>().0.iter().map(|&pair| {
                let sample = f64::from(i16::from_le_bytes(pair)) / 32_768.0;
                sample * sample
            });
            (squares.sum(), chunk.len() / 2)
        })
        .collect();
    let samples = pcm.len() / 2;
    let mean = energies.iter().map(|(sum, _)| sum).sum::<f64>() / samples.max(1) as f64;
    let (low, high) = SILENCE_THRESHOLD_DB;
    let threshold_db = (10.0 * mean.log10() - SILENCE_BELOW_MEAN_DB).clamp(low, high);
    let threshold = 10f64.powf(threshold_db / 10.0);
    let is_quiet = |&(sum, count): &(f64, usize)| sum < threshold * count as f64;
    // Without any sound above the threshold there is no speech to pause in.
    if energies.iter().all(is_quiet) {
        return Vec::new();
    }

    let audio_ms = (samples as u64 * 1_000).div_ceil(u64::from(sample_rate.max(1)));
    let mut silences = Vec::new();
    let mut from = None;
    for index in 0..=energies.len() {
        let at = (index as u64 * SILENCE_WINDOW_MS).min(audio_ms);
        if energies.get(index).is_some_and(is_quiet) {
            from.get_or_insert(at);
        } else if let Some(from) = from.take()
            && at - from >= MIN_SILENCE_MS
        {
            silences.push(SilentSpan {
                start_ms: start_ms.saturating_add(from),
                end_ms: start_ms.saturating_add(at),
            });
        }
    }
    silences.truncate(MAX_SILENCES);
    silences
}

/// Extracts normalized audio amplitude peaks from a prepared local preview file.
/// Returns `None` cleanly on silent/video-only media, cancellation, or decode error.
pub fn extract_preview_waveform(
    ffmpeg_path: &Path,
    media_path: &Path,
    start_ms: u64,
    workspace_dir: &Path,
    cancel: &CancelToken,
) -> Option<WaveformData> {
    if cancel.is_cancelled() {
        return None;
    }
    let running = Running::start(
        ffmpeg_path,
        ffmpeg::waveform_pcm(media_path, WAVEFORM_SAMPLE_RATE, WAVEFORM_MAX_SECS),
        workspace_dir,
    )
    .ok()?;
    let finished = running
        .wait_for_output(cancel, Some(WAVEFORM_TIMEOUT))
        .ok()?;
    if !finished.status.success() {
        return None;
    }
    let sample_count = (finished.stdout.len() / 2) as u64;
    if sample_count == 0 {
        return None;
    }
    let peaks = bucket_pcm_s16le(&finished.stdout, WAVEFORM_BUCKETS);
    if peaks.is_empty() {
        return None;
    }
    let audio_ms = sample_count
        .saturating_mul(1_000)
        .div_ceil(u64::from(WAVEFORM_SAMPLE_RATE));
    Some(WaveformData {
        start_ms,
        end_ms: start_ms.saturating_add(audio_ms),
        peaks,
        silences: find_silences(&finished.stdout, WAVEFORM_SAMPLE_RATE, start_ms),
    })
}

pub fn quality_format_key(pick: Pick) -> String {
    match pick {
        Pick::Copy(Quality::Original) => "copy:original".into(),
        Pick::Copy(quality @ Quality::MaxShortEdge(edge)) if quality.prefers_mp4() => {
            format!("copy:{}:mp4", u32::from(edge))
        }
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
    run_queued_export(ctx, cache, params, &[], &mut LookAhead::default())
}

pub(crate) fn check_params(params: &QuickExportParams) -> Result<(), AppError> {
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

    let is_picture = params.format == ExportFormat::Png;
    if is_picture != params.at_ms.is_some()
        || (is_picture && params.range.is_some())
        || params
            .at_ms
            .is_some_and(|at| at > params.source.duration_ms)
    {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "a picture needs one time and nothing else does".into(),
        });
    }

    let is_copied = params.format == ExportFormat::Video && params.cut == Cut::Fast;
    if params.speed != Speed::NORMAL && (params.range.is_none() || is_copied) {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "another speed needs a range that is encoded again".into(),
        });
    }

    if params.format != ExportFormat::Video {
        return Ok(());
    }

    let precise_range = params.range.filter(|_| params.cut == Cut::Precise);
    if let Some(target) = params.target_size
        && precise_range.is_none_or(|(in_ms, out_ms)| {
            params.speed.output_length(out_ms - in_ms) > target.max_length_ms()
        })
    {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "a target size needs a precise cut that is short enough".into(),
        });
    }
    let has_encoder = match params.target_size {
        Some(_) => params.tools.preferred_encoder == Some(Encoder::Libx264),
        None => params.tools.preferred_encoder.is_some(),
    };
    if precise_range.is_some() && !has_encoder {
        return Err(AppError {
            code: ErrorCode::EncoderUnavailable,
            retryable: false,
            detail_redacted: "no working H.264 encoder available".into(),
        });
    }
    Ok(())
}

/// The formats that the download of a video export asks for.
pub(crate) fn export_pick(params: &QuickExportParams) -> Pick {
    if params.range.is_some() && params.cut == Cut::Precise {
        Pick::Encode(params.quality)
    } else {
        Pick::Copy(params.quality)
    }
}

/// `run_quick_export` for a job with several clips: sources of the clips in `later`, which run
/// after this one, are fetched early.
pub fn run_queued_export(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &QuickExportParams,
    later: &[&QuickExportParams],
    look_ahead: &mut LookAhead,
) -> Result<ItemOutcome, AppError> {
    check_params(params)?;
    if params.format != ExportFormat::Video {
        // These fetch by their own rules, and may have to wait for a fetch that runs.
        ctx.set_stage(JobState::Fetching)?;
        let _alone = look_ahead.hold_back(ctx)?;
        return match params.format {
            ExportFormat::Png => still::run(ctx, cache, params),
            format => sound_and_gif::run(ctx, cache, params, format),
        };
    }

    ctx.set_stage(JobState::Fetching)?;
    let request = Request::of(params);
    let early: Vec<_> = later
        .iter()
        .take(CLIPS_AHEAD)
        .map(|next| {
            look_ahead
                .is_wanted(params, next)
                .then(|| Request::of(next))
        })
        .collect();
    let is_needed_again = later
        .iter()
        .any(|next| Request::of(next).is_same_file(&request));
    let fetched = look_ahead.fetch(ctx, cache, &request, &early, Ahead::Clips, is_needed_again)?;
    let (downloaded_path, lease) = &*fetched;
    let protected_inputs: Vec<PathBuf> = lease
        .iter()
        .map(|lease| lease.path().to_path_buf())
        .collect();

    export_fetched(ctx, params, downloaded_path.clone(), &protected_inputs)
}

/// Cuts, checks and saves the clip from the file that was fetched for it.
fn export_fetched(
    ctx: &mut ItemContext<'_>,
    params: &QuickExportParams,
    downloaded_path: PathBuf,
    protected_inputs: &[PathBuf],
) -> Result<ItemOutcome, AppError> {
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
            let ext = copy_extension(&working_source, &info);
            let staged = ctx.workspace_dir().join(format!("staged.{ext}"));
            let res = run_ffmpeg(
                ctx,
                &params.tools.ffmpeg,
                ffmpeg::copy(&working_source, &staged),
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
            if params.cut == Cut::Precise {
                checks.extend(audio_lead_gap(cov.audio_start_ms, in_ms));
            }

            match params.cut {
                Cut::Fast => {
                    let ext = copy_extension(&working_source, &info);
                    let staged = ctx.workspace_dir().join(format!("staged.{ext}"));
                    let start_us = info.start_us.unwrap_or(0);
                    let in_us = i128::from(in_ms) * 1000;
                    let from_us = u64::try_from((in_us - i128::from(start_us)).max(0)).unwrap_or(0);
                    let length_us = eff_out_ms.saturating_sub(in_ms) * 1000;
                    let res = run_ffmpeg(
                        ctx,
                        &params.tools.ffmpeg,
                        ffmpeg::fast_cut(&working_source, from_us, length_us, &staged),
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
                    checks.extend(audio_lead_gap(cov.audio_start_ms, real_in_ms));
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
                        let res = run_ffmpeg(
                            ctx,
                            &params.tools.ffmpeg,
                            ffmpeg::copy(&working_source, &remuxed),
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
                    let src = params
                        .crop
                        .and_then(|crop| src.cropped(&info, crop.aspect.ratio(), crop.position))
                        .unwrap_or(src)
                        .at_speed(&info, params.speed)
                        .faded(params.fade);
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

                    let (frames, length_us) = src.output_length(&cut_plan);
                    expected_precise_frames = Some(frames);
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
                    match params.target_size {
                        Some(target) => encode_within(
                            ctx,
                            &params.tools.ffmpeg,
                            &src,
                            &cut_plan,
                            target,
                            norm_filter.as_deref(),
                            &staged,
                        )?,
                        None => {
                            let (width, height) = video.size;
                            let pixels = u64::from(width) * u64::from(height) * frames;
                            let encoders = params.tools.encoders_for(pixels);
                            encode_with_first_working(
                                ctx,
                                &params.tools.ffmpeg,
                                &encoders,
                                length_us,
                                &staged,
                                |encoder| {
                                    ffmpeg::precise_cut_with_audio(
                                        &src,
                                        &cut_plan,
                                        encoder,
                                        norm_filter.as_deref(),
                                        &staged,
                                    )
                                },
                            )?;
                        }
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
            && let Ok(out_frames) = list_video_frames(
                &params.tools.ffprobe,
                &staged,
                ctx.workspace_dir(),
                None,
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
        ctx.commit_output(&staged, &params.output_dir, &final_name, protected_inputs)?;

    Ok(ItemOutcome {
        output_name: Some(committed.file_name),
        actual_in_ms: Some(actual_in_ms),
        actual_out_ms: Some(actual_out_ms),
        qc: Some(QcReceipt { checks }),
    })
}

fn encode_with_first_working(
    ctx: &mut ItemContext<'_>,
    ffmpeg_path: &Path,
    encoders: &[Encoder],
    planned_us: u64,
    staged: &Path,
    args_for: impl Fn(Encoder) -> Args,
) -> Result<(), AppError> {
    let mut result = Ok(());
    let clock = EncodeClock::start();
    for &encoder in encoders {
        let args = args_for(encoder);
        let whole = (0.0, 1.0);
        result = encode_and_check(ctx, ffmpeg_path, args, planned_us, whole, &clock, staged);
        match &result {
            Err(error) if error.code != ErrorCode::JobCancelled => {
                tracing::warn!(
                    encoder = encoder.name(),
                    code = ?error.code,
                    "encoder failed"
                );
            }
            _ => break,
        }
    }
    result
}

/// Encodes a file and decodes it once. `share` is the part of the progress bar for this.
fn encode_and_check(
    ctx: &mut ItemContext<'_>,
    ffmpeg_path: &Path,
    args: Args,
    planned_us: u64,
    share: (f64, f64),
    clock: &EncodeClock,
    staged: &Path,
) -> Result<(), AppError> {
    let private = Private::default();
    let encoded = run_encoder(ctx, ffmpeg_path, args, planned_us, share, clock)?;
    if !encoded.status.success() {
        return Err(ffmpeg_error(&encoded.log, Stage::Write, &private));
    }
    let checked = run_ffmpeg(ctx, ffmpeg_path, ffmpeg::decode_check(staged), |_| {})?;
    if !checked.status.success() {
        return Err(ffmpeg_error(&checked.log, Stage::Verify, &private));
    }
    Ok(())
}

/// Measures one encoding stage for its remaining time. Start it once the slot is there.
#[derive(Clone)]
pub(crate) struct EncodeClock {
    started: Instant,
    remaining: Arc<Mutex<RemainingTime>>,
}

impl EncodeClock {
    pub(crate) fn start() -> Self {
        Self {
            started: Instant::now(),
            remaining: Arc::default(),
        }
    }

    pub(crate) fn seconds_left(&self, share: f64) -> Option<u64> {
        let mut remaining = self.remaining.lock().unwrap_or_else(|e| e.into_inner());
        remaining.update(share, self.started.elapsed())
    }
}

pub(crate) fn run_encoder(
    ctx: &mut ItemContext<'_>,
    ffmpeg_path: &Path,
    args: Args,
    planned_us: u64,
    (from, to): (f64, f64),
    clock: &EncodeClock,
) -> Result<Finished, AppError> {
    let reporter = ctx.progress_reporter();
    let clock = clock.clone();
    run_ffmpeg(ctx, ffmpeg_path, args, move |state| {
        let share = from + (to - from) * state.share(planned_us);
        reporter.report(
            JobState::Processing,
            Some(share),
            Some(state.total_size),
            clock.seconds_left(share),
        );
    })
}

/// Encodes so that the file is not larger than `target`.
fn encode_within(
    ctx: &mut ItemContext<'_>,
    ffmpeg_path: &Path,
    source: &ffmpeg::Source,
    cut: &PreciseCut,
    target: TargetSize,
    audio_norm_filter: Option<&str>,
    staged: &Path,
) -> Result<(), AppError> {
    let private = Private::default();
    let mut budget = target_size::budget(target, source, cut);
    let (_, length_us) = source.output_length(cut);
    let measure = ffmpeg::precise_cut_within(source, cut, &budget, BudgetPass::Measure);
    let clock = EncodeClock::start();
    let first = (0.0, 0.4);
    let measured = run_encoder(ctx, ffmpeg_path, measure, length_us, first, &clock)?;
    if !measured.status.success() {
        return Err(ffmpeg_error(&measured.log, Stage::Write, &private));
    }
    for _ in 0..3 {
        let pass = BudgetPass::Write {
            audio_norm_filter,
            output: staged,
        };
        let write = ffmpeg::precise_cut_within(source, cut, &budget, pass);
        let rest = (0.4, 1.0);
        encode_and_check(ctx, ffmpeg_path, write, length_us, rest, &clock, staged)?;
        let bytes = fs::metadata(staged).map_or(u64::MAX, |file| file.len());
        if bytes <= target.bytes() {
            return Ok(());
        }
        budget = target_size::reduced(budget, target, bytes);
    }
    Err(AppError {
        code: ErrorCode::OutputVerifyFailed,
        retryable: false,
        detail_redacted: "output stays above the target size".into(),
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
                        let saved = params.source.saved_lookup.load(ctx.cancel_token())?;
                        let (dl_path, fmt_id, ext) = download_source(
                            ctx,
                            &params.tools,
                            &params.paths,
                            &source_url,
                            Pick::Copy(Quality::Original),
                            DownloadRange::Whole,
                            saved.as_deref(),
                            &mut false,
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
            if let Some(whole) = open_stream(ctx, params)? {
                return Ok(whole);
            }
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
                    let saved = params.source.saved_lookup.load(ctx.cancel_token())?;
                    let (dl_path, fmt_id, ext, end_ms) = download_section(
                        ctx,
                        &params.tools,
                        &params.paths,
                        &source_url,
                        Pick::Preview,
                        window,
                        saved.as_deref(),
                    )?;
                    drop(_net);
                    // What is not there must be neither shown nor cached as a part of the window.
                    let window = (window.0, end_ms.unwrap_or(window.1));
                    if window.1 < window.0.saturating_add(MIN_PREVIEW_MS) {
                        return Err(AppError {
                            code: ErrorCode::NetworkUnavailable,
                            retryable: true,
                            detail_redacted: "preview section arrived empty".into(),
                        });
                    }
                    let raw_key = CacheKey {
                        range_ms: Some(window),
                        ..raw_key
                    };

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

/// `None` if the video cannot be played this way. Then a part of it is downloaded as usual.
fn open_stream(
    ctx: &ItemContext<'_>,
    params: &PreviewParams,
) -> Result<Option<PreparedPreview>, AppError> {
    let source = &params.source;
    let codecs = &params.codec_support;
    let Some(runtime) = &params.stream_on else {
        return Ok(None);
    };
    if source.platform != Platform::Youtube
        || source.login_required
        || params.force_proxy
        || !(codecs.mp4_h264 && codecs.mp4_aac)
    {
        return Ok(None);
    }
    let saved = source.saved_lookup.load(ctx.cancel_token())?;
    let Some((address, available_at)) = saved.as_deref().and_then(single_file_address) else {
        return Ok(None);
    };
    let media = match RemoteMedia::open(runtime, address, available_at, ctx.cancel_token()) {
        Ok(media) => media,
        Err(error) => {
            // A cancelled job must not go on to the download.
            ctx.check_cancelled()?;
            tracing::warn!(detail = %error.detail_redacted, "could not play without a download");
            return Ok(None);
        }
    };
    ctx.check_cancelled()?;
    Ok(Some(PreparedPreview {
        file: MediaFile::Remote(Arc::new(media)),
        mime: "video/mp4",
        ready_path: PreviewReadyPath::Stream,
        media_origin_ms: 0,
        window: Some((0, source.duration_ms)),
    }))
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
        PreviewPath::Native if media_origin_ms == 0 => {
            let mime = preview_mime_for_ext(ext).ok_or_else(|| AppError {
                code: ErrorCode::PreviewCodecUnsupported,
                retryable: false,
                detail_redacted: "unsupported native preview container".into(),
            })?;
            Ok(PreparedPreview {
                file: MediaFile::Local(input_path.to_path_buf()),
                mime,
                ready_path: PreviewReadyPath::Native,
                media_origin_ms,
                window,
            })
        }
        PreviewPath::Native | PreviewPath::RemuxWebm => {
            ctx.set_stage(JobState::Processing)?;
            let _enc = ctx.acquire_slot(SlotKind::PreviewProxy)?;
            let mime = preview_mime_for_ext(ext).unwrap_or("video/webm");
            let container = mime.trim_start_matches("video/");
            let key = CacheKey {
                platform: params.source.platform,
                media_id: params.source.media_id.clone(),
                format_key: format!("preview:remux:{container}"),
                range_ms: window,
            };
            if let CacheLookup::Hit(hit) = cache.lookup(CacheKind::Proxies, &key, now_utc_secs()) {
                return Ok(PreparedPreview {
                    file: MediaFile::Local(hit.lease.path().to_path_buf()),
                    mime,
                    ready_path: PreviewReadyPath::Native,
                    media_origin_ms,
                    window,
                });
            }
            let staged = ctx.workspace_dir().join(format!("preview.{container}"));
            let res = run_ffmpeg(
                ctx,
                &params.tools.ffmpeg,
                ffmpeg::copy(input_path, &staged),
                |_| {},
            )?;
            if !res.status.success() {
                return Err(ffmpeg_error(&res.log, Stage::Write, private));
            }
            let _ = cache.put(
                CacheKind::Proxies,
                key.clone(),
                None,
                Some(container.into()),
                &staged,
                now_utc_secs(),
            );
            let final_path = match cache.lookup(CacheKind::Proxies, &key, now_utc_secs()) {
                CacheLookup::Hit(hit) => hit.lease.path().to_path_buf(),
                _ => staged,
            };
            Ok(PreparedPreview {
                file: MediaFile::Local(final_path),
                mime,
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
                    file: MediaFile::Local(hit.lease.path().to_path_buf()),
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
            let res = run_ffmpeg(ctx, &params.tools.ffmpeg, args, |_| {})?;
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
                file: MediaFile::Local(final_path),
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
            &mut false,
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
                    let saved = source.saved_lookup.load(ctx.cancel_token())?;
                    let (dl_path, fmt_id, ext) = download_source(
                        ctx,
                        tools,
                        paths,
                        &source_url,
                        pick,
                        DownloadRange::Whole,
                        saved.as_deref(),
                        &mut false,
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
            let needed = match cut {
                Cut::Fast => (sec_from, sec_to),
                Cut::Precise => (
                    in_ms,
                    out_ms
                        .saturating_add(REUSED_SECTION_TAIL_MS)
                        .min(source.duration_ms),
                ),
            };
            // A section that turned out too short must not come back from the cache.
            let covers_cut = |ctx: &ItemContext<'_>, file: &Path| {
                let (workspace, cancel) = (ctx.workspace_dir(), ctx.cancel_token());
                probe_media_info(&tools.ffprobe, file, workspace, cancel)
                    .and_then(|info| {
                        verify_stream_coverage(
                            &info,
                            &tools.ffprobe,
                            file,
                            workspace,
                            cancel,
                            in_ms,
                            out_ms,
                            source.duration_ms,
                            source.duration_precision,
                        )
                    })
                    .is_ok()
            };
            if let CacheLookup::Hit(hit) = cache.lookup_covering(
                CacheKind::Sources,
                source.platform,
                &source.media_id,
                &format_key,
                needed,
                now_utc_secs(),
            ) && covers_cut(ctx, hit.lease.path())
            {
                return Ok((hit.lease.path().to_path_buf(), Some(hit.lease)));
            }

            let saved = source.saved_lookup.load(ctx.cancel_token())?;
            let (dl_path, fmt_id, ext, _) = download_section(
                ctx,
                tools,
                paths,
                &source_url,
                pick,
                (sec_from, sec_to),
                saved.as_deref(),
            )?;
            let is_small =
                fs::metadata(&dl_path).is_ok_and(|file| file.len() <= CACHED_SECTION_MAX_BYTES);
            if !is_small || !covers_cut(ctx, &dl_path) {
                return Ok((dl_path, None));
            }
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key,
                range_ms: Some((sec_from, sec_to)),
            };
            let stored = cache.put(
                CacheKind::Sources,
                key.clone(),
                Some(fmt_id),
                Some(ext),
                &dl_path,
                now_utc_secs(),
            );
            match cache.lookup(CacheKind::Sources, &key, now_utc_secs()) {
                CacheLookup::Hit(hit) => Ok((hit.lease.path().to_path_buf(), Some(hit.lease))),
                _ if dl_path.is_file() => Ok((dl_path, None)),
                _ => Err(stored.err().unwrap_or_else(|| AppError {
                    code: ErrorCode::InputChangedDuringJob,
                    retryable: true,
                    detail_redacted: "downloaded section left the cache".into(),
                })),
            }
        }
    }
}

/// Downloads a section again, once, if the connection broke off and left only a part of it. The
/// last value is where the section ends when even then a part is missing.
fn download_section(
    ctx: &mut ItemContext<'_>,
    tools: &ToolRuntime,
    paths: &StoragePaths,
    source_url: &SourceUrl,
    pick: Pick,
    (from_ms, to_ms): (u64, u64),
    raw_lookup_json: Option<&[u8]>,
) -> Result<(PathBuf, String, String, Option<u64>), AppError> {
    let range = DownloadRange::Section(from_ms, to_ms);
    let mut has_reconnected = false;
    loop {
        let (file, format_id, extension) = download_source(
            ctx,
            tools,
            paths,
            source_url,
            pick,
            range,
            raw_lookup_json,
            &mut has_reconnected,
        )?;
        let end_ms = section_end_ms(ctx, tools, &file)
            .filter(|end| end.saturating_add(SECTION_END_TOLERANCE_MS) < to_ms);
        if end_ms.is_none() || has_reconnected {
            return Ok((file, format_id, extension, end_ms));
        }
        tracing::warn!(to_ms, end_ms, "section broke off");
        let _ = fs::remove_file(&file);
        has_reconnected = true;
    }
}

/// `None` if the file does not tell. A video stream without any picture ends at 0.
fn section_end_ms(ctx: &ItemContext<'_>, tools: &ToolRuntime, file: &Path) -> Option<u64> {
    let (workspace, cancel) = (ctx.workspace_dir(), ctx.cancel_token());
    let info = probe_media_info(&tools.ffprobe, file, workspace, cancel).ok()?;
    let video = info.video.first()?;
    let bounds = stream_bounds_ms(
        video.start_us.or(info.start_us),
        video.duration_us.or(info.duration_us),
        &tools.ffprobe,
        file,
        StreamKind::Video,
        video.time_base,
        workspace,
        cancel,
    );
    Some(bounds.map_or(0, |(_, end)| end))
}

fn pause(ctx: &ItemContext<'_>, length: Duration) -> Result<(), AppError> {
    let began = Instant::now();
    while began.elapsed() < length {
        ctx.check_cancelled()?;
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Tries again once with a fresh media address if the old one is refused, and once after a lost
/// connection, unless `has_reconnected` says that this has happened before. Nothing else is
/// repeated, above all not what the platform limits.
#[allow(clippy::too_many_arguments)]
fn download_source(
    ctx: &mut ItemContext<'_>,
    tools: &ToolRuntime,
    paths: &StoragePaths,
    source_url: &SourceUrl,
    pick: Pick,
    range: DownloadRange<'_>,
    raw_lookup_json: Option<&[u8]>,
    has_reconnected: &mut bool,
) -> Result<(PathBuf, String, String), AppError> {
    let private = Private::default();
    let ytdlp_cache = paths.ytdlp_cache_dir();
    let js_ref = tools
        .js_runtime
        .as_ref()
        .map(|(kind, path)| (*kind, path.as_path()));
    let ffmpeg_dir = tools.ffmpeg.parent();

    let mut has_fresh_address = false;
    let mut dl_dir = allocate_download_dir(ctx.workspace_dir())?;
    loop {
        let ytdlp = YtDlp {
            js_runtime: js_ref,
            allow_remote_components: tools.allow_remote_components,
            ffmpeg_dir,
            cache_dir: &ytdlp_cache,
            job_dir: &dl_dir,
            paced: false,
            bounded_requests: tools.bounded_requests,
        };
        let lookup_file = if !has_fresh_address {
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
        let section_ms = match range {
            DownloadRange::Section(from_ms, to_ms) => Some(to_ms.saturating_sub(from_ms)),
            _ => None,
        };
        let finished_line: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let fin_clone = Arc::clone(&finished_line);
        let progress_tracker = Arc::new(Mutex::new(DownloadProgress::new(vec![None, None])));
        let prog_clone = Arc::clone(&progress_tracker);
        let reporter = ctx.progress_reporter();
        // Sections come without any line until they are complete, so their file tells how far they
        // are.
        let watched = dl_dir.clone();
        let expected: Arc<Mutex<Option<ExpectedSize>>> = Arc::default();
        let watched_size = Arc::clone(&expected);
        let watcher = ctx.progress_reporter();
        let has_received = Arc::new(AtomicBool::new(false));
        let is_received = Arc::clone(&has_received);
        let stall = StallMonitor::with_probe(DEFAULT_STALL_TIMEOUT, STALL_SAMPLE, move || {
            let bytes = written_bytes(&watched);
            let is_complete = is_received.load(Ordering::Relaxed);
            if let Some(length) = section_ms.filter(|_| bytes > 0 && !is_complete) {
                let size = watched_size.lock().ok().and_then(|size| *size);
                let share = size.map(|size| size.section_share(bytes, length));
                watcher.report(JobState::Fetching, share, Some(bytes), None);
            }
            bytes
        });
        let res = ctx.run_process(&tools.yt_dlp, args, None, Some(stall), move |line| {
            if let Some(parsed) = DownloadLine::parse(line) {
                match parsed {
                    DownloadLine::Expected(size) => {
                        if let Ok(mut guard) = expected.lock() {
                            *guard = Some(size);
                        }
                    }
                    DownloadLine::Received(rec) => {
                        if section_ms.is_some() {
                            has_received.store(true, Ordering::Relaxed);
                            reporter.report(JobState::Fetching, Some(1.0), Some(rec.bytes), None);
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
        })?;
        if let Some(ref p) = lookup_file {
            let _ = fs::remove_file(p);
        }

        if !res.status.success() {
            if !has_fresh_address && is_address_refused(&res.log) {
                has_fresh_address = true;
                ctx.go_alone()?;
                let _ = fs::remove_dir_all(&dl_dir);
                dl_dir = allocate_download_dir(ctx.workspace_dir())?;
                continue;
            }
            let error = ytdlp_error(&res.log, &private);
            if !*has_reconnected && error.code == ErrorCode::NetworkUnavailable {
                *has_reconnected = true;
                // A whole video goes on where it stopped. A section starts again.
                if section_ms.is_some() {
                    let _ = fs::remove_dir_all(&dl_dir);
                    dl_dir = allocate_download_dir(ctx.workspace_dir())?;
                }
                tracing::warn!("connection lost, trying once more");
                pause(ctx, NETWORK_RETRY_PAUSE)?;
                continue;
            }
            return Err(error);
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverageCheck {
    pub effective_out_ms: u64,
    pub eof_adjusted: bool,
    pub audio_start_ms: Option<u64>,
}

/// A section may start with a picture that is older than its sound. That only matters if the cut
/// starts there too.
fn audio_lead_gap(audio_start_ms: Option<u64>, cut_start_ms: u64) -> Option<QcCheck> {
    let gap_ms = audio_start_ms?.saturating_sub(cut_start_ms);
    (gap_ms > AUDIO_COVERAGE_TOLERANCE_MS).then(|| QcCheck {
        id: QcCheckId::AudioLeadGap,
        result: QcResult::Warn,
        reason: Some("audio starts after the picture".into()),
        measured: Some(gap_ms as f64 / 1000.0),
    })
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

    let audio_start_ms = info
        .audio
        .first()
        .and_then(|audio| audio.start_us.or(info.start_us))
        .map(|us| u64::try_from(us.max(0)).unwrap_or(0) / 1000);

    Ok(CoverageCheck {
        effective_out_ms,
        eof_adjusted,
        audio_start_ms,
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

/// `around` is a cut in milliseconds. `None` lists the whole file.
pub(crate) fn list_video_frames(
    ffprobe_path: &Path,
    media: &Path,
    workspace: &Path,
    around: Option<(u64, u64)>,
    cancel: &CancelToken,
) -> Result<Vec<SourceFrame>, AppError> {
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
    let run = |around| list_video_frames(ffprobe_path, media, workspace, around, cancel);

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

/// The extension of a copy without encoding. A file from the cache has none of its own.
fn copy_extension(source: &Path, info: &MediaInfo) -> &'static str {
    match (info.is_matroska, source.extension()) {
        (true, Some(ext)) if ext == "webm" => "webm",
        (true, _) => "mkv",
        (false, _) => "mp4",
    }
}

pub(crate) fn replace_extension(name: &str, ext: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => format!("{stem}.{ext}"),
        _ => format!("{name}.{ext}"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn find_tool(name: &str) -> PathBuf {
        let paths = std::env::var_os("PATH").unwrap();
        std::env::split_paths(&paths)
            .map(|dir| {
                dir.join(name)
                    .with_extension(std::env::consts::EXE_EXTENSION)
            })
            .find(|path| path.is_file())
            .unwrap_or_else(|| panic!("{name} not found on PATH"))
    }

    /// `yt-dlp` does not exist here, so whatever needs a download fails.
    pub(crate) fn offline_tools() -> ToolRuntime {
        ToolRuntime {
            yt_dlp: std::env::temp_dir().join("ask2clip_no_yt_dlp.exe"),
            ffmpeg: find_tool("ffmpeg"),
            ffprobe: find_tool("ffprobe"),
            js_runtime: None,
            allow_remote_components: false,
            preferred_encoder: Some(Encoder::Libx264),
            hardware_encoder: None,
            hdr_available: false,
            loudnorm_available: false,
            missing_qc_filters: Vec::new(),
            bounded_requests: false,
        }
    }

    #[test]
    fn only_a_rate_limit_keeps_a_failed_renewal_from_trying_the_address() {
        let failing = |code| SavedLookup::Known {
            is_fresh: Arc::new(|| false),
            renew: Arc::new(move |_: &CancelToken| {
                Err(AppError {
                    code,
                    retryable: true,
                    detail_redacted: "renewal failed".into(),
                })
            }),
        };
        let cancel = CancelToken::default();
        let other = failing(ErrorCode::ExtractorFailed).load(&cancel);
        assert_eq!(other.unwrap(), None);
        let limited = failing(ErrorCode::SourceRateLimited).load(&cancel);
        assert_eq!(limited.unwrap_err().code, ErrorCode::SourceRateLimited);
    }

    #[test]
    fn sound_is_missing_only_if_it_starts_after_the_cut() {
        assert_eq!(audio_lead_gap(Some(20_409), 24_500), None);
        assert_eq!(audio_lead_gap(Some(24_590), 24_500), None);
        assert_eq!(audio_lead_gap(None, 24_500), None);
        let gap = audio_lead_gap(Some(27_500), 24_500).unwrap();
        assert_eq!((gap.id, gap.measured), (QcCheckId::AudioLeadGap, Some(3.0)));
    }

    pub(crate) fn long_source() -> SourceDescriptor {
        SourceDescriptor {
            source_key: "youtube:aaaaaaaaaaa".into(),
            platform: Platform::Youtube,
            media_id: "aaaaaaaaaaa".into(),
            canonical_url: "https://www.youtube.com/watch?v=aaaaaaaaaaa".into(),
            title: "Test".into(),
            duration_ms: 600_000,
            duration_precision: DurationPrecision::Exact,
            preview_tier: PreviewTier::L,
            login_required: false,
            has_hdr: Some(false),
            saved_lookup: SavedLookup::Missing,
        }
    }

    /// Noise, so that a size limit has something to do.
    fn make_video(ffmpeg: &Path, file: &Path, seconds: u32) {
        let video =
            format!("testsrc2=size=1280x720:rate=30:duration={seconds},noise=alls=40:allf=t");
        let audio = format!("sine=frequency=440:sample_rate=48000:duration={seconds}");
        let status = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &video])
            .args(["-f", "lavfi", "-i", &audio])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "20"])
            .args(["-pix_fmt", "yuv420p", "-g", "30", "-c:a", "aac"])
            .arg(file)
            .status()
            .unwrap();
        assert!(status.success());
    }

    pub(crate) fn run_job(
        name: &str,
        mut work: impl FnMut(&mut ItemContext<'_>, &CacheStore, &StoragePaths) -> Result<(), AppError>,
    ) -> JobState {
        use crate::dto::JobKind;
        use crate::jobs::{JobEngine, JobRequest, JobSnapshot, JobSnapshotItem};
        use crate::storage::log::{LogRing, RedactionConfig};

        let root = std::env::temp_dir().join(format!("ask2clip_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = StoragePaths::under_root(&root);
        let output_dir = root.join("output");
        fs::create_dir_all(&output_dir).unwrap();
        let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));
        let cache = CacheStore::new(paths.clone());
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
                    output_dir,
                    output_name: "clip.mp4".into(),
                    estimated_bytes: None,
                    payload: "{}".into(),
                }],
            },
            available_space_override: Some(1 << 30),
        };
        let (job_id, _) = engine.register(&request).unwrap();
        let summary = engine.execute_registered(&job_id, None, |ctx, _| {
            work(ctx, &cache, &paths)?;
            Ok(ItemOutcome {
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });
        let _ = fs::remove_dir_all(&root);
        if let Some(error) = &summary.error {
            eprintln!("{error:?}");
        }
        summary.state
    }

    #[test]
    fn long_work_goes_to_the_video_chip_first() {
        let mut tools = offline_tools();
        assert_eq!(tools.encoders_for(u64::MAX), [Encoder::Libx264]);
        tools.hardware_encoder = Some(Encoder::Nvenc);
        let limit = SOFTWARE_ENCODE_PIXELS;
        assert_eq!(tools.encoders_for(limit), [Encoder::Libx264]);
        let both = [Encoder::Nvenc, Encoder::Libx264];
        assert_eq!(tools.encoders_for(limit + 1), both);
        tools.preferred_encoder = Some(Encoder::Nvenc);
        assert_eq!(tools.encoders_for(limit + 1), [Encoder::Nvenc]);
    }

    #[test]
    fn next_encoder_follows_a_broken_one() {
        let tools = offline_tools();
        let state = run_job("encoder_fallback", |ctx, _, _| {
            let source = ctx.workspace_dir().join("source.mp4");
            let staged = ctx.workspace_dir().join("staged.mp4");
            make_video(&tools.ffmpeg, &source, 1);
            let encoders = [Encoder::VideoToolbox, Encoder::Libx264];
            let args_for = |encoder| {
                // An encoder that no build has, on every system.
                let name = match encoder {
                    Encoder::Libx264 => "libx264",
                    _ => "no_such_encoder",
                };
                Args::new(["-nostdin", "-v", "error", "-y", "-progress", "pipe:1"])
                    .option("-i", &source)
                    .with(["-c:v", name])
                    .value(&staged)
            };
            let mut run = |encoders: &[Encoder]| {
                encode_with_first_working(
                    ctx,
                    &tools.ffmpeg,
                    encoders,
                    1_000_000,
                    &staged,
                    args_for,
                )
            };
            assert!(run(&encoders[..1]).is_err());
            run(&encoders)
        });
        assert_eq!(state, JobState::Completed);
    }

    #[test]
    fn cached_section_serves_a_later_cut_without_a_download() {
        let tools = offline_tools();
        let source = long_source();
        let state = run_job("section_cache", |ctx, cache, paths| {
            let file = ctx.workspace_dir().join("section.mp4");
            make_video(&tools.ffmpeg, &file, 10);
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key: quality_format_key(Pick::Encode(Quality::Original)),
                range_ms: Some((0, 10_000)),
            };
            let now = now_utc_secs();
            cache
                .put(
                    CacheKind::Sources,
                    key,
                    None,
                    Some("mp4".into()),
                    &file,
                    now,
                )
                .unwrap();

            let mut acquire = |range, quality| {
                acquire_source_for_cut(
                    ctx,
                    cache,
                    &source,
                    Some(range),
                    Cut::Precise,
                    Pick::Encode(quality),
                    None,
                    &tools,
                    paths,
                )
            };
            let (_, lease) = acquire((2_000, 9_500), Quality::Original).unwrap();
            assert!(lease.is_some());
            drop(lease);
            assert!(acquire((2_000, 9_600), Quality::Original).is_err());
            let other = Quality::MaxShortEdge(crate::dto::ShortEdge::P720);
            assert!(acquire((2_000, 9_500), other).is_err());
            Ok(())
        });
        assert_eq!(state, JobState::Completed);
    }

    #[test]
    fn a_fast_cut_from_the_cache_keeps_the_container() {
        let tools = offline_tools();
        let source = long_source();
        for ext in ["mkv", "mp4"] {
            let name = format!("cached_{ext}");
            let output_dir = std::env::temp_dir()
                .join(format!("ask2clip_{name}_{}", std::process::id()))
                .join("output");
            let state = run_job(&name, |ctx, cache, paths| {
                let file = ctx.workspace_dir().join(format!("section.{ext}"));
                make_video(&tools.ffmpeg, &file, 5);
                let key = CacheKey {
                    platform: source.platform,
                    media_id: source.media_id.clone(),
                    format_key: quality_format_key(Pick::Copy(Quality::Original)),
                    range_ms: Some((0, 5_000)),
                };
                let now = now_utc_secs();
                cache
                    .put(CacheKind::Sources, key, None, Some(ext.into()), &file, now)
                    .unwrap();
                let params = QuickExportParams {
                    source: source.clone(),
                    range: Some((2_000, 4_000)),
                    at_ms: None,
                    cut: Cut::Fast,
                    quality: Quality::Original,
                    format: ExportFormat::Video,
                    target_size: None,
                    crop: None,
                    speed: Speed::NORMAL,
                    fade: Fade::NONE,
                    normalize_loudness: false,
                    cookie_file: None,
                    output_dir: output_dir.clone(),
                    output_name: "clip.mp4".into(),
                    tools: tools.clone(),
                    paths: paths.clone(),
                };
                let outcome = run_quick_export(ctx, cache, &params)?;
                assert_eq!(outcome.output_name, Some(format!("clip.{ext}")));
                Ok(())
            });
            assert_eq!(state, JobState::Completed);
        }
    }

    #[test]
    fn a_faded_cut_passes_its_checks() {
        let tools = offline_tools();
        let source = long_source();
        let output_dir = std::env::temp_dir()
            .join(format!("ask2clip_faded_cut_{}", std::process::id()))
            .join("output");
        let state = run_job("faded_cut", |ctx, cache, paths| {
            let file = ctx.workspace_dir().join("section.mp4");
            make_video(&tools.ffmpeg, &file, 5);
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key: quality_format_key(Pick::Encode(Quality::Original)),
                range_ms: Some((0, 5_000)),
            };
            let now = now_utc_secs();
            cache
                .put(
                    CacheKind::Sources,
                    key,
                    None,
                    Some("mp4".into()),
                    &file,
                    now,
                )
                .unwrap();
            let params = QuickExportParams {
                source: source.clone(),
                range: Some((1_000, 4_000)),
                at_ms: None,
                cut: Cut::Precise,
                quality: Quality::Original,
                format: ExportFormat::Video,
                target_size: None,
                crop: None,
                speed: Speed::NORMAL,
                fade: Fade::MS_1000,
                normalize_loudness: false,
                cookie_file: None,
                output_dir: output_dir.clone(),
                output_name: "clip.mp4".into(),
                tools: tools.clone(),
                paths: paths.clone(),
            };
            let outcome = run_quick_export(ctx, cache, &params)?;
            let checks = outcome.qc.unwrap().checks;
            let is_failed = |check: &QcCheck| check.result == QcResult::Fail;
            assert!(!checks.iter().any(is_failed), "{checks:?}");
            Ok(())
        });
        assert_eq!(state, JobState::Completed);
    }

    #[test]
    fn another_speed_needs_an_encoded_range_and_limits_apply_to_the_output() {
        let mut source = long_source();
        source.duration_ms = 1_000_000;
        let root = std::env::temp_dir().join("ask2clip_speed_params");
        let params = QuickExportParams {
            source,
            range: Some((1_000, 2_000)),
            at_ms: None,
            cut: Cut::Precise,
            quality: Quality::Original,
            format: ExportFormat::Video,
            target_size: None,
            crop: None,
            speed: Speed::new(200).unwrap(),
            fade: Fade::NONE,
            normalize_loudness: false,
            cookie_file: None,
            output_dir: root.clone(),
            output_name: "clip.mp4".into(),
            tools: offline_tools(),
            paths: StoragePaths::under_root(&root),
        };
        let code = |change: &dyn Fn(&mut QuickExportParams)| {
            let mut params = params.clone();
            change(&mut params);
            check_params(&params).err().map(|error| error.code)
        };
        let refused = Some(ErrorCode::RangeInvalid);

        assert_eq!(code(&|_| {}), None);
        assert_eq!(code(&|p| p.cut = Cut::Fast), refused);
        assert_eq!(code(&|p| p.range = None), refused);
        for format in [ExportFormat::M4a, ExportFormat::Mp3, ExportFormat::Gif] {
            let change = |p: &mut QuickExportParams| (p.format, p.cut) = (format, Cut::Fast);
            assert_eq!(code(&change), None, "{format:?}");
        }
        let picture = |p: &mut QuickExportParams| {
            (p.format, p.range, p.at_ms) = (ExportFormat::Png, None, Some(1_000));
        };
        assert_eq!(code(&picture), refused);

        let target = TargetSize::Mb10;
        let longest = target.max_length_ms();
        let sized = |length_ms, pct| {
            code(&|p| {
                p.range = Some((0, length_ms));
                p.speed = Speed::new(pct).unwrap();
                p.target_size = Some(target);
            })
        };
        assert_eq!(sized(2 * longest, 200), None);
        assert_eq!(sized(2 * longest + 2, 200), refused);
        assert_eq!(sized(longest / 2, 50), None);
        assert_eq!(sized(longest / 2 + 1, 50), refused);
    }

    #[test]
    fn a_retried_export_keeps_its_speed() {
        use crate::dto::JobKind;
        use crate::jobs::{JobEngine, JobRequest, JobSnapshot, JobSnapshotItem};
        use crate::storage::log::{LogRing, RedactionConfig};

        let root = std::env::temp_dir().join(format!("ask2clip_retry_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = StoragePaths::under_root(&root);
        let output_dir = root.join("output");
        fs::create_dir_all(&output_dir).unwrap();
        let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));
        let cache = CacheStore::new(paths.clone());
        let params = QuickExportParams {
            source: long_source(),
            range: Some((2_000, 4_000)),
            at_ms: None,
            cut: Cut::Precise,
            quality: Quality::Original,
            format: ExportFormat::Video,
            target_size: None,
            crop: None,
            speed: Speed::new(200).unwrap(),
            fade: Fade::NONE,
            normalize_loudness: false,
            cookie_file: None,
            output_dir: output_dir.clone(),
            output_name: "clip.mp4".into(),
            tools: offline_tools(),
            paths: paths.clone(),
        };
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
                    output_name: "clip.mp4".into(),
                    estimated_bytes: None,
                    payload: r#"{"speed_pct":200}"#.into(),
                }],
            },
            available_space_override: Some(1 << 30),
        };
        let run = |job_id: &str| {
            engine.execute_registered(job_id, None, |ctx, _| {
                run_quick_export(ctx, &cache, &params)
            })
        };
        // Nothing is in the cache and nothing can be downloaded yet.
        let (first, _) = engine.register(&request).unwrap();
        assert_eq!(run(&first).state, JobState::Failed);

        let file = root.join("section.mp4");
        make_video(&params.tools.ffmpeg, &file, 5);
        let key = CacheKey {
            platform: params.source.platform,
            media_id: params.source.media_id.clone(),
            format_key: quality_format_key(Pick::Encode(Quality::Original)),
            range_ms: Some((0, 5_000)),
        };
        cache
            .put(
                CacheKind::Sources,
                key,
                None,
                Some("mp4".into()),
                &file,
                now_utc_secs(),
            )
            .unwrap();
        let retry = engine.build_retry_failed_request(&first, None).unwrap();
        assert_eq!(retry.snapshot.items[0].payload, r#"{"speed_pct":200}"#);
        let (second, _) = engine.register(&retry).unwrap();
        let summary = run(&second);
        assert_eq!(summary.state, JobState::Completed, "{:?}", summary.error);
        let name = summary.items[0].output_name.as_ref().unwrap();
        let info = probe_media_info(
            &params.tools.ffprobe,
            &output_dir.join(name),
            &root,
            &CancelToken::default(),
        )
        .unwrap();
        let length = info.duration_us.unwrap();
        assert!((length - 1_000_000).abs() <= 50_000, "{length}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn short_cached_section_is_not_used() {
        let tools = offline_tools();
        let source = long_source();
        let state = run_job("short_section", |ctx, cache, paths| {
            let file = ctx.workspace_dir().join("section.mp4");
            make_video(&tools.ffmpeg, &file, 2);
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key: quality_format_key(Pick::Encode(Quality::Original)),
                range_ms: Some((0, 10_000)),
            };
            let now = now_utc_secs();
            cache
                .put(
                    CacheKind::Sources,
                    key,
                    None,
                    Some("mp4".into()),
                    &file,
                    now,
                )
                .unwrap();
            let acquired = acquire_source_for_cut(
                ctx,
                cache,
                &source,
                Some((1_000, 8_000)),
                Cut::Precise,
                Pick::Encode(Quality::Original),
                None,
                &tools,
                paths,
            );
            assert!(acquired.is_err());
            Ok(())
        });
        assert_eq!(state, JobState::Completed);
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Reply {
        Whole,
        /// Half of the answer, then the connection breaks.
        Broken,
        TooManyRequests,
    }

    /// Serves one file. `reply` gets the number of the request, from 1.
    fn serve(file: Vec<u8>, reply: fn(usize) -> Reply) -> (u16, Arc<AtomicU64>) {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&requests);
        let file = Arc::new(file);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (file, counter) = (Arc::clone(&file), Arc::clone(&counter));
                thread::spawn(move || {
                    let mut range = None;
                    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                    while let Some(Ok(line)) = lines
                        .next()
                        .filter(|line| line.as_ref().is_ok_and(|line| !line.is_empty()))
                    {
                        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                        {
                            let (from, to) = value.split_once('-').unwrap();
                            range = Some((from.parse().unwrap(), to.parse().ok()));
                        }
                    }
                    let number = counter.fetch_add(1, Ordering::Relaxed) + 1;
                    let reply = reply(number as usize);
                    let (from, to): (usize, Option<usize>) = range.unwrap_or((0, None));
                    let to = to.unwrap_or(usize::MAX).min(file.len() - 1);
                    let body = file.get(from..=to).unwrap_or_default();
                    let head = match reply {
                        Reply::TooManyRequests => "HTTP/1.1 429 Too Many Requests\r\n\
                            Content-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned(),
                        _ => format!(
                            "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\n\
                             Content-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\n\
                             Connection: close\r\n\r\n",
                            body.len(),
                            file.len()
                        ),
                    };
                    let sent = match reply {
                        Reply::Whole => body,
                        Reply::Broken => &body[..body.len() / 2],
                        Reply::TooManyRequests => &[],
                    };
                    let mut stream = stream;
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(sent);
                });
            }
        });
        (port, requests)
    }

    #[test]
    #[ignore = "needs yt-dlp"]
    fn sections_survive_a_lost_connection_but_do_not_press_a_limit() {
        let mut tools = offline_tools();
        tools.yt_dlp = find_tool("yt-dlp");
        tools.bounded_requests = true;
        for (name, reply, expected) in [
            ("whole", (|_| Reply::Whole) as fn(usize) -> Reply, None),
            (
                "broken_once",
                |number| match number {
                    2 => Reply::Broken,
                    _ => Reply::Whole,
                },
                None,
            ),
            (
                "limited",
                |_| Reply::TooManyRequests,
                Some(ErrorCode::SourceRateLimited),
            ),
        ] {
            let state = run_job(&format!("section_{name}"), |ctx, _, paths| {
                let file = ctx.workspace_dir().join("served.mp4");
                make_video(&tools.ffmpeg, &file, 20);
                let bytes = fs::read(&file).unwrap();
                let size = bytes.len();
                let (port, requests) = serve(bytes, reply);
                let lookup = serde_json::json!({
                    "id": "aaaaaaaaaaa", "title": "Test", "extractor": "youtube",
                    "extractor_key": "Youtube", "duration": 20,
                    "webpage_url": format!("http://127.0.0.1:{port}/page"),
                    "formats": [{
                        "format_id": "1", "ext": "mp4", "protocol": "http", "filesize": size,
                        "url": format!("http://127.0.0.1:{port}/served.mp4"),
                        "vcodec": "avc1", "acodec": "mp4a", "width": 1280, "height": 720,
                    }],
                });
                let source = long_source();
                let url = SourceUrl::new(source.platform, &source.media_id, &source.canonical_url)
                    .unwrap();
                let result = download_section(
                    ctx,
                    &tools,
                    paths,
                    &url,
                    Pick::Copy(Quality::Original),
                    (4_000, 16_000),
                    Some(lookup.to_string().as_bytes()),
                );
                match expected {
                    None => {
                        let (file, _, _, end_ms) = result?;
                        assert_eq!(end_ms, None, "{name}");
                        assert!(
                            section_end_ms(ctx, &tools, &file).unwrap() >= 15_900,
                            "{name}"
                        );
                    }
                    Some(code) => {
                        assert_eq!(result.unwrap_err().code, code, "{name}");
                        assert_eq!(requests.load(Ordering::Relaxed), 1, "{name}");
                    }
                }
                Ok(())
            });
            assert_eq!(state, JobState::Completed, "{name}");
        }
    }

    #[test]
    fn target_size_is_kept_with_sound_and_every_frame() {
        let tools = offline_tools();
        let state = run_job("target_size", |ctx, _, _| {
            let file = ctx.workspace_dir().join("source.mp4");
            make_video(&tools.ffmpeg, &file, 12);
            assert!(fs::metadata(&file).unwrap().len() > 20_000_000);
            let probe = |ctx: &ItemContext<'_>, file: &Path| {
                let (workspace, cancel) = (ctx.workspace_dir(), ctx.cancel_token());
                probe_media_info(&tools.ffprobe, file, workspace, cancel).unwrap()
            };
            let info = probe(ctx, &file);
            let source = ffmpeg::Source::new(&file, &info).unwrap();
            let cut = PreciseCut {
                seek_us: 0,
                frames: 330,
                length_us: 11_000_000,
                held: None,
            };
            let staged = ctx.workspace_dir().join("staged.mp4");
            let target = TargetSize::Mb10;
            encode_within(ctx, &tools.ffmpeg, &source, &cut, target, None, &staged)?;
            let bytes = fs::metadata(&staged).unwrap().len();
            assert!(bytes <= target.bytes(), "{bytes}");
            assert!(bytes > target.bytes() / 2, "{bytes}");
            let output = probe(ctx, &staged);
            assert_eq!((output.video.len(), output.audio.len()), (1, 1));
            let frames = list_video_frames(
                &tools.ffprobe,
                &staged,
                ctx.workspace_dir(),
                None,
                ctx.cancel_token(),
            )?;
            assert_eq!(frames.len(), 330);
            Ok(())
        });
        assert_eq!(state, JobState::Completed);
    }

    #[test]
    fn printing_alone_does_not_count_as_progress() {
        let folder = std::env::temp_dir().join(format!("ask2clip_stall_{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let run = |stall: StallMonitor| {
            let args = Args::new(["-nostdin", "-v", "error", "-re", "-progress", "pipe:1"])
                .with([
                    "-stats_period",
                    "0.1",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=duration=60",
                ])
                .with(["-f", "null", "-"]);
            Running::start(&find_tool("ffmpeg"), args, &folder)
                .unwrap()
                .wait_with_monitor(
                    &CancelToken::default(),
                    Some(Duration::from_secs(5)),
                    Some(stall),
                    |_| {},
                )
                .unwrap_err()
                .code
        };
        let by_lines = StallMonitor::new(Duration::from_secs(4));
        assert_eq!(run(by_lines), ErrorCode::RequestTimedOut);
        let by_state = StallMonitor::probe_only(Duration::from_secs(1), || 7);
        assert_eq!(run(by_state), ErrorCode::JobStalled);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn written_bytes_follow_an_open_file() {
        use std::io::Write;

        let folder = std::env::temp_dir().join(format!("ask2clip_written_{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut file = fs::File::create(folder.join("source.mp4.part")).unwrap();
        assert_eq!(written_bytes(&folder), 0);
        file.write_all(&[0; 5000]).unwrap();
        fs::write(folder.join("lookup.info.json"), [0; 700]).unwrap();
        assert_eq!(written_bytes(&folder), 5000);
        drop(file);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(written_bytes(&folder), 0);
    }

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
            is_matroska: false,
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
                saved_lookup: SavedLookup::Missing,
            },
            window: Some(window),
            force_proxy: true,
            stream_on: None,
            codec_support: CodecSupport::default(),
            tools: ToolRuntime {
                yt_dlp: PathBuf::from("yt-dlp-unused"),
                ffmpeg: ffmpeg.clone(),
                ffprobe: ffprobe.clone(),
                js_runtime: None,
                allow_remote_components: false,
                preferred_encoder: Some(Encoder::Libx264),
                hardware_encoder: None,
                hdr_available: false,
                loudnorm_available: false,
                missing_qc_filters: Vec::new(),
                bounded_requests: false,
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
        let MediaFile::Local(prepared_path) = &prepared.file else {
            panic!("a forced proxy is a local file");
        };
        assert_ne!(*prepared_path, cached_raw_path);

        let info =
            probe_media_info(&ffprobe, prepared_path, &root, &CancelToken::default()).unwrap();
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
        .wait_for_output(&cancel, Some(Duration::from_secs(60)))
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

    #[test]
    fn bucket_pcm_s16le_normalizes_peaks_and_filters_silence() {
        let silent = vec![0u8; 400];
        assert!(bucket_pcm_s16le(&silent, 20).is_empty());

        let samples: Vec<i16> = vec![0, 500, 0, -1000, 2000, 0, -4000, 0];
        let pcm: Vec<u8> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
        let peaks = bucket_pcm_s16le(&pcm, 4);
        assert_eq!(peaks, vec![125, 250, 500, 1000]);
    }
}
