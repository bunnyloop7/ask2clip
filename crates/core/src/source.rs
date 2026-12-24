//! Video addresses.

use serde_json::Value;

use crate::dto::{Cue, HeatmapPoint, Platform};

pub const MAX_HEATMAP_POINTS: usize = 200;
const HEATMAP_EOF_TOLERANCE_MS: u64 = 1000;
const ROLLING_CUE_GAP_MS: u64 = 500;

/// The canonical address of a video. No other kind of address reaches an external tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceUrl {
    platform: Platform,
    url: String,
}

impl SourceUrl {
    pub fn new(platform: Platform, media_id: &str, url: &str) -> Option<Self> {
        is_canonical_url(platform, media_id, url).then(|| Self {
            platform,
            url: url.to_owned(),
        })
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn as_str(&self) -> &str {
        &self.url
    }
}

/// Whether `url` is exactly the canonical address of `media_id` (docs/02 §3.5).
pub fn is_canonical_url(platform: Platform, media_id: &str, url: &str) -> bool {
    match platform {
        Platform::Youtube => {
            media_id.len() == 11
                && media_id.bytes().all(|b| is_word(b) || b == b'-')
                && url.strip_prefix("https://www.youtube.com/watch?v=") == Some(media_id)
        }
        Platform::Tiktok => {
            is_number(media_id)
                && url
                    .strip_prefix("https://www.tiktok.com/@")
                    .and_then(|rest| rest.split_once("/video/"))
                    .is_some_and(|(user, id)| {
                        id == media_id
                            && !user.is_empty()
                            && user.bytes().all(|b| is_word(b) || b == b'.' || b == b'-')
                    })
        }
        Platform::X => {
            url.strip_prefix("https://x.com/i/status/")
                .is_some_and(|rest| match media_id.split_once('_') {
                    None => is_number(media_id) && rest == media_id,
                    Some((post, index)) => {
                        is_number(post)
                            && is_number(index)
                            && index != "1"
                            && rest.split_once("/video/") == Some((post, index))
                    }
                })
        }
        Platform::Threads => false,
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_number(text: &str) -> bool {
    !text.starts_with('0') && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

pub fn parse_heatmap(raw: &Value, duration_ms: u64) -> Option<Vec<HeatmapPoint>> {
    if duration_ms == 0 {
        return None;
    }
    let items = raw.as_array()?;
    if items.is_empty() {
        return None;
    }

    let max_allowed_end = duration_ms.saturating_add(HEATMAP_EOF_TOLERANCE_MS);
    let mut valid = Vec::with_capacity(items.len().min(MAX_HEATMAP_POINTS));

    for item in items {
        let Some(start_s) = item.get("start_time").and_then(Value::as_f64) else {
            continue;
        };
        let Some(end_s) = item.get("end_time").and_then(Value::as_f64) else {
            continue;
        };
        let Some(value) = item.get("value").and_then(Value::as_f64) else {
            continue;
        };
        if !start_s.is_finite()
            || !end_s.is_finite()
            || !value.is_finite()
            || start_s < 0.0
            || end_s <= start_s
            || !(0.0..=1.0).contains(&value)
        {
            continue;
        }
        let start_ms_f = start_s * 1000.0;
        let end_ms_f = end_s * 1000.0;
        if !start_ms_f.is_finite() || !end_ms_f.is_finite() || end_ms_f > max_allowed_end as f64 {
            continue;
        }
        let start_ms = start_ms_f.round() as u64;
        let raw_end_ms = end_ms_f.round() as u64;
        if start_ms >= duration_ms || raw_end_ms > max_allowed_end {
            continue;
        }
        let end_ms = raw_end_ms.min(duration_ms);
        if end_ms <= start_ms {
            continue;
        }
        let value_milli = (value * 1000.0).round().clamp(0.0, 1000.0) as u16;
        valid.push(HeatmapPoint {
            start_ms,
            end_ms,
            value_milli,
        });
    }

    if valid.is_empty() {
        return None;
    }

    valid.sort_by_key(|point| (point.start_ms, point.end_ms));

    if valid.len() <= MAX_HEATMAP_POINTS {
        return Some(valid);
    }

    let total = valid.len();
    let mut downsampled = Vec::with_capacity(MAX_HEATMAP_POINTS);
    for bucket in 0..MAX_HEATMAP_POINTS {
        let from = bucket * total / MAX_HEATMAP_POINTS;
        let to = (bucket + 1) * total / MAX_HEATMAP_POINTS;
        let slice = &valid[from..to];
        if slice.is_empty() {
            continue;
        }
        let start_ms = slice[0].start_ms;
        let end_ms = slice.iter().map(|p| p.end_ms).max().unwrap_or(start_ms);
        if end_ms <= start_ms {
            continue;
        }
        let value_milli = slice.iter().map(|p| p.value_milli).max().unwrap_or(0);
        downsampled.push(HeatmapPoint {
            start_ms,
            end_ms,
            value_milli,
        });
    }

    (!downsampled.is_empty()).then_some(downsampled)
}

pub fn deduplicate_rolling_cues(cues: &[Cue]) -> Vec<Cue> {
    let mut out: Vec<Cue> = Vec::with_capacity(cues.len());
    let mut last_lines: Vec<String> = Vec::new();

    for cue in cues {
        if cue.end_ms <= cue.start_ms {
            continue;
        }
        let raw_lines = normalize_lines(&cue.text);
        if raw_lines.is_empty() {
            continue;
        }
        let full_text = raw_lines.join(" ");

        if let Some(prev) = out.last_mut()
            && cue.start_ms <= prev.end_ms.saturating_add(ROLLING_CUE_GAP_MS)
        {
            if full_text == prev.text {
                prev.end_ms = prev.end_ms.max(cue.end_ms);
                last_lines = raw_lines;
                continue;
            }

            let overlap = line_suffix_prefix_overlap(&last_lines, &raw_lines);
            let novel_lines = &raw_lines[overlap..];
            if novel_lines.is_empty() {
                prev.end_ms = prev.end_ms.max(cue.end_ms);
                last_lines = raw_lines;
                continue;
            }

            let mut novel_text = novel_lines.join(" ");
            if overlap == 0
                && let Some(rest) = strip_rolling_prefix(&novel_text, &prev.text)
            {
                if rest.is_empty() {
                    prev.end_ms = prev.end_ms.max(cue.end_ms);
                    last_lines = raw_lines;
                    continue;
                }
                novel_text = rest.to_owned();
            }

            out.push(Cue {
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                text: novel_text,
            });
            last_lines = raw_lines;
            continue;
        }

        out.push(Cue {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            text: full_text,
        });
        last_lines = raw_lines;
    }

    out
}

fn normalize_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        let collapsed = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            continue;
        }
        if lines.last().is_some_and(|prev| prev == &collapsed) {
            continue;
        }
        lines.push(collapsed);
    }
    lines
}

fn line_suffix_prefix_overlap(prev: &[String], next: &[String]) -> usize {
    let max_k = prev.len().min(next.len());
    for k in (1..=max_k).rev() {
        if prev[prev.len() - k..] == next[..k] {
            return k;
        }
    }
    0
}

fn strip_rolling_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return None;
    }
    let rest = text.strip_prefix(prefix)?;
    if rest.is_empty() {
        return Some("");
    }
    let first = rest.chars().next()?;
    let last_prefix = prefix.chars().last()?;
    if first.is_whitespace()
        || !first.is_ascii_alphanumeric()
        || !last_prefix.is_ascii_alphanumeric()
    {
        return Some(rest.trim_start());
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parse_heatmap_validates_bounds_and_clamps_approx_eof() {
        let raw = json!([
            { "start_time": 0.0, "end_time": 10.0, "value": 0.25 },
            { "start_time": 10.0, "end_time": 20.4, "value": 1.0 },
            { "start_time": -1.0, "end_time": 5.0, "value": 0.5 },
            { "start_time": 15.0, "end_time": 12.0, "value": 0.5 },
            { "start_time": 0.0, "end_time": 5.0, "value": 1.5 },
            { "start_time": 18.0, "end_time": 25.0, "value": 0.8 },
            { "start_time": "bad", "end_time": 5.0, "value": 0.2 }
        ]);
        let parsed = parse_heatmap(&raw, 20_000).expect("valid heatmap");
        assert_eq!(
            parsed,
            vec![
                HeatmapPoint {
                    start_ms: 0,
                    end_ms: 10_000,
                    value_milli: 250,
                },
                HeatmapPoint {
                    start_ms: 10_000,
                    end_ms: 20_000,
                    value_milli: 1000,
                },
            ]
        );
    }

    #[test]
    fn parse_heatmap_returns_none_when_absent_or_all_invalid() {
        assert_eq!(parse_heatmap(&json!(null), 60_000), None);
        assert_eq!(parse_heatmap(&json!([]), 60_000), None);
        assert_eq!(
            parse_heatmap(
                &json!([{"start_time": 0.0, "end_time": 1.0, "value": 0.5}]),
                0
            ),
            None
        );
        assert_eq!(
            parse_heatmap(
                &json!([{"start_time": 0.0, "end_time": 1e20, "value": 0.5}]),
                60_000
            ),
            None
        );
    }

    #[test]
    fn parse_heatmap_downsamples_above_limit_preserving_peak() {
        let entries: Vec<_> = (0..400)
            .map(|i| {
                let value = if i == 123 { 1.0 } else { 0.1 };
                json!({
                    "start_time": f64::from(i),
                    "end_time": f64::from(i + 1),
                    "value": value
                })
            })
            .collect();
        let parsed = parse_heatmap(&Value::Array(entries), 400_000).expect("downsampled");
        assert_eq!(parsed.len(), MAX_HEATMAP_POINTS);
        assert_eq!(parsed.iter().map(|p| p.value_milli).max(), Some(1000));
        assert!(
            parsed
                .iter()
                .all(|p| p.start_ms < p.end_ms && p.end_ms <= 400_000)
        );
    }

    #[test]
    fn deduplicate_rolling_cues_merges_two_line_and_prefix_rollups() {
        let input = vec![
            Cue {
                start_ms: 0,
                end_ms: 2000,
                text: "Welcome to the talk".into(),
            },
            Cue {
                start_ms: 2000,
                end_ms: 2010,
                text: "Welcome to the talk\n".into(),
            },
            Cue {
                start_ms: 2010,
                end_ms: 4000,
                text: "Welcome to the talk\ntoday we discuss batteries".into(),
            },
            Cue {
                start_ms: 4000,
                end_ms: 6000,
                text: "today we discuss batteries\nand recycling rates".into(),
            },
            Cue {
                start_ms: 15_000,
                end_ms: 17_000,
                text: "and recycling rates".into(),
            },
        ];

        assert_eq!(
            deduplicate_rolling_cues(&input),
            vec![
                Cue {
                    start_ms: 0,
                    end_ms: 2010,
                    text: "Welcome to the talk".into(),
                },
                Cue {
                    start_ms: 2010,
                    end_ms: 4000,
                    text: "today we discuss batteries".into(),
                },
                Cue {
                    start_ms: 4000,
                    end_ms: 6000,
                    text: "and recycling rates".into(),
                },
                Cue {
                    start_ms: 15_000,
                    end_ms: 17_000,
                    text: "and recycling rates".into(),
                },
            ]
        );
    }

    #[test]
    fn deduplicate_rolling_cues_handles_cjk_prefix_extension_without_breaking_words() {
        let input = vec![
            Cue {
                start_ms: 0,
                end_ms: 1500,
                text: "오늘은 배터리".into(),
            },
            Cue {
                start_ms: 1500,
                end_ms: 3000,
                text: "오늘은 배터리 재활용률을 봅니다".into(),
            },
            Cue {
                start_ms: 3000,
                end_ms: 4000,
                text: "car".into(),
            },
            Cue {
                start_ms: 4000,
                end_ms: 5000,
                text: "carpet".into(),
            },
        ];

        assert_eq!(
            deduplicate_rolling_cues(&input),
            vec![
                Cue {
                    start_ms: 0,
                    end_ms: 1500,
                    text: "오늘은 배터리".into(),
                },
                Cue {
                    start_ms: 1500,
                    end_ms: 3000,
                    text: "재활용률을 봅니다".into(),
                },
                Cue {
                    start_ms: 3000,
                    end_ms: 4000,
                    text: "car".into(),
                },
                Cue {
                    start_ms: 4000,
                    end_ms: 5000,
                    text: "carpet".into(),
                },
            ]
        );
    }
}
