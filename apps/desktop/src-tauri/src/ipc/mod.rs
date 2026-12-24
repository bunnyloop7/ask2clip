use std::fs;
use std::process::Command;
use std::time::Duration;

use ask2clip_core::doctor::plan::{DoctorAction, DoctorPlanPreview, filtered_manager_env};
use ask2clip_core::dto::{
    AppError, AppStatus, Bootstrap, Cut, ErrorCode, JobKind, JobState, JobSummary, JsRuntime,
    LinkId, Quality, QuickPrefs, Settings, SourceInfo, ToolId, ToolReport,
};
use ask2clip_core::engine::failure::{Private, ytdlp_error};
use ask2clip_core::engine::ytdlp::YtDlp;
use ask2clip_core::jobs::{
    ItemOutcome, JobRequest, JobSnapshot, JobSnapshotItem, JobWorkspace, clip_output_name,
};
use ask2clip_core::media_pipeline::{
    PreviewParams, QuickExportParams, run_prepare_preview, run_quick_export,
};
use ask2clip_core::net::fetch_pinned_image_blocking;
use ask2clip_core::process::Running;
use ask2clip_core::source::{SourceUrl, UrlInputOrigin, normalize_url, parse_probe_json};
use ask2clip_core::storage::sha256_hex;
use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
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

    let (platform, canonical, expected_id, start_hint_ms, needs_short_resolve) =
        if let Some(raw_url) = url {
            let norm = normalize_url(&raw_url, UrlInputOrigin::Manual)?;
            (
                norm.platform,
                norm.canonical_url,
                norm.media_id,
                norm.start_hint_ms,
                norm.needs_short_resolve,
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
            (
                platform,
                norm.canonical_url,
                norm.media_id,
                None,
                norm.needs_short_resolve,
            )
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

    let source_url = if needs_short_resolve {
        SourceUrl::tiktok_short(&canonical).ok_or_else(|| AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "short TikTok URL validation failed".into(),
        })?
    } else {
        let Some(ref id_for_url) = expected_id else {
            let _ = ws.cleanup();
            return Err(AppError {
                code: ErrorCode::UrlUnsupported,
                retryable: false,
                detail_redacted: "missing media id".into(),
            });
        };
        SourceUrl::new(platform, id_for_url, &canonical).ok_or_else(|| AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "canonical URL validation failed".into(),
        })?
    };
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

    let mut probed = parse_probe_json(
        &finished.stdout,
        platform,
        expected_id.as_deref(),
        start_hint_ms,
        false,
    )?;

    if let Some(ref thumb_url) = probed.thumbnail_url
        && let Ok(img) = fetch_pinned_image_blocking(thumb_url)
    {
        let thumbs_dir = paths.cache_root().join("thumbs");
        if fs::create_dir_all(&thumbs_dir).is_ok() {
            let ext = match img.mime {
                "image/png" => "png",
                "image/webp" => "webp",
                _ => "jpg",
            };
            let file_path = thumbs_dir.join(format!("{}.{ext}", sha256_hex(thumb_url.as_bytes())));
            if fs::write(&file_path, &img.bytes).is_ok()
                && let Ok(token) = state.register_media_file(file_path, img.mime)
            {
                probed.info.thumb_token = Some(token);
            }
        }
    }

    let info = probed.info.clone();
    state.cache_probed_source(probed);
    Ok(info)
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeRangeArg {
    pub in_ms: u64,
    pub out_ms: u64,
}

#[tauri::command]
pub fn prepare_preview(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    source_key: String,
    window_range: Option<TimeRangeArg>,
    force_proxy: Option<bool>,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.require_onboarding()?;
    let source = state
        .source_descriptor(&source_key)
        .ok_or_else(|| AppError {
            code: ErrorCode::SourceNotProbed,
            retryable: true,
            detail_redacted: "source must be probed before previewing".into(),
        })?;
    let tools = state.resolve_tool_runtime()?;
    let paths = state.storage_paths();
    let codec_support = state.codec_support();
    let engine = state.job_engine();
    let cache = state.cache();
    let req_window = window_range.map(|r| (r.in_ms, r.out_ms));

    let request = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::Preview,
            edl_rev: None,
            items: vec![JobSnapshotItem {
                index: 0,
                clip_id: None,
                source_key: Some(source_key.clone()),
                output_dir: paths.proxies_cache_dir(),
                output_name: "preview.mp4".into(),
                estimated_bytes: None,
                payload: serde_json::json!({ "window": req_window, "force_proxy": force_proxy.unwrap_or(false) }).to_string(),
            }],
        },
        available_space_override: None,
    };
    let (job_id, is_new) = engine.register(&request)?;
    if is_new {
        let job_id_bg = job_id.clone();
        let params = PreviewParams {
            source,
            window: req_window,
            force_proxy: force_proxy.unwrap_or(false),
            codec_support,
            tools,
            paths,
        };
        std::thread::spawn(move || {
            let _ = engine.execute_registered(&job_id_bg, None, |ctx, _| {
                let prepared = run_prepare_preview(ctx, &cache, &params)?;
                if let Some(app_state) = app.try_state::<AppState>() {
                    let token = app_state
                        .register_media_file(prepared.file_path.clone(), prepared.mime)?;
                    let payload = serde_json::json!({
                        "source_key": params.source.source_key,
                        "media_token": token,
                        "path": prepared.ready_path,
                        "window": prepared.window.map(|(in_ms, out_ms)| serde_json::json!({ "in_ms": in_ms, "out_ms": out_ms })),
                        "media_origin_ms": prepared.media_origin_ms,
                    });
                    let _ = app.emit("preview://ready", payload);
                }
                Ok(ItemOutcome {
                    output_name: None,
                    actual_in_ms: prepared.window.map(|(s, _)| s),
                    actual_out_ms: prepared.window.map(|(_, e)| e),
                    qc: None,
                })
            });
        });
    }
    Ok(job_id)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn quick_export(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    idempotency_key: String,
    source_key: String,
    range: Option<TimeRangeArg>,
    quality: Quality,
    cut: Cut,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    state.require_onboarding()?;
    let source = state
        .source_descriptor(&source_key)
        .ok_or_else(|| AppError {
            code: ErrorCode::SourceNotProbed,
            retryable: true,
            detail_redacted: "source must be probed before export".into(),
        })?;
    let tools = state.resolve_tool_runtime()?;
    let paths = state.storage_paths();
    let output_dir = state.resolve_output_dir();
    let range_tuple = range.map(|r| (r.in_ms, r.out_ms));
    let output_name = clip_output_name(
        &source.title,
        source.platform,
        &source.media_id,
        range_tuple,
        "mp4",
    );

    let engine = state.job_engine();
    let cache = state.cache();
    let request = JobRequest {
        idempotency_key: Some(idempotency_key),
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::QuickExport,
            edl_rev: None,
            items: vec![JobSnapshotItem {
                index: 0,
                clip_id: None,
                source_key: Some(source_key),
                output_dir: output_dir.clone(),
                output_name: output_name.clone(),
                estimated_bytes: None,
                payload:
                    serde_json::json!({ "range": range_tuple, "quality": quality, "cut": cut })
                        .to_string(),
            }],
        },
        available_space_override: None,
    };
    let (job_id, is_new) = engine.register(&request)?;
    if is_new {
        let job_id_bg = job_id.clone();
        let params = QuickExportParams {
            source,
            range: range_tuple,
            cut,
            quality,
            output_dir: output_dir.clone(),
            output_name,
            tools,
            paths,
        };
        std::thread::spawn(move || {
            let summary = engine.execute_registered(&job_id_bg, None, |ctx, _| {
                run_quick_export(ctx, &cache, &params)
            });
            if summary.state == JobState::Completed
                && let Some(file_name) = summary
                    .items
                    .first()
                    .and_then(|item| item.output_name.as_deref())
                && let Some(app_state) = app.try_state::<AppState>()
            {
                app_state.register_job_output(job_id_bg, output_dir.join(file_name));
            }
        });
    }
    Ok(job_id)
}

#[tauri::command]
pub fn job_cancel(
    window: WebviewWindow,
    state: State<'_, AppState>,
    job_id: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let _ = state.cancel_job(&job_id);
    Ok(())
}

#[tauri::command]
pub fn doctor_pick_tool(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    tool: ToolId,
) -> Result<Option<ToolReport>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let picked = app.dialog().file().blocking_pick_file();
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path = file_path.into_path().map_err(|_| AppError {
        code: ErrorCode::ToolRejectedShim,
        retryable: false,
        detail_redacted: "selected path is not a filesystem path".into(),
    })?;
    let report = state.set_pinned_tool(tool, Some(path))?;
    if let Some(scan) = state.cached_scan() {
        let _ = app.emit("doctor://changed", &scan.reports);
    }
    Ok(Some(report))
}

#[tauri::command]
pub fn doctor_reset_tool(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    tool: ToolId,
) -> Result<ToolReport, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let report = state.set_pinned_tool(tool, None)?;
    if let Some(scan) = state.cached_scan() {
        let _ = app.emit("doctor://changed", &scan.reports);
    }
    Ok(report)
}

#[tauri::command]
pub fn doctor_plan(
    window: WebviewWindow,
    state: State<'_, AppState>,
    action: DoctorAction,
    tool: ToolId,
    target: Option<String>,
) -> Result<DoctorPlanPreview, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.create_doctor_plan(action, tool, target)
}

#[tauri::command]
pub fn doctor_run_plan(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    plan_id: String,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let preview = state.peek_doctor_plan(&plan_id)?;
    let mut prompt = format!(
        "Run package manager command?\n\n{}",
        preview.command_preview
    );
    if let Some(ref hint) = preview.rollback_hint {
        prompt.push_str("\n\n");
        prompt.push_str(hint);
    }
    let confirmed = app
        .dialog()
        .message(prompt)
        .title("Tool Doctor")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancel)
        .blocking_show();
    if !confirmed {
        return Err(AppError {
            code: ErrorCode::JobCancelled,
            retryable: false,
            detail_redacted: "user cancelled tool installation plan".into(),
        });
    }

    let plan = state.take_doctor_plan(&plan_id)?;
    let engine = state.job_engine();
    let paths = state.storage_paths();
    let request = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::Doctor,
            edl_rev: None,
            items: vec![JobSnapshotItem {
                index: 0,
                clip_id: None,
                source_key: None,
                output_dir: paths.data_dir.clone(),
                output_name: "doctor".into(),
                estimated_bytes: None,
                payload: plan.command_preview.clone(),
            }],
        },
        available_space_override: None,
    };
    let (job_id, _) = engine.register(&request)?;
    let job_id_bg = job_id.clone();
    std::thread::spawn(move || {
        let _ = engine.execute_registered(&job_id_bg, None, |ctx, _| {
            ctx.set_stage(JobState::Processing)?;
            let mut cmd = Command::new(&plan.manager_path);
            cmd.args(&plan.args);
            cmd.env_clear();
            cmd.envs(filtered_manager_env());
            #[cfg(windows)]
            if plan.manager == ask2clip_core::dto::ToolManager::Winget {
                use std::os::windows::process::CommandExt;
                const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
                cmd.creation_flags(CREATE_NEW_CONSOLE);
            }
            let status = cmd.status().map_err(|_| AppError {
                code: ErrorCode::DoctorCommandFailed,
                retryable: true,
                detail_redacted: "failed to execute package manager".into(),
            })?;
            if let Some(app_state) = app.try_state::<AppState>() {
                let reports = app_state.scan_tools();
                let _ = app.emit("doctor://changed", &reports);
            }
            if !status.success() {
                return Err(AppError {
                    code: ErrorCode::DoctorCommandFailed,
                    retryable: true,
                    detail_redacted: "package manager exited with non-zero status".into(),
                });
            }
            Ok(ItemOutcome {
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });
    });
    Ok(job_id)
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
stub_command!(cache_get_usage, WindowScope::WorkbenchOnly);
stub_command!(cache_clear, WindowScope::WorkbenchOnly);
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
