use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{ErrorCode, QuickPrefs, ToolId, ToolStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct Bootstrap {
    pub app_version: String,
    pub os: Os,
    pub locale: Locale,
    pub shortcut_global: String,
    pub shortcut_registered: bool,
    pub quick_prefs: QuickPrefs,
    pub onboarding_done: bool,
    /// `null` while AI is off.
    pub ai_destination: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Windows,
    Macos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    En,
    Zh,
    Ja,
    Ko,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct AppStatus {
    pub tools: Vec<ToolState>,
    pub features: Vec<FeatureState>,
    pub active_jobs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct ToolState {
    pub tool: ToolId,
    pub status: ToolStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct FeatureState {
    pub id: FeatureId,
    pub available: bool,
    /// Why the button is disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<ErrorCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FeatureId {
    Probe,
    YoutubeFull,
    CutFast,
    CutPrecise,
    Composite,
    HdrToSdr,
    Ai,
}
