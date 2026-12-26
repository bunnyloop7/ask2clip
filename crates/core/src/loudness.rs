use std::path::Path;

use serde_json::Value;

use crate::engine::{Args, from_us};

pub const TARGET_LUFS: f64 = -14.0;
pub const TARGET_TP_DB: f64 = -1.5;
pub const TARGET_LRA: f64 = 11.0;
pub const MAX_GAIN_DB: f64 = 24.0;
pub const MIN_MEASURABLE_LUFS: f64 = -50.0;
const LIMITER_CEILING_DB: f64 = -2.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessStats {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub target_offset: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoudnessMode {
    Linear,
    Limited,
}

pub fn measure_filter() -> String {
    format!("loudnorm=I={TARGET_LUFS}:TP={TARGET_TP_DB}:LRA={TARGET_LRA}:print_format=json")
}

pub fn measure_args(source: &Path, seek_us: u64, duration_us: u64) -> Args {
    Args::new(["-nostdin", "-hide_banner", "-v", "info"])
        .option("-ss", from_us(seek_us))
        .option("-i", source)
        .option("-t", from_us(duration_us))
        .with(["-vn", "-sn", "-dn"])
        .option("-af", measure_filter())
        .with(["-f", "null", "-"])
}

pub fn select_mode(stats: Option<&LoudnessStats>) -> Option<LoudnessMode> {
    let s = stats?;
    if !s.input_i.is_finite() || s.input_i < MIN_MEASURABLE_LUFS {
        return None;
    }
    let gain_db = TARGET_LUFS - s.input_i;
    if gain_db.abs() <= MAX_GAIN_DB && s.input_tp + gain_db <= TARGET_TP_DB {
        Some(LoudnessMode::Linear)
    } else {
        Some(LoudnessMode::Limited)
    }
}

pub fn build_filter(stats: Option<&LoudnessStats>) -> Option<String> {
    let s = stats?;
    let mode = select_mode(Some(s))?;
    let gain_db = TARGET_LUFS - s.input_i;
    match mode {
        LoudnessMode::Linear => {
            let lra = TARGET_LRA.max((s.input_lra * 10.0).ceil() / 10.0);
            Some(format!(
                "loudnorm=I={TARGET_LUFS}:TP={TARGET_TP_DB}:LRA={lra:.2}\
                 :measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}\
                 :measured_thresh={:.2}:offset={:.2}:linear=true",
                s.input_i, s.input_tp, s.input_lra, s.input_thresh, s.target_offset
            ))
        }
        LoudnessMode::Limited => {
            let gain = gain_db.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
            let ceiling = 10_f64.powf(LIMITER_CEILING_DB / 20.0);
            Some(format!(
                "volume={gain:.2}dB,alimiter=limit={ceiling:.4}:attack=5:release=50:level=false:latency=true"
            ))
        }
    }
}

pub fn parse_stats(log: &str) -> Option<LoudnessStats> {
    let close = log.rfind('}')?;
    let open = log[..close].rfind('{')?;
    let parsed: Value = serde_json::from_str(&log[open..=close]).ok()?;
    let read_num = |key: &str| -> Option<f64> {
        let raw = parsed.get(key)?;
        let val = match raw {
            Value::Number(n) => n.as_f64()?,
            Value::String(s) => s.trim().parse::<f64>().ok()?,
            _ => return None,
        };
        val.is_finite().then_some(val)
    };
    Some(LoudnessStats {
        input_i: read_num("input_i")?,
        input_tp: read_num("input_tp")?,
        input_lra: read_num("input_lra")?,
        input_thresh: read_num("input_thresh")?,
        target_offset: read_num("target_offset")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_json_and_rejects_silent_inf() {
        let stderr = r#"[Parsed_loudnorm_0 @ 0x1] {
            "input_i" : "-23.50",
            "input_tp" : "-5.20",
            "input_lra" : "6.40",
            "input_thresh" : "-34.10",
            "target_offset" : "0.25"
        }"#;
        let stats = parse_stats(stderr).unwrap();
        assert!((stats.input_i - (-23.5)).abs() < 1e-6);
        assert_eq!(select_mode(Some(&stats)), Some(LoudnessMode::Limited));
        let filter = build_filter(Some(&stats)).unwrap();
        assert!(filter.starts_with("volume=9.50dB,alimiter="));
        assert!(filter.contains("latency=true"));

        let quiet_linear = LoudnessStats {
            input_i: -18.0,
            input_tp: -8.0,
            input_lra: 12.4,
            input_thresh: -28.0,
            target_offset: 0.1,
        };
        assert_eq!(select_mode(Some(&quiet_linear)), Some(LoudnessMode::Linear));
        let linear = build_filter(Some(&quiet_linear)).unwrap();
        assert!(linear.contains("linear=true"));
        assert!(linear.contains("LRA=12.40"));

        let near_silent = LoudnessStats {
            input_i: -60.0,
            input_tp: -52.0,
            input_lra: 1.0,
            input_thresh: -70.0,
            target_offset: 0.0,
        };
        assert_eq!(select_mode(Some(&near_silent)), None);
        assert!(build_filter(Some(&near_silent)).is_none());

        let very_quiet_capped = LoudnessStats {
            input_i: -45.0,
            input_tp: -40.0,
            input_lra: 2.0,
            input_thresh: -55.0,
            target_offset: 0.0,
        };
        assert_eq!(
            select_mode(Some(&very_quiet_capped)),
            Some(LoudnessMode::Limited)
        );
        let capped = build_filter(Some(&very_quiet_capped)).unwrap();
        assert!(capped.starts_with("volume=24.00dB,alimiter="));

        let silent = r#"{ "input_i": "-inf", "input_tp": "-inf", "input_lra": "0.00", "input_thresh": "-inf", "target_offset": "inf" }"#;
        assert!(parse_stats(silent).is_none());
        assert_eq!(select_mode(None), None);
        assert!(build_filter(None).is_none());
    }
}
