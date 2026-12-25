//! The Clip EDL document and its rules (docs/02 §3).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::dto::{AppError, Cut, ErrorCode, EvidenceKind, Platform, Quality, ShortEdge};
use crate::geometry::{Ratio, output_size};
use crate::schema::{Contract, Violation, read};
use crate::source::is_canonical_url;

pub const SCHEMA_VERSION: u64 = 1;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MIN_CLIP_MS: u64 = 500;
pub const MAX_CLIP_MS: u64 = 30 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ClipEdl {
    #[ts(type = "\"ask2clip/clip-edl\"")]
    pub schema: String,
    #[ts(type = "1")]
    pub schema_version: u64,
    pub edl_id: String,
    pub rev: u64,
    pub sources: Vec<Source>,
    pub clips: Vec<Clip>,
    /// Every clip ID once, in playing order.
    pub sequence: Vec<String>,
    pub export: ExportSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Source {
    pub source_id: String,
    pub platform: Platform,
    pub url: String,
    pub media_id: String,
    pub title: String,
    pub duration_ms: u64,
    pub login_required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Clip {
    pub clip_id: String,
    pub source_id: String,
    pub in_ms: u64,
    pub out_ms: u64,
    pub origin: Origin,
    pub label: String,
    pub ai: Option<AiNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Ai,
    User,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AiNote {
    pub reason: String,
    pub confidence: f64,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Evidence {
    pub kind: EvidenceKind,
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ExportSettings {
    pub mode: ExportMode,
    pub cut: Cut,
    pub quality: Quality,
    /// Kept but unused while `mode` is `individual`.
    pub composite: Option<Composite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub normalize_loudness: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExportMode {
    Individual,
    Composite,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Composite {
    pub frame: Frame,
    pub fps: Fps,
    pub fit: Fit,
    pub video_codec: VideoCodec,
    pub audio_codec: AudioCodec,
    pub container: Container,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Frame {
    Fixed {
        aspect: Aspect,
        width: u32,
        height: u32,
    },
    MatchFirstClip {
        #[ts(type = "2160 | 1440 | 1080 | 720 | 480")]
        short_edge: ShortEdge,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum Aspect {
    #[serde(rename = "16:9")]
    Wide,
    #[serde(rename = "9:16")]
    Tall,
    #[serde(rename = "1:1")]
    Square,
    #[serde(rename = "4:5")]
    Portrait,
}

impl Aspect {
    pub fn ratio(self) -> Ratio {
        match self {
            Self::Wide => (16, 9),
            Self::Tall => (9, 16),
            Self::Square => (1, 1),
            Self::Portrait => (4, 5),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fps {
    Fixed { num: u32, den: u32 },
    MatchFirstClip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    BlurPad,
    Letterbox,
    CropCenter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    Aac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    Mp4,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EdlError {
    #[error("the document was made by a newer version")]
    NewerVersion,
    #[error(transparent)]
    Invalid(#[from] Violation),
}

impl From<EdlError> for AppError {
    fn from(error: EdlError) -> Self {
        AppError {
            code: match error {
                EdlError::NewerVersion => ErrorCode::EdlVersionUnsupported,
                EdlError::Invalid(_) => ErrorCode::EdlInvalid,
            },
            retryable: false,
            detail_redacted: error.to_string(),
        }
    }
}

/// Reads a whole document. Nothing is repaired or read in part.
pub fn parse(bytes: &[u8]) -> Result<ClipEdl, EdlError> {
    let document = read(bytes, MAX_BYTES)?;
    if document["schema"] == "ask2clip/clip-edl"
        && document["schema_version"]
            .as_u64()
            .is_some_and(|version| version > SCHEMA_VERSION)
    {
        return Err(EdlError::NewerVersion);
    }
    let edl = Contract::ClipEdl.decode(document)?;
    check_meaning(&edl)?;
    Ok(edl)
}

/// Checks an edited document the way it will be checked when it is read back from disk.
pub fn validate(edl: &ClipEdl) -> Result<(), EdlError> {
    let bytes = serde_json::to_vec(edl).map_err(|_| Violation::new("", "json"))?;
    parse(&bytes).map(|_| ())
}

/// The rules that need several fields at once.
fn check_meaning(edl: &ClipEdl) -> Result<(), Violation> {
    let ensure = |ok: bool, at: String, rule: &str| {
        if ok {
            Ok(())
        } else {
            Err(Violation::new(at, rule))
        }
    };

    let mut durations = HashMap::new();
    for (i, source) in edl.sources.iter().enumerate() {
        let at = |field: &str| format!("/sources/{i}/{field}");
        let previous = durations.insert(source.source_id.as_str(), source.duration_ms);
        ensure(previous.is_none(), at("source_id"), "duplicate")?;
        ensure(
            is_canonical_url(source.platform, &source.media_id, &source.url),
            at("url"),
            "not_canonical",
        )?;
        ensure(is_safe_text(&source.title), at("title"), "unsafe_text")?;
    }

    let mut clip_ids = HashSet::new();
    for (i, clip) in edl.clips.iter().enumerate() {
        let at = |field: &str| format!("/clips/{i}/{field}");
        ensure(clip_ids.insert(&clip.clip_id), at("clip_id"), "duplicate")?;
        let Some(&duration_ms) = durations.get(clip.source_id.as_str()) else {
            return Err(Violation::new(at("source_id"), "unknown_source"));
        };
        ensure(clip.in_ms < clip.out_ms, at("out_ms"), "order")?;
        ensure(clip.out_ms <= duration_ms, at("out_ms"), "outside_source")?;
        let length = clip.out_ms - clip.in_ms;
        ensure(length >= MIN_CLIP_MS, at("out_ms"), "too_short")?;
        ensure(length <= MAX_CLIP_MS, at("out_ms"), "too_long")?;
        ensure(is_safe_text(&clip.label), at("label"), "unsafe_text")?;
        if let Some(note) = &clip.ai {
            ensure(is_safe_text(&note.reason), at("ai/reason"), "unsafe_text")?;
            for (j, evidence) in note.evidence.iter().enumerate() {
                ensure(
                    evidence.at_ms <= duration_ms,
                    at(&format!("ai/evidence/{j}/at_ms")),
                    "outside_source",
                )?;
            }
        }
    }

    let listed: HashSet<_> = edl.sequence.iter().collect();
    ensure(
        listed == clip_ids && edl.sequence.len() == edl.clips.len(),
        "/sequence".into(),
        "not_a_permutation",
    )?;

    if let Some(Composite {
        frame: Frame::Fixed {
            aspect,
            width,
            height,
        },
        ..
    }) = edl.export.composite
    {
        ensure(
            output_size(aspect.ratio(), width.min(height)) == Some((width, height)),
            "/export/composite/frame".into(),
            "aspect_size",
        )?;
    }
    Ok(())
}

/// No control characters and no invisible characters that reorder text.
fn is_safe_text(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}
