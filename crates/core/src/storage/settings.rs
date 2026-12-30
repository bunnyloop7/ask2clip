use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::dto::{
    AiMode, AiSettings, AppError, CacheLimits, CookieFiles, Cut, DetectSettings, ErrorCode,
    JsRuntime, Onboarding, Quality, QuickPrefs, Settings, ToolId, ToolSettings,
};
use crate::storage::atomic::{quarantine_corrupt, write_atomic};
use crate::storage::now_compact_timestamp;

pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub warnings: Vec<String>,
    pub existed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetSettings {
    pub settings: Settings,
    pub quarantined_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<LoadedSettings, AppError> {
        if !self.path.exists() {
            return Ok(LoadedSettings {
                settings: Settings::default(),
                warnings: Vec::new(),
                existed: false,
            });
        }
        let bytes = fs::read(&self.path).map_err(|_| unreadable("could not read settings file"))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| unreadable("settings file is not valid UTF-8"))?;
        let value: Value = serde_json::from_str(text)
            .map_err(|_| unreadable("settings file is not valid JSON"))?;
        let Value::Object(root) = value else {
            return Err(unreadable("settings root must be an object"));
        };
        let Some(version) = root.get("schema_version").and_then(Value::as_u64) else {
            return Err(unreadable("settings schema_version is missing or invalid"));
        };
        if version != u64::from(SETTINGS_SCHEMA_VERSION) {
            return Err(unreadable(format!(
                "unsupported settings schema_version: {version}"
            )));
        }

        let defaults = Settings::default();
        let mut settings = defaults.clone();
        let mut warnings = Vec::new();

        check_unknown_keys(
            &root,
            "",
            &[
                "schema_version",
                "locale",
                "onboarding",
                "autostart",
                "shortcut_global",
                "output_dir",
                "quick_prefs",
                "detect",
                "cookies",
                "tools",
                "cache",
                "ai",
            ],
            &mut warnings,
        );

        if let Some(value) = root.get("locale") {
            settings.locale = parse_or_default(value, "locale", defaults.locale, &mut warnings);
        }
        if let Some(value) = root.get("onboarding") {
            settings.onboarding = parse_onboarding(value, &defaults.onboarding, &mut warnings);
        }
        if let Some(value) = root.get("autostart") {
            settings.autostart =
                parse_or_default(value, "autostart", defaults.autostart, &mut warnings);
        }
        if let Some(value) = root.get("shortcut_global") {
            match value.as_str() {
                Some(text) if is_valid_shortcut(text) => settings.shortcut_global = text.to_owned(),
                _ => warn_field("shortcut_global", &mut warnings),
            }
        }
        if let Some(value) = root.get("output_dir") {
            match parse_optional_string(value) {
                Some(parsed) => settings.output_dir = parsed,
                None => warn_field("output_dir", &mut warnings),
            }
        }
        if let Some(value) = root.get("quick_prefs") {
            settings.quick_prefs = parse_quick_prefs(value, &defaults.quick_prefs, &mut warnings);
        }
        if let Some(value) = root.get("detect") {
            settings.detect = parse_detect(value, &defaults.detect, &mut warnings);
        }
        if let Some(value) = root.get("cookies") {
            settings.cookies = parse_cookies(value, &defaults.cookies, &mut warnings);
        }
        if let Some(value) = root.get("tools") {
            settings.tools = parse_tools(value, &defaults.tools, &mut warnings);
        }
        if let Some(value) = root.get("cache") {
            settings.cache = parse_cache(value, &defaults.cache, &mut warnings);
        }
        if let Some(value) = root.get("ai") {
            settings.ai = parse_ai(value, &defaults.ai, &mut warnings);
        }

        Ok(LoadedSettings {
            settings,
            warnings,
            existed: true,
        })
    }

    pub fn save(&self, settings: &Settings) -> Result<(), AppError> {
        let mut bytes = serde_json::to_vec_pretty(settings).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to serialize settings".into(),
        })?;
        bytes.push(b'\n');
        write_atomic(&self.path, &bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to save settings".into(),
        })
    }

    pub fn reset(&self) -> Result<ResetSettings, AppError> {
        let quarantined_path = if self.path.exists() {
            let quarantined =
                quarantine_corrupt(&self.path, &now_compact_timestamp()).map_err(|_| AppError {
                    code: ErrorCode::OutputWriteFailed,
                    retryable: true,
                    detail_redacted: "failed to quarantine previous settings".into(),
                })?;
            Some(quarantined)
        } else {
            None
        };
        let settings = Settings::default();
        self.save(&settings)?;
        Ok(ResetSettings {
            settings,
            quarantined_path,
        })
    }
}

fn unreadable(detail: impl Into<String>) -> AppError {
    AppError {
        code: ErrorCode::SettingsUnreadable,
        retryable: false,
        detail_redacted: detail.into(),
    }
}

fn check_unknown_keys(
    map: &Map<String, Value>,
    prefix: &str,
    known: &[&str],
    warnings: &mut Vec<String>,
) {
    for key in map.keys() {
        if !known.contains(&key.as_str()) {
            let full = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            tracing::warn!(field = %full, "ignoring unknown settings field");
            warnings.push(format!("unknown field: {full}"));
        }
    }
}

fn warn_field(field: &str, warnings: &mut Vec<String>) {
    tracing::warn!(field = %field, "resetting invalid settings field to default");
    warnings.push(format!("invalid field reset to default: {field}"));
}

fn parse_or_default<T: DeserializeOwned>(
    value: &Value,
    field: &str,
    default: T,
    warnings: &mut Vec<String>,
) -> T {
    match serde_json::from_value(value.clone()) {
        Ok(parsed) => parsed,
        Err(_) => {
            warn_field(field, warnings);
            default
        }
    }
}

fn parse_optional_string(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(text) if !text.is_empty() && !has_control(text) => Some(Some(text.clone())),
        _ => None,
    }
}

fn is_valid_shortcut(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 64 && !has_control(text)
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn parse_onboarding(value: &Value, default: &Onboarding, warnings: &mut Vec<String>) -> Onboarding {
    let Some(map) = value.as_object() else {
        warn_field("onboarding", warnings);
        return default.clone();
    };
    check_unknown_keys(
        map,
        "onboarding",
        &["completed", "responsible_use_version"],
        warnings,
    );
    let mut out = default.clone();
    if let Some(v) = map.get("completed") {
        out.completed = parse_or_default(v, "onboarding.completed", default.completed, warnings);
    }
    if let Some(v) = map.get("responsible_use_version") {
        out.responsible_use_version = parse_or_default(
            v,
            "onboarding.responsible_use_version",
            default.responsible_use_version,
            warnings,
        );
    }
    out
}

fn parse_quick_prefs(
    value: &Value,
    default: &QuickPrefs,
    warnings: &mut Vec<String>,
) -> QuickPrefs {
    let Some(map) = value.as_object() else {
        warn_field("quick_prefs", warnings);
        return *default;
    };
    let known = ["cut", "quality", "copy_when_done"];
    check_unknown_keys(map, "quick_prefs", &known, warnings);
    let mut out = *default;
    if let Some(v) = map.get("cut") {
        out.cut = parse_or_default::<Cut>(v, "quick_prefs.cut", default.cut, warnings);
    }
    if let Some(v) = map.get("quality") {
        out.quality =
            parse_or_default::<Quality>(v, "quick_prefs.quality", default.quality, warnings);
    }
    if let Some(v) = map.get("copy_when_done") {
        let field = "quick_prefs.copy_when_done";
        out.copy_when_done = parse_or_default(v, field, default.copy_when_done, warnings);
    }
    out
}

fn parse_detect(
    value: &Value,
    default: &DetectSettings,
    warnings: &mut Vec<String>,
) -> DetectSettings {
    let Some(map) = value.as_object() else {
        warn_field("detect", warnings);
        return default.clone();
    };
    check_unknown_keys(map, "detect", &["address_bar"], warnings);
    let mut out = default.clone();
    if let Some(v) = map.get("address_bar") {
        out.address_bar = parse_or_default(v, "detect.address_bar", default.address_bar, warnings);
    }
    out
}

fn parse_cookies(value: &Value, default: &CookieFiles, warnings: &mut Vec<String>) -> CookieFiles {
    let Some(map) = value.as_object() else {
        warn_field("cookies", warnings);
        return default.clone();
    };
    check_unknown_keys(map, "cookies", &["youtube", "tiktok", "x"], warnings);
    let mut out = default.clone();
    for (key, slot) in [
        ("youtube", &mut out.youtube),
        ("tiktok", &mut out.tiktok),
        ("x", &mut out.x),
    ] {
        if let Some(v) = map.get(key) {
            match parse_optional_string(v) {
                Some(parsed) => *slot = parsed,
                None => warn_field(&format!("cookies.{key}"), warnings),
            }
        }
    }
    out
}

fn parse_tools(value: &Value, default: &ToolSettings, warnings: &mut Vec<String>) -> ToolSettings {
    let Some(map) = value.as_object() else {
        warn_field("tools", warnings);
        return default.clone();
    };
    check_unknown_keys(
        map,
        "tools",
        &[
            "js_runtime",
            "pinned_paths",
            "allow_remote_components",
            "check_updates_weekly",
        ],
        warnings,
    );
    let mut out = default.clone();
    if let Some(v) = map.get("js_runtime") {
        out.js_runtime =
            parse_or_default::<JsRuntime>(v, "tools.js_runtime", default.js_runtime, warnings);
    }
    if let Some(v) = map.get("pinned_paths") {
        match v.as_object() {
            Some(paths) => {
                let mut valid = BTreeMap::new();
                for (tool_key, path_val) in paths {
                    let parsed_key: Result<ToolId, _> =
                        serde_json::from_value(Value::String(tool_key.clone()));
                    let parsed_path = path_val
                        .as_str()
                        .filter(|text| !text.is_empty() && !has_control(text));
                    match (parsed_key, parsed_path) {
                        (Ok(tool_id), Some(path_text)) => {
                            valid.insert(tool_id, path_text.to_owned());
                        }
                        _ => warn_field(&format!("tools.pinned_paths.{tool_key}"), warnings),
                    }
                }
                out.pinned_paths = valid;
            }
            None => warn_field("tools.pinned_paths", warnings),
        }
    }
    if let Some(v) = map.get("allow_remote_components") {
        out.allow_remote_components = parse_or_default(
            v,
            "tools.allow_remote_components",
            default.allow_remote_components,
            warnings,
        );
    }
    if let Some(v) = map.get("check_updates_weekly") {
        out.check_updates_weekly = parse_or_default(
            v,
            "tools.check_updates_weekly",
            default.check_updates_weekly,
            warnings,
        );
    }
    out
}

fn parse_cache(value: &Value, default: &CacheLimits, warnings: &mut Vec<String>) -> CacheLimits {
    let Some(map) = value.as_object() else {
        warn_field("cache", warnings);
        return default.clone();
    };
    check_unknown_keys(
        map,
        "cache",
        &["sources_max_bytes", "proxies_max_bytes"],
        warnings,
    );
    let mut out = default.clone();
    if let Some(v) = map.get("sources_max_bytes") {
        match v.as_u64() {
            Some(limit) if limit > 0 => out.sources_max_bytes = limit,
            _ => warn_field("cache.sources_max_bytes", warnings),
        }
    }
    if let Some(v) = map.get("proxies_max_bytes") {
        match v.as_u64() {
            Some(limit) if limit > 0 => out.proxies_max_bytes = limit,
            _ => warn_field("cache.proxies_max_bytes", warnings),
        }
    }
    out
}

fn parse_ai(value: &Value, default: &AiSettings, warnings: &mut Vec<String>) -> AiSettings {
    let Some(map) = value.as_object() else {
        warn_field("ai", warnings);
        return default.clone();
    };
    check_unknown_keys(
        map,
        "ai",
        &["mode", "provider", "model", "base_url", "token_budget"],
        warnings,
    );
    let mut out = default.clone();
    if let Some(v) = map.get("mode") {
        out.mode = parse_or_default::<AiMode>(v, "ai.mode", default.mode, warnings);
    }
    if let Some(v) = map.get("provider") {
        match v {
            Value::Null => out.provider = None,
            Value::String(text) if is_valid_ai_provider(text) => out.provider = Some(text.clone()),
            _ => warn_field("ai.provider", warnings),
        }
    }
    if let Some(v) = map.get("model") {
        match parse_optional_string(v) {
            Some(parsed) => out.model = parsed,
            None => warn_field("ai.model", warnings),
        }
    }
    if let Some(v) = map.get("base_url") {
        match parse_optional_string(v) {
            Some(parsed) => out.base_url = parsed,
            None => warn_field("ai.base_url", warnings),
        }
    }
    if let Some(v) = map.get("token_budget") {
        match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(budget) if budget > 0 => out.token_budget = budget,
            _ => warn_field("ai.token_budget", warnings),
        }
    }
    out
}

fn is_valid_ai_provider(text: &str) -> bool {
    if matches!(
        text,
        "anthropic" | "openai" | "openai_compatible" | "gemini" | "ollama"
    ) {
        return true;
    }
    text.strip_prefix("cli:").is_some_and(|name| {
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::Locale;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ask2clip-settings-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_returns_defaults_without_creating_file() {
        let dir = temp_dir("missing");
        let store = SettingsStore::new(dir.join("settings.json"));
        let loaded = store.load().unwrap();
        assert!(!loaded.existed);
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.settings, Settings::default());
        assert!(!store.path().exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_and_invalid_fields_recover_per_field() {
        let dir = temp_dir("recover");
        let path = dir.join("settings.json");
        fs::write(
            &path,
            r#"{
                "schema_version": 1,
                "locale": "ko",
                "extra_root": 123,
                "autostart": "not-a-bool",
                "cache": { "sources_max_bytes": 0, "proxies_max_bytes": 4096, "extra_cache": true },
                "ai": { "mode": "api", "provider": "invalid", "token_budget": 12000 }
            }"#,
        )
        .unwrap();
        let store = SettingsStore::new(&path);
        let loaded = store.load().unwrap();
        assert_eq!(loaded.settings.locale, Locale::Ko);
        assert_eq!(loaded.settings.autostart, Settings::default().autostart);
        assert_eq!(
            loaded.settings.cache.sources_max_bytes,
            Settings::default().cache.sources_max_bytes
        );
        assert_eq!(loaded.settings.cache.proxies_max_bytes, 4096);
        assert_eq!(loaded.settings.ai.mode, AiMode::Api);
        assert_eq!(loaded.settings.ai.provider, None);
        assert_eq!(loaded.settings.ai.token_budget, 12000);
        assert!(loaded.warnings.len() >= 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_when_done_is_optional_and_off() {
        let dir = temp_dir("copy");
        let path = dir.join("settings.json");
        let store = SettingsStore::new(&path);
        let load = |prefs: &str| {
            let text = format!(r#"{{ "schema_version": 1, "quick_prefs": {prefs} }}"#);
            fs::write(&path, text).unwrap();
            store.load().unwrap()
        };
        let old = load(r#"{ "cut": "precise", "quality": "original" }"#);
        assert!(old.warnings.is_empty(), "{:?}", old.warnings);
        assert!(!old.settings.quick_prefs.copy_when_done);
        let on = load(r#"{ "copy_when_done": true }"#);
        assert!(on.settings.quick_prefs.copy_when_done);
        store.save(&on.settings).unwrap();
        assert_eq!(store.load().unwrap().settings, on.settings);
        let bad = load(r#"{ "copy_when_done": "yes" }"#);
        assert!(!bad.settings.quick_prefs.copy_when_done);
        assert_eq!(bad.warnings.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_and_future_version_preserve_original_file() {
        let dir = temp_dir("corrupt");
        let path = dir.join("settings.json");
        let future = br#"{"schema_version": 99, "locale": "ja"}"#;
        fs::write(&path, future).unwrap();
        let store = SettingsStore::new(&path);
        let error = store.load().unwrap_err();
        assert_eq!(error.code, ErrorCode::SettingsUnreadable);
        assert_eq!(fs::read(&path).unwrap(), future);

        let broken = b"{not json";
        fs::write(&path, broken).unwrap();
        assert_eq!(
            store.load().unwrap_err().code,
            ErrorCode::SettingsUnreadable
        );
        assert_eq!(fs::read(&path).unwrap(), broken);

        let reset = store.reset().unwrap();
        let quarantined = reset.quarantined_path.unwrap();
        assert_eq!(fs::read(&quarantined).unwrap(), broken);
        assert_eq!(store.load().unwrap().settings, Settings::default());
        let _ = fs::remove_dir_all(&dir);
    }
}
