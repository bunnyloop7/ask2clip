use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::dto::{
    AppError, Candidate, CandidateDetail, Chapter, Cue, CueWord, ErrorCode, EvidenceKind, Hit,
    SubtitleKind, SubtitleTrack,
};
use crate::source::{deduplicate_rolling_cues, is_youtube_id};

const MAX_SEARCH_CANDIDATES: usize = 10;
const SEARCH_WINDOW_MS: u64 = 45_000;
const MAX_WORD_MS: u64 = 1200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawStoryboardSheet {
    pub url: String,
    pub cols: u32,
    pub rows: u32,
    pub tile_w: u32,
    pub tile_h: u32,
    pub start_ms: u64,
    pub interval_ms: u64,
    pub count: u32,
}

pub fn pick_subtitle_lang(tracks: &[SubtitleTrack], preferred: Option<&str>) -> Option<String> {
    if let Some(pref) = preferred {
        if tracks
            .iter()
            .any(|t| t.lang == pref && t.kind == SubtitleKind::Manual)
        {
            return Some(pref.to_owned());
        }
        if tracks.iter().any(|t| t.lang == pref) {
            return Some(pref.to_owned());
        }
    }
    // The lookup has put the best track first.
    tracks.first().map(|t| t.lang.clone())
}

pub fn parse_vtt(raw: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut timed = HashMap::new();
    let lines: Vec<&str> = raw.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i].trim();
        if let Some((start_ms, end_ms)) = parse_vtt_timing(line) {
            i += 1;
            let mut text_lines = Vec::new();
            // Automatic captions can start with a line of only a space, which does not end them.
            while i < lines.len()
                && !lines[i].is_empty()
                && (text_lines.is_empty() || !lines[i].trim().is_empty())
            {
                if let Some(words) = timed_words(lines[i], start_ms, end_ms) {
                    timed.insert(start_ms, words);
                }
                let cleaned = strip_vtt_tags(lines[i]);
                if !cleaned.is_empty() {
                    text_lines.push(cleaned);
                }
                i += 1;
            }
            if end_ms > start_ms && !text_lines.is_empty() {
                cues.push(Cue {
                    start_ms,
                    end_ms,
                    text: text_lines.join("\n"),
                    words: None,
                });
            }
        } else {
            i += 1;
        }
    }
    let mut cues = deduplicate_rolling_cues(&cues);
    for cue in &mut cues {
        let words = timed.remove(&cue.start_ms);
        cue.words = words.filter(|words| {
            let letters = words.iter().flat_map(|word| word.text.split_whitespace());
            letters
                .flat_map(str::chars)
                .eq(cue.text.split_whitespace().flat_map(str::chars))
        });
    }
    cues
}

/// The words of a line like `so<00:00:01.200><c> today</c>`. `None` without such times or if they
/// do not rise.
fn timed_words(line: &str, start_ms: u64, end_ms: u64) -> Option<Vec<CueWord>> {
    let mut starts = vec![(start_ms, String::new())];
    let mut rest = line;
    while let Some((text, tagged)) = rest.split_once('<') {
        let (tag, after) = tagged.split_once('>')?;
        starts.last_mut()?.1 += text;
        if tag.starts_with(|first: char| first.is_ascii_digit()) {
            starts.push((parse_vtt_ts(tag)?, String::new()));
        }
        rest = after;
    }
    starts.last_mut()?.1 += rest;
    if starts.len() < 2 {
        return None;
    }
    starts.retain(|(_, text)| !text.trim().is_empty());
    let ends = starts.iter().skip(1).map(|&(start, _)| start);
    let ends: Vec<_> = ends.chain([end_ms]).collect();
    let words = starts.iter().zip(ends).map(|((start_ms, text), next_ms)| {
        (*start_ms < next_ms).then(|| CueWord {
            start_ms: *start_ms,
            end_ms: next_ms.min(start_ms + MAX_WORD_MS),
            text: decode_entities(text),
        })
    });
    words.collect()
}

fn parse_vtt_timing(line: &str) -> Option<(u64, u64)> {
    let (left, right_rest) = line.split_once("-->")?;
    let right = right_rest.split_whitespace().next()?;
    Some((parse_vtt_ts(left.trim())?, parse_vtt_ts(right.trim())?))
}

fn parse_vtt_ts(ts: &str) -> Option<u64> {
    let ts = ts.replace(',', ".");
    let (hms, ms_str) = match ts.split_once('.') {
        Some((a, b)) => (a, b),
        None => (ts.as_str(), "0"),
    };
    let parts: Vec<u64> = hms
        .split(':')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let secs = match parts.as_slice() {
        [m, s] => m.checked_mul(60)?.checked_add(*s)?,
        [h, m, s] => h
            .checked_mul(3600)?
            .checked_add(m.checked_mul(60)?)?
            .checked_add(*s)?,
        _ => return None,
    };
    let mut ms_norm = ms_str.chars().take(3).collect::<String>();
    while ms_norm.len() < 3 {
        ms_norm.push('0');
    }
    let ms: u64 = ms_norm.parse().ok()?;
    secs.checked_mul(1000)?.checked_add(ms)
}

fn strip_vtt_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut inside = false;
    for ch in line.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out).trim().to_owned()
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

pub fn normalize_search_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        for lower in mapped.to_lowercase() {
            out.push(lower);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_ngrams(text: &str) -> HashSet<String> {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut set = HashSet::new();
    for pair in chars.windows(2) {
        let s: String = pair.iter().collect();
        set.insert(s);
    }
    set
}

fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c as u32,
            0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF
        )
    })
}

pub fn search_local_transcript(
    cues: &[Cue],
    chapters: &[Chapter],
    raw_terms: &[String],
) -> Vec<Hit> {
    let terms: Vec<String> = raw_terms
        .iter()
        .map(|t| normalize_search_text(t))
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }

    let mut hits = Vec::new();

    for ch in chapters {
        let norm_title = normalize_search_text(&ch.title);
        let (score, matched) = score_text(&norm_title, &terms);
        if score > 0.0 {
            hits.push(Hit {
                kind: EvidenceKind::Chapter,
                start_ms: ch.start_ms,
                end_ms: ch.end_ms,
                text: ch.title.clone(),
                score: score + 2.0,
                matched_terms: matched,
            });
        }
    }

    let mut idx = 0usize;
    while idx < cues.len() {
        let win_start = cues[idx].start_ms;
        let win_limit = win_start.saturating_add(SEARCH_WINDOW_MS);
        let mut win_end = cues[idx].end_ms;
        let mut combined = String::new();
        let mut end_idx = idx;
        while end_idx < cues.len() && cues[end_idx].start_ms < win_limit {
            if !combined.is_empty() {
                combined.push(' ');
            }
            combined.push_str(&cues[end_idx].text);
            win_end = win_end.max(cues[end_idx].end_ms);
            end_idx += 1;
        }
        let norm = normalize_search_text(&combined);
        let (score, matched) = score_text(&norm, &terms);
        if score > 0.0 {
            hits.push(Hit {
                kind: EvidenceKind::Transcript,
                start_ms: win_start,
                end_ms: win_end,
                text: combined.chars().take(240).collect(),
                score,
                matched_terms: matched,
            });
        }
        idx = end_idx.max(idx + 1);
    }

    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.start_ms.cmp(&b.start_ms))
    });
    hits
}

fn score_text(norm_text: &str, terms: &[String]) -> (f64, Vec<String>) {
    let mut score = 0.0;
    let mut matched = Vec::new();
    let text_ngrams = if has_cjk(norm_text) {
        Some(extract_ngrams(norm_text))
    } else {
        None
    };

    for term in terms {
        let exact_count = norm_text.matches(term.as_str()).count();
        if exact_count > 0 {
            score += 1.0 + (exact_count as f64).min(5.0) * 0.25;
            matched.push(term.clone());
        } else if has_cjk(term)
            && let Some(ref ng) = text_ngrams
        {
            let term_ng = extract_ngrams(term);
            if !term_ng.is_empty() {
                let overlap = term_ng.intersection(ng).count();
                let ratio = overlap as f64 / term_ng.len() as f64;
                if ratio >= 0.5 {
                    score += ratio;
                    matched.push(term.clone());
                }
            }
        }
    }
    (score, matched)
}

pub fn parse_search_candidates(raw_bytes: &[u8]) -> Result<Vec<Candidate>, AppError> {
    let root: Value = serde_json::from_slice(raw_bytes).map_err(|_| AppError {
        code: ErrorCode::ToolOutputInvalid,
        retryable: true,
        detail_redacted: "yt-dlp search output is not valid JSON".into(),
    })?;
    let entries = root
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in entries {
        if out.len() >= MAX_SEARCH_CANDIDATES {
            break;
        }
        let live_status = entry
            .get("live_status")
            .and_then(Value::as_str)
            .unwrap_or("");
        if matches!(live_status, "is_live" | "is_upcoming") {
            continue;
        }
        let Some(id) = entry.get("id").and_then(Value::as_str).filter(|s| {
            s.len() == 11
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }) else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let title = entry
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .take(300)
            .collect::<String>();
        let channel = entry
            .get("channel")
            .and_then(Value::as_str)
            .or_else(|| entry.get("uploader").and_then(Value::as_str))
            .map(|s| s.trim().chars().take(120).collect::<String>())
            .filter(|s| !s.is_empty());
        let duration_ms = entry
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| (d * 1000.0).round() as u64);

        out.push(Candidate {
            source_key: format!("youtube:{id}"),
            title,
            channel,
            duration_ms,
            view_count: entry.get("view_count").and_then(Value::as_u64),
            thumb_token: None,
            detail: CandidateDetail::None,
            error: None,
        });
    }
    Ok(out)
}

/// The picture address of each search result by source key.
pub fn search_thumbnail_urls(raw_bytes: &[u8]) -> HashMap<String, String> {
    let Ok(root) = serde_json::from_slice::<Value>(raw_bytes) else {
        return HashMap::new();
    };
    let entries = root.get("entries").and_then(Value::as_array);
    let https = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned)
    };
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry.get("id").and_then(Value::as_str)?;
            let listed = entry.get("thumbnails").and_then(Value::as_array);
            let listed = listed.map(Vec::as_slice).unwrap_or(&[]);
            let width = |t: &Value| t.get("width").and_then(Value::as_u64).unwrap_or(0);
            // A list row does not need the largest one.
            let fitting = listed
                .iter()
                .filter(|t| width(t) >= 320)
                .min_by_key(|t| width(t))
                .or_else(|| listed.iter().max_by_key(|t| width(t)));
            let url = https(fitting.and_then(|t| t.get("url")))
                .or_else(|| https(entry.get("thumbnail")))
                .or_else(|| {
                    is_youtube_id(id).then(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))
                })?;
            Some((format!("youtube:{id}"), url))
        })
        .collect()
}

/// The one sheet of the largest storyboard that shows `at_ms`.
pub fn parse_storyboard_sheet_at(raw_json: &[u8], at_ms: u64) -> Option<RawStoryboardSheet> {
    parse_storyboard_sheets(raw_json, usize::MAX)
        .into_iter()
        .take_while(|sheet| sheet.start_ms <= at_ms)
        .last()
}

/// The largest pictures that cover the whole video with at most `max_sheets` images.
pub fn parse_storyboard_sheets(raw_json: &[u8], max_sheets: usize) -> Vec<RawStoryboardSheet> {
    let Ok(root) = serde_json::from_slice::<Value>(raw_json) else {
        return Vec::new();
    };
    let Some(formats) = root.get("formats").and_then(Value::as_array) else {
        return Vec::new();
    };
    let best = formats
        .iter()
        .filter(|f| f.get("format_note").and_then(Value::as_str) == Some("storyboard"))
        .filter(|f| {
            let sheets = f.get("fragments").and_then(Value::as_array);
            sheets.is_some_and(|sheets| sheets.len() <= max_sheets)
        })
        .max_by_key(|f| f.get("width").and_then(Value::as_u64).unwrap_or(0));
    let Some(fmt) = best else {
        return Vec::new();
    };
    let cols = fmt.get("columns").and_then(Value::as_u64).unwrap_or(0) as u32;
    let rows = fmt.get("rows").and_then(Value::as_u64).unwrap_or(0) as u32;
    let tile_w = fmt.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
    let tile_h = fmt.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
    if cols == 0 || rows == 0 || tile_w == 0 || tile_h == 0 {
        return Vec::new();
    }
    let Some(frags) = fmt.get("fragments").and_then(Value::as_array) else {
        return Vec::new();
    };
    let per_sheet = cols.saturating_mul(rows).max(1);
    let rate = fmt.get("fps").and_then(Value::as_f64);
    let rate = rate.filter(|rate| rate.is_finite() && *rate > 0.0);
    let mut total_s = 0.0;
    let mut tiles_before = Vec::new();
    let mut tiles = 0u32;
    let mut sheets = Vec::new();
    for frag in frags {
        let Some(url) = frag
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with("https://"))
        else {
            continue;
        };
        let dur_s = frag.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
        if !dur_s.is_finite() || dur_s <= 0.0 {
            continue;
        }
        // The last sheet is rarely full.
        let count = rate.map_or(per_sheet, |rate| {
            ((dur_s * rate).round() as u32).clamp(1, per_sheet)
        });
        sheets.push(RawStoryboardSheet {
            url: url.to_owned(),
            cols,
            rows,
            tile_w,
            tile_h,
            start_ms: 0,
            interval_ms: 0,
            count,
        });
        tiles_before.push(tiles);
        tiles = tiles.saturating_add(count);
        total_s += dur_s;
    }
    // The first picture shows the start and the last one the end, so there is one gap less than
    // pictures. The durations in the list ignore that and drift by up to one picture.
    let interval_ms = total_s * 1000.0 / f64::from(tiles.saturating_sub(1).max(1));
    for (sheet, before) in sheets.iter_mut().zip(tiles_before) {
        sheet.start_ms = (f64::from(before) * interval_ms).round() as u64;
        sheet.interval_ms = (interval_ms.round() as u64).max(1);
    }
    sheets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_captions_keep_the_times_of_their_words() {
        let raw = "WEBVTT\n\n\
            00:00:01.000 --> 00:00:03.000 align:start position:0%\n \n\
            so<00:00:01.200><c> today</c><00:00:01.500><c> R&amp;D</c>\n\n\
            00:00:03.000 --> 00:00:03.010 align:start position:0%\nso today R&amp;D\n \n\n\
            00:00:03.010 --> 00:00:09.000 align:start position:0%\nso today R&amp;D\n\
            is<00:00:03.400><c> fun</c>\n\n\
            00:00:09.000 --> 00:00:10.000\nplain line\n \n\
            next\n00:00:11.000 --> 00:00:12.000\nanother line\n";
        let cues = parse_vtt(raw);
        let words = |index: usize| -> Vec<(u64, u64, &str)> {
            let words = cues[index].words.iter().flatten();
            words
                .map(|w| (w.start_ms, w.end_ms, w.text.as_str()))
                .collect()
        };
        assert_eq!(cues.len(), 4);
        assert_eq!(
            words(0),
            [
                (1000, 1200, "so"),
                (1200, 1500, " today"),
                (1500, 2700, " R&D")
            ]
        );
        assert_eq!(cues[1].text, "is fun");
        assert_eq!(words(1), [(3010, 3400, "is"), (3400, 4600, " fun")]);
        assert_eq!(
            (cues[2].text.as_str(), &cues[2].words),
            ("plain line", &None)
        );
    }

    #[test]
    fn words_that_do_not_fit_the_line_are_dropped() {
        let backwards = "00:00:05.000 --> 00:00:08.000\none<00:00:04.000><c> two</c>\n";
        assert_eq!(parse_vtt(backwards)[0].words, None);
        let broken = "00:00:05.000 --> 00:00:08.000\none<00:00:06.000\n";
        assert!(parse_vtt(broken).iter().all(|cue| cue.words.is_none()));
    }

    #[test]
    fn parses_rolling_vtt_and_deduplicates_cues() {
        let vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nHello <c>world</c>\n\n00:00:03.000 --> 00:00:05.000\nHello world\nnext line\n";
        let cues = parse_vtt(vtt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Hello world");
        assert_eq!(cues[1].text, "next line");
    }

    #[test]
    fn storyboard_covers_the_whole_video() {
        let level = |width: u64, cols: u64, durations: &[f64]| {
            let sheets = durations.iter().enumerate().map(
                |(i, d)| serde_json::json!({ "url": format!("https://i.ytimg.com/{width}/{i}"), "duration": d }),
            );
            serde_json::json!({
                "format_note": "storyboard", "width": width, "height": width / 2,
                "columns": cols, "rows": cols, "fps": 128.0 / 635.0,
                "fragments": sheets.collect::<Vec<_>>(),
            })
        };
        let json = serde_json::json!({ "formats": [
            level(80, 10, &[496.09, 138.91]),
            level(160, 5, &[124.02, 124.02, 124.02, 124.02, 124.02, 14.9]),
            level(320, 3, &[44.65; 14]),
        ] });
        let raw = serde_json::to_vec(&json).unwrap();

        let sheets = parse_storyboard_sheets(&raw, 6);
        assert_eq!((sheets.len(), sheets[0].tile_w), (6, 160));
        assert_eq!((sheets[0].count, sheets[0].interval_ms), (25, 5_000));
        let last = &sheets[5];
        assert_eq!(
            (last.start_ms, last.count, last.interval_ms),
            (625_000, 3, 5_000)
        );

        assert_eq!(parse_storyboard_sheets(&raw, 5)[0].tile_w, 80);
        assert!(parse_storyboard_sheets(&raw, 1).is_empty());
    }

    #[test]
    fn a_time_picks_one_sheet_of_the_largest_storyboard() {
        let level = |width: u64, durations: &[f64]| {
            let sheets = durations.iter().enumerate().map(
                |(i, d)| serde_json::json!({ "url": format!("https://i.ytimg.com/{width}/{i}"), "duration": d }),
            );
            serde_json::json!({
                "format_note": "storyboard", "width": width, "height": width / 2,
                "columns": 3, "rows": 3, "fps": 0.2,
                "fragments": sheets.collect::<Vec<_>>(),
            })
        };
        let json = serde_json::json!({ "formats": [
            level(80, &[135.0]),
            level(320, &[45.0, 45.0, 45.0]),
        ] });
        let raw = serde_json::to_vec(&json).unwrap();
        let url = |at_ms| parse_storyboard_sheet_at(&raw, at_ms).unwrap().url;

        assert_eq!(url(0), "https://i.ytimg.com/320/0");
        assert_eq!(url(60_000), "https://i.ytimg.com/320/1");
        assert_eq!(url(u64::MAX), "https://i.ytimg.com/320/2");
        assert_eq!(parse_storyboard_sheet_at(b"{}", 0), None);
    }

    #[test]
    fn search_results_carry_views_and_a_picture_address() {
        let json = br#"{ "entries": [
            {"id": "abcdefghijk", "view_count": 1234567,
             "thumbnail": "https://i.ytimg.com/large.jpg", "thumbnails": [
                {"url": "https://i.ytimg.com/small.jpg", "width": 120},
                {"url": "https://i.ytimg.com/fit.jpg", "width": 360},
                {"url": "https://i.ytimg.com/large.jpg", "width": 1280}
            ]},
            {"id": "dQw4w9WgXcQ", "thumbnails": [{"url": "http://i.ytimg.com/plain.jpg"}]},
            {"id": "lllllllllll", "thumbnail": "https://i.ytimg.com/only.jpg"},
            {"id": "../not-an-id"}
        ] }"#;
        let candidates = parse_search_candidates(json).unwrap();
        assert_eq!(candidates[0].view_count, Some(1_234_567));
        assert_eq!(candidates[1].view_count, None);

        let urls = search_thumbnail_urls(json);
        assert_eq!(urls["youtube:abcdefghijk"], "https://i.ytimg.com/fit.jpg");
        assert_eq!(
            urls["youtube:dQw4w9WgXcQ"],
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg"
        );
        assert_eq!(urls["youtube:lllllllllll"], "https://i.ytimg.com/only.jpg");
        assert!(!urls.contains_key("youtube:../not-an-id"));
    }

    #[test]
    fn searches_cjk_and_prioritizes_chapters() {
        let cues = vec![
            Cue {
                start_ms: 0,
                end_ms: 5_000,
                text: "오늘 핵심 결론을 설명합니다".into(),
                words: None,
            },
            Cue {
                start_ms: 50_000,
                end_ms: 55_000,
                text: "日本語の字幕テストと全文検索".into(),
                words: None,
            },
            Cue {
                start_ms: 100_000,
                end_ms: 105_000,
                text: "中文视频剪辑总结".into(),
                words: None,
            },
        ];
        let chapters = vec![Chapter {
            start_ms: 0,
            end_ms: 20_000,
            title: "핵심 결론".into(),
        }];

        let ko_hits = search_local_transcript(&cues, &chapters, &["핵심 결론".into()]);
        assert_eq!(ko_hits[0].kind, EvidenceKind::Chapter);

        let ja_hits = search_local_transcript(&cues, &[], &["字幕テスト".into()]);
        assert_eq!(ja_hits.len(), 1);
        assert_eq!(ja_hits[0].start_ms, 50_000);

        let zh_hits = search_local_transcript(&cues, &[], &["视频剪辑".into()]);
        assert_eq!(zh_hits.len(), 1);
        assert_eq!(zh_hits[0].start_ms, 100_000);
    }

    #[test]
    fn parses_search_candidates_deduping_and_filtering_live() {
        let json = br#"{
            "entries": [
                {"id": "dQw4w9WgXcQ", "title": "First", "duration": 212},
                {"id": "dQw4w9WgXcQ", "title": "Dup", "duration": 212},
                {"id": "LiveStream1", "title": "Live", "live_status": "is_live"},
                {"id": "Upcoming001", "title": "Soon", "live_status": "is_upcoming"},
                {"id": "abcdefghijk", "title": "Second", "uploader": "Chan", "duration": 45.5}
            ]
        }"#;
        let candidates = parse_search_candidates(json).unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].source_key, "youtube:dQw4w9WgXcQ");
        assert_eq!(candidates[1].duration_ms, Some(45_500));
    }
}
