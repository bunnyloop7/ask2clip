use std::collections::HashMap;
use std::fmt::Write;

use crate::dto::{Cue, Platform};
use crate::edl::{ClipEdl, Fps, Frame};
use crate::time::FrameRate;

pub fn format_srt_timestamp(ms: u64) -> String {
    let total_secs = ms / 1000;
    let millis = ms % 1000;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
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

pub fn generate_board_fcpxml(edl: &ClipEdl) -> String {
    let rate = match edl.export.composite.as_ref().map(|c| c.fps) {
        Some(Fps::Fixed { num, den }) => {
            FrameRate::new(num, den).unwrap_or_else(|| FrameRate::new(30, 1).unwrap())
        }
        _ => FrameRate::new(30, 1).unwrap(),
    };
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
        let label = if clip.label.trim().is_empty() {
            edl.sources
                .iter()
                .find(|s| s.source_id == clip.source_id)
                .map_or(clip.clip_id.as_str(), |s| s.title.as_str())
        } else {
            clip.label.as_str()
        };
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
        let safe_id = sanitize_media_token(&src.media_id);
        let rel_media = format!("{}_{safe_id}.mp4", platform_slug(src.platform));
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
}
