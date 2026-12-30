//! Video addresses.

use std::collections::{HashMap, HashSet};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use url::Url;

use crate::dto::{
    AppError, Candidate, Chapter, Cue, DurationPrecision, ErrorCode, HeatmapPoint,
    OriginalContainer, Platform, SourceInfo, SubtitleKind, SubtitleTrack,
};
use crate::preview::classify_preview_tier;
use crate::process::CancelToken;

pub const MAX_HEATMAP_POINTS: usize = 200;
pub const MAX_CLIPBOARD_BYTES: usize = 8 * 1024;
const HEATMAP_EOF_TOLERANCE_MS: u64 = 1000;
const ROLLING_CUE_GAP_MS: u64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlInputOrigin {
    Clipboard,
    AddressBar,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedUrl {
    pub platform: Platform,
    pub media_id: Option<String>,
    pub canonical_url: String,
    pub start_hint_ms: Option<u64>,
    pub needs_short_resolve: bool,
}

const SCHEME_OPTIONAL_HOSTS: &[&str] = &[
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtu.be",
    "tiktok.com",
    "www.tiktok.com",
    "m.tiktok.com",
    "vm.tiktok.com",
    "vt.tiktok.com",
    "x.com",
    "www.x.com",
    "mobile.x.com",
    "twitter.com",
    "www.twitter.com",
    "mobile.twitter.com",
];

pub fn normalize_url(raw: &str, origin: UrlInputOrigin) -> Result<NormalizedUrl, AppError> {
    if origin == UrlInputOrigin::Clipboard && raw.len() > MAX_CLIPBOARD_BYTES {
        return Err(url_unsupported("clipboard text exceeds 8 KiB limit"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(url_unsupported("input must be a single URL without spaces"));
    }

    let candidate = if trimmed.contains("://") {
        let lower_prefix = trimmed.get(..8).unwrap_or("").to_ascii_lowercase();
        if !lower_prefix.starts_with("https://") {
            return Err(url_unsupported("only https URLs are supported"));
        }
        trimmed.to_owned()
    } else if origin == UrlInputOrigin::Clipboard {
        return Err(url_unsupported("clipboard URL must include https://"));
    } else {
        let host_part = trimmed
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !SCHEME_OPTIONAL_HOSTS.contains(&host_part.as_str()) {
            return Err(url_unsupported("unsupported host"));
        }
        format!("https://{trimmed}")
    };

    let parsed = Url::parse(&candidate).map_err(|_| url_unsupported("invalid URL syntax"))?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return Err(url_unsupported(
            "URL must be plain https without credentials or port",
        ));
    }

    let Some(host_raw) = parsed.host_str() else {
        return Err(url_unsupported("URL missing host"));
    };
    let host = host_raw.to_ascii_lowercase();
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|seg| !seg.is_empty()).collect())
        .unwrap_or_default();

    if matches!(
        host.as_str(),
        "threads.net" | "www.threads.net" | "threads.com" | "www.threads.com"
    ) {
        return Err(url_unsupported("Threads is not supported yet"));
    }

    match host.as_str() {
        "youtu.be" => {
            if segments.len() != 1 || !is_youtube_id(segments[0]) {
                return Err(url_unsupported("invalid YouTube short URL"));
            }
            let id = segments[0];
            Ok(NormalizedUrl {
                platform: Platform::Youtube,
                media_id: Some(id.to_owned()),
                canonical_url: format!("https://www.youtube.com/watch?v={id}"),
                start_hint_ms: extract_youtube_time(&parsed),
                needs_short_resolve: false,
            })
        }
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            let id = match segments.as_slice() {
                ["watch"] => parsed
                    .query_pairs()
                    .find_map(|(k, v)| (k == "v").then(|| v.into_owned()))
                    .filter(|v| is_youtube_id(v)),
                ["shorts" | "live" | "embed", id] if is_youtube_id(id) => Some((*id).to_owned()),
                _ => None,
            }
            .ok_or_else(|| url_unsupported("unsupported YouTube path"))?;
            Ok(NormalizedUrl {
                platform: Platform::Youtube,
                canonical_url: format!("https://www.youtube.com/watch?v={id}"),
                media_id: Some(id),
                start_hint_ms: extract_youtube_time(&parsed),
                needs_short_resolve: false,
            })
        }
        "tiktok.com" | "www.tiktok.com" | "m.tiktok.com" => match segments.as_slice() {
            [user, "video", id]
                if user.starts_with('@')
                    && user.len() > 1
                    && user[1..]
                        .bytes()
                        .all(|b| is_word(b) || b == b'.' || b == b'-')
                    && is_number(id) =>
            {
                let handle = &user[1..];
                Ok(NormalizedUrl {
                    platform: Platform::Tiktok,
                    media_id: Some((*id).to_owned()),
                    canonical_url: format!("https://www.tiktok.com/@{handle}/video/{id}"),
                    start_hint_ms: None,
                    needs_short_resolve: false,
                })
            }
            ["t", code]
                if matches!(host.as_str(), "www.tiktok.com" | "tiktok.com")
                    && is_short_code(code) =>
            {
                Ok(NormalizedUrl {
                    platform: Platform::Tiktok,
                    media_id: None,
                    canonical_url: format!("https://www.tiktok.com/t/{code}"),
                    start_hint_ms: None,
                    needs_short_resolve: true,
                })
            }
            _ => Err(url_unsupported("unsupported TikTok path")),
        },
        "vm.tiktok.com" | "vt.tiktok.com" => match segments.as_slice() {
            [code] if is_short_code(code) => Ok(NormalizedUrl {
                platform: Platform::Tiktok,
                media_id: None,
                canonical_url: format!("https://{host}/{code}"),
                start_hint_ms: None,
                needs_short_resolve: true,
            }),
            _ => Err(url_unsupported("invalid TikTok short URL")),
        },
        "x.com" | "www.x.com" | "mobile.x.com" | "twitter.com" | "www.twitter.com"
        | "mobile.twitter.com" => {
            let (post_id, video_index) = match segments.as_slice() {
                [user, "status" | "statuses", id] if is_x_user(user) && is_number(id) => {
                    (*id, None)
                }
                [user, "status" | "statuses", id, "video", idx]
                    if is_x_user(user) && is_number(id) && is_number(idx) =>
                {
                    (*id, Some(*idx))
                }
                _ => return Err(url_unsupported("unsupported X status path")),
            };
            let (canonical_url, media_id) = match video_index {
                Some(idx) if idx != "1" => (
                    format!("https://x.com/i/status/{post_id}/video/{idx}"),
                    format!("{post_id}_{idx}"),
                ),
                _ => (
                    format!("https://x.com/i/status/{post_id}"),
                    post_id.to_owned(),
                ),
            };
            Ok(NormalizedUrl {
                platform: Platform::X,
                media_id: Some(media_id),
                canonical_url,
                start_hint_ms: None,
                needs_short_resolve: false,
            })
        }
        _ => Err(url_unsupported("unsupported host")),
    }
}

/// As many addresses as the paste list of the workbench loads at once.
pub const MAX_URL_LIST: usize = 10;

/// The links of a list handed over to the workbench that it can load.
pub fn supported_urls(urls: &[String]) -> Vec<String> {
    loadable(urls).take(MAX_URL_LIST).cloned().collect()
}

/// How many links [`supported_urls`] drops because the list is too long.
pub fn left_out_urls(urls: &[String]) -> usize {
    loadable(urls).count().saturating_sub(MAX_URL_LIST)
}

fn loadable(urls: &[String]) -> impl Iterator<Item = &String> {
    urls.iter()
        .filter(|url| normalize_url(url, UrlInputOrigin::Manual).is_ok())
}

pub fn parse_time_param(raw: &str) -> Option<u64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse::<u64>().ok()?.checked_mul(1000);
    }
    let mut total_secs = 0u64;
    let mut current = 0u64;
    let mut has_digits = false;
    let mut has_unit = false;
    for byte in text.bytes() {
        if byte.is_ascii_digit() {
            has_digits = true;
            current = current
                .checked_mul(10)?
                .checked_add(u64::from(byte - b'0'))?;
        } else {
            if !has_digits {
                return None;
            }
            let mult = match byte.to_ascii_lowercase() {
                b'h' => 3600u64,
                b'm' => 60u64,
                b's' => 1u64,
                _ => return None,
            };
            total_secs = total_secs.checked_add(current.checked_mul(mult)?)?;
            current = 0;
            has_digits = false;
            has_unit = true;
        }
    }
    if has_digits || !has_unit {
        return None;
    }
    total_secs.checked_mul(1000)
}

/// The query counts first, then a `#t=` fragment.
fn extract_youtube_time(parsed: &Url) -> Option<u64> {
    parsed
        .query_pairs()
        .find_map(|(k, v)| (k == "t" || k == "start").then(|| parse_time_param(&v)))
        .flatten()
        .or_else(|| {
            parsed
                .fragment()?
                .split('&')
                .find_map(|pair| pair.strip_prefix("t="))
                .and_then(parse_time_param)
        })
}

/// The picture that YouTube keeps at an address made from the video id, so that it can be shown
/// while the video is still being looked up.
pub fn youtube_picture_url(address: &NormalizedUrl) -> Option<String> {
    let id = address.media_id.as_deref()?;
    (address.platform == Platform::Youtube && is_youtube_id(id))
        .then(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))
}

pub(crate) fn is_youtube_id(text: &str) -> bool {
    text.len() == 11 && text.bytes().all(|b| is_word(b) || b == b'-')
}

fn is_short_code(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| is_word(b) || b == b'-')
}

fn is_x_user(text: &str) -> bool {
    !text.is_empty() && text.len() <= 32 && text.bytes().all(is_word)
}

fn url_unsupported(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::UrlUnsupported,
        retryable: false,
        detail_redacted: detail.to_owned(),
    }
}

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

    pub fn tiktok_short(url: &str) -> Option<Self> {
        let norm = normalize_url(url, UrlInputOrigin::Manual).ok()?;
        (norm.platform == Platform::Tiktok && norm.needs_short_resolve).then_some(Self {
            platform: Platform::Tiktok,
            url: norm.canonical_url,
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
                words: None,
            });
            last_lines = raw_lines;
            continue;
        }

        out.push(Cue {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            text: full_text,
            words: None,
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

/// How long the media addresses of a lookup are used. What it says about the video stays valid.
pub const SOURCE_REGISTRY_TTL: Duration = Duration::from_secs(10 * 60);
const RENEWAL_WAIT_STEP: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub struct ProbedSource {
    pub info: SourceInfo,
    pub thumbnail_url: Option<String>,
    pub raw_json: Vec<u8>,
}

pub fn parse_probe_json(
    raw_bytes: &[u8],
    expected_platform: Platform,
    expected_post_id: Option<&str>,
    start_hint_ms: Option<u64>,
    login_required: bool,
) -> Result<ProbedSource, AppError> {
    let raw: Value = serde_json::from_slice(raw_bytes).map_err(|_| AppError {
        code: ErrorCode::ToolOutputInvalid,
        retryable: false,
        detail_redacted: "yt-dlp metadata output is not valid JSON".into(),
    })?;
    let Some(obj) = raw.as_object() else {
        return Err(AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: false,
            detail_redacted: "yt-dlp metadata root must be an object".into(),
        });
    };

    let is_live = obj.get("is_live").and_then(Value::as_bool).unwrap_or(false)
        || obj.get("live_status").and_then(Value::as_str) == Some("is_live");
    if is_live {
        return Err(AppError {
            code: ErrorCode::SourceLiveUnsupported,
            retryable: false,
            detail_redacted: "live streams are not supported".into(),
        });
    }

    let extractor_key = obj
        .get("extractor_key")
        .and_then(Value::as_str)
        .unwrap_or("");
    let expected_extractor = match expected_platform {
        Platform::Youtube => "Youtube",
        Platform::Tiktok => "TikTok",
        Platform::X => "Twitter",
        Platform::Threads => "",
    };
    if extractor_key != expected_extractor {
        return Err(url_unsupported(
            "extractor_key does not match expected platform",
        ));
    }

    let raw_id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: false,
            detail_redacted: "metadata missing id".into(),
        })?;

    if let Some(expected) = expected_post_id {
        // Only the ids of X end in `_<number of the video>`. YouTube ids can contain `_`.
        let (actual_post, expected_base) = match expected_platform {
            Platform::X => (
                obj.get("display_id")
                    .and_then(Value::as_str)
                    .unwrap_or(raw_id),
                expected.split('_').next().unwrap_or(expected),
            ),
            _ => (raw_id, expected),
        };
        if actual_post != expected_base {
            return Err(url_unsupported(
                "metadata post id does not match requested URL",
            ));
        }
    }

    let (media_id, canonical_url) = match expected_platform {
        Platform::Youtube => (
            raw_id.to_owned(),
            format!("https://www.youtube.com/watch?v={raw_id}"),
        ),
        Platform::Tiktok => {
            let uploader = obj
                .get("uploader")
                .and_then(Value::as_str)
                .or_else(|| obj.get("uploader_id").and_then(Value::as_str))
                .filter(|u| {
                    !u.is_empty() && u.bytes().all(|b| is_word(b) || b == b'.' || b == b'-')
                })
                .ok_or_else(|| url_unsupported("TikTok metadata missing valid uploader"))?;
            (
                raw_id.to_owned(),
                format!("https://www.tiktok.com/@{uploader}/video/{raw_id}"),
            )
        }
        Platform::X => {
            let post_id = expected_post_id.unwrap_or(raw_id);
            let url = match post_id.split_once('_') {
                Some((base, idx)) if idx != "1" => {
                    format!("https://x.com/i/status/{base}/video/{idx}")
                }
                Some((base, _)) => format!("https://x.com/i/status/{base}"),
                None => format!("https://x.com/i/status/{post_id}"),
            };
            (post_id.to_owned(), url)
        }
        Platform::Threads => return Err(url_unsupported("Threads is not supported")),
    };

    if !is_canonical_url(expected_platform, &media_id, &canonical_url) {
        return Err(url_unsupported("resolved metadata URL is not canonical"));
    }

    let raw_title = obj
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError {
            code: ErrorCode::ToolOutputInvalid,
            retryable: false,
            detail_redacted: "metadata missing title".into(),
        })?;
    let title = sanitize_metadata_text(raw_title, 300);

    let Some(duration_f) = obj
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0)
    else {
        return Err(AppError {
            code: ErrorCode::SourceFormatUnavailable,
            retryable: false,
            detail_redacted: "metadata missing playable duration".into(),
        });
    };
    let duration_ms = (duration_f * 1000.0).round() as u64;
    let duration_precision = if duration_f.fract().abs() < 1e-6 {
        DurationPrecision::Approx
    } else {
        DurationPrecision::Exact
    };

    let formats = obj
        .get("formats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut has_video = false;
    let mut has_audio = false;
    let mut has_sdr = false;
    let mut has_hdr = false;
    let mut has_storyboard = false;
    let mut short_edges: Vec<u32> = Vec::new();

    for fmt in formats {
        if fmt.get("format_note").and_then(Value::as_str) == Some("storyboard") {
            has_storyboard = true;
            continue;
        }
        let vcodec = fmt.get("vcodec").and_then(Value::as_str).unwrap_or("none");
        let acodec = fmt.get("acodec").and_then(Value::as_str).unwrap_or("none");
        if acodec != "none" && !acodec.is_empty() {
            has_audio = true;
        }
        if vcodec != "none" && !vcodec.is_empty() {
            has_video = true;
            let width = fmt.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
            let height = fmt.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
            let edge = width.min(height);
            if edge > 0 && !short_edges.contains(&edge) {
                short_edges.push(edge);
            }
            let dr = fmt
                .get("dynamic_range")
                .and_then(Value::as_str)
                .unwrap_or("SDR");
            if dr.eq_ignore_ascii_case("SDR") {
                has_sdr = true;
            } else {
                has_hdr = true;
            }
        }
    }
    if !has_video {
        return Err(AppError {
            code: ErrorCode::SourceFormatUnavailable,
            retryable: false,
            detail_redacted: "no video formats found".into(),
        });
    }
    short_edges.sort_unstable();

    let est_bytes = obj
        .get("filesize")
        .and_then(Value::as_u64)
        .or_else(|| obj.get("filesize_approx").and_then(Value::as_u64))
        .or_else(|| {
            obj.get("requested_formats")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|f| {
                            f.get("filesize")
                                .and_then(Value::as_u64)
                                .or_else(|| f.get("filesize_approx").and_then(Value::as_u64))
                        })
                        .sum::<u64>()
                })
        })
        .filter(|&b| b > 0);

    let original_container = match obj.get("ext").and_then(Value::as_str) {
        Some("mp4" | "m4v") => Some(OriginalContainer::Mp4),
        Some("mkv" | "webm") => Some(OriginalContainer::Mkv),
        _ => None,
    };

    let chapters = obj
        .get("chapters")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|ch| {
                    let s = ch.get("start_time")?.as_f64()?;
                    let e = ch.get("end_time")?.as_f64()?;
                    if !s.is_finite() || !e.is_finite() || s < 0.0 || e <= s {
                        return None;
                    }
                    let start_ms = (s * 1000.0).round() as u64;
                    let end_ms = ((e * 1000.0).round() as u64).min(duration_ms);
                    if end_ms <= start_ms {
                        return None;
                    }
                    let title = sanitize_metadata_text(
                        ch.get("title").and_then(Value::as_str).unwrap_or(""),
                        120,
                    );
                    Some(Chapter {
                        start_ms,
                        end_ms,
                        title,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut subtitles = Vec::new();
    let mut originals = Vec::new();
    for (field, kind) in [
        ("subtitles", SubtitleKind::Manual),
        ("automatic_captions", SubtitleKind::Auto),
    ] {
        if let Some(map) = obj.get(field).and_then(Value::as_object) {
            let mut langs: Vec<&String> = map.keys().collect();
            if kind == SubtitleKind::Auto {
                // Read before the filter below, which drops the marks.
                originals = langs
                    .iter()
                    .filter_map(|lang| lang.strip_suffix("-orig"))
                    .collect();
                keep_spoken_languages(&mut langs);
            }
            langs.sort();
            for lang in langs {
                if !subtitles
                    .iter()
                    .any(|t: &SubtitleTrack| t.lang == *lang && t.kind == kind)
                {
                    subtitles.push(SubtitleTrack {
                        lang: lang.clone(),
                        kind,
                    });
                }
            }
        }
    }

    let spoken = obj
        .get("language")
        .and_then(Value::as_str)
        .filter(|language| !language.is_empty())
        .or(match originals[..] {
            [only] => Some(only),
            _ => None,
        });
    if let Some(spoken) = spoken {
        put_spoken_first(&mut subtitles, spoken);
    }

    let heatmap = obj
        .get("heatmap")
        .and_then(|v| parse_heatmap(v, duration_ms));

    let channel = obj
        .get("channel")
        .and_then(Value::as_str)
        .or_else(|| obj.get("uploader").and_then(Value::as_str))
        .map(|s| sanitize_metadata_text(s, 120))
        .filter(|s| !s.is_empty());

    let fps_milli = obj
        .get("fps")
        .and_then(Value::as_f64)
        .filter(|fps| (1.0..=1000.0).contains(fps))
        .map(|fps| (fps * 1000.0).round() as u32);

    let sibling_count = obj
        .get("playlist_count")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1)
        .max(1);

    let platform_prefix = match expected_platform {
        Platform::Youtube => "youtube",
        Platform::Tiktok => "tiktok",
        Platform::X => "x",
        Platform::Threads => "threads",
    };
    let source_key = format!("{platform_prefix}:{media_id}");
    let preview_tier = classify_preview_tier(duration_ms, est_bytes);

    let thumbnail_url = obj
        .get("thumbnail")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned);

    Ok(ProbedSource {
        info: SourceInfo {
            source_key,
            platform: expected_platform,
            url: canonical_url,
            media_id,
            title,
            channel,
            sibling_count,
            duration_ms,
            duration_precision,
            start_hint_ms,
            thumb_token: None,
            has_storyboard,
            subtitles,
            chapters,
            heatmap,
            short_edges,
            has_sdr,
            has_hdr,
            has_audio,
            est_bytes,
            fps_milli,
            original_container,
            preview_tier,
            login_required,
        },
        thumbnail_url,
        raw_json: raw_bytes.to_vec(),
    })
}

/// Quotes, sentence snapping and the search must work on what is said, not on a translation of it.
/// All callers take the first track.
fn put_spoken_first(tracks: &mut [SubtitleTrack], spoken: &str) {
    let primary = |lang: &str| lang.split('-').next().unwrap_or(lang).to_ascii_lowercase();
    tracks.sort_by_key(|track| {
        let lang = track.lang.strip_suffix("-orig").unwrap_or(&track.lang);
        if primary(lang) != primary(spoken) {
            // The sort is stable: the other tracks stay as they are.
            return (true, false, false);
        }
        let is_auto = track.kind == SubtitleKind::Auto;
        (false, is_auto, !lang.eq_ignore_ascii_case(spoken))
    });
}

/// YouTube lists its automatic captions translated into every language it knows. `yt-dlp` marks the
/// spoken one with a second entry, `<language>-orig`.
fn keep_spoken_languages(langs: &mut Vec<&String>) {
    let spoken: HashSet<String> = langs
        .iter()
        .filter_map(|lang| lang.strip_suffix("-orig"))
        .map(str::to_owned)
        .collect();
    if langs.iter().any(|lang| spoken.contains(*lang)) {
        langs.retain(|lang| spoken.contains(*lang));
    }
}

fn sanitize_metadata_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '\t' | '\r' | '\n') {
                ' '
            } else {
                c
            }
        })
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
        .collect();
    cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

#[derive(Debug, Clone)]
struct RegistryEntry {
    probed: ProbedSource,
    expires_at: Instant,
}

#[derive(Debug, Default)]
pub struct SourceRegistry {
    entries: HashMap<String, RegistryEntry>,
    known_urls: HashMap<String, (Platform, String)>,
}

impl SourceRegistry {
    pub fn insert(&mut self, probed: ProbedSource) {
        let key = probed.info.source_key.clone();
        self.known_urls
            .insert(key.clone(), (probed.info.platform, probed.info.url.clone()));
        self.entries.insert(
            key,
            RegistryEntry {
                probed,
                expires_at: Instant::now() + SOURCE_REGISTRY_TTL,
            },
        );
    }

    pub fn remember_candidates(&mut self, candidates: &[Candidate]) {
        for candidate in candidates {
            if let Some(id) = candidate.source_key.strip_prefix("youtube:") {
                self.known_urls
                    .entry(candidate.source_key.clone())
                    .or_insert_with(|| {
                        (
                            Platform::Youtube,
                            format!("https://www.youtube.com/watch?v={id}"),
                        )
                    });
            }
        }
    }

    pub fn get_fresh(&self, source_key: &str) -> Option<&ProbedSource> {
        let entry = self.entries.get(source_key)?;
        (Instant::now() < entry.expires_at).then_some(&entry.probed)
    }

    /// Whatever its age, for everything but media addresses.
    pub fn get(&self, source_key: &str) -> Option<&ProbedSource> {
        self.entries.get(source_key).map(|entry| &entry.probed)
    }

    /// The recent lookup of the same video. The start time belongs to the address, not to the video.
    pub fn recent_lookup(&self, url: &NormalizedUrl) -> Option<SourceInfo> {
        let media_id = url.media_id.as_deref()?;
        let known = self.entries.values().find(|entry| {
            entry.probed.info.platform == url.platform && entry.probed.info.media_id == media_id
        })?;
        (Instant::now() < known.expires_at).then(|| SourceInfo {
            start_hint_ms: url.start_hint_ms,
            ..known.probed.info.clone()
        })
    }

    pub fn known_url(&self, source_key: &str) -> Option<(Platform, &str)> {
        self.known_urls
            .get(source_key)
            .map(|(p, u)| (*p, u.as_str()))
    }

    #[cfg(test)]
    fn expire(&mut self, source_key: &str) {
        self.entries.get_mut(source_key).unwrap().expires_at = Instant::now();
    }
}

/// Lets only one lookup of a video run at a time, so that the others can use its result.
#[derive(Debug, Default)]
pub struct SourceRenewals {
    active: Mutex<HashSet<String>>,
    changed: Condvar,
}

#[derive(Debug)]
pub struct RenewalTurn<'a> {
    renewals: &'a SourceRenewals,
    source_key: String,
}

impl SourceRenewals {
    pub fn wait_turn(
        &self,
        source_key: &str,
        cancel: &CancelToken,
    ) -> Result<RenewalTurn<'_>, AppError> {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.is_cancelled() {
                return Err(AppError {
                    code: ErrorCode::JobCancelled,
                    retryable: false,
                    detail_redacted: "cancelled while waiting for a lookup".into(),
                });
            }
            if active.insert(source_key.to_owned()) {
                return Ok(RenewalTurn {
                    renewals: self,
                    source_key: source_key.to_owned(),
                });
            }
            (active, _) = self
                .changed
                .wait_timeout(active, RENEWAL_WAIT_STEP)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for RenewalTurn<'_> {
    fn drop(&mut self) {
        let mut active = self
            .renewals
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.remove(&self.source_key);
        self.renewals.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn youtube_start_time_is_read_from_the_fragment_after_the_query() {
        for (input, start) in [
            ("https://youtu.be/EXAMPLE0001#t=90", Some(90_000)),
            (
                "https://www.youtube.com/watch?v=EXAMPLE0001#t=1m30s",
                Some(90_000),
            ),
            (
                "https://www.youtube.com/shorts/EXAMPLE0001#t=1h2m3s",
                Some(3_723_000),
            ),
            ("https://youtu.be/EXAMPLE0001?t=5#t=90", Some(5_000)),
            (
                "https://www.youtube.com/watch?v=EXAMPLE0001&start=7#t=90",
                Some(7_000),
            ),
            ("https://youtu.be/EXAMPLE0001?t=bad#t=90", Some(90_000)),
            ("https://youtu.be/EXAMPLE0001#t=bad", None),
            ("https://youtu.be/EXAMPLE0001#top", None),
        ] {
            let found = normalize_url(input, UrlInputOrigin::Manual).unwrap();
            assert_eq!(found.start_hint_ms, start, "{input}");
            assert_eq!(
                found.canonical_url,
                "https://www.youtube.com/watch?v=EXAMPLE0001"
            );
        }
    }

    #[test]
    fn x_statuses_paths_have_the_same_canonical_address() {
        for (input, canonical, media_id) in [
            (
                "https://x.com/nasa/statuses/1234567890",
                "https://x.com/i/status/1234567890",
                "1234567890",
            ),
            (
                "https://twitter.com/nasa/statuses/1234567890/video/2",
                "https://x.com/i/status/1234567890/video/2",
                "1234567890_2",
            ),
        ] {
            let found = normalize_url(input, UrlInputOrigin::Manual).unwrap();
            assert_eq!(found.canonical_url, canonical);
            assert_eq!(found.media_id.as_deref(), Some(media_id));
        }
    }

    #[test]
    fn only_youtube_has_a_picture_before_the_lookup() {
        let picture = |raw: &str| {
            youtube_picture_url(&normalize_url(raw, UrlInputOrigin::Manual).expect("supported URL"))
        };
        let expected = Some("https://i.ytimg.com/vi/abcDEF12_-3/mqdefault.jpg".to_owned());
        assert_eq!(picture("https://youtu.be/abcDEF12_-3?t=5"), expected);
        assert_eq!(
            picture("https://www.youtube.com/shorts/abcDEF12_-3"),
            expected
        );
        assert_eq!(picture("https://x.com/user/status/1234567890"), None);
        assert_eq!(
            picture("https://www.tiktok.com/@user/video/1234567890"),
            None
        );
    }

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
    fn a_video_is_looked_up_once_at_a_time() {
        let renewals = SourceRenewals::default();
        let cancel = CancelToken::default();
        let first = renewals.wait_turn("youtube:a", &cancel).unwrap();
        let other = renewals.wait_turn("youtube:b", &cancel).unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| renewals.wait_turn("youtube:a", &cancel).is_ok());
            std::thread::sleep(Duration::from_millis(30));
            assert!(!waiting.is_finished());
            drop(first);
            assert!(waiting.join().unwrap());
        });
        cancel.cancel();
        let refused = renewals.wait_turn("youtube:b", &cancel).unwrap_err();
        assert_eq!(refused.code, ErrorCode::JobCancelled);
        drop(other);
    }

    #[test]
    fn search_candidates_can_be_looked_up_by_key() {
        let raw = json!({ "entries": [{ "id": "EXAMPLE0001", "title": "Sample Talk" }] });
        let candidates =
            crate::transcript::parse_search_candidates(raw.to_string().as_bytes()).unwrap();
        let mut registry = SourceRegistry::default();
        registry.remember_candidates(&candidates);
        assert_eq!(
            registry.known_url("youtube:EXAMPLE0001"),
            Some((
                Platform::Youtube,
                "https://www.youtube.com/watch?v=EXAMPLE0001"
            ))
        );
        assert!(registry.get_fresh("youtube:EXAMPLE0001").is_none());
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
                words: None,
            },
            Cue {
                start_ms: 2000,
                end_ms: 2010,
                text: "Welcome to the talk\n".into(),
                words: None,
            },
            Cue {
                start_ms: 2010,
                end_ms: 4000,
                text: "Welcome to the talk\ntoday we discuss batteries".into(),
                words: None,
            },
            Cue {
                start_ms: 4000,
                end_ms: 6000,
                text: "today we discuss batteries\nand recycling rates".into(),
                words: None,
            },
            Cue {
                start_ms: 15_000,
                end_ms: 17_000,
                text: "and recycling rates".into(),
                words: None,
            },
        ];

        assert_eq!(
            deduplicate_rolling_cues(&input),
            vec![
                Cue {
                    start_ms: 0,
                    end_ms: 2010,
                    text: "Welcome to the talk".into(),
                    words: None,
                },
                Cue {
                    start_ms: 2010,
                    end_ms: 4000,
                    text: "today we discuss batteries".into(),
                    words: None,
                },
                Cue {
                    start_ms: 4000,
                    end_ms: 6000,
                    text: "and recycling rates".into(),
                    words: None,
                },
                Cue {
                    start_ms: 15_000,
                    end_ms: 17_000,
                    text: "and recycling rates".into(),
                    words: None,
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
                words: None,
            },
            Cue {
                start_ms: 1500,
                end_ms: 3000,
                text: "오늘은 배터리 재활용률을 봅니다".into(),
                words: None,
            },
            Cue {
                start_ms: 3000,
                end_ms: 4000,
                text: "car".into(),
                words: None,
            },
            Cue {
                start_ms: 4000,
                end_ms: 5000,
                text: "carpet".into(),
                words: None,
            },
        ];

        assert_eq!(
            deduplicate_rolling_cues(&input),
            vec![
                Cue {
                    start_ms: 0,
                    end_ms: 1500,
                    text: "오늘은 배터리".into(),
                    words: None,
                },
                Cue {
                    start_ms: 1500,
                    end_ms: 3000,
                    text: "재활용률을 봅니다".into(),
                    words: None,
                },
                Cue {
                    start_ms: 3000,
                    end_ms: 4000,
                    text: "car".into(),
                    words: None,
                },
                Cue {
                    start_ms: 4000,
                    end_ms: 5000,
                    text: "carpet".into(),
                    words: None,
                },
            ]
        );
    }

    #[test]
    fn normalize_url_covers_clipboard_address_bar_and_rejection_cases() {
        let valid_clipboard = [
            (
                "https://www.youtube.com/watch?v=EXAMPLE0001&list=PL123&si=track&t=1h2m3s",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                Some(3_723_000),
                false,
            ),
            (
                "https://m.youtube.com/watch?v=EXAMPLE0001&t=90s",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                Some(90_000),
                false,
            ),
            (
                "https://music.youtube.com/watch?v=EXAMPLE0001&start=45",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                Some(45_000),
                false,
            ),
            (
                "https://youtube.com/shorts/EXAMPLE0001?feature=share",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                None,
                false,
            ),
            (
                "https://www.youtube.com/live/EXAMPLE0001?si=abc",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                None,
                false,
            ),
            (
                "https://www.youtube.com/embed/EXAMPLE0001?t=12",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                Some(12_000),
                false,
            ),
            (
                "https://youtu.be/EXAMPLE0001?t=90&si=xyz",
                Platform::Youtube,
                Some("EXAMPLE0001"),
                "https://www.youtube.com/watch?v=EXAMPLE0001",
                Some(90_000),
                false,
            ),
            (
                "https://www.tiktok.com/@creator.1/video/7000000000000000001?is_from_webapp=1",
                Platform::Tiktok,
                Some("7000000000000000001"),
                "https://www.tiktok.com/@creator.1/video/7000000000000000001",
                None,
                false,
            ),
            (
                "https://m.tiktok.com/@creator/video/7000000000000000001",
                Platform::Tiktok,
                Some("7000000000000000001"),
                "https://www.tiktok.com/@creator/video/7000000000000000001",
                None,
                false,
            ),
            (
                "https://vm.tiktok.com/ZM8abc123/",
                Platform::Tiktok,
                None,
                "https://vm.tiktok.com/ZM8abc123",
                None,
                true,
            ),
            (
                "https://vt.tiktok.com/ZS8xyz999/?token=abc",
                Platform::Tiktok,
                None,
                "https://vt.tiktok.com/ZS8xyz999",
                None,
                true,
            ),
            (
                "https://www.tiktok.com/t/ZT8qwert/",
                Platform::Tiktok,
                None,
                "https://www.tiktok.com/t/ZT8qwert",
                None,
                true,
            ),
            (
                "https://x.com/nasa/status/1234567890?s=20&t=secret",
                Platform::X,
                Some("1234567890"),
                "https://x.com/i/status/1234567890",
                None,
                false,
            ),
            (
                "https://twitter.com/nasa/status/1234567890/video/1",
                Platform::X,
                Some("1234567890"),
                "https://x.com/i/status/1234567890",
                None,
                false,
            ),
            (
                "https://mobile.twitter.com/i/status/1234567890/video/2?s=46",
                Platform::X,
                Some("1234567890_2"),
                "https://x.com/i/status/1234567890/video/2",
                None,
                false,
            ),
        ];

        for (raw, platform, media_id, canonical, start_hint, short) in valid_clipboard {
            let out = normalize_url(raw, UrlInputOrigin::Clipboard).unwrap_or_else(|e| {
                panic!("expected valid for {raw}: {e:?}");
            });
            assert_eq!(out.platform, platform, "{raw}");
            assert_eq!(out.media_id.as_deref(), media_id, "{raw}");
            assert_eq!(out.canonical_url, canonical, "{raw}");
            assert_eq!(out.start_hint_ms, start_hint, "{raw}");
            assert_eq!(out.needs_short_resolve, short, "{raw}");
        }

        let uia = normalize_url(
            "www.youtube.com/watch?v=EXAMPLE0001",
            UrlInputOrigin::AddressBar,
        )
        .expect("UIA scheme completion");
        assert_eq!(
            uia.canonical_url,
            "https://www.youtube.com/watch?v=EXAMPLE0001"
        );
        assert!(
            normalize_url(
                "www.youtube.com/watch?v=EXAMPLE0001",
                UrlInputOrigin::Clipboard
            )
            .is_err()
        );
        assert!(normalize_url("x.com/nasa/status/1234567890", UrlInputOrigin::Manual).is_ok());

        let rejected = [
            "http://www.youtube.com/watch?v=EXAMPLE0001",
            "http://x.com/nasa/status/1234567890",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://evil-youtube.com/watch?v=EXAMPLE0001",
            "https://user:pass@www.youtube.com/watch?v=EXAMPLE0001",
            "https://www.youtube.com:8443/watch?v=EXAMPLE0001",
            "https://www.youtube.com/playlist?list=PL123",
            "https://www.youtube.com/watch?v=short",
            "check this https://youtu.be/EXAMPLE0001 out",
            "https://youtu.be/EXAMPLE0001\nhttps://youtu.be/EXAMPLE0002",
            "https://www.threads.net/@nasa/post/C76rBuSve9i",
            "https://www.threads.com/@nasa/post/C76rBuSve9i",
            "https://www.tiktok.com/@nasa",
            "https://x.com/nasa",
            "",
        ];
        for raw in rejected {
            for origin in [
                UrlInputOrigin::Clipboard,
                UrlInputOrigin::AddressBar,
                UrlInputOrigin::Manual,
            ] {
                let err = normalize_url(raw, origin).expect_err(raw);
                assert_eq!(err.code, ErrorCode::UrlUnsupported, "{raw}");
            }
        }

        let huge = format!("https://youtu.be/EXAMPLE0001?pad={}", "a".repeat(9000));
        assert_eq!(
            normalize_url(&huge, UrlInputOrigin::Clipboard)
                .unwrap_err()
                .code,
            ErrorCode::UrlUnsupported
        );
    }

    #[test]
    fn the_tracks_of_the_spoken_language_come_first() {
        let tracks = |language: Option<&str>, manual: &[&str], auto: &[&str]| {
            let map = |langs: &[&str]| {
                langs
                    .iter()
                    .map(|lang| ((*lang).to_owned(), json!([])))
                    .collect::<serde_json::Map<_, _>>()
            };
            let sample = json!({
                "extractor_key": "Youtube", "id": "EXAMPLE0001", "title": "Talk", "duration": 120.0,
                "formats": [{ "vcodec": "vp9", "width": 1920, "height": 1080 }],
                "language": language,
                "subtitles": map(manual),
                "automatic_captions": map(auto),
            });
            let raw = serde_json::to_vec(&sample).unwrap();
            let probed = parse_probe_json(&raw, Platform::Youtube, None, None, false).unwrap();
            probed.info.subtitles
        };
        let named = |tracks: Vec<SubtitleTrack>| {
            tracks
                .into_iter()
                .map(|t| match t.kind {
                    SubtitleKind::Manual => t.lang,
                    SubtitleKind::Auto => format!("{} (auto)", t.lang),
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(
            named(tracks(Some("en-US"), &["ar", "en", "zh-CN"], &[])),
            ["en", "ar", "zh-CN"]
        );
        assert_eq!(
            named(tracks(
                Some("en"),
                &["ar", "en-GB", "en"],
                &["en", "en-orig"]
            )),
            ["en", "en-GB", "en (auto)", "ar"]
        );
        assert_eq!(
            named(tracks(Some("zh"), &["ja", "zh-Hans"], &[])),
            ["zh-Hans", "ja"]
        );
        assert_eq!(
            named(tracks(
                Some("es"),
                &["ar"],
                &["en", "en-orig", "es", "es-orig", "fr"]
            )),
            ["es (auto)", "ar", "en (auto)"]
        );
        assert_eq!(
            named(tracks(None, &["ar", "de"], &["fr", "ja", "ja-orig"])),
            ["ja (auto)", "ar", "de"]
        );
        // Nothing says what is spoken.
        assert_eq!(
            named(tracks(None, &["en", "ar"], &["fr", "de"])),
            ["ar", "en", "de (auto)", "fr (auto)"]
        );
        assert_eq!(
            named(tracks(None, &["ar"], &["en", "en-orig", "es", "es-orig"])),
            ["ar", "en (auto)", "es (auto)"]
        );

        // A translation by hand must not win over what is said.
        let spoken_only_by_machine = tracks(Some("en"), &["ar"], &["en", "en-orig"]);
        assert_eq!(
            crate::transcript::pick_subtitle_lang(&spoken_only_by_machine, None).as_deref(),
            Some("en")
        );
    }

    #[test]
    fn a_youtube_id_with_an_underscore_is_the_requested_video() {
        let sample = json!({
            "extractor_key": "Youtube", "id": "EXAMPLE_001", "title": "Talk", "duration": 120.0,
            "formats": [{ "vcodec": "vp9", "acodec": "opus", "width": 1920, "height": 1080 }],
        });
        let raw = serde_json::to_vec(&sample).unwrap();
        let probe = |id| parse_probe_json(&raw, Platform::Youtube, Some(id), None, false);
        assert!(probe("EXAMPLE_001").is_ok());
        assert!(probe("EXAMPLE").is_err());
    }

    #[test]
    fn parse_probe_json_validates_live_extractor_post_id_and_extracts_metadata() {
        let sample = json!({
            "extractor_key": "Youtube",
            "id": "EXAMPLE0001",
            "title": "Sample\n\u{202e} Talk",
            "channel": "Demo",
            "duration": 120.0,
            "ext": "mkv",
            "filesize_approx": 15_000_000u64,
            "thumbnail": "https://i.ytimg.com/vi/EXAMPLE0001/hqdefault.jpg",
            "formats": [
                { "format_note": "storyboard", "vcodec": "none", "acodec": "none" },
                { "vcodec": "vp9", "acodec": "none", "width": 1920, "height": 1080, "dynamic_range": "SDR" },
                { "vcodec": "none", "acodec": "opus" }
            ],
            "chapters": [
                { "start_time": 0.0, "end_time": 30.0, "title": "Intro" }
            ],
            "subtitles": { "en": [] },
            "automatic_captions": { "aa": [], "ab": [], "ko": [], "ko-orig": [] },
            "heatmap": [
                { "start_time": 0.0, "end_time": 60.0, "value": 0.2 },
                { "start_time": 60.0, "end_time": 120.0, "value": 1.0 }
            ]
        });
        let bytes = serde_json::to_vec(&sample).unwrap();
        let probed = parse_probe_json(
            &bytes,
            Platform::Youtube,
            Some("EXAMPLE0001"),
            Some(15_000),
            false,
        )
        .unwrap();
        assert_eq!(probed.info.source_key, "youtube:EXAMPLE0001");
        assert_eq!(probed.info.title, "Sample Talk");
        assert_eq!(probed.info.duration_ms, 120_000);
        assert_eq!(probed.info.duration_precision, DurationPrecision::Approx);
        assert_eq!(probed.info.start_hint_ms, Some(15_000));
        assert!(probed.info.has_storyboard);
        let tracks = probed.info.subtitles.iter();
        assert_eq!(
            tracks
                .map(|t| (t.lang.as_str(), t.kind))
                .collect::<Vec<_>>(),
            [("ko", SubtitleKind::Auto), ("en", SubtitleKind::Manual)]
        );
        assert_eq!(probed.info.heatmap.as_ref().map(Vec::len), Some(2));
        assert_eq!(probed.info.short_edges, vec![1080]);
        assert_eq!(probed.info.preview_tier, crate::dto::PreviewTier::S);

        let mut registry = SourceRegistry::default();
        registry.insert(probed);
        assert!(registry.get_fresh("youtube:EXAMPLE0001").is_some());
        assert_eq!(
            registry.known_url("youtube:EXAMPLE0001"),
            Some((
                Platform::Youtube,
                "https://www.youtube.com/watch?v=EXAMPLE0001"
            ))
        );

        let same = |address: &str| normalize_url(address, UrlInputOrigin::Manual).unwrap();
        let again = same("https://youtu.be/EXAMPLE0001?t=42");
        let reused = registry.recent_lookup(&again).unwrap();
        assert_eq!(reused.start_hint_ms, Some(42_000));
        assert_eq!(reused.title, "Sample Talk");
        let other = same("https://youtu.be/EXAMPLE0002");
        assert!(registry.recent_lookup(&other).is_none());

        registry.expire("youtube:EXAMPLE0001");
        assert!(registry.get_fresh("youtube:EXAMPLE0001").is_none());
        assert!(registry.recent_lookup(&again).is_none());
        assert!(registry.get("youtube:EXAMPLE0001").is_some());

        let live = serde_json::to_vec(&json!({ "is_live": true })).unwrap();
        assert_eq!(
            parse_probe_json(&live, Platform::Youtube, None, None, false)
                .unwrap_err()
                .code,
            ErrorCode::SourceLiveUnsupported
        );

        assert_eq!(
            parse_probe_json(&bytes, Platform::X, Some("EXAMPLE0001"), None, false)
                .unwrap_err()
                .code,
            ErrorCode::UrlUnsupported
        );

        assert_eq!(
            parse_probe_json(&bytes, Platform::Youtube, Some("OTHERID0001"), None, false)
                .unwrap_err()
                .code,
            ErrorCode::UrlUnsupported
        );
    }
}
