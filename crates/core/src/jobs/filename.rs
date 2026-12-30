use std::path::{Path, PathBuf};

use crate::dto::Platform;
use crate::storage::decompose_utc;
use crate::time::Speed;

pub const PARTIAL_SUFFIX: &str = ".ask2clip-partial";
const MAX_UTF16_UNITS: usize = 200;
const MAX_UTF8_BYTES: usize = 240;
const NUMBER_RESERVE: usize = 7;
const PARTIAL_STEM_MAX_BYTES: usize = 160;

const RESERVED_WINDOWS_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn clip_output_name(
    title: &str,
    platform: Platform,
    media_id: &str,
    range_ms: Option<(u64, u64)>,
    speed: Speed,
    ext: &str,
) -> String {
    let speed_part = match speed {
        Speed::NORMAL => String::new(),
        other => format!("_{}x", other.factor()),
    };
    let range_part = range_ms.map(|(in_ms, out_ms)| {
        format!("_{}-{}{speed_part}", format_hms(in_ms), format_hms(out_ms))
    });
    named("", title, platform, media_id, range_part, ext)
}

/// [`clip_output_name`] for a board clip saved on its own: its label, unless empty, leads the name.
pub fn board_clip_output_name(
    label: &str,
    title: &str,
    platform: Platform,
    media_id: &str,
    (in_ms, out_ms): (u64, u64),
    ext: &str,
) -> String {
    let range_part = Some(format!("_{}-{}", format_hms(in_ms), format_hms(out_ms)));
    named(label, title, platform, media_id, range_part, ext)
}

/// Like [`clip_output_name`], with the one time of a picture.
pub fn still_output_name(
    title: &str,
    platform: Platform,
    media_id: &str,
    at_ms: u64,
    ext: &str,
) -> String {
    let time_part = Some(format!("_{}", format_hms(at_ms)));
    named("", title, platform, media_id, time_part, ext)
}

fn named(
    label: &str,
    title: &str,
    platform: Platform,
    media_id: &str,
    time_part: Option<String>,
    ext: &str,
) -> String {
    let ext = sanitize_ext(ext);
    let suffix = match &time_part {
        Some(time) => format!("{time}.{ext}"),
        None => format!(".{ext}"),
    };
    let clean_title = sanitize_stem(title);
    let fallback = sanitize_stem(&format!("{}_{}", platform_name(platform), media_id));
    let fallback = if fallback.is_empty() {
        "clip".to_owned()
    } else {
        fallback
    };
    let base = if clean_title.is_empty() {
        fallback.clone()
    } else {
        clean_title
    };
    let label = label_stem(label, &suffix);
    let base = if label.is_empty() {
        base
    } else {
        format!("{label} - {base}")
    };
    build_limited_name(&base, &suffix, &fallback)
}

/// UTF-16 units and UTF-8 bytes left for the stem beside the suffix and a collision number.
fn stem_limits(suffix: &str) -> (usize, usize) {
    let suffix_utf16 = suffix.encode_utf16().count();
    (
        MAX_UTF16_UNITS.saturating_sub(suffix_utf16 + NUMBER_RESERVE),
        MAX_UTF8_BYTES.saturating_sub(suffix.len() + NUMBER_RESERVE),
    )
}

/// A label takes at most half of the stem, so it never pushes the title out.
fn label_stem(raw: &str, suffix: &str) -> String {
    let (max_utf16, max_utf8) = stem_limits(suffix);
    let clean = sanitize_stem(raw);
    // Spoken lines often start with "...", and a leading dot hides the file on macOS.
    let clean = clean.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    let short = truncate_both(clean, max_utf16 / 2, max_utf8 / 2);
    trim_trailing_dots_and_space(&short).to_owned()
}

pub fn composite_output_name(utc_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = decompose_utc(utc_secs);
    format!("ask2clip_{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}.mp4")
}

pub fn numbered_candidate(output_dir: &Path, final_name: &str, index: u32) -> PathBuf {
    if index <= 1 {
        return output_dir.join(final_name);
    }
    let (stem, ext) = split_ext(final_name);
    match ext {
        Some(ext) => output_dir.join(format!("{stem} ({index}).{ext}")),
        None => output_dir.join(format!("{stem} ({index})")),
    }
}

pub fn partial_path(output_dir: &Path, final_name: &str, job_id: &str) -> PathBuf {
    let safe_base = truncate_utf8_chars(final_name, PARTIAL_STEM_MAX_BYTES)
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let base = if safe_base.is_empty() {
        "clip"
    } else {
        safe_base
    };
    output_dir.join(format!("{base}.{job_id}{PARTIAL_SUFFIX}"))
}

fn build_limited_name(base: &str, suffix: &str, fallback: &str) -> String {
    let (max_utf16, max_utf8) = stem_limits(suffix);

    let mut stem = truncate_both(base, max_utf16, max_utf8);
    stem = trim_trailing_dots_and_space(&stem).to_owned();
    if stem.is_empty() {
        stem =
            trim_trailing_dots_and_space(&truncate_both(fallback, max_utf16, max_utf8)).to_owned();
    }
    if stem.is_empty() {
        stem = "clip".to_owned();
    }
    let mut candidate = format!("{stem}{suffix}");
    if is_reserved_windows_device(&candidate) {
        let prefixed = format!("_{stem}");
        let mut adjusted = truncate_both(&prefixed, max_utf16, max_utf8);
        adjusted = trim_trailing_dots_and_space(&adjusted).to_owned();
        if adjusted.is_empty() || adjusted == "_" {
            adjusted = "_clip".to_owned();
        }
        candidate = format!("{adjusted}{suffix}");
    }
    candidate
}

fn sanitize_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_forbidden_char(ch) {
            continue;
        }
        out.push(ch);
    }
    let trimmed = out.trim_start();
    trim_trailing_dots_and_space(trimmed).to_owned()
}

fn sanitize_ext(ext: &str) -> String {
    let cleaned: String = ext
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if cleaned.is_empty() {
        "mp4".to_owned()
    } else {
        cleaned
    }
}

fn is_forbidden_char(ch: char) -> bool {
    if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
        return true;
    }
    matches!(
        ch as u32,
        0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069
    )
}

fn trim_trailing_dots_and_space(text: &str) -> &str {
    text.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

fn is_reserved_windows_device(file_name: &str) -> bool {
    let head = file_name
        .split('.')
        .next()
        .unwrap_or(file_name)
        .trim_end_matches(' ');
    RESERVED_WINDOWS_NAMES
        .iter()
        .any(|reserved| head.eq_ignore_ascii_case(reserved))
}

fn truncate_both(text: &str, max_utf16: usize, max_utf8: usize) -> String {
    let mut utf16 = 0usize;
    let mut utf8 = 0usize;
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        let next16 = utf16 + ch.len_utf16();
        let next8 = utf8 + ch.len_utf8();
        if next16 > max_utf16 || next8 > max_utf8 {
            break;
        }
        utf16 = next16;
        utf8 = next8;
        end = idx + ch.len_utf8();
    }
    text[..end].to_owned()
}

fn truncate_utf8_chars(text: &str, max_bytes: usize) -> &str {
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        if idx + ch.len_utf8() > max_bytes {
            break;
        }
        end = idx + ch.len_utf8();
    }
    &text[..end]
}

fn split_ext(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    }
}

fn format_hms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}h{minutes:02}m{seconds:02}s")
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Youtube => "youtube",
        Platform::Tiktok => "tiktok",
        Platform::X => "x",
        Platform::Threads => "threads",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_reserved_names_ads_and_limits_length() {
        assert_eq!(
            clip_output_name(
                "CON",
                Platform::Youtube,
                "abc12345678",
                None,
                Speed::NORMAL,
                "mp4"
            ),
            "_CON.mp4"
        );
        assert_eq!(
            clip_output_name(
                "con.stream",
                Platform::Youtube,
                "abc12345678",
                None,
                Speed::NORMAL,
                "mp4"
            ),
            "_con.stream.mp4"
        );
        assert_eq!(
            clip_output_name("lpt9", Platform::X, "123", None, Speed::NORMAL, "mkv"),
            "_lpt9.mkv"
        );
        assert_eq!(
            clip_output_name(
                "file:ads/bad\\name*?...   ",
                Platform::Youtube,
                "abc",
                Some((615_999, 642_500)),
                Speed::NORMAL,
                "mp4"
            ),
            "fileadsbadname_00h10m15s-00h10m42s.mp4"
        );
        assert_eq!(
            clip_output_name(
                "///...   ",
                Platform::Tiktok,
                "7001",
                None,
                Speed::NORMAL,
                "mp4"
            ),
            "tiktok_7001.mp4"
        );
        let long_ko = "가".repeat(200);
        let generated = clip_output_name(
            &long_ko,
            Platform::Youtube,
            "id1",
            Some((0, 5000)),
            Speed::NORMAL,
            "mp4",
        );
        let numbered = numbered_candidate(Path::new("."), &generated, 9999);
        let name = numbered.file_name().unwrap().to_str().unwrap();
        assert!(name.encode_utf16().count() <= MAX_UTF16_UNITS);
        assert!(name.len() <= MAX_UTF8_BYTES);

        let partial = partial_path(Path::new("."), &generated, "01JEXAMPLE0000000000000001");
        assert!(partial.file_name().unwrap().len() <= 255);
    }

    #[test]
    fn another_speed_is_part_of_the_name() {
        let name = |range, pct| {
            let speed = Speed::new(pct).unwrap();
            clip_output_name("Title", Platform::Youtube, "abc", range, speed, "mp4")
        };
        let range = Some((41_000, 46_000));
        assert_eq!(name(range, 100), "Title_00h00m41s-00h00m46s.mp4");
        assert_eq!(name(range, 200), "Title_00h00m41s-00h00m46s_2x.mp4");
        assert_eq!(name(range, 50), "Title_00h00m41s-00h00m46s_0.5x.mp4");
        assert_eq!(name(range, 75), "Title_00h00m41s-00h00m46s_0.75x.mp4");
    }

    #[test]
    fn pictures_are_named_after_one_time() {
        assert_eq!(
            still_output_name("Title", Platform::Youtube, "abc", 615_999, "png"),
            "Title_00h10m15s.png"
        );
        assert_eq!(
            still_output_name("///", Platform::X, "123", 0, "png"),
            "x_123_00h00m00s.png"
        );
    }

    #[test]
    fn a_board_clip_label_leads_the_file_name() {
        let name = |label, title| {
            let range = (615_999, 642_500);
            board_clip_output_name(label, title, Platform::Youtube, "abc", range, "mp4")
        };
        assert_eq!(
            name("Label", "Title"),
            "Label - Title_00h10m15s-00h10m42s.mp4"
        );
        for no_label in ["", "   ", "/?*..."] {
            assert_eq!(name(no_label, "Title"), "Title_00h10m15s-00h10m42s.mp4");
        }
        assert_eq!(
            name(" ...What is a: \"pointer\"? ", "Title"),
            "What is a pointer - Title_00h10m15s-00h10m42s.mp4"
        );
        assert_eq!(
            name("Intro", "///"),
            "Intro - youtube_abc_00h10m15s-00h10m42s.mp4"
        );
        assert_eq!(
            name("con.x", "Title"),
            "_con.x - Title_00h10m15s-00h10m42s.mp4"
        );
    }

    #[test]
    fn a_long_label_leaves_room_for_title_times_and_number() {
        let times = "_00h00m00s-00h00m05s.mp4";
        let (max_utf16, max_utf8) = stem_limits(times);
        for (label, title) in [("a", "b"), ("가", "나"), ("😀", "t")] {
            let generated = board_clip_output_name(
                &label.repeat(120),
                &title.repeat(300),
                Platform::Youtube,
                "id1",
                (0, 5000),
                "mp4",
            );
            assert!(generated.ends_with(times), "{generated}");
            let (head, rest) = generated.split_once(" - ").unwrap();
            assert!(head.encode_utf16().count() <= max_utf16 / 2);
            assert!(head.len() <= max_utf8 / 2);
            assert!(rest.starts_with(title), "{generated}");

            let numbered = numbered_candidate(Path::new("."), &generated, 9999);
            let name = numbered.file_name().unwrap().to_str().unwrap();
            assert!(name.encode_utf16().count() <= MAX_UTF16_UNITS);
            assert!(name.len() <= MAX_UTF8_BYTES);
        }
    }

    #[test]
    fn composite_name_format() {
        assert_eq!(
            composite_output_name(1_798_070_400),
            "ask2clip_20261224_000000.mp4"
        );
    }
}
