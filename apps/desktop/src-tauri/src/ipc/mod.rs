use std::time::Duration;

use ask2clip_core::dto::{
    AppError, AppStatus, Bootstrap, ErrorCode, JobSummary, JsRuntime, LinkId, QuickPrefs, Settings,
    SourceInfo, ToolReport,
};
use ask2clip_core::engine::failure::{Private, ytdlp_error};
use ask2clip_core::engine::ytdlp::YtDlp;
use ask2clip_core::jobs::JobWorkspace;
use ask2clip_core::process::Running;
use ask2clip_core::source::{SourceUrl, UrlInputOrigin, normalize_url, parse_probe_json};
use serde_json::Value;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::app::shortcut::rebind_shortcut;
use crate::app::{AppState, SettingsPatch, WorkbenchRoute, link_url, show_workbench};
use crate::detect::{self, DetectResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowScope {
    Common,
    QuickOnly,
    WorkbenchOnly,
}

pub const COMMAND_SCOPES: &[(&str, WindowScope)] = &[
    ("app_get_bootstrap", WindowScope::Common),
    ("app_get_status", WindowScope::Common),
    ("app_open_link", WindowScope::Common),
    ("window_open_workbench", WindowScope::QuickOnly),
    ("window_hide_quick", WindowScope::QuickOnly),
    ("window_report_painted", WindowScope::Common),
    ("onboarding_complete", WindowScope::WorkbenchOnly),
    ("detect_source_url", WindowScope::QuickOnly),
    ("codec_probe_report", WindowScope::Common),
    ("probe_source", WindowScope::Common),
    ("fetch_storyboard", WindowScope::WorkbenchOnly),
    ("prepare_preview", WindowScope::Common),
    ("quick_draft_save", WindowScope::QuickOnly),
    ("quick_draft_get", WindowScope::QuickOnly),
    ("quick_export", WindowScope::QuickOnly),
    ("edl_get_board", WindowScope::Common),
    ("edl_recover_board", WindowScope::WorkbenchOnly),
    ("edl_apply_ops", WindowScope::Common),
    ("edl_undo", WindowScope::Common),
    ("edl_redo", WindowScope::Common),
    ("edl_export_file", WindowScope::WorkbenchOnly),
    ("edl_import_file", WindowScope::WorkbenchOnly),
    ("search_sources", WindowScope::WorkbenchOnly),
    ("request_cancel", WindowScope::Common),
    ("fetch_transcripts", WindowScope::Common),
    ("transcript_get", WindowScope::Common),
    ("transcript_search_local", WindowScope::Common),
    ("ai_get_gate_status", WindowScope::Common),
    ("ai_diagnose_backend", WindowScope::WorkbenchOnly),
    ("ai_set_consent", WindowScope::WorkbenchOnly),
    ("ai_preview_request", WindowScope::Common),
    ("ai_submit", WindowScope::Common),
    ("ai_get_result", WindowScope::Common),
    ("ai_cancel", WindowScope::Common),
    ("export_board", WindowScope::WorkbenchOnly),
    ("job_list", WindowScope::Common),
    ("job_retry_failed", WindowScope::WorkbenchOnly),
    ("job_cancel", WindowScope::Common),
    ("job_reveal_output", WindowScope::Common),
    ("cache_get_usage", WindowScope::WorkbenchOnly),
    ("cache_clear", WindowScope::WorkbenchOnly),
    ("doctor_scan", WindowScope::WorkbenchOnly),
    ("doctor_pick_tool", WindowScope::WorkbenchOnly),
    ("doctor_reset_tool", WindowScope::WorkbenchOnly),
    ("doctor_plan", WindowScope::WorkbenchOnly),
    ("doctor_run_plan", WindowScope::WorkbenchOnly),
    ("diagnostics_export", WindowScope::WorkbenchOnly),
    ("settings_get", WindowScope::WorkbenchOnly),
    ("settings_update", WindowScope::WorkbenchOnly),
    ("settings_reset", WindowScope::WorkbenchOnly),
    ("settings_pick_output_dir", WindowScope::WorkbenchOnly),
    ("settings_reset_output_dir", WindowScope::WorkbenchOnly),
    ("quick_prefs_update", WindowScope::QuickOnly),
    ("secrets_has_key", WindowScope::WorkbenchOnly),
    ("secrets_set_key", WindowScope::WorkbenchOnly),
    ("secrets_clear_key", WindowScope::WorkbenchOnly),
    ("cookies_set_file", WindowScope::WorkbenchOnly),
    ("cookies_clear", WindowScope::WorkbenchOnly),
    ("shortcut_set", WindowScope::WorkbenchOnly),
];

pub fn check_window_allowed(window_label: &str, scope: WindowScope) -> Result<(), AppError> {
    let allowed = match scope {
        WindowScope::Common => matches!(window_label, "quick" | "workbench"),
        WindowScope::QuickOnly => window_label == "quick",
        WindowScope::WorkbenchOnly => window_label == "workbench",
    };
    if allowed {
        Ok(())
    } else {
        Err(AppError {
            code: ErrorCode::WindowNotAllowed,
            retryable: false,
            detail_redacted: "command is not allowed for this window".into(),
        })
    }
}

fn not_implemented_yet(window: &WebviewWindow, scope: WindowScope) -> Result<Value, AppError> {
    check_window_allowed(window.label(), scope)?;
    Err(AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "command is not implemented in this slice".into(),
    })
}

#[tauri::command]
pub fn app_get_bootstrap(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Bootstrap, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    Ok(state.bootstrap())
}

#[tauri::command]
pub fn app_get_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<AppStatus, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    Ok(state.status())
}

#[tauri::command]
pub fn app_open_link(
    app: AppHandle,
    window: WebviewWindow,
    link_id: LinkId,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    app.opener()
        .open_url(link_url(link_id), None::<&str>)
        .map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: true,
            detail_redacted: "failed to open link in browser".into(),
        })
}

#[tauri::command]
pub fn window_open_workbench(
    app: AppHandle,
    window: WebviewWindow,
    route: WorkbenchRoute,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    show_workbench(&app, route);
    Ok(())
}

#[tauri::command]
pub fn window_hide_quick(window: WebviewWindow) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    window.hide().map_err(|_| AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "failed to hide quick window".into(),
    })
}

#[tauri::command]
pub fn window_report_painted(
    window: WebviewWindow,
    state: State<'_, AppState>,
    show_id: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.record_painted(show_id);
    Ok(())
}

#[tauri::command]
pub fn onboarding_complete(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    responsible_use_version: u32,
    autostart: bool,
) -> Result<bool, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let boot = state.complete_onboarding(responsible_use_version, autostart)?;
    let autostart_ok = if autostart {
        app.autolaunch().enable().is_ok()
    } else {
        app.autolaunch().disable().is_ok()
    };
    let _ = app.emit("settings://changed", &boot);
    Ok(autostart_ok)
}

#[tauri::command]
pub fn settings_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Settings, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.get_settings()
}

#[tauri::command]
pub fn settings_update(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<Settings, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let autostart_change = patch.autostart;
    let (settings, boot) = state.update_settings(patch)?;
    if let Some(enable) = autostart_change {
        let _ = if enable {
            app.autolaunch().enable()
        } else {
            app.autolaunch().disable()
        };
    }
    let _ = app.emit("settings://changed", &boot);
    Ok(settings)
}

#[tauri::command]
pub fn settings_reset(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Settings, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let (settings, boot) = state.reset_settings()?;
    let _ = app.emit("settings://changed", &boot);
    Ok(settings)
}

#[tauri::command]
pub fn settings_pick_output_dir(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Option<String>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let picked = app.dialog().file().blocking_pick_folder();
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path = file_path.into_path().map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: false,
        detail_redacted: "selected output path is not a filesystem path".into(),
    })?;
    state.set_output_dir(Some(path)).map(Some)
}

#[tauri::command]
pub fn settings_reset_output_dir(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.set_output_dir(None)
}

#[tauri::command]
pub fn quick_prefs_update(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    prefs: QuickPrefs,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    let boot = state.update_quick_prefs(prefs)?;
    let _ = app.emit("settings://changed", &boot);
    Ok(())
}

#[tauri::command]
pub fn detect_source_url(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<DetectResult, AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    Ok(detect::detect_source_url(state.address_bar_enabled()))
}

#[tauri::command]
pub fn shortcut_set(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    accelerator: String,
) -> Result<Bootstrap, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let previous = state.shortcut_global();
    rebind_shortcut(&app, &previous, &accelerator)?;
    let boot = state.set_shortcut_global(accelerator)?;
    let _ = app.emit("settings://changed", &boot);
    Ok(boot)
}

#[tauri::command]
pub fn codec_probe_report(
    window: WebviewWindow,
    state: State<'_, AppState>,
    _webview_version: String,
    supported: Vec<String>,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.update_codec_support(&supported);
    Ok(())
}

#[tauri::command]
pub fn request_cancel(
    window: WebviewWindow,
    state: State<'_, AppState>,
    request_id: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.cancel_request(&request_id);
    Ok(())
}

#[tauri::command]
pub fn quick_draft_save(
    window: WebviewWindow,
    state: State<'_, AppState>,
    source_key: String,
    draft: Value,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    state.save_quick_draft(source_key, draft);
    Ok(())
}

#[tauri::command]
pub fn quick_draft_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
    source_key: String,
) -> Result<Option<Value>, AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    Ok(state.get_quick_draft(&source_key))
}

#[tauri::command]
pub fn doctor_scan(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<ToolReport>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let reports = state.scan_tools();
    let _ = app.emit("doctor://changed", &reports);
    Ok(reports)
}

#[tauri::command]
pub fn job_list(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<JobSummary>, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    Ok(state.list_jobs())
}

#[tauri::command]
pub fn job_reveal_output(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    job_id: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let Some(path) = state.job_output_path(&job_id) else {
        return Err(AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "output file is not available for this job".into(),
        });
    };
    app.opener().reveal_item_in_dir(path).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to reveal output file in system file manager".into(),
    })
}

#[tauri::command]
pub fn probe_source(
    window: WebviewWindow,
    state: State<'_, AppState>,
    request_id: String,
    url: Option<String>,
    source_key: Option<String>,
) -> Result<SourceInfo, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.require_onboarding()?;

    let (platform, canonical, expected_id, start_hint_ms) = if let Some(raw_url) = url {
        let norm = normalize_url(&raw_url, UrlInputOrigin::Manual)?;
        (
            norm.platform,
            norm.canonical_url,
            norm.media_id,
            norm.start_hint_ms,
        )
    } else if let Some(key) = source_key {
        let Some((platform, known)) = state.source_known_url(&key) else {
            return Err(AppError {
                code: ErrorCode::SourceNotProbed,
                retryable: true,
                detail_redacted: "source is not in registry".into(),
            });
        };
        let norm = normalize_url(&known, UrlInputOrigin::Manual)?;
        (platform, norm.canonical_url, norm.media_id, None)
    } else {
        return Err(AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "url or source_key is required".into(),
        });
    };

    let scan = match state.cached_scan() {
        Some(existing) => existing,
        None => {
            let _ = state.scan_tools();
            state.cached_scan().ok_or_else(|| AppError {
                code: ErrorCode::ToolNotFound,
                retryable: false,
                detail_redacted: "tool scan unavailable".into(),
            })?
        }
    };
    let yt_dlp_path = scan.resolved.yt_dlp.ok_or_else(|| AppError {
        code: ErrorCode::ToolNotFound,
        retryable: false,
        detail_redacted: "yt-dlp is not available".into(),
    })?;

    let settings = state.settings_snapshot();
    let paths = state.storage_paths();
    let ws = JobWorkspace::create(&paths, &format!("probe-{request_id}"))?;
    let js_runtime = match settings.tools.js_runtime {
        JsRuntime::Deno => scan.resolved.deno.as_deref().map(|p| (JsRuntime::Deno, p)),
        JsRuntime::Node => scan.resolved.node.as_deref().map(|p| (JsRuntime::Node, p)),
    };
    let ffmpeg_dir = scan.resolved.ffmpeg.as_deref().and_then(|p| p.parent());
    let ytdlp_cache = paths.ytdlp_cache_dir();
    let tool = YtDlp {
        js_runtime,
        allow_remote_components: settings.tools.allow_remote_components,
        ffmpeg_dir,
        cache_dir: &ytdlp_cache,
        job_dir: ws.dir(),
        paced: false,
    };

    let Some(ref id_for_url) = expected_id else {
        let _ = ws.cleanup();
        return Err(AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "short URL resolution not yet wired".into(),
        });
    };
    let source_url = SourceUrl::new(platform, id_for_url, &canonical).ok_or_else(|| AppError {
        code: ErrorCode::UrlUnsupported,
        retryable: false,
        detail_redacted: "canonical URL validation failed".into(),
    })?;
    let args = tool.lookup(&source_url, None);
    let cancel = state.register_request(request_id.clone());
    let result = Running::start(&yt_dlp_path, args, ws.dir())
        .and_then(|running| running.wait_for_output(&cancel, Some(Duration::from_secs(30))));
    state.finish_request(&request_id);
    let _ = ws.cleanup();

    let finished = result?;
    if !finished.status.success() {
        let private = Private {
            home: None,
            cookies: None,
        };
        return Err(ytdlp_error(&finished.log, &private));
    }

    let probed = parse_probe_json(
        &finished.stdout,
        platform,
        expected_id.as_deref(),
        start_hint_ms,
        false,
    )?;
    let info = probed.info.clone();
    state.cache_probed_source(probed);
    Ok(info)
}

macro_rules! stub_command {
    ($name:ident, $scope:expr) => {
        #[tauri::command]
        pub fn $name(window: WebviewWindow) -> Result<Value, AppError> {
            not_implemented_yet(&window, $scope)
        }
    };
}

stub_command!(fetch_storyboard, WindowScope::WorkbenchOnly);
stub_command!(prepare_preview, WindowScope::Common);
stub_command!(quick_export, WindowScope::QuickOnly);
stub_command!(edl_get_board, WindowScope::Common);
stub_command!(edl_recover_board, WindowScope::WorkbenchOnly);
stub_command!(edl_apply_ops, WindowScope::Common);
stub_command!(edl_undo, WindowScope::Common);
stub_command!(edl_redo, WindowScope::Common);
stub_command!(edl_export_file, WindowScope::WorkbenchOnly);
stub_command!(edl_import_file, WindowScope::WorkbenchOnly);
stub_command!(search_sources, WindowScope::WorkbenchOnly);
stub_command!(fetch_transcripts, WindowScope::Common);
stub_command!(transcript_get, WindowScope::Common);
stub_command!(transcript_search_local, WindowScope::Common);
stub_command!(ai_get_gate_status, WindowScope::Common);
stub_command!(ai_diagnose_backend, WindowScope::WorkbenchOnly);
stub_command!(ai_set_consent, WindowScope::WorkbenchOnly);
stub_command!(ai_preview_request, WindowScope::Common);
stub_command!(ai_submit, WindowScope::Common);
stub_command!(ai_get_result, WindowScope::Common);
stub_command!(ai_cancel, WindowScope::Common);
stub_command!(export_board, WindowScope::WorkbenchOnly);
stub_command!(job_retry_failed, WindowScope::WorkbenchOnly);
stub_command!(job_cancel, WindowScope::Common);
stub_command!(cache_get_usage, WindowScope::WorkbenchOnly);
stub_command!(cache_clear, WindowScope::WorkbenchOnly);
stub_command!(doctor_pick_tool, WindowScope::WorkbenchOnly);
stub_command!(doctor_reset_tool, WindowScope::WorkbenchOnly);
stub_command!(doctor_plan, WindowScope::WorkbenchOnly);
stub_command!(doctor_run_plan, WindowScope::WorkbenchOnly);
stub_command!(diagnostics_export, WindowScope::WorkbenchOnly);
stub_command!(secrets_has_key, WindowScope::WorkbenchOnly);
stub_command!(secrets_set_key, WindowScope::WorkbenchOnly);
stub_command!(secrets_clear_key, WindowScope::WorkbenchOnly);
stub_command!(cookies_set_file, WindowScope::WorkbenchOnly);
stub_command!(cookies_clear, WindowScope::WorkbenchOnly);

pub fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        app_get_bootstrap,
        app_get_status,
        app_open_link,
        window_open_workbench,
        window_hide_quick,
        window_report_painted,
        onboarding_complete,
        detect_source_url,
        codec_probe_report,
        probe_source,
        fetch_storyboard,
        prepare_preview,
        quick_draft_save,
        quick_draft_get,
        quick_export,
        edl_get_board,
        edl_recover_board,
        edl_apply_ops,
        edl_undo,
        edl_redo,
        edl_export_file,
        edl_import_file,
        search_sources,
        request_cancel,
        fetch_transcripts,
        transcript_get,
        transcript_search_local,
        ai_get_gate_status,
        ai_diagnose_backend,
        ai_set_consent,
        ai_preview_request,
        ai_submit,
        ai_get_result,
        ai_cancel,
        export_board,
        job_list,
        job_retry_failed,
        job_cancel,
        job_reveal_output,
        cache_get_usage,
        cache_clear,
        doctor_scan,
        doctor_pick_tool,
        doctor_reset_tool,
        doctor_plan,
        doctor_run_plan,
        diagnostics_export,
        settings_get,
        settings_update,
        settings_reset,
        settings_pick_output_dir,
        settings_reset_output_dir,
        quick_prefs_update,
        secrets_has_key,
        secrets_set_key,
        secrets_clear_key,
        cookies_set_file,
        cookies_clear,
        shortcut_set,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_guards_enforce_exact_scope_for_all_commands() {
        assert_eq!(COMMAND_SCOPES.len(), 59);
        for &(name, scope) in COMMAND_SCOPES {
            let quick = check_window_allowed("quick", scope);
            let workbench = check_window_allowed("workbench", scope);
            let unknown = check_window_allowed("other", scope);
            assert_eq!(
                unknown.unwrap_err().code,
                ErrorCode::WindowNotAllowed,
                "{name}"
            );
            match scope {
                WindowScope::Common => {
                    assert!(quick.is_ok(), "{name}");
                    assert!(workbench.is_ok(), "{name}");
                }
                WindowScope::QuickOnly => {
                    assert!(quick.is_ok(), "{name}");
                    assert_eq!(
                        workbench.unwrap_err().code,
                        ErrorCode::WindowNotAllowed,
                        "{name}"
                    );
                }
                WindowScope::WorkbenchOnly => {
                    assert_eq!(
                        quick.unwrap_err().code,
                        ErrorCode::WindowNotAllowed,
                        "{name}"
                    );
                    assert!(workbench.is_ok(), "{name}");
                }
            }
        }
    }
}
