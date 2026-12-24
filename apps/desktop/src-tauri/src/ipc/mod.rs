use ask2clip_core::dto::{AppError, AppStatus, Bootstrap, ErrorCode, LinkId, QuickPrefs, Settings};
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

macro_rules! stub_command {
    ($name:ident, $scope:expr) => {
        #[tauri::command]
        pub fn $name(window: WebviewWindow) -> Result<Value, AppError> {
            not_implemented_yet(&window, $scope)
        }
    };
}

stub_command!(codec_probe_report, WindowScope::Common);
stub_command!(probe_source, WindowScope::Common);
stub_command!(fetch_storyboard, WindowScope::WorkbenchOnly);
stub_command!(prepare_preview, WindowScope::Common);
stub_command!(quick_draft_save, WindowScope::QuickOnly);
stub_command!(quick_draft_get, WindowScope::QuickOnly);
stub_command!(quick_export, WindowScope::QuickOnly);
stub_command!(edl_get_board, WindowScope::Common);
stub_command!(edl_recover_board, WindowScope::WorkbenchOnly);
stub_command!(edl_apply_ops, WindowScope::Common);
stub_command!(edl_undo, WindowScope::Common);
stub_command!(edl_redo, WindowScope::Common);
stub_command!(edl_export_file, WindowScope::WorkbenchOnly);
stub_command!(edl_import_file, WindowScope::WorkbenchOnly);
stub_command!(search_sources, WindowScope::WorkbenchOnly);
stub_command!(request_cancel, WindowScope::Common);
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
stub_command!(job_list, WindowScope::Common);
stub_command!(job_retry_failed, WindowScope::WorkbenchOnly);
stub_command!(job_cancel, WindowScope::Common);
stub_command!(job_reveal_output, WindowScope::Common);
stub_command!(cache_get_usage, WindowScope::WorkbenchOnly);
stub_command!(cache_clear, WindowScope::WorkbenchOnly);
stub_command!(doctor_scan, WindowScope::WorkbenchOnly);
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
