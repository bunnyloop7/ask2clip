use std::path::Path;
use std::time::Duration;

use crate::dto::{QcCheck, QcCheckId, QcResult};
use crate::engine::{Args, from_us};
use crate::process::{CancelToken, Running};

const ANALYSIS_WIDTH: u32 = 96;
const ANALYSIS_TIMEOUT: Duration = Duration::from_secs(30);
const BOUNDARY_WINDOW_US: u64 = 80_000;
const BOUNDARY_RMS_WARN_DBFS: f64 = -22.0;
const BLACK_MIN_WARN_SECS: f64 = 0.5;
const FREEZE_MIN_SECS: f64 = 3.0;
const DEAD_TAIL_MIN_SECS: f64 = 3.0;
const SILENT_COVERAGE_RATIO: f64 = 0.98;
const STREAM_START_TOLERANCE_US: i64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SignalAnalysis {
    pub black: Vec<Span>,
    pub freeze: Vec<Span>,
    pub silence: Vec<Span>,
}

#[derive(Debug, Clone)]
pub struct ExtendedQcInput<'a> {
    pub ffmpeg_path: &'a Path,
    pub media_path: &'a Path,
    pub workspace_dir: &'a Path,
    pub cancel: &'a CancelToken,
    pub duration_us: u64,
    pub has_audio: bool,
    pub source_has_audio: bool,
    pub missing_qc_filters: &'a [String],
    pub check_video_anomalies: bool,
}

pub fn parse_signal_log(log: &str, duration_s: f64) -> SignalAnalysis {
    let mut black = Vec::new();
    let mut freeze = Vec::new();
    let mut silence = Vec::new();

    let mut open_freeze: Option<f64> = None;
    let mut open_silence: Option<f64> = None;

    for line in log.lines() {
        if let (Some(start), Some(end)) = (
            extract_key_f64(line, "black_start:"),
            extract_key_f64(line, "black_end:"),
        ) && end > start
        {
            black.push(Span {
                start_s: start.max(0.0),
                end_s: end.min(duration_s.max(end)),
            });
        }

        if let Some(start) = extract_key_f64(line, "freeze_start:") {
            open_freeze = Some(start.max(0.0));
        }
        if let Some(end) = extract_key_f64(line, "freeze_end:") {
            let start = open_freeze.take().unwrap_or_else(|| {
                extract_key_f64(line, "freeze_duration:").map_or(0.0, |dur| (end - dur).max(0.0))
            });
            if end > start {
                freeze.push(Span {
                    start_s: start,
                    end_s: end,
                });
            }
        }

        if let Some(start) = extract_key_f64(line, "silence_start:") {
            open_silence = Some(start.max(0.0));
        }
        if let Some(end) = extract_key_f64(line, "silence_end:") {
            let start = open_silence.take().unwrap_or_else(|| {
                extract_key_f64(line, "silence_duration:").map_or(0.0, |dur| (end - dur).max(0.0))
            });
            let clamped_start = start.max(0.0);
            let clamped_end = end.min(duration_s.max(clamped_start));
            if clamped_end > clamped_start {
                silence.push(Span {
                    start_s: clamped_start,
                    end_s: clamped_end,
                });
            }
        }
    }

    if let Some(start) = open_freeze
        && duration_s > start
    {
        freeze.push(Span {
            start_s: start,
            end_s: duration_s,
        });
    }
    if let Some(start) = open_silence
        && duration_s > start
    {
        silence.push(Span {
            start_s: start,
            end_s: duration_s,
        });
    }

    SignalAnalysis {
        black,
        freeze,
        silence,
    }
}

pub fn parse_astats_rms_dbfs(log: &str) -> Option<f64> {
    let mut best: Option<f64> = None;
    for line in log.lines() {
        let trimmed = line.trim();
        let val_str = trimmed
            .split_once("RMS level dB:")
            .map(|(_, rest)| rest.trim())
            .or_else(|| {
                trimmed
                    .split_once("lavfi.astats.Overall.RMS_level=")
                    .map(|(_, rest)| rest.trim())
            });
        let Some(raw) = val_str else {
            continue;
        };
        let token = raw.split_whitespace().next().unwrap_or("");
        if token.eq_ignore_ascii_case("-inf") || token.eq_ignore_ascii_case("inf") {
            best = Some(best.map_or(-120.0, |prev| prev.max(-120.0)));
            continue;
        }
        if let Ok(v) = token.parse::<f64>()
            && v.is_finite()
        {
            best = Some(best.map_or(v, |prev| prev.max(v)));
        }
    }
    best
}

pub fn evaluate_stream_start(video_start_us: Option<i64>, audio_start_us: Option<i64>) -> QcCheck {
    let v_ok = video_start_us.is_none_or(|us| us.abs() <= STREAM_START_TOLERANCE_US);
    let a_ok = audio_start_us.is_none_or(|us| us.abs() <= STREAM_START_TOLERANCE_US);
    let worst_ms = [video_start_us, audio_start_us]
        .into_iter()
        .flatten()
        .map(|us| us.abs() as f64 / 1000.0)
        .fold(0.0_f64, f64::max);
    QcCheck {
        id: QcCheckId::StreamStart,
        result: if v_ok && a_ok {
            QcResult::Pass
        } else {
            QcResult::Warn
        },
        reason: (!(v_ok && a_ok)).then(|| "output stream start differs from 0s".into()),
        measured: Some(worst_ms),
    }
}

pub fn evaluate_fps(actual_rate: (u32, u32), expected_num: u32, expected_den: u32) -> QcCheck {
    if actual_rate.1 == 0 || expected_den == 0 {
        return QcCheck {
            id: QcCheckId::Fps,
            result: QcResult::Skipped,
            reason: Some("frame rate unavailable".into()),
            measured: None,
        };
    }
    let actual = f64::from(actual_rate.0) / f64::from(actual_rate.1);
    let expected = f64::from(expected_num) / f64::from(expected_den);
    let ok = (actual - expected).abs() <= 0.05;
    QcCheck {
        id: QcCheckId::Fps,
        result: if ok { QcResult::Pass } else { QcResult::Fail },
        reason: (!ok).then(|| format!("expected {expected:.3} fps, got {actual:.3} fps")),
        measured: Some((actual * 1000.0).round() / 1000.0),
    }
}

pub fn run_extended_qc(input: &ExtendedQcInput<'_>) -> Vec<QcCheck> {
    let mut checks = Vec::new();
    let duration_s = input.duration_us as f64 / 1_000_000.0;
    let has_filter = |name: &str| !input.missing_qc_filters.iter().any(|m| m == name);

    let want_black = input.check_video_anomalies && has_filter("blackdetect");
    let want_freeze = input.check_video_anomalies && has_filter("freezedetect");
    let want_silence = input.has_audio && has_filter("silencedetect");

    if input.check_video_anomalies && !want_black && !want_freeze {
        checks.push(QcCheck {
            id: QcCheckId::BlackOrFreeze,
            result: QcResult::Skipped,
            reason: Some("filter_missing".into()),
            measured: None,
        });
    }

    if want_black || want_freeze || want_silence {
        let mut graph = Vec::new();
        let mut maps: Vec<&str> = Vec::new();
        if want_black || want_freeze {
            let mut v_filters = vec![format!("scale={ANALYSIS_WIDTH}:-2:flags=area")];
            if want_black {
                v_filters.push("blackdetect=d=0.1:pix_th=0.10".into());
            }
            if want_freeze {
                v_filters.push(format!("freezedetect=n=-50dB:d={FREEZE_MIN_SECS}"));
            }
            graph.push(format!("[0:v:0]{}[v]", v_filters.join(",")));
            maps.extend(["-map", "[v]"]);
        }
        if want_silence {
            graph.push("[0:a:0]silencedetect=n=-50dB:d=0.1[a]".into());
            maps.extend(["-map", "[a]"]);
        }
        let args = Args::new([
            "-nostdin",
            "-hide_banner",
            "-nostats",
            "-v",
            "info",
            "-skip_loop_filter",
            "all",
            "-flags2",
            "fast",
        ])
        .option("-i", input.media_path)
        .option("-filter_complex", graph.join(";"))
        .with_slice(&maps)
        .with(["-f", "null", "-"]);

        let analysis = Running::start(input.ffmpeg_path, args, input.workspace_dir)
            .and_then(|r| r.wait_for_output(input.cancel, Some(ANALYSIS_TIMEOUT)))
            .ok()
            .filter(|fin| fin.status.success())
            .map(|fin| parse_signal_log(&fin.log, duration_s));

        if let Some(a) = analysis {
            if want_black || want_freeze {
                let longest_black = a
                    .black
                    .iter()
                    .map(|s| s.end_s - s.start_s)
                    .fold(0.0_f64, f64::max);
                let longest_freeze = a
                    .freeze
                    .iter()
                    .map(|s| s.end_s - s.start_s)
                    .fold(0.0_f64, f64::max);
                let warn =
                    longest_black >= BLACK_MIN_WARN_SECS || longest_freeze >= FREEZE_MIN_SECS;
                checks.push(QcCheck {
                    id: QcCheckId::BlackOrFreeze,
                    result: if warn { QcResult::Warn } else { QcResult::Pass },
                    reason: warn.then(|| {
                        format!("black={longest_black:.2}s freeze={longest_freeze:.2}s detected")
                    }),
                    measured: Some(longest_black.max(longest_freeze)),
                });
            }

            if want_silence || want_black {
                let tail_silence = trailing_span_secs(&a.silence, duration_s);
                let tail_black = trailing_span_secs(&a.black, duration_s);
                let tail_dead = tail_silence.max(tail_black);
                let dead_warn = tail_dead >= DEAD_TAIL_MIN_SECS;
                checks.push(QcCheck {
                    id: QcCheckId::DeadTail,
                    result: if dead_warn {
                        QcResult::Warn
                    } else {
                        QcResult::Pass
                    },
                    reason: dead_warn.then(|| format!("trailing silence/black {tail_dead:.2}s")),
                    measured: Some(tail_dead),
                });
            }

            if want_silence && input.source_has_audio && duration_s > 0.2 {
                let total_silence: f64 = a
                    .silence
                    .iter()
                    .map(|s| (s.end_s - s.start_s).max(0.0))
                    .sum();
                let ratio = (total_silence / duration_s).min(1.0);
                let silent_warn = ratio >= SILENT_COVERAGE_RATIO;
                checks.push(QcCheck {
                    id: QcCheckId::SilentOutput,
                    result: if silent_warn {
                        QcResult::Warn
                    } else {
                        QcResult::Pass
                    },
                    reason: silent_warn.then(|| "output audio appears completely silent".into()),
                    measured: Some(ratio),
                });
            }
        } else {
            if want_black || want_freeze {
                checks.push(QcCheck {
                    id: QcCheckId::BlackOrFreeze,
                    result: QcResult::Skipped,
                    reason: Some("analysis_unavailable".into()),
                    measured: None,
                });
            }
            if want_silence {
                checks.push(QcCheck {
                    id: QcCheckId::DeadTail,
                    result: QcResult::Skipped,
                    reason: Some("analysis_unavailable".into()),
                    measured: None,
                });
            }
        }
    }

    if !input.has_audio {
        checks.push(QcCheck {
            id: QcCheckId::BoundaryRms,
            result: QcResult::Skipped,
            reason: Some("no_audio_stream".into()),
            measured: None,
        });
        if !input.check_video_anomalies {
            checks.push(QcCheck {
                id: QcCheckId::DeadTail,
                result: QcResult::Skipped,
                reason: Some("no_audio_stream".into()),
                measured: None,
            });
        }
        checks.push(QcCheck {
            id: QcCheckId::SilentOutput,
            result: QcResult::Skipped,
            reason: Some("no_audio_stream".into()),
            measured: None,
        });
    } else if !has_filter("astats") {
        checks.push(QcCheck {
            id: QcCheckId::BoundaryRms,
            result: QcResult::Skipped,
            reason: Some("filter_missing".into()),
            measured: None,
        });
    } else {
        let head_rms = measure_edge_rms(
            input.ffmpeg_path,
            input.media_path,
            input.workspace_dir,
            0,
            BOUNDARY_WINDOW_US.min(input.duration_us),
            input.cancel,
        );
        let tail_start = input.duration_us.saturating_sub(BOUNDARY_WINDOW_US);
        let tail_rms = if tail_start > 0 {
            measure_edge_rms(
                input.ffmpeg_path,
                input.media_path,
                input.workspace_dir,
                tail_start,
                BOUNDARY_WINDOW_US.min(input.duration_us),
                input.cancel,
            )
        } else {
            head_rms
        };
        let peak_edge = match (head_rms, tail_rms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        match peak_edge {
            Some(rms) => {
                let warn = rms > BOUNDARY_RMS_WARN_DBFS;
                checks.push(QcCheck {
                    id: QcCheckId::BoundaryRms,
                    result: if warn { QcResult::Warn } else { QcResult::Pass },
                    reason: warn.then(|| format!("cut edge RMS {rms:.1} dBFS exceeds -22 dBFS")),
                    measured: Some((rms * 10.0).round() / 10.0),
                });
            }
            None => checks.push(QcCheck {
                id: QcCheckId::BoundaryRms,
                result: QcResult::Skipped,
                reason: Some("analysis_unavailable".into()),
                measured: None,
            }),
        }
    }

    checks
}

fn measure_edge_rms(
    ffmpeg_path: &Path,
    media_path: &Path,
    workspace_dir: &Path,
    start_us: u64,
    len_us: u64,
    cancel: &CancelToken,
) -> Option<f64> {
    if len_us == 0 {
        return None;
    }
    let args = Args::new(["-nostdin", "-hide_banner", "-nostats", "-v", "info"])
        .option("-ss", from_us(start_us))
        .option("-i", media_path)
        .option("-t", from_us(len_us))
        .with([
            "-vn",
            "-sn",
            "-dn",
            "-af",
            "astats=metadata=0:reset=0",
            "-f",
            "null",
            "-",
        ]);
    let fin = Running::start(ffmpeg_path, args, workspace_dir)
        .ok()?
        .wait_for_output(cancel, Some(ANALYSIS_TIMEOUT))
        .ok()?;
    if !fin.status.success() {
        return None;
    }
    parse_astats_rms_dbfs(&fin.log)
}

fn trailing_span_secs(spans: &[Span], duration_s: f64) -> f64 {
    spans
        .iter()
        .filter(|s| s.end_s >= duration_s - 0.15)
        .map(|s| (s.end_s - s.start_s).max(0.0))
        .fold(0.0_f64, f64::max)
}

fn extract_key_f64(line: &str, key: &str) -> Option<f64> {
    let (_, rest) = line.split_once(key)?;
    let token = rest
        .trim_start()
        .split(|c: char| c.is_whitespace() || c == '|' || c == ',')
        .next()?;
    let val = token.parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_black_freeze_silence_and_astats_logs() {
        let log = "\
[blackdetect @ 000001] black_start:0 black_end:1.25 black_duration:1.25\n\
[freezedetect @ 000002] lavfi.freezedetect.freeze_start: 4.0\n\
[freezedetect @ 000002] lavfi.freezedetect.freeze_duration: 3.5\n\
[freezedetect @ 000002] lavfi.freezedetect.freeze_end: 7.5\n\
[silencedetect @ 000003] silence_start: 7.0\n\
[silencedetect @ 000003] silence_end: 10.0 | silence_duration: 3.0\n";
        let parsed = parse_signal_log(log, 10.0);
        assert_eq!(parsed.black.len(), 1);
        assert!((parsed.black[0].end_s - 1.25).abs() < 1e-6);
        assert_eq!(parsed.freeze.len(), 1);
        assert!((parsed.freeze[0].end_s - parsed.freeze[0].start_s - 3.5).abs() < 1e-6);
        assert_eq!(parsed.silence.len(), 1);
        assert!((trailing_span_secs(&parsed.silence, 10.0) - 3.0).abs() < 1e-6);

        let astats =
            "[Parsed_astats_0 @ 0x1] Overall\n[Parsed_astats_0 @ 0x1] RMS level dB: -15.42\n";
        assert!((parse_astats_rms_dbfs(astats).unwrap() - (-15.42)).abs() < 1e-6);
    }

    #[test]
    fn evaluates_stream_start_and_fps_checks() {
        assert_eq!(
            evaluate_stream_start(Some(0), Some(500)).result,
            QcResult::Pass
        );
        assert_eq!(
            evaluate_stream_start(Some(35_000), Some(0)).result,
            QcResult::Warn
        );
        assert_eq!(
            evaluate_fps((30000, 1001), 30000, 1001).result,
            QcResult::Pass
        );
        assert_eq!(evaluate_fps((25, 1), 30, 1).result, QcResult::Fail);
    }
}
