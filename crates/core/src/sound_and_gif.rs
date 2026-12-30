//! A range of a video as sound only, or as a GIF (docs/02 §6.1).

use std::fs;
use std::path::Path;

use crate::dto::{
    AppError, Cut, ErrorCode, ExportFormat, JobState, PreviewTier, QcCheck, QcCheckId, QcReceipt,
    QcResult, Quality, ShortEdge,
};
use crate::engine::ffmpeg::{self, Color, GifSize, SoundCodec, Source};
use crate::engine::ffprobe::MediaInfo;
use crate::engine::ytdlp::Pick;
use crate::engine::{Args, failure};
use crate::geometry::{Ratio, contain};
use crate::jobs::{ItemContext, ItemOutcome, SlotKind};
use crate::media_pipeline::{
    EncodeClock, QuickExportParams, SourceDescriptor, acquire_source_for_cut,
    measure_and_build_loudnorm, probe_media_info, replace_extension, run_encoder, run_ffmpeg,
    verify_stream_coverage,
};
use crate::qc::{ExtendedQcInput, run_extended_qc};
use crate::storage::cache::CacheStore;

/// Chat apps take files of this size without an account upgrade.
pub const GIF_MAX_BYTES: u64 = 10_000_000;
/// The longer edge and the frames per second. The last one stays below the limit even if nothing
/// can be compressed.
const GIF_STEPS: [(u32, u32); 4] = [(480, 15), (400, 12), (320, 10), (240, 10)];
/// AAC and MP3 only hold whole blocks, and MP3 adds one at each end.
const SOUND_LENGTH_TOLERANCE_US: u64 = 100_000;
/// GIF counts in hundredths of a second, and a picture lasts up to a tenth.
const GIF_LENGTH_TOLERANCE_US: u64 = 110_000;

fn error(code: ErrorCode, detail: &str) -> AppError {
    AppError {
        code,
        retryable: false,
        detail_redacted: detail.into(),
    }
}

/// The picture is dropped or gets small, so a small download is enough. The sound is the same in
/// all sizes. A short video is there already, for the preview.
fn pick(source: &SourceDescriptor, format: ExportFormat) -> Pick {
    let is_usable = format != ExportFormat::Gif || source.has_hdr == Some(false);
    if source.preview_tier == PreviewTier::S && !source.login_required && is_usable {
        Pick::Copy(Quality::Original)
    } else {
        Pick::Encode(Quality::MaxShortEdge(ShortEdge::P480))
    }
}

pub(crate) fn run(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &QuickExportParams,
    format: ExportFormat,
) -> Result<ItemOutcome, AppError> {
    let (in_ms, out_ms) = params
        .range
        .ok_or_else(|| error(ErrorCode::RangeInvalid, "this format needs a range"))?;
    let speed = params.speed;
    if format
        .max_length_ms()
        .is_some_and(|max| speed.output_length(out_ms - in_ms) > max)
    {
        return Err(error(
            ErrorCode::RangeInvalid,
            "range is too long for this format",
        ));
    }
    let tools = &params.tools;

    ctx.set_stage(JobState::Fetching)?;
    let download_permit = ctx.acquire_slot(SlotKind::Download)?;
    let (mut file, lease) = acquire_source_for_cut(
        ctx,
        cache,
        &params.source,
        params.range,
        Cut::Precise,
        pick(&params.source, format),
        params.cookie_file.as_deref(),
        tools,
        &params.paths,
    )?;
    drop(download_permit);

    ctx.set_stage(JobState::Processing)?;
    let _encode_permit = ctx.acquire_slot(SlotKind::ExportEncode)?;
    let probe = |ctx: &ItemContext<'_>, file: &Path| {
        probe_media_info(
            &tools.ffprobe,
            file,
            ctx.workspace_dir(),
            ctx.cancel_token(),
        )
    };
    let mut info = probe(ctx, &file)?;
    let covered = verify_stream_coverage(
        &info,
        &tools.ffprobe,
        &file,
        ctx.workspace_dir(),
        ctx.cancel_token(),
        in_ms,
        out_ms,
        params.source.duration_ms,
        params.source.duration_precision,
    )?;
    let out_ms = covered.effective_out_ms;
    let mut checks = Vec::new();
    if covered.eof_adjusted {
        checks.push(QcCheck {
            id: QcCheckId::EofAdjusted,
            result: QcResult::Warn,
            reason: Some("adjusted end to actual stream end within 1s approx tolerance".into()),
            measured: Some(out_ms as f64),
        });
    }
    // FFmpeg cannot seek to an exact time in MPEG-TS.
    if info.is_mpeg_ts {
        let copy = ctx.workspace_dir().join("remuxed.mp4");
        let copied = run_ffmpeg(ctx, &tools.ffmpeg, ffmpeg::copy(&file, &copy), |_| {})?;
        if !copied.status.success() {
            return Err(write_error(&copied.log));
        }
        file = copy;
        info = probe(ctx, &file)?;
    }

    let start_us = i128::from(info.start_us.unwrap_or(0));
    let from_us = u64::try_from(i128::from(in_ms) * 1000 - start_us).unwrap_or(0);
    let length_us = (out_ms - in_ms) * 1000;
    let output_us = speed.output_length(length_us);
    let extension = format.extension();
    let staged = ctx.workspace_dir().join(format!("staged.{extension}"));
    let codec = match format {
        ExportFormat::Video | ExportFormat::Png => {
            return Err(error(ErrorCode::InternalStateError, "not sound or GIF"));
        }
        ExportFormat::M4a => Some(SoundCodec::Aac),
        ExportFormat::Mp3 => Some(SoundCodec::Mp3),
        ExportFormat::Gif => None,
    };
    if let Some(codec) = codec {
        if info.audio.is_empty() {
            return Err(error(
                ErrorCode::AudioUnavailable,
                "source has no audio stream",
            ));
        }
        let norm = (params.normalize_loudness && tools.loudnorm_available)
            .then(|| {
                measure_and_build_loudnorm(
                    &tools.ffmpeg,
                    &file,
                    from_us,
                    length_us,
                    ctx.workspace_dir(),
                    ctx.cancel_token(),
                )
            })
            .flatten();
        let args = ffmpeg::sound(
            &file,
            &info,
            from_us,
            length_us,
            speed,
            codec,
            norm.as_deref(),
            params.fade,
            &staged,
        );
        let check = ffmpeg::sound_decode_check(&staged);
        encode(ctx, &tools.ffmpeg, args, check, output_us)?;
    } else {
        let source = Source::new(&file, &info)
            .map(|source| source.at_speed(&info, speed))
            .filter(|source| source.color != Color::Hdr || tools.hdr_available)
            .ok_or_else(|| {
                error(
                    ErrorCode::HdrConversionUnavailable,
                    "source colors cannot be converted",
                )
            })?;
        encode_gif(ctx, &tools.ffmpeg, &source, from_us, length_us, &staged)?;
    }

    let output = probe(ctx, &staged)?;
    checks.extend(output_checks(&output, codec, output_us));
    if checks.iter().any(|check| check.result == QcResult::Fail) {
        return Err(AppError {
            retryable: true,
            ..error(
                ErrorCode::OutputVerifyFailed,
                "exported output failed QC verification",
            )
        });
    }
    checks.extend(run_extended_qc(&ExtendedQcInput {
        ffmpeg_path: &tools.ffmpeg,
        media_path: &staged,
        workspace_dir: ctx.workspace_dir(),
        cancel: ctx.cancel_token(),
        duration_us: output_us,
        has_audio: codec.is_some(),
        source_has_audio: codec.is_some(),
        missing_qc_filters: &tools.missing_qc_filters,
        check_video_anomalies: codec.is_none(),
    }));

    let inputs: Vec<_> = lease
        .iter()
        .map(|lease| lease.path().to_path_buf())
        .collect();
    let name = replace_extension(&params.output_name, extension);
    let committed = ctx.commit_output(&staged, &params.output_dir, &name, &inputs)?;
    Ok(ItemOutcome {
        output_name: Some(committed.file_name),
        actual_in_ms: Some(in_ms),
        actual_out_ms: Some(out_ms),
        qc: Some(QcReceipt { checks }),
    })
}

fn write_error(log: &str) -> AppError {
    failure::ffmpeg_error(log, failure::Stage::Write, &failure::Private::default())
}

fn encode(
    ctx: &mut ItemContext<'_>,
    program: &Path,
    args: Args,
    check: Args,
    length_us: u64,
) -> Result<(), AppError> {
    let clock = EncodeClock::start();
    let encoded = run_encoder(ctx, program, args, length_us, (0.0, 1.0), &clock)?;
    if !encoded.status.success() {
        return Err(write_error(&encoded.log));
    }
    let checked = run_ffmpeg(ctx, program, check, |_| {})?;
    if !checked.status.success() {
        let private = failure::Private::default();
        let stage = failure::Stage::Verify;
        return Err(failure::ffmpeg_error(&checked.log, stage, &private));
    }
    Ok(())
}

/// Makes the picture smaller until the file is below the limit.
fn encode_gif(
    ctx: &mut ItemContext<'_>,
    program: &Path,
    source: &Source,
    from_us: u64,
    length_us: u64,
    staged: &Path,
) -> Result<(), AppError> {
    let output_us = source
        .retime
        .map_or(length_us, |retime| retime.speed.output_length(length_us));
    let mut step = 0;
    while let Some(size) = gif_size(source.shape, source.short_edge, step) {
        let args = ffmpeg::gif(source, from_us, length_us, size, staged);
        let check = ffmpeg::decode_check(staged);
        encode(ctx, program, args, check, output_us)?;
        let bytes = fs::metadata(staged).map_or(u64::MAX, |file| file.len());
        if bytes <= GIF_MAX_BYTES {
            return Ok(());
        }
        step = next_gif_step(step, bytes);
    }
    Err(error(
        ErrorCode::OutputVerifyFailed,
        "GIF stays above the size limit",
    ))
}

/// `None` after the last step.
fn gif_size(shape: Ratio, short_edge: u32, step: usize) -> Option<GifSize> {
    let &(edge, rate) = GIF_STEPS.get(step)?;
    let (short, long) = (shape.0.min(shape.1), shape.0.max(shape.1));
    let source_edge = u64::from(short_edge) * long / short.max(1);
    let edge = edge.min(u32::try_from(source_edge).unwrap_or(edge)).max(2);
    let picture = contain(shape, (edge, edge))?;
    Some(GifSize {
        width: picture.width,
        height: picture.height,
        rate,
    })
}

/// Skips the steps that would be too large as well, but never the last one.
fn next_gif_step(step: usize, bytes: u64) -> usize {
    let weight = |(edge, rate): (u32, u32)| u64::from(edge * edge * rate);
    let now = weight(GIF_STEPS[step]);
    let last = GIF_STEPS.len() - 1;
    (step + 1..last)
        .find(|&next| {
            let expected = u128::from(bytes) * u128::from(weight(GIF_STEPS[next]));
            expected / u128::from(now) <= u128::from(GIF_MAX_BYTES)
        })
        .unwrap_or(last.max(step + 1))
}

fn output_checks(output: &MediaInfo, codec: Option<SoundCodec>, length_us: u64) -> Vec<QcCheck> {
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
    let streams = (output.video.len(), output.audio.len());
    let (expected, tolerance) = match codec {
        Some(_) => ((0, 1), SOUND_LENGTH_TOLERANCE_US),
        None => ((1, 0), GIF_LENGTH_TOLERANCE_US),
    };
    let length = output
        .duration_us
        .and_then(|length| u64::try_from(length).ok());
    let mut checks = vec![
        check(QcCheckId::Opens, true, "", None),
        check(
            QcCheckId::StreamCount,
            streams == expected,
            "unexpected output stream count",
            Some((streams.0 + streams.1) as f64),
        ),
        check(
            QcCheckId::Duration,
            length.is_some_and(|length| length.abs_diff(length_us) <= tolerance),
            "output length differs from the range",
            length.map(|length| length as f64 / 1e6),
        ),
        check(QcCheckId::Decode, true, "", None),
    ];
    if let Some(codec) = codec {
        let is_same = output
            .audio
            .first()
            .is_some_and(|audio| audio.codec == codec.name());
        checks.push(check(
            QcCheckId::AudioFormat,
            is_same,
            "unexpected audio format",
            None,
        ));
    }
    checks
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::media_pipeline::tests::{long_source, offline_tools, run_job};
    use crate::media_pipeline::{quality_format_key, run_quick_export};
    use crate::storage::cache::{CacheKey, CacheKind};
    use crate::storage::now_utc_secs;
    use crate::time::{Fade, Speed};

    #[test]
    fn gif_sizes_shrink_and_never_grow_beyond_the_source() {
        let size = |shape, edge, step| {
            gif_size(shape, edge, step).map(|size| (size.width, size.height, size.rate))
        };
        assert_eq!(size((16, 9), 1080, 0), Some((480, 270, 15)));
        assert_eq!(size((9, 16), 1080, 2), Some((180, 320, 10)));
        assert_eq!(size((16, 9), 180, 0), Some((320, 180, 15)));
        assert_eq!(size((1, 1), 720, 3), Some((240, 240, 10)));
        assert_eq!(size((1, 1), 720, 4), None);
    }

    #[test]
    fn gif_steps_skip_what_would_be_too_large() {
        assert_eq!(next_gif_step(0, 11_000_000), 1);
        assert_eq!(next_gif_step(0, 25_000_000), 2);
        assert_eq!(next_gif_step(0, 90_000_000), 3);
        assert_eq!(next_gif_step(2, 11_000_000), 3);
        assert_eq!(next_gif_step(3, 11_000_000), 4);
    }

    #[test]
    fn short_videos_reuse_the_preview() {
        let mut source = long_source();
        let small = Pick::Encode(Quality::MaxShortEdge(ShortEdge::P480));
        assert_eq!(pick(&source, ExportFormat::Mp3), small);
        source.preview_tier = PreviewTier::S;
        let whole = Pick::Copy(Quality::Original);
        assert_eq!(pick(&source, ExportFormat::Gif), whole);
        source.has_hdr = None;
        assert_eq!(pick(&source, ExportFormat::Gif), small);
        assert_eq!(pick(&source, ExportFormat::M4a), whole);
        source.login_required = true;
        assert_eq!(pick(&source, ExportFormat::M4a), small);
    }

    struct Exported {
        info: MediaInfo,
        bytes: u64,
        outcome: ItemOutcome,
    }

    /// Exports from `section`, which starts at 0, without a download.
    fn export(
        name: &str,
        section: &Path,
        format: ExportFormat,
        range: Option<(u64, u64)>,
        check: impl Fn(Result<Exported, AppError>),
    ) {
        export_at(
            name,
            section,
            format,
            range,
            Speed::NORMAL,
            Fade::NONE,
            check,
        );
    }

    fn export_at(
        name: &str,
        section: &Path,
        format: ExportFormat,
        range: Option<(u64, u64)>,
        speed: Speed,
        fade: Fade,
        check: impl Fn(Result<Exported, AppError>),
    ) {
        let mut tools = offline_tools();
        tools.loudnorm_available = true;
        let state = run_job(name, |ctx, cache, paths| {
            let source = long_source();
            let key = CacheKey {
                platform: source.platform,
                media_id: source.media_id.clone(),
                format_key: quality_format_key(pick(&source, format)),
                range_ms: Some((0, 10_000)),
            };
            // The cache takes the file away.
            let file = ctx.workspace_dir().join("section.mp4");
            fs::copy(section, &file).unwrap();
            let extension = Some("mp4".into());
            let kind = CacheKind::Sources;
            cache
                .put(kind, key, None, extension, &file, now_utc_secs())
                .unwrap();
            let output_dir = paths.data_dir.join("results");
            fs::create_dir_all(&output_dir).unwrap();
            let params = QuickExportParams {
                source,
                range,
                at_ms: None,
                cut: Cut::Fast,
                quality: Quality::Original,
                format,
                target_size: None,
                crop: None,
                speed,
                fade,
                normalize_loudness: format == ExportFormat::Mp3,
                cookie_file: None,
                output_dir,
                output_name: "clip.mp4".into(),
                tools: tools.clone(),
                paths: paths.clone(),
            };
            check(run_quick_export(ctx, cache, &params).map(|outcome| {
                let name = outcome.output_name.as_ref().unwrap();
                let file = params.output_dir.join(name);
                let (workspace, cancel) = (ctx.workspace_dir(), ctx.cancel_token());
                Exported {
                    info: probe_media_info(&tools.ffprobe, &file, workspace, cancel).unwrap(),
                    bytes: fs::metadata(&file).unwrap().len(),
                    outcome,
                }
            }));
            Ok(())
        });
        assert_eq!(state, JobState::Completed, "{name}");
    }

    /// Ten seconds of noise.
    fn make_section(name: &str, sound: &[&str]) -> PathBuf {
        let file = std::env::temp_dir().join(format!("ask2clip_{name}_{}.mp4", std::process::id()));
        let video = "testsrc2=size=640x360:rate=30:duration=10,noise=alls=40:allf=t";
        let status = std::process::Command::new(offline_tools().ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", video])
            .args(sound)
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "24"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&file)
            .status()
            .unwrap();
        assert!(status.success());
        file
    }

    #[test]
    fn ranges_become_sound_and_gifs() {
        let sound = "sine=frequency=440:sample_rate=48000:duration=10";
        let section = make_section("sound_and_gif", &["-f", "lavfi", "-i", sound]);

        let faded = Some((2_250, 9_250));
        for format in [ExportFormat::M4a, ExportFormat::Mp3] {
            let fade = Fade::MS_1000;
            export_at(
                "faded_sound",
                &section,
                format,
                faded,
                Speed::NORMAL,
                fade,
                |result| {
                    let checks = result.unwrap().outcome.qc.unwrap().checks;
                    let is_failed = |check: &QcCheck| check.result == QcResult::Fail;
                    assert!(!checks.iter().any(is_failed), "{checks:?}");
                },
            );
        }

        for (format, codec) in [(ExportFormat::M4a, "aac"), (ExportFormat::Mp3, "mp3")] {
            export(codec, &section, format, Some((2_250, 9_250)), |result| {
                let Exported { info, outcome, .. } = result.unwrap();
                assert_eq!((info.video.len(), info.audio.len()), (0, 1));
                assert_eq!(info.audio[0].codec, codec);
                let length = info.duration_us.unwrap();
                assert!((length - 7_000_000).abs() <= 100_000, "{length}");
                assert_eq!(outcome.actual_in_ms, Some(2_250));
                let name = outcome.output_name.unwrap();
                assert_eq!(name, format!("clip.{}", format.extension()));
                let checks = outcome.qc.unwrap().checks;
                let is_known =
                    |check: &QcCheck| check.reason.as_deref() != Some("analysis_unavailable");
                assert!(checks.iter().all(is_known), "{checks:?}");
            });
        }

        // Noise of this length is far above the limit in the largest size.
        let range = Some((1_000, 8_500));
        export("gif", &section, ExportFormat::Gif, range, |result| {
            let Exported { info, bytes, .. } = result.unwrap();
            assert_eq!((info.video.len(), info.audio.len()), (1, 0));
            assert_eq!(info.video[0].codec, "gif");
            assert!(bytes <= GIF_MAX_BYTES, "{bytes}");
            assert!(info.video[0].size.0 < 480, "{:?}", info.video[0].size);
            let length = info.duration_us.unwrap();
            assert!((length - 7_500_000).abs() <= 110_000, "{length}");
        });

        for (name, format, range) in [
            ("long_gif", ExportFormat::Gif, Some((1_000, 16_001))),
            ("whole_mp3", ExportFormat::Mp3, None),
        ] {
            export(name, &section, format, range, |result| {
                assert_eq!(result.err().unwrap().code, ErrorCode::RangeInvalid);
            });
        }
        let _ = fs::remove_file(section);
    }

    #[test]
    fn another_speed_changes_the_length_of_sound_and_gifs() {
        let sound = "sine=frequency=440:sample_rate=48000:duration=10";
        let section = make_section("speed_sound", &["-f", "lavfi", "-i", sound]);
        let speed = |pct| Speed::new(pct).unwrap();

        for (name, format, pct, range, length_us) in [
            ("m4a_2x", ExportFormat::M4a, 200, (2_000, 8_000), 3_000_000),
            ("mp3_half", ExportFormat::Mp3, 50, (2_000, 4_000), 4_000_000),
            ("gif_2x", ExportFormat::Gif, 200, (1_000, 3_000), 1_000_000),
            ("gif_half", ExportFormat::Gif, 50, (1_000, 2_000), 2_000_000),
        ] {
            let range = Some(range);
            export_at(
                name,
                &section,
                format,
                range,
                speed(pct),
                Fade::NONE,
                |result| {
                    let Exported { info, outcome, .. } = result.unwrap();
                    let length = info.duration_us.unwrap();
                    assert!((length - length_us).abs() <= 110_000, "{name}: {length}");
                    // The range stays the one in the source.
                    assert_eq!(outcome.actual_in_ms, range.map(|r| r.0), "{name}");
                    assert_eq!(outcome.actual_out_ms, range.map(|r| r.1), "{name}");
                },
            );
        }

        // The limit of a GIF is one of the file: 8 s at half speed are too long.
        let range = Some((1_000, 9_000));
        export_at(
            "gif_slow",
            &section,
            ExportFormat::Gif,
            range,
            speed(50),
            Fade::NONE,
            |result| {
                assert_eq!(result.err().unwrap().code, ErrorCode::RangeInvalid);
            },
        );
        // 16 s at double speed are short enough. The cache holds too little for them, so the
        // export goes on to the download.
        let range = Some((1_000, 17_000));
        export_at(
            "gif_fast",
            &section,
            ExportFormat::Gif,
            range,
            speed(200),
            Fade::NONE,
            |result| {
                assert_ne!(result.err().unwrap().code, ErrorCode::RangeInvalid);
            },
        );
        let _ = fs::remove_file(section);
    }

    #[test]
    fn a_silent_video_has_no_sound_to_export() {
        let section = make_section("silent", &[]);
        let range = Some((1_000, 3_000));
        export("silent", &section, ExportFormat::Mp3, range, |result| {
            assert_eq!(result.err().unwrap().code, ErrorCode::AudioUnavailable);
        });
        let _ = fs::remove_file(section);
    }
}
