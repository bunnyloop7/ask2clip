//! docs/03 §3.3, `ffprobe`: arguments and output.

use std::path::Path;

use serde::Deserialize;

use super::{Args, from_ms as seconds};
use crate::time::{SourceFrame, TimeBase};

/// Frames are listed this far around a cut, to find the key frame and the frame on screen.
const MARGIN_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    Video,
    Audio,
}

/// For [`read_info`].
pub fn info(file: &Path) -> Args {
    Args::new(["-v", "error", "-of", "json"])
        .with(["-show_format", "-show_streams"])
        .value(file)
}

/// For [`read_frames`]. `around` is a cut in milliseconds of the file's own clock; `None` lists the
/// whole file.
pub fn frames(file: &Path, around: Option<(u64, u64)>) -> Args {
    let mut args = packets("v:0", "packet=pts,duration,flags");
    if let Some((from_ms, to_ms)) = around {
        let from = from_ms.saturating_sub(MARGIN_MS);
        let range = format!("{}%{}", seconds(from), seconds(to_ms + MARGIN_MS));
        args = args.option("-read_intervals", range);
    }
    args.value(file)
}

/// For [`read_span`].
pub fn span(file: &Path, stream: StreamKind) -> Args {
    let stream = match stream {
        StreamKind::Video => "v:0",
        StreamKind::Audio => "a:0",
    };
    packets(stream, "packet=pts,duration").value(file)
}

fn packets(stream: &str, entries: &str) -> Args {
    Args::new(["-v", "error", "-select_streams", stream]).with([
        "-show_entries",
        entries,
        "-of",
        "csv=p=0",
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    /// FFmpeg cannot seek to a frame in such a file. It has to be copied into an MP4 file first.
    pub is_mpeg_ts: bool,
    /// MKV or WebM.
    pub is_matroska: bool,
    pub start_us: Option<i64>,
    pub duration_us: Option<i64>,
    pub video: Vec<VideoStream>,
    pub audio: Vec<AudioStream>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStream {
    pub codec: String,
    /// Stored size, before `pixel_ratio` and `rotation` apply.
    pub size: (u32, u32),
    /// `(0, 1)` if unknown.
    pub pixel_ratio: (u32, u32),
    /// Degrees, in either direction.
    pub rotation: i32,
    pub time_base: TimeBase,
    /// `(0, 0)` if unknown.
    pub average_rate: (u32, u32),
    pub pixel_format: Option<String>,
    pub colors: ColorTags,
    pub start_us: Option<i64>,
    pub duration_us: Option<i64>,
}

/// `None` where the file does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColorTags {
    pub matrix: Option<String>,
    pub transfer: Option<String>,
    pub primaries: Option<String>,
    pub range: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStream {
    pub codec: String,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub start_us: Option<i64>,
    pub duration_us: Option<i64>,
}

/// `None` if the output is not what `ffprobe` prints for a media file.
pub fn read_info(json: &[u8]) -> Option<MediaInfo> {
    let Report { format, streams } = serde_json::from_slice(json).ok()?;
    let mut info = MediaInfo {
        is_mpeg_ts: format.format_name == "mpegts",
        is_matroska: format.format_name.starts_with("matroska"),
        start_us: micros(&format.start_time),
        duration_us: micros(&format.duration),
        video: Vec::new(),
        audio: Vec::new(),
    };
    for stream in streams {
        let (start_us, duration_us) = (micros(&stream.start_time), micros(&stream.duration));
        let codec = stream.codec_name.unwrap_or_default();
        match stream.codec_type.as_deref() {
            Some("video") => info.video.push(VideoStream {
                codec,
                size: (stream.width?, stream.height?),
                pixel_ratio: pair(&stream.sample_aspect_ratio, ':').unwrap_or((0, 1)),
                rotation: stream
                    .side_data_list
                    .iter()
                    .find_map(|data| data.rotation)
                    .or_else(|| stream.tags.rotate.as_ref()?.parse().ok())
                    .map_or(0, |degrees| degrees.round() as i32),
                time_base: pair(&stream.time_base, '/').map(|(num, den)| TimeBase { num, den })?,
                average_rate: pair(&stream.avg_frame_rate, '/').unwrap_or((0, 0)),
                pixel_format: stream.pix_fmt,
                colors: ColorTags {
                    matrix: known(stream.color_space),
                    transfer: known(stream.color_transfer),
                    primaries: known(stream.color_primaries),
                    range: known(stream.color_range),
                },
                start_us,
                duration_us,
            }),
            Some("audio") => info.audio.push(AudioStream {
                codec,
                sample_rate: stream.sample_rate.and_then(|rate| rate.parse().ok()),
                channels: stream.channels,
                start_us,
                duration_us,
            }),
            _ => {}
        }
    }
    Some(info)
}

/// The frames that a player shows, in file order. `None` if one of them has no time.
pub fn read_frames(csv: &str) -> Option<Vec<SourceFrame>> {
    let mut frames = Vec::new();
    for line in csv.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.trim().split(',');
        let (pts, duration, flags) = (fields.next()?, fields.next()?, fields.next()?);
        if !flags.contains('D') {
            frames.push(SourceFrame {
                pts: pts.parse().ok()?,
                duration: duration.parse().unwrap_or(0),
            });
        }
    }
    Some(frames)
}

pub fn read_keyframe_before_ms(csv: &str, time_base: TimeBase, in_ms: u64) -> Option<u64> {
    if time_base.den == 0 {
        return None;
    }
    let mut latest_ms: Option<u64> = None;
    for line in csv.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.trim().split(',');
        let (Some(pts_s), Some(_dur), Some(flags)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if flags.contains('D') || !flags.contains('K') {
            continue;
        }
        let Ok(pts) = pts_s.parse::<i64>() else {
            continue;
        };
        let ms_i128 =
            (i128::from(pts) * i128::from(time_base.num) * 1000) / i128::from(time_base.den);
        if let Ok(ms) = u64::try_from(ms_i128.max(0))
            && ms <= in_ms
        {
            latest_ms = Some(latest_ms.map_or(ms, |prev| prev.max(ms)));
        }
    }
    latest_ms
}

/// Start and end of a stream in ticks. MKV files do not store them.
pub fn read_span(csv: &str) -> Option<(i64, i64)> {
    let times = csv.lines().filter_map(|line| {
        let mut fields = line.trim().split(',');
        let pts: i64 = fields.next()?.parse().ok()?;
        let duration: i64 = fields.next()?.parse().unwrap_or(0);
        Some((pts, pts.saturating_add(duration)))
    });
    times.reduce(|(start, end), (from, to)| (start.min(from), end.max(to)))
}

#[derive(Deserialize)]
struct Report {
    format: Format,
    streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct Format {
    format_name: String,
    start_time: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    sample_aspect_ratio: Option<String>,
    time_base: Option<String>,
    avg_frame_rate: Option<String>,
    pix_fmt: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    color_range: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    start_time: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
    #[serde(default)]
    tags: Tags,
}

#[derive(Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

#[derive(Default, Deserialize)]
struct Tags {
    rotate: Option<String>,
}

fn known(tag: Option<String>) -> Option<String> {
    tag.filter(|tag| tag != "unknown")
}

fn pair(text: &Option<String>, separator: char) -> Option<(u32, u32)> {
    let (left, right) = text.as_ref()?.split_once(separator)?;
    Some((left.parse().ok()?, right.parse().ok()?))
}

/// Decimal seconds without a detour through floating point.
fn micros(text: &Option<String>) -> Option<i64> {
    let text = text.as_ref()?;
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, text.as_str()),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole: u32 = whole.parse().ok()?;
    let fraction: i64 = format!("{fraction:0<6}")[..6].parse().ok()?;
    Some(sign * (i64::from(whole) * 1_000_000 + fraction))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds() {
        let micros = |text: &str| micros(&Some(text.to_owned()));
        assert_eq!(micros("615.250000"), Some(615_250_000));
        assert_eq!(micros("-0.021333"), Some(-21_333));
        assert_eq!(micros("12"), Some(12_000_000));
        assert_eq!(micros("1.5"), Some(1_500_000));
        assert_eq!(micros("0.1234567"), Some(123_456));
        for text in ["N/A", "", "-", "1.2.3", "1e3", "1.-5", "--1"] {
            assert_eq!(micros(text), None, "{text}");
        }
    }

    #[test]
    fn frame_lists() {
        let frame = |pts, duration| SourceFrame { pts, duration };
        let csv = "-1024,512,KD_\r\n0,512,K__,\r\n1024,512,___\r\n512,N/A,___\r\n\r\n";
        let shown = vec![frame(0, 512), frame(1024, 512), frame(512, 0)];
        assert_eq!(read_frames(csv), Some(shown));
        assert_eq!(read_frames(""), Some(Vec::new()));
        assert_eq!(read_frames("N/A,512,K__\n"), None);
        assert_eq!(read_frames("0,512\n"), None);

        assert_eq!(read_span("20,20\n-7,20\n41,21\nN/A,5\n"), Some((-7, 62)));
        assert_eq!(read_span(""), None);
    }

    #[test]
    fn broken_reports() {
        for json in [
            "",
            "{}",
            r#"{"streams":[],"format":{}}"#,
            r#"{"streams":[{"codec_type":"video"}],"format":{"format_name":"mpegts"}}"#,
        ] {
            assert_eq!(read_info(json.as_bytes()), None, "{json}");
        }
    }
}
