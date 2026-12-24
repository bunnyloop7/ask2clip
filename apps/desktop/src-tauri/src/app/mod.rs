pub mod placement;
pub mod shortcut;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ask2clip_core::doctor::{Doctor, ScanReport, SearchEnv};
use ask2clip_core::dto::{
    AiMode, AiSettings, AppError, AppStatus, Bootstrap, CacheLimits, CookieFiles, DetectSettings,
    ErrorCode, FeatureId, FeatureState, JobSummary, JsRuntime, LinkId, Locale, Os, QuickPrefs,
    Settings, ToolId, ToolReport, ToolState, ToolStatus,
};
use ask2clip_core::preview::{CodecSupport, MediaTokenStore};
use ask2clip_core::process::CancelToken;
use ask2clip_core::source::SourceRegistry;
use ask2clip_core::storage::StoragePaths;
use ask2clip_core::storage::settings::SettingsStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::http::{Request, Response};
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::media_scheme::handle_media_request;

const QUICK_DRAFT_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchRoute {
    Board,
    Onboarding,
    Settings,
    Doctor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondInstanceAction {
    FocusQuick,
    OpenWorkbench(WorkbenchRoute),
    Ignore,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    pub locale: Option<Locale>,
    pub autostart: Option<bool>,
    pub detect: Option<DetectSettings>,
    pub tools: Option<ToolsPatch>,
    pub cache: Option<CacheLimits>,
    pub ai: Option<AiSettings>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsPatch {
    pub js_runtime: Option<JsRuntime>,
    pub allow_remote_components: Option<bool>,
    pub check_updates_weekly: Option<bool>,
}

#[derive(Debug, Clone)]
struct QuickDraftEntry {
    draft: Value,
    saved_at: Instant,
}

#[derive(Debug)]
struct AppInner {
    paths: StoragePaths,
    store: SettingsStore,
    settings: Settings,
    settings_unreadable: bool,
    shortcut_registered: bool,
    active_jobs: u32,
    next_show_seq: u64,
    last_painted_show_id: Option<String>,
    media_tokens: MediaTokenStore,
    sources: SourceRegistry,
    codec_support: CodecSupport,
    quick_drafts: HashMap<String, QuickDraftEntry>,
    last_scan: Option<ScanReport>,
    jobs: Vec<JobSummary>,
    job_outputs: HashMap<String, PathBuf>,
    active_requests: HashMap<String, CancelToken>,
}

#[derive(Debug)]
pub struct AppState {
    inner: Mutex<AppInner>,
}

impl AppState {
    pub fn load(paths: StoragePaths) -> Self {
        let store = SettingsStore::new(paths.settings_file());
        let (settings, settings_unreadable) = match store.load() {
            Ok(loaded) => (loaded.settings, false),
            Err(error) => {
                tracing::warn!(code = ?error.code, "starting with in-memory default settings");
                (Settings::default(), true)
            }
        };
        Self {
            inner: Mutex::new(AppInner {
                paths,
                store,
                settings,
                settings_unreadable,
                shortcut_registered: false,
                active_jobs: 0,
                next_show_seq: 0,
                last_painted_show_id: None,
                media_tokens: MediaTokenStore::default(),
                sources: SourceRegistry::default(),
                codec_support: CodecSupport::default(),
                quick_drafts: HashMap::new(),
                last_scan: None,
                jobs: Vec::new(),
                job_outputs: HashMap::new(),
                active_requests: HashMap::new(),
            }),
        }
    }

    pub fn register_request(&self, request_id: String) -> CancelToken {
        let token = CancelToken::default();
        self.lock()
            .active_requests
            .insert(request_id, token.clone());
        token
    }

    pub fn finish_request(&self, request_id: &str) {
        self.lock().active_requests.remove(request_id);
    }

    pub fn cancel_request(&self, request_id: &str) {
        if let Some(token) = self.lock().active_requests.remove(request_id) {
            token.cancel();
        }
    }

    pub fn serve_media(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let inner = self.lock();
        handle_media_request(&inner.media_tokens, request)
    }

    pub fn update_codec_support(&self, supported: &[String]) {
        self.lock().codec_support = CodecSupport::from_probe_list(supported);
    }

    pub fn save_quick_draft(&self, source_key: String, draft: Value) {
        let mut inner = self.lock();
        inner
            .quick_drafts
            .retain(|_, entry| entry.saved_at.elapsed() <= QUICK_DRAFT_TTL);
        inner.quick_drafts.insert(
            source_key,
            QuickDraftEntry {
                draft,
                saved_at: Instant::now(),
            },
        );
    }

    pub fn get_quick_draft(&self, source_key: &str) -> Option<Value> {
        let mut inner = self.lock();
        inner
            .quick_drafts
            .retain(|_, entry| entry.saved_at.elapsed() <= QUICK_DRAFT_TTL);
        inner.quick_drafts.get(source_key).map(|e| e.draft.clone())
    }

    pub fn list_jobs(&self) -> Vec<JobSummary> {
        self.lock().jobs.clone()
    }

    pub fn job_output_path(&self, job_id: &str) -> Option<PathBuf> {
        self.lock().job_outputs.get(job_id).cloned()
    }

    pub fn scan_tools(&self) -> Vec<ToolReport> {
        let (paths, settings) = {
            let inner = self.lock();
            (inner.paths.clone(), inner.settings.clone())
        };
        let env = SearchEnv::from_system(&settings, false);
        let report = Doctor::new(paths).scan(&settings, &env);
        let reports = report.reports.clone();
        self.lock().last_scan = Some(report);
        reports
    }

    pub fn require_onboarding(&self) -> Result<(), AppError> {
        if self.onboarding_done() {
            Ok(())
        } else {
            Err(AppError {
                code: ErrorCode::OnboardingRequired,
                retryable: false,
                detail_redacted: "complete responsible-use onboarding first".into(),
            })
        }
    }

    pub fn storage_paths(&self) -> StoragePaths {
        self.lock().paths.clone()
    }

    pub fn settings_snapshot(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn cached_scan(&self) -> Option<ScanReport> {
        self.lock().last_scan.clone()
    }

    pub fn source_known_url(
        &self,
        source_key: &str,
    ) -> Option<(ask2clip_core::dto::Platform, String)> {
        self.lock()
            .sources
            .known_url(source_key)
            .map(|(p, u)| (p, u.to_owned()))
    }

    pub fn cache_probed_source(&self, probed: ask2clip_core::source::ProbedSource) {
        self.lock().sources.insert(probed);
    }

    pub fn onboarding_done(&self) -> bool {
        self.lock().settings.onboarding.completed
    }

    pub fn settings_unreadable(&self) -> bool {
        self.lock().settings_unreadable
    }

    pub fn active_jobs(&self) -> u32 {
        self.lock().active_jobs
    }

    pub fn shortcut_global(&self) -> String {
        self.lock().settings.shortcut_global.clone()
    }

    pub fn address_bar_enabled(&self) -> bool {
        self.lock().settings.detect.address_bar
    }

    pub fn set_shortcut_registered(&self, registered: bool) {
        self.lock().shortcut_registered = registered;
    }

    pub fn set_shortcut_global(&self, accelerator: String) -> Result<Bootstrap, AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        next.shortcut_global = accelerator;
        inner.store.save(&next)?;
        inner.settings = next;
        inner.shortcut_registered = true;
        Ok(bootstrap_from(&inner.settings, inner.shortcut_registered))
    }

    pub fn next_show_id(&self) -> String {
        let mut inner = self.lock();
        inner.next_show_seq += 1;
        format!("show_{}", inner.next_show_seq)
    }

    pub fn record_painted(&self, show_id: String) {
        self.lock().last_painted_show_id = Some(show_id);
    }

    pub fn bootstrap(&self) -> Bootstrap {
        let inner = self.lock();
        bootstrap_from(&inner.settings, inner.shortcut_registered)
    }

    pub fn status(&self) -> AppStatus {
        let inner = self.lock();
        if let Some(scan) = &inner.last_scan {
            let tools = scan
                .reports
                .iter()
                .map(|r| ToolState {
                    tool: r.tool,
                    status: r.status,
                })
                .collect();
            return AppStatus {
                tools,
                features: scan.features.clone(),
                active_jobs: inner.active_jobs,
            };
        }
        let tools = [
            ToolId::YtDlp,
            ToolId::Ffmpeg,
            ToolId::Ffprobe,
            ToolId::Deno,
            ToolId::Node,
        ]
        .into_iter()
        .map(|tool| ToolState {
            tool,
            status: ToolStatus::Unknown,
        })
        .collect();
        let features = [
            (FeatureId::Probe, Some(ErrorCode::ToolNotFound)),
            (FeatureId::YoutubeFull, Some(ErrorCode::JsRuntimeMissing)),
            (FeatureId::CutFast, Some(ErrorCode::ToolNotFound)),
            (FeatureId::CutPrecise, Some(ErrorCode::EncoderUnavailable)),
            (
                FeatureId::Composite,
                Some(ErrorCode::ToolUnsupportedVersion),
            ),
            (
                FeatureId::HdrToSdr,
                Some(ErrorCode::HdrConversionUnavailable),
            ),
            (FeatureId::Ai, Some(ErrorCode::AiGateLocked)),
        ]
        .into_iter()
        .map(|(id, reason)| FeatureState {
            id,
            available: false,
            reason,
        })
        .collect();
        AppStatus {
            tools,
            features,
            active_jobs: inner.active_jobs,
        }
    }

    pub fn get_settings(&self) -> Result<Settings, AppError> {
        let inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        Ok(mask_settings(&inner.settings))
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Result<(Settings, Bootstrap), AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        if let Some(locale) = patch.locale {
            next.locale = locale;
        }
        if let Some(autostart) = patch.autostart {
            next.autostart = autostart;
        }
        if let Some(detect) = patch.detect {
            next.detect = detect;
        }
        if let Some(tools) = patch.tools {
            if let Some(runtime) = tools.js_runtime {
                next.tools.js_runtime = runtime;
            }
            if let Some(allow) = tools.allow_remote_components {
                next.tools.allow_remote_components = allow;
            }
            if let Some(weekly) = tools.check_updates_weekly {
                next.tools.check_updates_weekly = weekly;
            }
        }
        if let Some(cache) = patch.cache {
            if cache.sources_max_bytes == 0 || cache.proxies_max_bytes == 0 {
                return Err(AppError {
                    code: ErrorCode::RangeInvalid,
                    retryable: false,
                    detail_redacted: "cache limits must be positive".into(),
                });
            }
            next.cache = cache;
        }
        if let Some(ai) = patch.ai {
            if ai.token_budget == 0 {
                return Err(AppError {
                    code: ErrorCode::RangeInvalid,
                    retryable: false,
                    detail_redacted: "token_budget must be positive".into(),
                });
            }
            next.ai = ai;
        }
        inner.store.save(&next)?;
        inner.settings = next;
        let masked = mask_settings(&inner.settings);
        let boot = bootstrap_from(&inner.settings, inner.shortcut_registered);
        Ok((masked, boot))
    }

    pub fn reset_settings(&self) -> Result<(Settings, Bootstrap), AppError> {
        let mut inner = self.lock();
        let reset = inner.store.reset()?;
        inner.settings = reset.settings;
        inner.settings_unreadable = false;
        let masked = mask_settings(&inner.settings);
        let boot = bootstrap_from(&inner.settings, inner.shortcut_registered);
        Ok((masked, boot))
    }

    pub fn complete_onboarding(
        &self,
        responsible_use_version: u32,
        autostart: bool,
    ) -> Result<Bootstrap, AppError> {
        if responsible_use_version == 0 {
            return Err(AppError {
                code: ErrorCode::OnboardingRequired,
                retryable: false,
                detail_redacted: "responsible_use_version must be positive".into(),
            });
        }
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        let mut next = inner.settings.clone();
        next.onboarding.completed = true;
        next.onboarding.responsible_use_version = responsible_use_version;
        next.autostart = autostart;
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(bootstrap_from(&inner.settings, inner.shortcut_registered))
    }

    pub fn update_quick_prefs(&self, prefs: QuickPrefs) -> Result<Bootstrap, AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            inner.settings.quick_prefs = prefs;
            return Ok(bootstrap_from(&inner.settings, inner.shortcut_registered));
        }
        let mut next = inner.settings.clone();
        next.quick_prefs = prefs;
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(bootstrap_from(&inner.settings, inner.shortcut_registered))
    }

    pub fn set_output_dir(&self, dir: Option<PathBuf>) -> Result<String, AppError> {
        let mut inner = self.lock();
        if inner.settings_unreadable {
            return Err(AppError {
                code: ErrorCode::SettingsUnreadable,
                retryable: false,
                detail_redacted: "settings file could not be read; reset required".into(),
            });
        }
        if let Some(ref path) = dir {
            probe_writable_dir(path)?;
        }
        let mut next = inner.settings.clone();
        next.output_dir = dir
            .as_ref()
            .and_then(|path| path.to_str().map(str::to_owned));
        inner.store.save(&next)?;
        inner.settings = next;
        Ok(display_output_dir(inner.settings.output_dir.as_deref()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AppInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn bootstrap_from(settings: &Settings, shortcut_registered: bool) -> Bootstrap {
    let ai_destination = match settings.ai.mode {
        AiMode::Off => None,
        AiMode::Api | AiMode::Cli => match (&settings.ai.provider, &settings.ai.model) {
            (Some(provider), Some(model)) => Some(format!("{provider}/{model}")),
            (Some(provider), None) => Some(provider.clone()),
            _ => None,
        },
    };
    Bootstrap {
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        os: if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Windows
        },
        locale: settings.locale,
        shortcut_global: settings.shortcut_global.clone(),
        shortcut_registered,
        quick_prefs: settings.quick_prefs,
        onboarding_done: settings.onboarding.completed,
        ai_destination,
    }
}

fn mask_settings(settings: &Settings) -> Settings {
    let mut out = settings.clone();
    out.cookies = CookieFiles {
        youtube: mask_file_name(settings.cookies.youtube.as_deref()),
        tiktok: mask_file_name(settings.cookies.tiktok.as_deref()),
        x: mask_file_name(settings.cookies.x.as_deref()),
    };
    out
}

fn mask_file_name(path: Option<&str>) -> Option<String> {
    let raw = path?;
    let name = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())?;
    Some(name.to_owned())
}

pub fn display_output_dir(path: Option<&str>) -> String {
    match path {
        None => "Videos/ask2clip".to_owned(),
        Some(raw) => Path::new(raw)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| "<selected>".to_owned(), str::to_owned),
    }
}

fn probe_writable_dir(dir: &Path) -> Result<(), AppError> {
    if !dir.is_dir() {
        return Err(AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected output path is not a directory".into(),
        });
    }
    let probe = dir.join(format!(".ask2clip-write-probe-{}", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected output directory is not writable".into(),
        })?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

pub fn link_url(link: LinkId) -> &'static str {
    match link {
        LinkId::YtDlp => "https://github.com/yt-dlp/yt-dlp",
        LinkId::Ffmpeg => "https://ffmpeg.org/",
        LinkId::Deno => "https://deno.com/",
        LinkId::Node => "https://nodejs.org/",
        LinkId::AppReleases => "https://github.com/bunnyloop7/ask2clip/releases",
    }
}

pub fn parse_second_instance_args(argv: &[String]) -> SecondInstanceAction {
    let args = argv.get(1..).unwrap_or(&[]);
    if args.is_empty() {
        return SecondInstanceAction::FocusQuick;
    }
    let mut action = SecondInstanceAction::Ignore;
    for arg in args {
        match arg.as_str() {
            "--quick" => action = SecondInstanceAction::FocusQuick,
            "--workbench" => action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Board),
            "--route=board" => action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Board),
            "--route=onboarding" => {
                action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Onboarding)
            }
            "--route=settings" => {
                action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Settings)
            }
            "--route=doctor" => {
                action = SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Doctor)
            }
            _ => {}
        }
    }
    action
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let open_quick = MenuItemBuilder::with_id("tray_quick", "Quick Clip").build(app)?;
    let open_workbench = MenuItemBuilder::with_id("tray_workbench", "Workbench").build(app)?;
    let open_settings = MenuItemBuilder::with_id("tray_settings", "Settings").build(app)?;
    let quit = MenuItemBuilder::with_id("tray_quit", "Quit").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[&open_quick, &open_workbench, &open_settings, &quit])
        .build()?;

    let mut builder = TrayIconBuilder::with_id("ask2clip-tray")
        .menu(&menu)
        .tooltip("ask2clip")
        .on_menu_event(|handle, event| match event.id().as_ref() {
            "tray_quick" => show_quick(handle, "tray"),
            "tray_workbench" => show_workbench(handle, WorkbenchRoute::Board),
            "tray_settings" => show_workbench(handle, WorkbenchRoute::Settings),
            "tray_quit" => request_quit(handle),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_quick(tray.app_handle(), "tray");
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

pub fn show_quick(handle: &AppHandle, reason: &str) {
    let show_id = handle
        .try_state::<AppState>()
        .map(|state| state.next_show_id())
        .unwrap_or_else(|| "show_0".to_owned());
    if let Some(window) = handle.get_webview_window("quick") {
        let _ = window.show();
        let _ = window.set_focus();
        let _ = window.emit(
            "window://shown",
            serde_json::json!({ "show_id": show_id, "reason": reason }),
        );
    }
}

pub fn show_workbench(handle: &AppHandle, route: WorkbenchRoute) {
    if let Some(window) = handle.get_webview_window("workbench") {
        let _ = window.show();
        let _ = window.set_focus();
        let _ = window.emit("workbench://route", serde_json::json!({ "route": route }));
    }
}

pub fn request_quit(handle: &AppHandle) {
    let active_jobs = handle
        .try_state::<AppState>()
        .map(|state| state.active_jobs())
        .unwrap_or(0);
    if active_jobs == 0 {
        handle.exit(0);
        return;
    }
    let handle_clone = handle.clone();
    handle
        .dialog()
        .message("Active jobs are still running. Cancel them and quit?")
        .title("ask2clip")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Cancel jobs and quit".into(),
            "Keep working".into(),
        ))
        .show(move |confirmed| {
            if confirmed {
                handle_clone.exit(0);
            }
        });
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_paths(name: &str) -> StoragePaths {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ask2clip-app-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        StoragePaths::new(dir.join("config"), dir.join("data"), dir.join("cache"))
    }

    #[test]
    fn corrupted_settings_starts_with_defaults_without_overwriting_disk() {
        let paths = temp_paths("corrupt");
        let path = paths.settings_file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"{broken json";
        fs::write(&path, original).unwrap();

        let state = AppState::load(paths.clone());
        assert!(state.settings_unreadable());
        assert!(!state.onboarding_done());
        assert_eq!(state.bootstrap().locale, Locale::En);
        assert_eq!(
            state.get_settings().unwrap_err().code,
            ErrorCode::SettingsUnreadable
        );
        assert_eq!(fs::read(&path).unwrap(), original);

        let (reset, _) = state.reset_settings().unwrap();
        assert!(!state.settings_unreadable());
        assert_eq!(reset.locale, Locale::En);
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn quick_draft_is_stored_in_memory_only() {
        let paths = temp_paths("draft");
        let state = AppState::load(paths.clone());
        state.save_quick_draft(
            "youtube:EXAMPLE0001".into(),
            serde_json::json!({ "in_ms": 1000, "out_ms": 5000 }),
        );
        assert_eq!(
            state.get_quick_draft("youtube:EXAMPLE0001"),
            Some(serde_json::json!({ "in_ms": 1000, "out_ms": 5000 }))
        );
        assert!(!paths.data_dir.exists());
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn second_instance_args_allowlist_ignores_arbitrary_paths_and_flags() {
        assert_eq!(
            parse_second_instance_args(&["ask2clip".into()]),
            SecondInstanceAction::FocusQuick
        );
        assert_eq!(
            parse_second_instance_args(&["ask2clip".into(), "--route=settings".into()]),
            SecondInstanceAction::OpenWorkbench(WorkbenchRoute::Settings)
        );
        assert_eq!(
            parse_second_instance_args(&[
                "ask2clip".into(),
                "--exec".into(),
                "/tmp/evil.mp4".into(),
                "https://example.com".into()
            ]),
            SecondInstanceAction::Ignore
        );
    }

    #[test]
    fn link_urls_are_strictly_https_allowlisted() {
        for link in [
            LinkId::YtDlp,
            LinkId::Ffmpeg,
            LinkId::Deno,
            LinkId::Node,
            LinkId::AppReleases,
        ] {
            assert!(link_url(link).starts_with("https://"));
        }
    }
}
