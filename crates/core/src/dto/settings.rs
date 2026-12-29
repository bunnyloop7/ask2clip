use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{Cut, Locale, Quality, ToolId};

/// `settings.json` (docs/02 §8.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Settings {
    #[ts(type = "1")]
    pub schema_version: u32,
    pub locale: Locale,
    pub onboarding: Onboarding,
    pub autostart: bool,
    pub shortcut_global: String,
    pub output_dir: Option<String>,
    pub quick_prefs: QuickPrefs,
    pub detect: DetectSettings,
    pub cookies: CookieFiles,
    pub tools: ToolSettings,
    pub cache: CacheLimits,
    pub ai: AiSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Onboarding {
    pub completed: bool,
    pub responsible_use_version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct QuickPrefs {
    pub cut: Cut,
    pub quality: Quality,
    /// Put the file of a finished quick export on the clipboard.
    pub copy_when_done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DetectSettings {
    pub address_bar: bool,
}

/// A file path on disk. The WebView only ever gets the masked file name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CookieFiles {
    pub youtube: Option<String>,
    pub tiktok: Option<String>,
    pub x: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ToolSettings {
    pub js_runtime: JsRuntime,
    pub pinned_paths: BTreeMap<ToolId, String>,
    pub allow_remote_components: bool,
    pub check_updates_weekly: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JsRuntime {
    Deno,
    Node,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CacheLimits {
    pub sources_max_bytes: u64,
    pub proxies_max_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AiSettings {
    pub mode: AiMode,
    #[ts(
        type = "\"anthropic\" | \"openai\" | \"openai_compatible\" | \"gemini\" | \"ollama\" | `cli:${string}` | null"
    )]
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub token_budget: u32,
}

/// `Api` is Mode 1 and `Cli` is Mode 2 of docs/03 §4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AiMode {
    Off,
    Api,
    Cli,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            locale: Locale::En,
            onboarding: Onboarding {
                completed: false,
                responsible_use_version: 0,
            },
            autostart: false,
            shortcut_global: if cfg!(target_os = "macos") {
                "Ctrl+Option+C".into()
            } else {
                "Ctrl+Alt+C".into()
            },
            output_dir: None,
            quick_prefs: QuickPrefs {
                cut: Cut::Fast,
                quality: Quality::Original,
                copy_when_done: false,
            },
            detect: DetectSettings { address_bar: true },
            cookies: CookieFiles {
                youtube: None,
                tiktok: None,
                x: None,
            },
            tools: ToolSettings {
                js_runtime: JsRuntime::Deno,
                pinned_paths: BTreeMap::new(),
                allow_remote_components: false,
                check_updates_weekly: false,
            },
            cache: CacheLimits {
                sources_max_bytes: 5 << 30,
                proxies_max_bytes: 2 << 30,
            },
            ai: AiSettings {
                mode: AiMode::Off,
                provider: None,
                model: None,
                base_url: None,
                token_budget: 8000,
            },
        }
    }
}
