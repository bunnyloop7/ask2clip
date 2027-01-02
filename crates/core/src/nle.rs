use std::collections::HashMap;
use std::fmt::Write;

use serde_json::{Value, json};

use crate::dto::{Cue, Platform};
use crate::edl::{Clip, ClipEdl, Fps, Frame, Source};
use crate::time::FrameRate;

pub fn format_srt_timestamp(ms: u64) -> String {
    format_timestamp(ms, ',')
}

pub fn format_vtt_timestamp(ms: u64) -> String {
    format_timestamp(ms, '.')
}

/// WebVTT cues cannot contain blank lines or the timing arrow `-->`.
fn sanitize_vtt_text(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(|line| {
            let cleaned: String = line.chars().filter(|ch| !ch.is_control()).collect();
            cleaned.trim().replace("-->", "-\u{200b}->")
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn generate_range_vtt(cues: &[Cue], in_ms: u64, out_ms: u64) -> String {
    if out_ms <= in_ms {
        return String::new();
    }
    let mut body = String::new();
    for cue in cues {
        if cue.end_ms <= in_ms || cue.start_ms >= out_ms {
            continue;
        }
        let text = sanitize_vtt_text(&cue.text);
        if text.is_empty() {
            continue;
        }
        let start = cue.start_ms.max(in_ms) - in_ms;
        let end = cue.end_ms.min(out_ms) - in_ms;
        if end <= start {
            continue;
        }
        let _ = writeln!(
            body,
            "{} --> {}\n{text}\n",
            format_vtt_timestamp(start),
            format_vtt_timestamp(end)
        );
    }
    if body.is_empty() {
        String::new()
    } else {
        format!("WEBVTT\n\n{body}")
    }
}

pub fn generate_board_vtt(edl: &ClipEdl, transcripts: &HashMap<String, Vec<Cue>>) -> String {
    let mut body = String::new();
    let mut timeline_ms = 0u64;

    for clip_id in &edl.sequence {
        let Some(clip) = edl.clips.iter().find(|c| c.clip_id == *clip_id) else {
            continue;
        };
        let clip_len = clip.out_ms.saturating_sub(clip.in_ms);
        let Some(src) = edl.sources.iter().find(|s| s.source_id == clip.source_id) else {
            timeline_ms = timeline_ms.saturating_add(clip_len);
            continue;
        };
        let key = format!("{}:{}", platform_slug(src.platform), src.media_id);
        if let Some(cues) = transcripts.get(&key) {
            for cue in cues {
                if cue.end_ms <= clip.in_ms || cue.start_ms >= clip.out_ms {
                    continue;
                }
                let text = sanitize_vtt_text(&cue.text);
                if text.is_empty() {
                    continue;
                }
                let start = timeline_ms.saturating_add(cue.start_ms.max(clip.in_ms) - clip.in_ms);
                let end = timeline_ms.saturating_add(cue.end_ms.min(clip.out_ms) - clip.in_ms);
                if end <= start {
                    continue;
                }
                let _ = writeln!(
                    body,
                    "{} --> {}\n{text}\n",
                    format_vtt_timestamp(start),
                    format_vtt_timestamp(end)
                );
            }
        }
        timeline_ms = timeline_ms.saturating_add(clip_len);
    }

    if body.is_empty() {
        String::new()
    } else {
        format!("WEBVTT\n\n{body}")
    }
}

fn otio_rational_time(frames: u64, fps: f64) -> Value {
    json!({
        "OTIO_SCHEMA": "RationalTime.1",
        "rate": fps,
        "value": frames as f64,
    })
}

fn otio_time_range(start_frames: u64, duration_frames: u64, fps: f64) -> Value {
    json!({
        "OTIO_SCHEMA": "TimeRange.1",
        "start_time": otio_rational_time(start_frames, fps),
        "duration": otio_rational_time(duration_frames, fps),
    })
}

/// The board as an OpenTimelineIO (`.otio`) JSON timeline. Media references use safe relative names only.
pub fn generate_board_otio(edl: &ClipEdl) -> String {
    let rate = board_rate(edl);
    let fps = f64::from(rate.num()) / f64::from(rate.den());
    let children: Vec<Value> = board_clips(edl)
        .map(|(clip, source)| {
            let start_frames = ms_to_frames_floor(clip.in_ms, rate);
            let dur_frames = rate.frames(clip.out_ms.saturating_sub(clip.in_ms));
            let avail_frames = rate.frames(source.duration_ms);
            json!({
                "OTIO_SCHEMA": "Clip.1",
                "name": one_line(clip_name(clip, source)),
                "source_range": otio_time_range(start_frames, dur_frames, fps),
                "media_reference": {
                    "OTIO_SCHEMA": "ExternalReference.1",
                    "name": one_line(&source.title),
                    "target_url": media_file_name(source),
                    "available_range": otio_time_range(0, avail_frames, fps),
                    "metadata": {
                        "platform": platform_slug(source.platform),
                        "source_url": source.url,
                    }
                },
                "metadata": {},
                "effects": [],
                "markers": [],
            })
        })
        .collect();

    let timeline = json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": one_line(&edl.edl_id),
        "global_start_time": otio_rational_time(0, fps),
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "name": "tracks",
            "children": [
                {
                    "OTIO_SCHEMA": "Track.1",
                    "name": "Video 1",
                    "kind": "Video",
                    "children": children,
                    "metadata": {},
                    "effects": [],
                    "markers": [],
                }
            ],
            "metadata": {},
            "effects": [],
            "markers": [],
        },
        "metadata": {},
    });
    let mut out = serde_json::to_string_pretty(&timeline).unwrap_or_else(|_| "{}".into());
    out.push('\n');
    out
}

fn format_timestamp(ms: u64, fraction_mark: char) -> String {
    let total_secs = ms / 1000;
    let millis = ms % 1000;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}{fraction_mark}{millis:03}")
}

pub fn generate_range_srt(cues: &[Cue], in_ms: u64, out_ms: u64) -> String {
    if out_ms <= in_ms {
        return String::new();
    }
    let mut out = String::new();
    let mut seq = 1usize;
    for cue in cues {
        if cue.end_ms <= in_ms || cue.start_ms >= out_ms {
            continue;
        }
        let text = cue.text.trim();
        if text.is_empty() {
            continue;
        }
        let start = cue.start_ms.max(in_ms) - in_ms;
        let end = cue.end_ms.min(out_ms) - in_ms;
        if end <= start {
            continue;
        }
        let _ = writeln!(
            out,
            "{seq}\n{} --> {}\n{text}\n",
            format_srt_timestamp(start),
            format_srt_timestamp(end)
        );
        seq += 1;
    }
    out
}

pub fn generate_board_srt(edl: &ClipEdl, transcripts: &HashMap<String, Vec<Cue>>) -> String {
    let mut out = String::new();
    let mut seq = 1usize;
    let mut timeline_ms = 0u64;

    for clip_id in &edl.sequence {
        let Some(clip) = edl.clips.iter().find(|c| c.clip_id == *clip_id) else {
            continue;
        };
        let clip_len = clip.out_ms.saturating_sub(clip.in_ms);
        let Some(src) = edl.sources.iter().find(|s| s.source_id == clip.source_id) else {
            timeline_ms = timeline_ms.saturating_add(clip_len);
            continue;
        };
        let key = format!("{}:{}", platform_slug(src.platform), src.media_id);
        if let Some(cues) = transcripts.get(&key) {
            for cue in cues {
                if cue.end_ms <= clip.in_ms || cue.start_ms >= clip.out_ms {
                    continue;
                }
                let text = cue.text.trim();
                if text.is_empty() {
                    continue;
                }
                let start = timeline_ms.saturating_add(cue.start_ms.max(clip.in_ms) - clip.in_ms);
                let end = timeline_ms.saturating_add(cue.end_ms.min(clip.out_ms) - clip.in_ms);
                if end <= start {
                    continue;
                }
                let _ = writeln!(
                    out,
                    "{seq}\n{} --> {}\n{text}\n",
                    format_srt_timestamp(start),
                    format_srt_timestamp(end)
                );
                seq += 1;
            }
        }
        timeline_ms = timeline_ms.saturating_add(clip_len);
    }

    out
}

/// The clips in playing order with their videos.
fn board_clips(edl: &ClipEdl) -> impl Iterator<Item = (&Clip, &Source)> {
    edl.sequence.iter().filter_map(|clip_id| {
        let clip = edl.clips.iter().find(|c| c.clip_id == *clip_id)?;
        let source = edl.sources.iter().find(|s| s.source_id == clip.source_id)?;
        Some((clip, source))
    })
}

/// The fixed frame rate of the composite, 30 frames per second otherwise.
fn board_rate(edl: &ClipEdl) -> FrameRate {
    let fixed = match edl.export.composite.as_ref().map(|c| c.fps) {
        Some(Fps::Fixed { num, den }) => FrameRate::new(num, den),
        _ => None,
    };
    fixed
        .or_else(|| FrameRate::new(30, 1))
        .expect("30 fps is an allowed rate")
}

fn clip_name<'a>(clip: &'a Clip, source: &'a Source) -> &'a str {
    if clip.label.trim().is_empty() {
        &source.title
    } else {
        &clip.label
    }
}

/// The name under which an NLE looks for the media of a video. Never a local path.
fn media_file_name(source: &Source) -> String {
    let safe_id = sanitize_media_token(&source.media_id);
    format!("{}_{safe_id}.mp4", platform_slug(source.platform))
}

/// Text on one line: line breaks become a space, other control characters are removed.
fn one_line(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .chars()
        .filter_map(|ch| match ch {
            '\n' => Some(' '),
            other => (!other.is_control()).then_some(other),
        })
        .collect()
}

/// RFC 4180.
fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

/// A cell of text that others wrote. A spreadsheet must not run it as a formula.
fn csv_text_cell(raw: &str) -> String {
    let text = one_line(raw);
    let starts_formula = |text: &str| text.trim_start().starts_with(['=', '+', '-', '@']);
    if raw.starts_with(['\t', '\r']) || starts_formula(raw) || starts_formula(&text) {
        csv_field(&format!("'{text}"))
    } else {
        csv_field(&text)
    }
}

/// The board as an edit list for spreadsheets, one row per clip.
pub fn generate_board_csv(edl: &ClipEdl) -> String {
    let mut out = String::from(
        "index,label,source_title,platform,url,in_time,out_time,duration,timeline_start,timeline_end\n",
    );
    let time = |ms| format_timestamp(ms, '.');
    let mut timeline_ms = 0u64;
    for (index, (clip, source)) in board_clips(edl).enumerate() {
        let length = clip.out_ms.saturating_sub(clip.in_ms);
        let end = timeline_ms.saturating_add(length);
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{}",
            index + 1,
            csv_text_cell(&clip.label),
            csv_text_cell(&source.title),
            platform_slug(source.platform),
            csv_field(&source.url),
            time(clip.in_ms),
            time(clip.out_ms),
            time(length),
            time(timeline_ms),
            time(end),
        );
        timeline_ms = end;
    }
    out
}

/// Non-drop-frame `HH:MM:SS:FF`. A rate such as 29.97 counts with the next whole number.
fn timecode(frames: u64, rate: FrameRate) -> String {
    let base = u64::from(rate.num().div_ceil(rate.den()));
    let secs = frames / base;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60,
        frames % base
    )
}

/// The board as a CMX 3600 edit decision list. Every video has its own reel.
pub fn generate_board_cmx_edl(edl: &ClipEdl) -> String {
    let rate = board_rate(edl);
    let mut out = format!("TITLE: {}\nFCM: NON-DROP FRAME\n", one_line(&edl.edl_id));
    let mut reels: Vec<&str> = Vec::new();
    let mut record = 0u64;
    for (index, (clip, source)) in board_clips(edl).enumerate() {
        let id = source.source_id.as_str();
        let reel = reels
            .iter()
            .position(|seen| *seen == id)
            .unwrap_or_else(|| {
                reels.push(id);
                reels.len() - 1
            });
        let reel = format!("SRC{:03}", reel + 1);
        let start = ms_to_frames_floor(clip.in_ms, rate);
        let length = rate.frames(clip.out_ms.saturating_sub(clip.in_ms));
        let end = record.saturating_add(length);
        let _ = writeln!(
            out,
            "{:03}  {reel:<8} V     C        {} {} {} {}\n* FROM CLIP NAME: {}\n* SOURCE FILE: {}",
            index + 1,
            timecode(start, rate),
            timecode(start.saturating_add(length), rate),
            timecode(record, rate),
            timecode(end, rate),
            one_line(clip_name(clip, source)),
            media_file_name(source),
        );
        record = end;
    }
    out
}

pub fn generate_board_fcpxml(edl: &ClipEdl) -> String {
    let rate = board_rate(edl);
    let (width, height) = match edl.export.composite.as_ref().map(|c| c.frame) {
        Some(Frame::Fixed { width, height, .. }) => (width, height),
        _ => (1920, 1080),
    };

    let mut used_sources = Vec::new();
    let mut source_ref_ids: HashMap<&str, String> = HashMap::new();
    for clip_id in &edl.sequence {
        if let Some(clip) = edl.clips.iter().find(|c| c.clip_id == *clip_id)
            && !source_ref_ids.contains_key(clip.source_id.as_str())
            && let Some(src) = edl.sources.iter().find(|s| s.source_id == clip.source_id)
        {
            let r_id = format!("r{}", used_sources.len() + 2);
            source_ref_ids.insert(src.source_id.as_str(), r_id.clone());
            used_sources.push((r_id, src));
        }
    }

    let mut spine_xml = String::new();
    let mut offset_frames = 0u64;
    for clip_id in &edl.sequence {
        let Some(clip) = edl.clips.iter().find(|c| c.clip_id == *clip_id) else {
            continue;
        };
        let Some(asset_ref) = source_ref_ids.get(clip.source_id.as_str()) else {
            continue;
        };
        let start_frames = ms_to_frames_floor(clip.in_ms, rate);
        let dur_frames = rate.frames(clip.out_ms.saturating_sub(clip.in_ms));
        let label = edl
            .sources
            .iter()
            .find(|s| s.source_id == clip.source_id)
            .map_or(clip.clip_id.as_str(), |s| clip_name(clip, s));
        let _ = writeln!(
            spine_xml,
            "            <asset-clip ref=\"{asset_ref}\" name=\"{}\" offset=\"{}\" start=\"{}\" duration=\"{}\" format=\"r1\" tcFormat=\"NDF\"/>",
            xml_escape(label),
            rational_time(offset_frames, rate),
            rational_time(start_frames, rate),
            rational_time(dur_frames, rate),
        );
        offset_frames = offset_frames.saturating_add(dur_frames);
    }

    let mut resources_xml = format!(
        "    <format id=\"r1\" name=\"FFVideoFormat{}x{}p\" frameDuration=\"{}/{}s\" width=\"{width}\" height=\"{height}\"/>\n",
        width,
        height,
        rate.den(),
        rate.num()
    );
    for (r_id, src) in used_sources {
        let dur_frames = rate.frames(src.duration_ms);
        let rel_media = media_file_name(src);
        let _ = writeln!(
            resources_xml,
            "    <asset id=\"{r_id}\" name=\"{}\" start=\"0s\" duration=\"{}\" hasVideo=\"1\" hasAudio=\"1\" format=\"r1\">\n      <media-rep kind=\"original-media\" src=\"{}\"/>\n    </asset>",
            xml_escape(&src.title),
            rational_time(dur_frames, rate),
            xml_escape(&rel_media),
        );
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE fcpxml>\n\
         <fcpxml version=\"1.10\">\n\
           <resources>\n\
         {resources_xml}  </resources>\n\
           <library>\n\
             <event name=\"ask2clip\">\n\
               <project name=\"{}\">\n\
                 <sequence format=\"r1\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\">\n\
                   <spine>\n\
         {spine_xml}          </spine>\n\
                 </sequence>\n\
               </project>\n\
             </event>\n\
           </library>\n\
         </fcpxml>\n",
        xml_escape(&edl.edl_id),
        rational_time(offset_frames, rate),
    )
}

fn platform_slug(platform: Platform) -> &'static str {
    match platform {
        Platform::Youtube => "youtube",
        Platform::Tiktok => "tiktok",
        Platform::X => "x",
        Platform::Threads => "threads",
    }
}

fn ms_to_frames_floor(ms: u64, rate: FrameRate) -> u64 {
    let prod = u128::from(ms) * u128::from(rate.num());
    let denom = u128::from(rate.den()) * 1000;
    u64::try_from(prod / denom).unwrap_or(u64::MAX)
}

fn rational_time(frames: u64, rate: FrameRate) -> String {
    if frames == 0 {
        return "0s".into();
    }
    let num = u128::from(frames) * u128::from(rate.den());
    let den = u128::from(rate.num());
    if num.is_multiple_of(den) {
        format!("{}s", num / den)
    } else {
        format!("{num}/{den}s")
    }
}

fn sanitize_media_token(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '_') {
        "clip".into()
    } else {
        cleaned
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{Cut, Quality};
    use crate::edl::{
        Aspect, AudioCodec, Clip, Composite, Container, ExportMode, ExportSettings, Fit, Origin,
        Source, VideoCodec,
    };

    fn sample_edl() -> ClipEdl {
        ClipEdl {
            schema: "ask2clip/clip-edl".into(),
            schema_version: 1,
            edl_id: "edl_TEST01".into(),
            rev: 1,
            sources: vec![Source {
                source_id: "src_1".into(),
                platform: Platform::Youtube,
                url: "https://www.youtube.com/watch?v=EXAMPLE0001".into(),
                media_id: "EXAMPLE0001".into(),
                title: "Talk & Demo <v1>".into(),
                duration_ms: 60_000,
                login_required: false,
            }],
            clips: vec![
                Clip {
                    clip_id: "clp_1".into(),
                    source_id: "src_1".into(),
                    in_ms: 10_000,
                    out_ms: 15_000,
                    origin: Origin::User,
                    label: "Intro <1>".into(),
                    ai: None,
                },
                Clip {
                    clip_id: "clp_2".into(),
                    source_id: "src_1".into(),
                    in_ms: 30_000,
                    out_ms: 34_000,
                    origin: Origin::User,
                    label: "Wrap".into(),
                    ai: None,
                },
            ],
            sequence: vec!["clp_1".into(), "clp_2".into()],
            export: ExportSettings {
                mode: ExportMode::Composite,
                cut: Cut::Precise,
                quality: Quality::Original,
                composite: Some(Composite {
                    frame: Frame::Fixed {
                        aspect: Aspect::Tall,
                        width: 1080,
                        height: 1920,
                    },
                    fps: Fps::Fixed {
                        num: 30000,
                        den: 1001,
                    },
                    fit: Fit::BlurPad,
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    container: Container::Mp4,
                }),
                normalize_loudness: None,
            },
        }
    }

    #[test]
    fn generates_remapped_board_srt_across_clips() {
        let edl = sample_edl();
        let mut map = HashMap::new();
        map.insert(
            "youtube:EXAMPLE0001".into(),
            vec![
                Cue {
                    start_ms: 9_000,
                    end_ms: 12_500,
                    text: "First line".into(),
                    words: None,
                },
                Cue {
                    start_ms: 31_000,
                    end_ms: 33_250,
                    text: "Second line".into(),
                    words: None,
                },
            ],
        );
        let srt = generate_board_srt(&edl, &map);
        assert!(srt.contains("1\n00:00:00,000 --> 00:00:02,500\nFirst line"));
        assert!(srt.contains("2\n00:00:06,000 --> 00:00:08,250\nSecond line"));
    }

    #[test]
    fn generates_escaped_rational_fcpxml_without_local_paths() {
        let edl = sample_edl();
        let xml = generate_board_fcpxml(&edl);
        assert!(xml.contains("<fcpxml version=\"1.10\">"));
        assert!(xml.contains("frameDuration=\"1001/30000s\""));
        assert!(xml.contains("name=\"Talk &amp; Demo &lt;v1&gt;\""));
        assert!(xml.contains("name=\"Intro &lt;1&gt;\""));
        assert!(xml.contains("src=\"youtube_EXAMPLE0001.mp4\""));
        assert!(!xml.contains("file:///"));
        assert_eq!(sanitize_media_token("../../evil:name?"), "______evil_name_");
        assert_eq!(sanitize_media_token("///"), "clip");
    }

    fn with_fps(mut edl: ClipEdl, fps: Fps) -> ClipEdl {
        edl.export.composite.as_mut().unwrap().fps = fps;
        edl
    }

    #[test]
    fn board_csv_quotes_fields_and_accumulates_the_timeline() {
        let mut edl = sample_edl();
        edl.clips[0].label = "Intro, \"one\"".into();
        edl.clips[1].label = "two\r\nlines\0\u{7}".into();
        edl.sources[0].title = "Talk, \"Demo\"".into();
        let row = "youtube,https://www.youtube.com/watch?v=EXAMPLE0001";
        assert_eq!(
            generate_board_csv(&edl),
            format!(
                "index,label,source_title,platform,url,in_time,out_time,duration,timeline_start,timeline_end\n\
                 1,\"Intro, \"\"one\"\"\",\"Talk, \"\"Demo\"\"\",{row},00:00:10.000,00:00:15.000,00:00:05.000,00:00:00.000,00:00:05.000\n\
                 2,two lines,\"Talk, \"\"Demo\"\"\",{row},00:00:30.000,00:00:34.000,00:00:04.000,00:00:05.000,00:00:09.000\n"
            )
        );
        assert_eq!(csv_field("a\nb"), "\"a\nb\"");
        assert_eq!(csv_field("a\rb"), "\"a\rb\"");
        assert_eq!(csv_field("plain"), "plain");
    }

    #[test]
    fn board_csv_neutralizes_spreadsheet_formulas() {
        for (raw, cell) in [
            ("=SUM(A1)", "'=SUM(A1)"),
            ("+1", "'+1"),
            ("-1", "'-1"),
            ("@cmd", "'@cmd"),
            ("  =1", "'  =1"),
            ("\t1", "'1"),
            ("\r1", "'1"),
            ("\0=1", "'=1"),
            ("\n=1", "' =1"),
            (
                "=HYPERLINK(\"u\",\"n\")",
                "\"'=HYPERLINK(\"\"u\"\",\"\"n\"\")\"",
            ),
            ("a=1", "a=1"),
        ] {
            assert_eq!(csv_text_cell(raw), cell, "{raw:?}");
        }
        let mut edl = sample_edl();
        edl.clips[0].label = "=SUM(A1)".into();
        edl.sources[0].title = "@title".into();
        assert!(generate_board_csv(&edl).contains("1,'=SUM(A1),'@title,youtube,"));
    }

    #[test]
    fn board_cmx_edl_numbers_reels_and_counts_frames() {
        let edl = with_fps(sample_edl(), Fps::Fixed { num: 24, den: 1 });
        assert_eq!(
            generate_board_cmx_edl(&edl),
            "TITLE: edl_TEST01\n\
             FCM: NON-DROP FRAME\n\
             001  SRC001   V     C        00:00:10:00 00:00:15:00 00:00:00:00 00:00:05:00\n\
             * FROM CLIP NAME: Intro <1>\n\
             * SOURCE FILE: youtube_EXAMPLE0001.mp4\n\
             002  SRC001   V     C        00:00:30:00 00:00:34:00 00:00:05:00 00:00:09:00\n\
             * FROM CLIP NAME: Wrap\n\
             * SOURCE FILE: youtube_EXAMPLE0001.mp4\n"
        );

        // 29.97 frames per second are counted with a base of 30, without dropped numbers.
        let ntsc = generate_board_cmx_edl(&sample_edl());
        assert!(ntsc.contains("00:00:09:29 00:00:14:29 00:00:00:00 00:00:05:00"));
        assert!(ntsc.contains("00:00:29:29 00:00:33:29 00:00:05:00 00:00:09:00"));

        let thirty = generate_board_cmx_edl(&with_fps(sample_edl(), Fps::MatchFirstClip));
        assert!(thirty.contains("00:00:10:00 00:00:15:00 00:00:00:00 00:00:05:00"));

        let mut late = with_fps(sample_edl(), Fps::Fixed { num: 24, den: 1 });
        late.sources[0].duration_ms = 4_000_000;
        late.clips[0].in_ms = 3_661_500;
        late.clips[0].out_ms = 3_666_500;
        assert!(generate_board_cmx_edl(&late).contains("01:01:01:12 01:01:06:12"));
    }

    #[test]
    fn board_exports_name_each_source_once_and_hold_no_local_path() {
        let mut edl = sample_edl();
        let mut second = edl.sources[0].clone();
        second.source_id = "src_2".into();
        second.platform = Platform::X;
        second.media_id = "20_2".into();
        second.url = "https://x.com/i/status/20/video/2".into();
        second.title = "Second\nsource".into();
        edl.sources.push(second);
        let mut third = edl.clips[0].clone();
        third.clip_id = "clp_3".into();
        third.source_id = "src_2".into();
        third.label = "  ".into();
        edl.clips.push(third);
        edl.sequence = vec!["clp_3".into(), "clp_1".into(), "clp_3".into()];

        let cmx = generate_board_cmx_edl(&edl);
        assert!(cmx.contains("001  SRC001   V"));
        assert!(cmx.contains("002  SRC002   V"));
        assert!(cmx.contains("003  SRC001   V"));
        assert!(cmx.contains("* FROM CLIP NAME: Second source\n* SOURCE FILE: x_20_2.mp4\n"));
        let csv = generate_board_csv(&edl);
        assert!(csv.contains("1,  ,Second source,x,https://x.com/i/status/20/video/2,"));
        let otio = generate_board_otio(&edl);
        for text in [cmx, csv, otio] {
            assert!(!text.contains("file:") && !text.contains('\r'));
            assert!(!text.contains("/Users/") && !text.contains(":\\"));
        }
    }

    #[test]
    fn generates_remapped_board_vtt_and_neutralizes_cue_arrows() {
        let edl = sample_edl();
        let mut map = HashMap::new();
        map.insert(
            "youtube:EXAMPLE0001".into(),
            vec![
                Cue {
                    start_ms: 9_000,
                    end_ms: 12_500,
                    text: "Line one\n\nA --> B\0".into(),
                    words: None,
                },
                Cue {
                    start_ms: 31_000,
                    end_ms: 33_250,
                    text: "Second line".into(),
                    words: None,
                },
            ],
        );
        let vtt = generate_board_vtt(&edl, &map);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:00.000 --> 00:00:02.500\nLine one\nA -\u{200b}-> B\n\n"));
        assert!(vtt.contains("00:00:06.000 --> 00:00:08.250\nSecond line\n"));
        assert!(!vtt.contains('\0'));
        assert!(generate_board_vtt(&edl, &HashMap::new()).is_empty());
        // Non-overlapping or whitespace-only cues must yield empty string (no lone WEBVTT header).
        let mut non_overlapping = HashMap::new();
        non_overlapping.insert(
            "youtube:EXAMPLE0001".into(),
            vec![
                Cue {
                    start_ms: 0,
                    end_ms: 5_000,
                    text: "Outside range".into(),
                    words: None,
                },
                Cue {
                    start_ms: 10_500,
                    end_ms: 11_000,
                    text: "   \n\t  ".into(),
                    words: None,
                },
            ],
        );
        assert!(generate_board_vtt(&edl, &non_overlapping).is_empty());
        assert!(
            generate_range_vtt(&map["youtube:EXAMPLE0001"], 10_000, 12_500)
                .starts_with("WEBVTT\n\n")
        );
    }

    #[test]
    fn generates_valid_otio_json_with_rational_times_and_safe_media_refs() {
        let edl = with_fps(sample_edl(), Fps::Fixed { num: 24, den: 1 });
        let raw = generate_board_otio(&edl);
        let parsed: Value = serde_json::from_str(&raw).expect("valid otio json");
        assert_eq!(parsed["OTIO_SCHEMA"], "Timeline.1");
        assert_eq!(parsed["name"], "edl_TEST01");
        let clips = parsed["tracks"]["children"][0]["children"]
            .as_array()
            .expect("track children");
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0]["OTIO_SCHEMA"], "Clip.1");
        assert_eq!(clips[0]["name"], "Intro <1>");
        assert_eq!(clips[0]["source_range"]["start_time"]["value"], 240.0);
        assert_eq!(clips[0]["source_range"]["duration"]["value"], 120.0);
        assert_eq!(clips[0]["source_range"]["duration"]["rate"], 24.0);
        assert_eq!(
            clips[0]["media_reference"]["target_url"],
            "youtube_EXAMPLE0001.mp4"
        );
        assert_eq!(clips[1]["source_range"]["start_time"]["value"], 720.0);
        assert_eq!(clips[1]["source_range"]["duration"]["value"], 96.0);

        // 29.97fps (30000/1001) keeps exact rational fps float and whole-frame counts; blank label falls back to source title.
        let mut ntsc_edl = sample_edl();
        ntsc_edl.clips[0].label = "   ".into();
        let ntsc: Value = serde_json::from_str(&generate_board_otio(&ntsc_edl)).expect("valid");
        let ntsc_clips = ntsc["tracks"]["children"][0]["children"]
            .as_array()
            .expect("ntsc clips");
        let expected_rate = 30000.0 / 1001.0;
        assert_eq!(ntsc_clips[0]["name"], "Talk & Demo <v1>");
        assert!(
            (ntsc_clips[0]["source_range"]["duration"]["rate"]
                .as_f64()
                .unwrap()
                - expected_rate)
                .abs()
                < 1e-9
        );
        assert_eq!(
            ntsc_clips[0]["source_range"]["start_time"]["value"]
                .as_f64()
                .unwrap()
                .fract(),
            0.0
        );
        assert_eq!(
            ntsc_clips[0]["source_range"]["duration"]["value"]
                .as_f64()
                .unwrap()
                .fract(),
            0.0
        );
    }
}
