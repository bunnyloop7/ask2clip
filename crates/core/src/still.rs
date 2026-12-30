//! The picture that is on screen at one time of a video, as PNG (docs/02 §6.1).

use crate::dto::{
    AppError, Cut, ErrorCode, ExportFormat, JobState, QcCheck, QcCheckId, QcReceipt, QcResult,
};
use crate::engine::failure;
use crate::engine::ffmpeg::{self, Color, Source};
use crate::engine::ffprobe::VideoStream;
use crate::engine::ytdlp::Pick;
use crate::jobs::{ItemContext, ItemOutcome, SlotKind};
use crate::media_pipeline::{
    QuickExportParams, acquire_source_for_cut, list_video_frames, probe_media_info,
    probe_video_frames, replace_extension, run_ffmpeg,
};
use crate::storage::cache::CacheStore;
use crate::time::frame_on_screen;

/// The shortest range that can be asked for. It starts a bit before the picture, so that the
/// frame which is on screen then is part of the download.
const WINDOW_MS: u64 = 500;
const LEAD_MS: u64 = 250;
/// A video may end a bit before the length that the platform states.
const END_TOLERANCE_MS: u64 = 1_000;
/// As for a precise cut.
const LATE_START_TOLERANCE_MS: u64 = 100;

fn error(code: ErrorCode, detail: &str) -> AppError {
    AppError {
        code,
        retryable: false,
        detail_redacted: detail.into(),
    }
}

fn window(at_ms: u64, duration_ms: u64) -> (u64, u64) {
    let start = at_ms
        .saturating_sub(LEAD_MS)
        .min(duration_ms.saturating_sub(WINDOW_MS));
    (start, (start + WINDOW_MS).min(duration_ms))
}

/// The whole picture with square pixels, as it is shown on screen.
fn full_size(video: &VideoStream, source: &Source) -> (u32, u32) {
    let is_turned = video.rotation.rem_euclid(180) == 90;
    let turned = |(a, b): (u32, u32)| if is_turned { (b, a) } else { (a, b) };
    let (width, height) = match source.crop {
        Some(area) => (area.width, area.height),
        None => turned(video.size),
    };
    let (num, den) = turned(video.pixel_ratio);
    if num == 0 || den == 0 {
        return (width, height);
    }
    let (num, den) = (u64::from(num), u64::from(den));
    let square = (u64::from(width) * num + den / 2) / den;
    (u32::try_from(square).unwrap_or(width).max(1), height)
}

pub(crate) fn run(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &QuickExportParams,
) -> Result<ItemOutcome, AppError> {
    let at_ms = params
        .at_ms
        .ok_or_else(|| error(ErrorCode::RangeInvalid, "a picture needs a time"))?;
    let tools = &params.tools;
    let (from_ms, to_ms) = window(at_ms, params.source.duration_ms);

    ctx.set_stage(JobState::Fetching)?;
    let download_permit = ctx.acquire_slot(SlotKind::Download)?;
    let (mut file, lease) = acquire_source_for_cut(
        ctx,
        cache,
        &params.source,
        Some((from_ms, to_ms)),
        Cut::Precise,
        Pick::Encode(params.quality),
        params.cookie_file.as_deref(),
        tools,
        &params.paths,
    )?;
    drop(download_permit);

    ctx.set_stage(JobState::Processing)?;
    let _encode_permit = ctx.acquire_slot(SlotKind::ExportEncode)?;
    let probe = |ctx: &ItemContext<'_>, file: &std::path::Path| {
        let (workspace, cancel) = (ctx.workspace_dir(), ctx.cancel_token());
        probe_media_info(&tools.ffprobe, file, workspace, cancel)
    };
    let write_error =
        |log: &str, stage| failure::ffmpeg_error(log, stage, &failure::Private::default());
    let mut info = probe(ctx, &file)?;
    // FFmpeg cannot seek to an exact time in MPEG-TS.
    if info.is_mpeg_ts {
        let copy = ctx.workspace_dir().join("remuxed.mp4");
        let copied = run_ffmpeg(ctx, &tools.ffmpeg, ffmpeg::copy(&file, &copy), |_| {})?;
        if !copied.status.success() {
            return Err(write_error(&copied.log, failure::Stage::Write));
        }
        file = copy;
        info = probe(ctx, &file)?;
    }

    let source = Source::new(&file, &info)
        .filter(|source| source.color != Color::Hdr || tools.hdr_available)
        .ok_or_else(|| {
            error(
                ErrorCode::HdrConversionUnavailable,
                "source colors cannot be converted",
            )
        })?;
    let source = params
        .crop
        .and_then(|crop| source.cropped(&info, crop.aspect.ratio(), crop.position))
        .unwrap_or(source);
    let video = info.video.first().ok_or_else(|| {
        error(
            ErrorCode::SourceFormatUnavailable,
            "source has no video stream",
        )
    })?;

    let frames = probe_video_frames(
        &tools.ffprobe,
        &file,
        ctx.workspace_dir(),
        video.time_base,
        at_ms,
        at_ms + 1,
        ctx.cancel_token(),
    )?;
    let shown = frame_on_screen(&frames, video.time_base, at_ms)
        .ok_or_else(|| error(ErrorCode::RangeInvalid, "no video frame at this time"))?;
    let shown_ms = u64::try_from(shown.time_us / 1000).unwrap_or(0);
    // The first frame stands in if the download starts after the requested time.
    // From 0 on it starts where the video does, so no earlier picture exists to miss.
    let starts_late =
        shown_ms > at_ms && from_ms > 0 && shown_ms > from_ms + LATE_START_TOLERANCE_MS;
    let ends_early = u64::try_from(shown.end_us / 1000).unwrap_or(0) < at_ms
        && at_ms + END_TOLERANCE_MS < params.source.duration_ms;
    if starts_late || ends_early {
        return Err(AppError {
            retryable: true,
            ..error(
                ErrorCode::OutputVerifyFailed,
                "downloaded video does not cover the requested time",
            )
        });
    }

    let seek_us = shown.time_us - info.start_us.unwrap_or(0);
    let size = full_size(video, &source);
    let staged = ctx.workspace_dir().join("staged.png");
    let args = ffmpeg::still(&source, u64::try_from(seek_us).unwrap_or(0), size, &staged);
    let written = run_ffmpeg(ctx, &tools.ffmpeg, args, |_| {})?;
    if !written.status.success() {
        return Err(write_error(&written.log, failure::Stage::Write));
    }
    let checked = run_ffmpeg(ctx, &tools.ffmpeg, ffmpeg::decode_check(&staged), |_| {})?;
    if !checked.status.success() {
        return Err(write_error(&checked.log, failure::Stage::Verify));
    }

    let output = probe(ctx, &staged)?;
    let pictures = list_video_frames(
        &tools.ffprobe,
        &staged,
        ctx.workspace_dir(),
        None,
        ctx.cancel_token(),
    )?;
    let check = |id, is_ok: bool, reason: &str, measured| QcCheck {
        id,
        result: if is_ok {
            QcResult::Pass
        } else {
            QcResult::Fail
        },
        reason: (!is_ok).then(|| reason.to_owned()),
        measured,
    };
    let checks = vec![
        check(QcCheckId::Opens, true, "", None),
        check(QcCheckId::Decode, true, "", None),
        check(
            QcCheckId::FrameCount,
            pictures.len() == 1,
            "expected exactly one picture",
            Some(pictures.len() as f64),
        ),
        check(
            QcCheckId::Geometry,
            output.video.first().is_some_and(|video| video.size == size),
            "unexpected picture size",
            None,
        ),
    ];
    if checks.iter().any(|check| check.result == QcResult::Fail) {
        return Err(AppError {
            retryable: true,
            ..error(
                ErrorCode::OutputVerifyFailed,
                "exported output failed QC verification",
            )
        });
    }

    let inputs: Vec<_> = lease
        .iter()
        .map(|lease| lease.path().to_path_buf())
        .collect();
    let name = replace_extension(&params.output_name, ExportFormat::Png.extension());
    let committed = ctx.commit_output(&staged, &params.output_dir, &name, &inputs)?;
    Ok(ItemOutcome {
        output_name: Some(committed.file_name),
        actual_in_ms: Some(shown_ms),
        actual_out_ms: None,
        qc: Some(QcReceipt { checks }),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;
    use crate::dto::{Crop, Quality};
    use crate::edl::Aspect;
    use crate::media_pipeline::tests::{long_source, offline_tools, run_job};
    use crate::media_pipeline::{quality_format_key, run_quick_export};
    use crate::storage::cache::{CacheKey, CacheKind};
    use crate::storage::now_utc_secs;
    use crate::time::{Fade, Speed};

    const DURATION_MS: u64 = 10_000;

    /// Ten seconds at 10 frames per second. Frame `n` is plain grey of luma `20 + 4 (n mod 50)`.
    fn make_counter(name: &str, shape: &str) -> PathBuf {
        let file = std::env::temp_dir().join(format!("ask2clip_{name}_{}.mp4", std::process::id()));
        let video = format!(
            "color=black:size=64x36:rate=10:duration=10,format=yuv420p,\
             geq=lum='20+4*mod(N,50)':cb=128:cr=128{shape}"
        );
        let status = Command::new(offline_tools().ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &video])
            .args(["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv420p"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(status.success());
        file
    }

    fn frame_number(png: &Path) -> u64 {
        let output = Command::new(offline_tools().ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(png)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let luma = f64::from(output.stdout[0]) * 219.0 / 255.0 + 16.0;
        ((luma - 20.0) / 4.0).round() as u64
    }

    struct Saved {
        frame: u64,
        size: (u32, u32),
        name: String,
        outcome: ItemOutcome,
    }

    fn save(
        name: &str,
        video: &Path,
        format: ExportFormat,
        at_ms: Option<u64>,
        range: Option<(u64, u64)>,
        crop: Option<Crop>,
        check: impl Fn(Result<Saved, AppError>),
    ) {
        let tools = offline_tools();
        let state = run_job(name, |ctx, cache, paths| {
            let mut source = long_source();
            source.duration_ms = DURATION_MS;
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key: quality_format_key(Pick::Encode(Quality::Original)),
                range_ms: Some((0, DURATION_MS)),
            };
            // The cache takes the file away.
            let file = ctx.workspace_dir().join("section.mp4");
            fs::copy(video, &file).unwrap();
            let kind = CacheKind::Sources;
            let extension = Some("mp4".into());
            cache
                .put(kind, key, None, extension, &file, now_utc_secs())
                .unwrap();
            let output_dir = paths.data_dir.join("results");
            fs::create_dir_all(&output_dir).unwrap();
            let params = QuickExportParams {
                source,
                range,
                at_ms,
                cut: Cut::Fast,
                quality: Quality::Original,
                format,
                target_size: None,
                crop,
                speed: Speed::NORMAL,
                fade: Fade::NONE,
                normalize_loudness: false,
                cookie_file: None,
                output_dir,
                output_name: "clip.png".into(),
                tools: tools.clone(),
                paths: paths.clone(),
            };
            check(run_quick_export(ctx, cache, &params).map(|outcome| {
                let name = outcome.output_name.clone().unwrap();
                let file = params.output_dir.join(&name);
                let (workspace, cancel) = (ctx.workspace_dir(), ctx.cancel_token());
                let info = probe_media_info(&tools.ffprobe, &file, workspace, cancel).unwrap();
                Saved {
                    frame: frame_number(&file),
                    size: info.video[0].size,
                    name,
                    outcome,
                }
            }));
            Ok(())
        });
        assert_eq!(state, JobState::Completed, "{name}");
    }

    #[test]
    fn windows_stay_inside_the_video() {
        assert_eq!(window(0, 10_000), (0, 500));
        assert_eq!(window(2_000, 10_000), (1_750, 2_250));
        assert_eq!(window(10_000, 10_000), (9_500, 10_000));
        assert_eq!(window(200, 400), (0, 400));
    }

    #[test]
    fn the_frame_on_screen_becomes_a_picture() {
        let video = make_counter("still", "");
        for (name, at_ms, frame, time_ms) in [
            ("still_exact", 2_000, 20, 2_000),
            ("still_before", 1_999, 19, 1_900),
            ("still_first", 0, 0, 0),
            ("still_end", DURATION_MS, 49, 9_900),
        ] {
            save(
                name,
                &video,
                ExportFormat::Png,
                Some(at_ms),
                None,
                None,
                |result| {
                    let saved = result.unwrap();
                    assert_eq!((saved.frame, saved.size), (frame, (64, 36)), "{at_ms}");
                    assert_eq!(saved.name, "clip.png");
                    assert_eq!(saved.outcome.actual_in_ms, Some(time_ms));
                    assert_eq!(saved.outcome.actual_out_ms, None);
                },
            );
        }
        let _ = fs::remove_file(video);
    }

    #[test]
    fn pictures_have_square_pixels_and_the_crop() {
        let square = Crop {
            aspect: Aspect::Square,
            position: 500,
        };
        for (name, shape, crop, size) in [
            ("still_crop", "", Some(square), (36, 36)),
            ("still_wide", ",setsar=2", None, (128, 36)),
            ("still_wide_crop", ",setsar=2", Some(square), (36, 36)),
        ] {
            let video = make_counter(name, shape);
            save(
                name,
                &video,
                ExportFormat::Png,
                Some(500),
                None,
                crop,
                |result| {
                    let saved = result.unwrap();
                    assert_eq!((saved.frame, saved.size), (5, size), "{name}");
                },
            );
            let _ = fs::remove_file(video);
        }
    }

    #[test]
    fn a_time_belongs_to_pictures_only() {
        let video = make_counter("still_args", "");
        for (name, format, at_ms, range) in [
            (
                "at_video",
                ExportFormat::Video,
                Some(1_000),
                Some((0, 2_000)),
            ),
            ("at_gif", ExportFormat::Gif, Some(1_000), Some((0, 2_000))),
            (
                "png_range",
                ExportFormat::Png,
                Some(1_000),
                Some((0, 2_000)),
            ),
            ("png_no_time", ExportFormat::Png, None, None),
            ("png_late", ExportFormat::Png, Some(DURATION_MS + 1), None),
        ] {
            save(name, &video, format, at_ms, range, None, |result| {
                assert_eq!(result.err().unwrap().code, ErrorCode::RangeInvalid);
            });
        }
        let _ = fs::remove_file(video);
    }
}
