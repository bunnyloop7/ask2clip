use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AppError;
use crate::edl::Aspect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Youtube,
    Tiktok,
    X,
    Threads,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Cut {
    Fast,
    Precise,
}

/// `"original"` or `{ "max_short_edge": 1080 }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Original,
    MaxShortEdge(#[ts(type = "2160 | 1440 | 1080 | 720 | 480")] ShortEdge),
}

impl Quality {
    /// For streams that are copied. Above 1080p, MP4 would cost picture quality.
    pub fn prefers_mp4(self) -> bool {
        matches!(self, Self::MaxShortEdge(edge) if edge <= ShortEdge::P1080)
    }
}

/// The largest size of an exported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TargetSize {
    Mb10,
    Mb25,
    Mb50,
}

impl TargetSize {
    fn megabytes(self) -> u64 {
        match self {
            Self::Mb10 => 10,
            Self::Mb25 => 25,
            Self::Mb50 => 50,
        }
    }

    pub fn bytes(self) -> u64 {
        self.megabytes() * 1_000_000
    }

    /// Longer clips would not get enough bits. `targetSizeMaxMs` in `packages/core` has the same
    /// limit.
    pub fn max_length_ms(self) -> u64 {
        self.megabytes() * 36_000
    }
}

/// The part of the picture that a quick export keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct Crop {
    pub aspect: Aspect,
    /// From 0 (left or top) to 1000 (right or bottom).
    pub position: u16,
}

/// What a quick export writes. `M4a`, `Mp3` and `Gif` need a range, `Png` a single time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    #[default]
    Video,
    M4a,
    Mp3,
    Gif,
    Png,
}

impl ExportFormat {
    /// The container of a video may still change to that of the source.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Video => "mp4",
            Self::M4a => "m4a",
            Self::Mp3 => "mp3",
            Self::Gif => "gif",
            Self::Png => "png",
        }
    }

    /// `GIF_MAX_MS` in `packages/core` has the same limit.
    pub fn max_length_ms(self) -> Option<u64> {
        (self == Self::Gif).then_some(15_000)
    }
}

/// The shorter side of a picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub enum ShortEdge {
    P480 = 480,
    P720 = 720,
    P1080 = 1080,
    P1440 = 1440,
    P2160 = 2160,
}

impl From<ShortEdge> for u32 {
    fn from(edge: ShortEdge) -> u32 {
        edge as u32
    }
}

impl TryFrom<u32> for ShortEdge {
    type Error = &'static str;

    fn try_from(pixels: u32) -> Result<Self, Self::Error> {
        [
            Self::P480,
            Self::P720,
            Self::P1080,
            Self::P1440,
            Self::P2160,
        ]
        .into_iter()
        .find(|&edge| u32::from(edge) == pixels)
        .ok_or("not an allowed short edge")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct SourceInfo {
    pub source_key: String,
    pub platform: Platform,
    pub url: String,
    pub media_id: String,
    pub title: String,
    pub channel: Option<String>,
    pub sibling_count: u32,
    pub duration_ms: u64,
    pub duration_precision: DurationPrecision,
    pub start_hint_ms: Option<u64>,
    pub thumb_token: Option<String>,
    pub has_storyboard: bool,
    pub subtitles: Vec<SubtitleTrack>,
    pub chapters: Vec<Chapter>,
    pub heatmap: Option<Vec<HeatmapPoint>>,
    pub short_edges: Vec<u32>,
    pub has_sdr: bool,
    pub has_hdr: bool,
    pub has_audio: bool,
    pub est_bytes: Option<u64>,
    /// Thousandths of a frame per second, as the platform states them.
    pub fps_milli: Option<u32>,
    pub original_container: Option<OriginalContainer>,
    pub preview_tier: PreviewTier,
    /// The lookup only worked with the user's cookies.
    pub login_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DurationPrecision {
    Approx,
    Exact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct SubtitleTrack {
    pub lang: String,
    pub kind: SubtitleKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleKind {
    Manual,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct Chapter {
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct HeatmapPoint {
    pub start_ms: u64,
    pub end_ms: u64,
    pub value_milli: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OriginalContainer {
    Mp4,
    Mkv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
pub enum PreviewTier {
    S,
    L,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct Candidate {
    pub source_key: String,
    pub title: String,
    pub channel: Option<String>,
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub view_count: Option<u64>,
    pub thumb_token: Option<String>,
    pub detail: CandidateDetail,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CandidateDetail {
    None,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// Only automatic captions say when each word starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub words: Option<Vec<CueWord>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct CueWord {
    pub start_ms: u64,
    /// The start of the next word, but at most 1.2 seconds after this one.
    pub end_ms: u64,
    /// With the space in front of it. All words together are the text of the cue.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Transcript,
    Chapter,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct Hit {
    pub kind: EvidenceKind,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub score: f64,
    pub matched_terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct StoryboardSprite {
    pub media_token: String,
    pub cols: u32,
    pub rows: u32,
    pub tile_w: u32,
    pub tile_h: u32,
    pub start_ms: u64,
    pub interval_ms: u64,
    pub count: u32,
}
