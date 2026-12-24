use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolId {
    YtDlp,
    Ffmpeg,
    Ffprobe,
    Deno,
    Node,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ready,
    Degraded,
    Missing,
    UnsupportedVersion,
    Rejected,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ToolReport {
    pub tool: ToolId,
    pub status: ToolStatus,
    pub version: Option<String>,
    pub found_by: Option<FoundBy>,
    pub display_path: Option<String>,
    pub manager: Option<ToolManager>,
    pub missing_features: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub encoders: Option<Vec<EncoderCheck>>,
    pub license: String,
    pub homepage: LinkId,
    pub last_good_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FoundBy {
    Pinned,
    Path,
    KnownDir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolManager {
    Winget,
    Brew,
    Standalone,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct EncoderCheck {
    pub name: String,
    pub ok: bool,
}

/// The only pages the app opens in the browser. The addresses stay in Rust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LinkId {
    YtDlp,
    Ffmpeg,
    Deno,
    Node,
    AppReleases,
}
