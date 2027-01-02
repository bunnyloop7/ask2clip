use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ask2clip_core::ai_runtime::{BackendGateStatus, execute_mode1_blocking};
use ask2clip_core::board::{BoardApplyResult, BoardOp, BoardView, RecoverAction, clips_to_export};
use ask2clip_core::composite::{CompositeClipInput, CompositeExportParams, run_composite_export};
use ask2clip_core::doctor::plan::{DoctorAction, DoctorPlanPreview, filtered_manager_env};
use ask2clip_core::dto::{
    AiPreview, AiRequestKind, AiResult, AppError, AppStatus, Bootstrap, Candidate, Crop, Cue, Cut,
    ErrorCode, ExportFormat, Hit, JobKind, JobState, JobSummary, JsRuntime, LinkId, Platform,
    Quality, QuickPrefs, Settings, SourceInfo, StoryboardSprite, TargetSize, ToolId, ToolReport,
};
use ask2clip_core::edl::ExportMode;
use ask2clip_core::engine::failure::{Private, ytdlp_error};
use ask2clip_core::engine::ytdlp::YtDlp;
use ask2clip_core::jobs::workspace::free_space;
use ask2clip_core::jobs::{
    ItemContext, ItemOutcome, JobRequest, JobSnapshot, JobSnapshotItem, JobWorkspace,
    board_clip_output_name, clip_output_name, composite_output_name, still_output_name,
};
use ask2clip_core::look_ahead::LookAhead;
use ask2clip_core::media_pipeline::{
    PreviewParams, QuickExportParams, SavedLookup, SourceDescriptor, ToolRuntime,
    extract_preview_waveform, run_prepare_preview, run_queued_export,
};
use ask2clip_core::net::fetch_pinned_image_blocking;
use ask2clip_core::nle::{
    generate_board_cmx_edl, generate_board_csv, generate_board_fcpxml, generate_board_otio,
    generate_board_srt, generate_board_vtt, generate_range_srt,
};
use ask2clip_core::preview::MediaFile;
use ask2clip_core::process::{CancelToken, Running};
use ask2clip_core::source::{
    NormalizedUrl, ProbedSource, SourceUrl, UrlInputOrigin, normalize_url, parse_probe_json,
    youtube_picture_url,
};
use ask2clip_core::storage::atomic::write_atomic;
use ask2clip_core::storage::cache::{CacheKind, CacheUsage};
use ask2clip_core::storage::{now_utc_secs, sha256_hex};
use ask2clip_core::time::{Fade, Speed};
use ask2clip_core::transcript::{
    parse_search_candidates, parse_storyboard_sheet_at, parse_storyboard_sheets, parse_vtt,
    pick_subtitle_lang, search_local_transcript, search_thumbnail_urls,
};
use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

use crate::app::shortcut::rebind_shortcut;
use crate::app::window_state::save_windows;
use crate::app::{
    AppState, JobParams, SettingsPatch, WorkbenchRoute, link_url, refresh_tray, show_quick,
    show_workbench_with_list,
};
use crate::clipboard::copy_files;
use crate::detect::{self, DetectResult};
use crate::keep_awake::KeepAwake;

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
    ("window_open_quick", WindowScope::WorkbenchOnly),
    ("window_report_painted", WindowScope::Common),
    ("onboarding_complete", WindowScope::WorkbenchOnly),
    ("detect_source_url", WindowScope::QuickOnly),
    ("codec_probe_report", WindowScope::Common),
    ("probe_source", WindowScope::Common),
    ("lookup_picture", WindowScope::Common),
    ("fetch_storyboard", WindowScope::Common),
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
    ("edl_export_nle", WindowScope::WorkbenchOnly),
    ("edl_import_file", WindowScope::WorkbenchOnly),
    ("search_sources", WindowScope::WorkbenchOnly),
    ("request_cancel", WindowScope::Common),
    ("fetch_transcripts", WindowScope::Common),
    ("transcript_get", WindowScope::Common),
    ("transcript_export_srt", WindowScope::Common),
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
    ("job_retry_failed", WindowScope::Common),
    ("job_cancel", WindowScope::Common),
    ("job_reveal_output", WindowScope::Common),
    ("job_copy_output", WindowScope::Common),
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

async fn run_blocking<T, F>(task: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: true,
            detail_redacted: "background IPC task failed".into(),
        })?
}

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
    urls: Option<Vec<String>>,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    show_workbench_with_list(&app, route, &urls.unwrap_or_default());
    Ok(())
}

#[tauri::command]
pub fn window_open_quick(app: AppHandle, window: WebviewWindow) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    show_quick(&app, "tray");
    Ok(())
}

#[tauri::command]
pub fn window_hide_quick(app: AppHandle, window: WebviewWindow) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    window.hide().map_err(|_| AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "failed to hide quick window".into(),
    })?;
    save_windows(&app);
    Ok(())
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
    refresh_tray(&app);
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
    refresh_tray(&app);
    let _ = app.emit("settings://changed", &boot);
    Ok(settings)
}

#[tauri::command]
pub async fn settings_pick_output_dir(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<String>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let picked = app.dialog().file().blocking_pick_folder();
        let Some(file_path) = picked else {
            return Ok(None);
        };
        let path = file_path.into_path().map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected output path is not a filesystem path".into(),
        })?;
        app.state::<AppState>().set_output_dir(Some(path)).map(Some)
    })
    .await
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
pub async fn detect_source_url(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<DetectResult, AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    run_blocking(move || {
        let enabled = app.state::<AppState>().address_bar_enabled();
        Ok(detect::detect_source_url(enabled))
    })
    .await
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
pub async fn doctor_scan(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Vec<ToolReport>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let reports = app.state::<AppState>().scan_tools();
        let _ = app.emit("doctor://changed", &reports);
        Ok(reports)
    })
    .await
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
    let Some(path) = state.job_output_paths(&job_id).into_iter().next() else {
        return Err(output_unavailable());
    };
    app.opener().reveal_item_in_dir(path).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to reveal output file in system file manager".into(),
    })
}

/// Puts the finished files on the clipboard, as the file manager does.
#[tauri::command]
pub async fn job_copy_output(
    app: AppHandle,
    window: WebviewWindow,
    job_id: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    run_blocking(move || {
        let paths = app.state::<AppState>().job_output_paths(&job_id);
        copy_outputs(&window, paths)
    })
    .await
}

fn output_unavailable() -> AppError {
    AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: false,
        detail_redacted: "output file is not available for this job".into(),
    }
}

/// The files that a job has completed. All of them lie in one folder.
fn completed_files(summary: &JobSummary, folder: &Path) -> Vec<PathBuf> {
    let names = summary.items.iter().filter_map(|i| i.output_name.as_ref());
    names.map(|name| folder.join(name)).collect()
}

#[tauri::command]
pub async fn probe_source(
    app: AppHandle,
    window: WebviewWindow,
    request_id: String,
    url: Option<String>,
    source_key: Option<String>,
) -> Result<SourceInfo, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    run_blocking(move || {
        probe_source_blocking(&app.state::<AppState>(), request_id, url, source_key)
    })
    .await
}

fn probe_source_blocking(
    state: &AppState,
    request_id: String,
    url: Option<String>,
    source_key: Option<String>,
) -> Result<SourceInfo, AppError> {
    state.require_onboarding()?;

    let address = if let Some(raw_url) = url {
        normalize_url(&raw_url, UrlInputOrigin::Manual)?
    } else if let Some(key) = source_key {
        known_address(state, &key)?
    } else {
        return Err(AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "url or source_key is required".into(),
        });
    };
    if let Some(info) = state.recent_lookup(&address) {
        return Ok(info);
    }

    let cancel = state.register_request(request_id.clone());
    let looked_up = look_up_source(state, &address, &cancel);
    state.finish_request(&request_id);
    let mut probed = looked_up?;

    if let Some(ref thumb_url) = probed.thumbnail_url
        && let Some((path, mime)) = fetch_image(
            &thumbs_dir(state),
            &sha256_hex(thumb_url.as_bytes()),
            thumb_url,
        )
        && let Ok(token) = state.register_media_file(MediaFile::Local(path), mime)
    {
        probed.info.thumb_token = Some(token);
    }

    let info = probed.info.clone();
    state.cache_probed_source(probed);
    Ok(info)
}

/// The media token of the picture of the video at `url`, shown until a scene of it is known.
/// Starts no lookup.
#[tauri::command]
pub async fn lookup_picture(
    app: AppHandle,
    window: WebviewWindow,
    url: String,
) -> Result<Option<String>, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    run_blocking(move || {
        let state = app.state::<AppState>();
        state.require_onboarding()?;
        let address = normalize_url(&url, UrlInputOrigin::Manual)?;
        Ok(youtube_picture_url(&address).and_then(|picture| {
            let stem = sha256_hex(picture.as_bytes());
            let (path, mime) = cached_image(&thumbs_dir(&state), &stem, &picture)?;
            state.register_media_file(MediaFile::Local(path), mime).ok()
        }))
    })
    .await
}

const IMAGE_TYPES: [(&str, &str); 3] = [
    ("jpg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
];

fn thumbs_dir(state: &AppState) -> PathBuf {
    state.storage_paths().cache_root().join("thumbs")
}

/// Fetches the picture at `url` into `dir` as `stem` with the ending of its type.
fn fetch_image(dir: &Path, stem: &str, url: &str) -> Option<(PathBuf, &'static str)> {
    let img = fetch_pinned_image_blocking(url).ok()?;
    let (ext, _) = IMAGE_TYPES.iter().find(|(_, mime)| *mime == img.mime)?;
    let path = dir.join(format!("{stem}.{ext}"));
    write_atomic(&path, &img.bytes).ok()?;
    Some((path, img.mime))
}

/// Like [`fetch_image`], but a picture that is there already is not fetched again.
fn cached_image(dir: &Path, stem: &str, url: &str) -> Option<(PathBuf, &'static str)> {
    let known = IMAGE_TYPES.iter().find_map(|(ext, mime)| {
        let path = dir.join(format!("{stem}.{ext}"));
        path.is_file().then_some((path, *mime))
    });
    known.or_else(|| fetch_image(dir, stem, url))
}

fn known_address(state: &AppState, source_key: &str) -> Result<NormalizedUrl, AppError> {
    let (_, known) = state.source_known_url(source_key).ok_or_else(|| AppError {
        code: ErrorCode::SourceNotProbed,
        retryable: true,
        detail_redacted: "source is not in registry".into(),
    })?;
    normalize_url(&known, UrlInputOrigin::Manual)
}

/// The lookup of a known source with usable media addresses.
fn recent_raw_lookup(
    state: &AppState,
    source_key: &str,
    cancel: &CancelToken,
) -> Result<Vec<u8>, AppError> {
    let _turn = state.wait_renewal_turn(source_key, cancel)?;
    if let Some(probed) = state.get_fresh_probed_source(source_key) {
        return Ok(probed.raw_json);
    }
    let address = known_address(state, source_key)?;
    let mut probed = look_up_source(state, &address, cancel)?;
    if let Some(previous) = state.get_probed_source(source_key) {
        probed.info.thumb_token = previous.info.thumb_token;
    }
    let raw = probed.raw_json.clone();
    state.cache_probed_source(probed);
    Ok(raw)
}

fn describe_source(
    app: &AppHandle,
    state: &AppState,
    source_key: &str,
) -> Option<SourceDescriptor> {
    let (app, key) = (app.clone(), source_key.to_owned());
    let (checked_app, checked_key) = (app.clone(), key.clone());
    let renew = move |cancel: &CancelToken| recent_raw_lookup(&app.state(), &key, cancel);
    let is_fresh = move || {
        let state = checked_app.state::<AppState>();
        state.has_fresh_source(&checked_key)
    };
    state.source_descriptor(source_key, Arc::new(renew), Arc::new(is_fresh))
}

fn look_up_source(
    state: &AppState,
    address: &NormalizedUrl,
    cancel: &CancelToken,
) -> Result<ProbedSource, AppError> {
    let platform = address.platform;
    let canonical = &address.canonical_url;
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
    let ws = JobWorkspace::create_unique(&paths, "probe")?;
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
        bounded_requests: false,
    };

    let source_url = if address.needs_short_resolve {
        SourceUrl::tiktok_short(canonical).ok_or_else(|| AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "short TikTok URL validation failed".into(),
        })?
    } else {
        let Some(ref id_for_url) = address.media_id else {
            let _ = ws.cleanup();
            return Err(AppError {
                code: ErrorCode::UrlUnsupported,
                retryable: false,
                detail_redacted: "missing media id".into(),
            });
        };
        SourceUrl::new(platform, id_for_url, canonical).ok_or_else(|| AppError {
            code: ErrorCode::UrlUnsupported,
            retryable: false,
            detail_redacted: "canonical URL validation failed".into(),
        })?
    };
    let args = tool.lookup(&source_url, None);
    let mut used_cookies = false;
    let mut result = Running::start(&yt_dlp_path, args, ws.dir())
        .and_then(|running| running.wait_for_output(cancel, Some(Duration::from_secs(30))));

    if let Ok(ref fin) = result
        && !fin.status.success()
    {
        let private = Private {
            home: None,
            cookies: None,
        };
        let err = ytdlp_error(&fin.log, &private);
        if err.code == ErrorCode::SourceLoginRequired
            && let Some(cookie_path) = state.platform_cookie_path(platform)
            && let Ok(job_cookie) =
                ask2clip_core::cookies::stage_job_cookie_copy(&cookie_path, platform, ws.dir())
        {
            used_cookies = true;
            let cookie_args = tool.lookup(&source_url, Some(&job_cookie));
            result = Running::start(&yt_dlp_path, cookie_args, ws.dir())
                .and_then(|running| running.wait_for_output(cancel, Some(Duration::from_secs(30))));
            let _ = fs::remove_file(&job_cookie);
        }
    }
    let _ = ws.cleanup();

    let finished = result?;
    if !finished.status.success() {
        let private = Private {
            home: None,
            cookies: None,
        };
        return Err(ytdlp_error(&finished.log, &private));
    }

    parse_probe_json(
        &finished.stdout,
        platform,
        address.media_id.as_deref(),
        address.start_hint_ms,
        used_cookies,
    )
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
    stream: Option<bool>,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.require_onboarding()?;
    let source = describe_source(&app, &state, &source_key).ok_or_else(|| AppError {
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
                payload: serde_json::json!({ "window": req_window, "force_proxy": force_proxy.unwrap_or(false), "stream": stream }).to_string(),
            }],
        },
        available_space_override: None,
    };
    let (job_id, is_new) = engine.register(&request)?;
    if is_new {
        let job_id_bg = job_id.clone();
        let target_window = window.label().to_owned();
        state.cancel_window_waveform(&target_window);
        let ffmpeg_for_wf = tools.ffmpeg.clone();
        let jobs_dir_for_wf = paths.jobs_dir();
        let source_key_for_wf = source_key.clone();
        let params = PreviewParams {
            source,
            window: req_window,
            force_proxy: force_proxy.unwrap_or(false),
            stream_on: (stream == Some(true))
                .then(|| tauri::async_runtime::handle().inner().clone()),
            codec_support,
            tools,
            paths,
        };
        std::thread::spawn(move || {
            let mut prepared_for_wf: Option<(PathBuf, u64)> = None;
            let exec_res = engine.execute_registered(&job_id_bg, None, |ctx, _| {
                let prepared = run_prepare_preview(ctx, &cache, &params)?;
                if let Some(app_state) = app.try_state::<AppState>() {
                    let token = app_state
                        .register_media_file(prepared.file.clone(), prepared.mime)?;
                    if matches!(prepared.file, MediaFile::Remote(_)) {
                        app_state.keep_newest_streams(&target_window, &token);
                    }
                    let payload = serde_json::json!({
                        "job_id": job_id_bg,
                        "source_key": params.source.source_key,
                        "media_token": token,
                        "path": prepared.ready_path,
                        "window": prepared.window.map(|(in_ms, out_ms)| serde_json::json!({ "in_ms": in_ms, "out_ms": out_ms })),
                        "media_origin_ms": prepared.media_origin_ms,
                    });
                    let _ = app.emit_to(&target_window, "preview://ready", payload);
                    if let MediaFile::Local(path) = &prepared.file {
                        prepared_for_wf = Some((path.clone(), prepared.media_origin_ms));
                    }
                }
                Ok(ItemOutcome {
                    output_name: None,
                    actual_in_ms: prepared.window.map(|(s, _)| s),
                    actual_out_ms: prepared.window.map(|(_, e)| e),
                    qc: None,
                })
            });
            if exec_res.state == JobState::Completed
                && let Some((media_path, origin_ms)) = prepared_for_wf
                && let Some(app_state) = app.try_state::<AppState>()
            {
                let wf_cancel = app_state.replace_window_waveform_token(&target_window);
                let wf_dir = jobs_dir_for_wf.join(format!("wf_{job_id_bg}"));
                let _ = fs::create_dir_all(&wf_dir);
                if let Some(wf) = extract_preview_waveform(
                    &ffmpeg_for_wf,
                    &media_path,
                    origin_ms,
                    &wf_dir,
                    &wf_cancel,
                ) && !wf_cancel.is_cancelled()
                {
                    let wf_payload = serde_json::json!({
                        "job_id": job_id_bg,
                        "source_key": source_key_for_wf,
                        "start_ms": wf.start_ms,
                        "end_ms": wf.end_ms,
                        "peaks": wf.peaks,
                        "silences": wf.silences,
                    });
                    let _ = app.emit_to(&target_window, "preview://waveform", wf_payload);
                }
                let _ = fs::remove_dir_all(&wf_dir);
            }
            if let Some(app_state) = app.try_state::<AppState>() {
                app_state.enforce_cache_limits();
            }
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
    normalize_loudness: Option<bool>,
    target_size: Option<TargetSize>,
    crop: Option<Crop>,
    format: Option<ExportFormat>,
    at_ms: Option<u64>,
    speed_pct: Option<u32>,
    fade_ms: Option<u32>,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::QuickOnly)?;
    state.require_onboarding()?;
    let speed = Speed::new(speed_pct.unwrap_or(100)).ok_or_else(|| AppError {
        code: ErrorCode::RangeInvalid,
        retryable: false,
        detail_redacted: "this speed is not offered".into(),
    })?;
    let fade = Fade::new(fade_ms.unwrap_or(0)).ok_or_else(|| AppError {
        code: ErrorCode::RangeInvalid,
        retryable: false,
        detail_redacted: "this fade is not offered".into(),
    })?;
    let source = describe_source(&app, &state, &source_key).ok_or_else(|| AppError {
        code: ErrorCode::SourceNotProbed,
        retryable: true,
        detail_redacted: "source must be probed before export".into(),
    })?;
    let tools = state.resolve_tool_runtime()?;
    let paths = state.storage_paths();
    let output_dir = state.resolve_output_dir();
    let range_tuple = range.map(|r| (r.in_ms, r.out_ms));
    let format = format.unwrap_or_default();
    // Only what is encoded again can fade, and only a range has ends of its own.
    let can_fade = range_tuple.is_some()
        && match format {
            ExportFormat::Video => cut == Cut::Precise,
            ExportFormat::M4a | ExportFormat::Mp3 => true,
            ExportFormat::Gif | ExportFormat::Png => false,
        };
    let fade = if can_fade { fade } else { Fade::NONE };
    let output_name = match at_ms {
        Some(at_ms) => still_output_name(
            &source.title,
            source.platform,
            &source.media_id,
            at_ms,
            format.extension(),
        ),
        None => clip_output_name(
            &source.title,
            source.platform,
            &source.media_id,
            range_tuple,
            speed,
            format.extension(),
        ),
    };

    let engine = state.job_engine();
    let norm_loudness = normalize_loudness.unwrap_or(false);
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
                payload: serde_json::json!({
                    "range": range_tuple,
                    "quality": quality,
                    "cut": cut,
                    "normalize_loudness": norm_loudness,
                    "target_size": target_size,
                    "crop": crop,
                    "format": format,
                    "at_ms": at_ms,
                    "speed_pct": speed.pct(),
                    "fade_ms": fade.ms(),
                })
                .to_string(),
            }],
        },
        available_space_override: None,
    };
    let cookie_file = state.platform_cookie_path(source.platform);
    let (job_id, is_new) = engine.register(&request)?;
    if is_new {
        let params = QuickExportParams {
            source,
            range: range_tuple,
            at_ms,
            cut,
            quality,
            format,
            target_size,
            crop,
            speed,
            fade,
            normalize_loudness: norm_loudness,
            cookie_file,
            output_dir: output_dir.clone(),
            output_name,
            tools,
            paths,
        };
        let params = JobParams::Clips([(0, params)].into());
        start_export_job(app.clone(), &state, job_id.clone(), params);
    }
    Ok(job_id)
}

/// Keeps the parameters for a retry and runs the job in the background.
fn start_export_job(app: AppHandle, state: &AppState, job_id: String, params: JobParams) {
    state.store_job_params(job_id.clone(), params.clone());
    let engine = state.job_engine();
    let cache = state.cache();
    std::thread::spawn(move || {
        // Dropped with the closure's locals, also if the job panics.
        let awake = KeepAwake::hold();
        let mut look_ahead = LookAhead::default();
        let summary = engine.execute_registered(&job_id, None, |ctx, item| match &params {
            JobParams::Clips(clips) => {
                let clip = clips.get(&item.index).ok_or_else(|| AppError {
                    code: ErrorCode::InternalStateError,
                    retryable: false,
                    detail_redacted: "missing export item parameters".into(),
                })?;
                let later: Vec<_> = ctx
                    .later_item_indices()
                    .filter_map(|index| clips.get(&index))
                    .collect();
                run_queued_export(ctx, &cache, clip, &later, &mut look_ahead)
            }
            JobParams::Composite(composite) => run_composite_export(ctx, &cache, composite),
        });
        drop(awake);
        let folder = match &params {
            JobParams::Clips(clips) => clips.values().next().map(|clip| &clip.output_dir),
            JobParams::Composite(composite) => Some(&composite.output_dir),
        };
        if let Some(folder) = folder
            && let Some(app_state) = app.try_state::<AppState>()
        {
            let files = completed_files(&summary, folder);
            app_state.register_job_outputs(job_id.clone(), files.clone());
            app_state.enforce_cache_limits();
            if summary.kind == JobKind::QuickExport
                && summary.state == JobState::Completed
                && app_state.settings_snapshot().quick_prefs.copy_when_done
            {
                copy_finished(app.clone(), job_id, files);
            }
        }
    });
}

/// Copies on the same kind of thread as `job_copy_output`. Only success is reported.
fn copy_finished(app: AppHandle, job_id: String, files: Vec<PathBuf>) {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(window) = app.get_webview_window("quick") else {
            return;
        };
        match copy_outputs(&window, files) {
            Ok(()) => {
                let _ = app.emit("job://copied", serde_json::json!({ "job_id": job_id }));
            }
            Err(error) => {
                tracing::warn!(detail = %error.detail_redacted, "finished file was not copied");
            }
        }
    });
}

/// Puts those of `paths` that still exist on the clipboard. `window` owns it on Windows.
fn copy_outputs(window: &WebviewWindow, mut paths: Vec<PathBuf>) -> Result<(), AppError> {
    paths.retain(|path| path.is_file());
    if paths.is_empty() {
        return Err(output_unavailable());
    }
    #[cfg(windows)]
    let copied = window
        .hwnd()
        .map_err(|_| "window is gone")
        .and_then(|owner| copy_files(owner.0 as isize, &paths));
    #[cfg(not(windows))]
    let copied = {
        let _ = window;
        copy_files(&paths)
    };
    copied.map_err(|detail| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: detail.into(),
    })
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
pub async fn doctor_pick_tool(
    app: AppHandle,
    window: WebviewWindow,
    tool: ToolId,
) -> Result<Option<ToolReport>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let picked = app.dialog().file().blocking_pick_file();
        let Some(file_path) = picked else {
            return Ok(None);
        };
        let path = file_path.into_path().map_err(|_| AppError {
            code: ErrorCode::ToolRejectedShim,
            retryable: false,
            detail_redacted: "selected path is not a filesystem path".into(),
        })?;
        let state = app.state::<AppState>();
        let report = state.set_pinned_tool(tool, Some(path))?;
        if let Some(scan) = state.cached_scan() {
            let _ = app.emit("doctor://changed", &scan.reports);
        }
        Ok(Some(report))
    })
    .await
}

#[tauri::command]
pub async fn doctor_reset_tool(
    app: AppHandle,
    window: WebviewWindow,
    tool: ToolId,
) -> Result<ToolReport, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let state = app.state::<AppState>();
        let report = state.set_pinned_tool(tool, None)?;
        if let Some(scan) = state.cached_scan() {
            let _ = app.emit("doctor://changed", &scan.reports);
        }
        Ok(report)
    })
    .await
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
pub async fn doctor_run_plan(
    app: AppHandle,
    window: WebviewWindow,
    plan_id: String,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || doctor_run_plan_blocking(app, plan_id)).await
}

fn doctor_run_plan_blocking(app: AppHandle, plan_id: String) -> Result<String, AppError> {
    let state = app.state::<AppState>();
    let preview = state.peek_doctor_plan(&plan_id)?;
    let texts = state.texts();
    let mut prompt = format!("{}\n\n{}", texts.install_question, preview.command_preview);
    if let Some(ref hint) = preview.rollback_hint {
        prompt.push_str("\n\n");
        prompt.push_str(texts.rollback_hint(hint));
    }
    let confirmed = app
        .dialog()
        .message(prompt)
        .title(texts.install_title)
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
            #[cfg(not(windows))]
            {
                use std::process::Stdio;
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
            }
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            let mut child = cmd.spawn().map_err(|_| AppError {
                code: ErrorCode::DoctorCommandFailed,
                retryable: true,
                detail_redacted: "failed to execute package manager".into(),
            })?;
            let status = loop {
                if ctx.cancel_token().is_cancelled() {
                    if !matches!(child.try_wait(), Ok(Some(_))) {
                        #[cfg(unix)]
                        {
                            unsafe extern "C" {
                                fn kill(pid: i32, sig: i32) -> i32;
                            }
                            const SIGTERM: i32 = 15;
                            const SIGKILL: i32 = 9;
                            let pid = child.id() as i32;
                            if pid > 0 {
                                unsafe {
                                    let _ = kill(-pid, SIGTERM);
                                }
                                let grace = std::time::Instant::now();
                                while grace.elapsed() < Duration::from_secs(2) {
                                    if matches!(child.try_wait(), Ok(Some(_))) {
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(50));
                                }
                                if matches!(child.try_wait(), Ok(None)) {
                                    unsafe {
                                        let _ = kill(-pid, SIGKILL);
                                    }
                                }
                            }
                        }
                        let _ = child.kill();
                    }
                    let _ = child.wait();
                    return Err(AppError {
                        code: ErrorCode::JobCancelled,
                        retryable: false,
                        detail_redacted: "doctor command cancelled".into(),
                    });
                }
                match child.try_wait() {
                    Ok(Some(st)) => break st,
                    Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(AppError {
                            code: ErrorCode::DoctorCommandFailed,
                            retryable: true,
                            detail_redacted: "failed waiting on package manager".into(),
                        });
                    }
                }
            };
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

#[tauri::command]
pub fn edl_get_board(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<BoardView, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.board_get()
}

#[tauri::command]
pub fn edl_recover_board(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    action: RecoverAction,
) -> Result<BoardView, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    let view = state.board_recover(action)?;
    let _ = app.emit("edl://changed", serde_json::json!({ "rev": view.rev }));
    Ok(view)
}

#[tauri::command]
pub fn edl_apply_ops(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    base_rev: u64,
    ops: Vec<BoardOp>,
) -> Result<BoardApplyResult, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let res = state.board_apply_ops(base_rev, &ops)?;
    let _ = app.emit("edl://changed", serde_json::json!({ "rev": res.rev }));
    Ok(res)
}

#[tauri::command]
pub fn edl_undo(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let rev = state.board_undo()?;
    let _ = app.emit("edl://changed", serde_json::json!({ "rev": rev }));
    Ok(serde_json::json!({ "rev": rev }))
}

#[tauri::command]
pub fn edl_redo(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let rev = state.board_redo()?;
    let _ = app.emit("edl://changed", serde_json::json!({ "rev": rev }));
    Ok(serde_json::json!({ "rev": rev }))
}

#[tauri::command]
pub async fn edl_export_file(app: AppHandle, window: WebviewWindow) -> Result<bool, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let bytes = app.state::<AppState>().board_export_bytes()?;
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter(app.state::<AppState>().texts().file_clip_edl, &["json"])
            .set_file_name("board.edl.json")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = picked.into_path().map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected save path is not a filesystem path".into(),
        })?;
        fs::write(path, bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed writing EDL file".into(),
        })?;
        Ok(true)
    })
    .await
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NleExportFormat {
    Fcpxml,
    Srt,
    Vtt,
    Csv,
    Edl,
    Otio,
}

#[tauri::command]
pub async fn edl_export_nle(
    app: AppHandle,
    window: WebviewWindow,
    format: NleExportFormat,
) -> Result<bool, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let state = app.state::<AppState>();
        let edl = state.board_snapshot()?;
        if edl.sequence.is_empty() {
            return Err(AppError {
                code: ErrorCode::RangeInvalid,
                retryable: false,
                detail_redacted: "board has no clips to export".into(),
            });
        }
        let (content, filter_label, ext, default_name) = match format {
            NleExportFormat::Fcpxml => (
                generate_board_fcpxml(&edl),
                state.texts().file_fcpxml,
                "fcpxml",
                "board.fcpxml",
            ),
            NleExportFormat::Srt => {
                let transcripts = state.all_transcripts_by_source();
                let srt = generate_board_srt(&edl, &transcripts);
                if srt.trim().is_empty() {
                    return Err(AppError {
                        code: ErrorCode::TranscriptUnavailable,
                        retryable: true,
                        detail_redacted: "no loaded transcript cues overlap the board clips".into(),
                    });
                }
                (srt, state.texts().file_srt, "srt", "board.srt")
            }
            NleExportFormat::Vtt => {
                let transcripts = state.all_transcripts_by_source();
                let vtt = generate_board_vtt(&edl, &transcripts);
                if vtt.trim().is_empty() {
                    return Err(AppError {
                        code: ErrorCode::TranscriptUnavailable,
                        retryable: true,
                        detail_redacted: "no loaded transcript cues overlap the board clips".into(),
                    });
                }
                (vtt, state.texts().file_vtt, "vtt", "board.vtt")
            }
            NleExportFormat::Csv => (
                generate_board_csv(&edl),
                state.texts().file_csv,
                "csv",
                "board.csv",
            ),
            NleExportFormat::Edl => (
                generate_board_cmx_edl(&edl),
                state.texts().file_edl,
                "edl",
                "board.edl",
            ),
            NleExportFormat::Otio => (
                generate_board_otio(&edl),
                state.texts().file_otio,
                "otio",
                "board.otio",
            ),
        };
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter(filter_label, &[ext])
            .set_file_name(default_name)
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = picked.into_path().map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected save path is not a filesystem path".into(),
        })?;
        fs::write(path, content.as_bytes()).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed writing NLE export file".into(),
        })?;
        Ok(true)
    })
    .await
}

#[tauri::command]
pub async fn edl_import_file(
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Option<BoardView>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter(app.state::<AppState>().texts().file_clip_edl, &["json"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|_| AppError {
            code: ErrorCode::EdlInvalid,
            retryable: false,
            detail_redacted: "selected import path is not a filesystem path".into(),
        })?;
        let bytes = fs::read(path).map_err(|_| AppError {
            code: ErrorCode::EdlInvalid,
            retryable: false,
            detail_redacted: "failed reading EDL file".into(),
        })?;
        let view = app.state::<AppState>().board_import_bytes(&bytes)?;
        let _ = app.emit("edl://changed", serde_json::json!({ "rev": view.rev }));
        Ok(Some(view))
    })
    .await
}

#[tauri::command]
pub async fn fetch_storyboard(
    app: AppHandle,
    window: WebviewWindow,
    source_key: String,
    known_only: Option<bool>,
    at_ms: Option<u64>,
) -> Result<Vec<StoryboardSprite>, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    run_blocking(move || {
        let state = app.state::<AppState>();
        state.require_onboarding()?;
        let raw = if known_only == Some(true) || at_ms.is_some() {
            // Pictures in a list or one over the player are not worth a lookup. An old one will do.
            let known = state.get_probed_source(&source_key);
            known
                .ok_or_else(|| AppError {
                    code: ErrorCode::SourceNotProbed,
                    retryable: true,
                    detail_redacted: "source was not looked up in this session".into(),
                })?
                .raw_json
        } else {
            recent_raw_lookup(&state, &source_key, &CancelToken::default())?
        };
        let sheets = match at_ms {
            Some(at_ms) => parse_storyboard_sheet_at(&raw, at_ms).into_iter().collect(),
            None => parse_storyboard_sheets(&raw, 6),
        };
        let dir = thumbs_dir(&state);
        let state: &AppState = &state;
        let sprites: Vec<StoryboardSprite> = std::thread::scope(|scope| {
            let fetches: Vec<_> = sheets
                .iter()
                .map(|sheet| {
                    let dir = &dir;
                    scope.spawn(move || {
                        let stem = format!("sb_{}", sha256_hex(sheet.url.as_bytes()));
                        let (path, mime) = cached_image(dir, &stem, &sheet.url)?;
                        let file = MediaFile::Local(path);
                        Some(StoryboardSprite {
                            media_token: state.register_media_file(file, mime).ok()?,
                            cols: sheet.cols,
                            rows: sheet.rows,
                            tile_w: sheet.tile_w,
                            tile_h: sheet.tile_h,
                            start_ms: sheet.start_ms,
                            interval_ms: sheet.interval_ms,
                            count: sheet.count,
                        })
                    })
                })
                .collect();
            // Joined in the order of the sheets.
            fetches
                .into_iter()
                .filter_map(|fetch| fetch.join().ok().flatten())
                .collect()
        });
        Ok(sprites)
    })
    .await
}

#[tauri::command]
pub async fn search_sources(
    app: AppHandle,
    window: WebviewWindow,
    request_id: String,
    queries: Vec<String>,
) -> Result<Vec<Candidate>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let state = app.state::<AppState>();
        state.require_onboarding()?;
        let turn = SEARCH_TURN.fetch_add(1, Ordering::SeqCst) + 1;
        let tools = state.resolve_tool_runtime()?;
        let paths = state.storage_paths();
        let ws = JobWorkspace::create_unique(&paths, "search")?;
        let js_ref = tools.js_runtime.as_ref().map(|(k, p)| (*k, p.as_path()));
        let ytdlp_cache = paths.ytdlp_cache_dir();
        let ytdlp = YtDlp {
            js_runtime: js_ref,
            allow_remote_components: tools.allow_remote_components,
            ffmpeg_dir: tools.ffmpeg.parent(),
            cache_dir: &ytdlp_cache,
            job_dir: ws.dir(),
            paced: queries.len() > 1,
            bounded_requests: false,
        };
        let cancel = state.register_request(request_id.clone());
        let mut seen = std::collections::HashSet::new();
        let mut all = Vec::new();
        let mut pictures = HashMap::new();
        for query in queries.into_iter().take(5) {
            let Some(args) = ytdlp.search(&query) else {
                continue;
            };
            let res = Running::start(&tools.yt_dlp, args, ws.dir())
                .and_then(|r| r.wait_for_output(&cancel, Some(Duration::from_secs(30))));
            match res {
                Ok(fin) if fin.status.success() => {
                    pictures.extend(search_thumbnail_urls(&fin.stdout));
                    if let Ok(items) = parse_search_candidates(&fin.stdout) {
                        for c in items {
                            if seen.insert(c.source_key.clone()) && all.len() < 10 {
                                all.push(c);
                            }
                        }
                    }
                }
                Ok(fin) => {
                    let err = ytdlp_error(&fin.log, &Private::default());
                    if matches!(
                        err.code,
                        ErrorCode::SourceBotCheck | ErrorCode::SourceRateLimited
                    ) {
                        state.finish_request(&request_id);
                        let _ = ws.cleanup();
                        return Err(err);
                    }
                }
                Err(err) => {
                    state.finish_request(&request_id);
                    let _ = ws.cleanup();
                    return Err(err);
                }
            }
        }
        state.finish_request(&request_id);
        let _ = ws.cleanup();
        state.remember_candidates(&all);
        send_search_thumbnails(&app, turn, &all, pictures);
        Ok(all)
    })
    .await
}

/// Counts the searches, so that the pictures of an older one are not loaded any more.
static SEARCH_TURN: AtomicU64 = AtomicU64::new(0);
const THUMBNAILS_AT_ONCE: usize = 4;

/// Loads the pictures of the results after the list is there.
fn send_search_thumbnails(
    app: &AppHandle,
    turn: u64,
    results: &[Candidate],
    mut pictures: HashMap<String, String>,
) {
    let waiting: VecDeque<(String, String)> = results
        .iter()
        .filter_map(|c| Some((c.source_key.clone(), pictures.remove(&c.source_key)?)))
        .collect();
    let waiting = Arc::new(Mutex::new(waiting));
    for _ in 0..THUMBNAILS_AT_ONCE {
        let (app, waiting) = (app.clone(), Arc::clone(&waiting));
        std::thread::spawn(move || {
            let is_newest = || SEARCH_TURN.load(Ordering::SeqCst) == turn;
            let next = || waiting.lock().ok().and_then(|mut list| list.pop_front());
            while let Some((source_key, url)) = next() {
                if !is_newest() {
                    break;
                }
                let state = app.state::<AppState>();
                let stem = sha256_hex(url.as_bytes());
                let token =
                    cached_image(&thumbs_dir(&state), &stem, &url).and_then(|(path, mime)| {
                        state.register_media_file(MediaFile::Local(path), mime).ok()
                    });
                if let Some(thumb_token) = token
                    && is_newest()
                {
                    let payload = serde_json::json!({
                        "source_key": source_key,
                        "thumb_token": thumb_token,
                    });
                    let _ = app.emit_to("workbench", "search://thumb", payload);
                }
            }
        });
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptItemArg {
    pub source_key: String,
    pub lang: Option<String>,
}

#[tauri::command]
pub fn fetch_transcripts(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    items: Vec<TranscriptItemArg>,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.require_onboarding()?;
    if items.is_empty() {
        return Err(AppError {
            code: ErrorCode::RangeInvalid,
            retryable: false,
            detail_redacted: "at least one source_key is required".into(),
        });
    }
    let tools = state.resolve_tool_runtime()?;
    let paths = state.storage_paths();
    let engine = state.job_engine();
    let mut resolved_items = Vec::new();
    let mut snap_items = Vec::new();
    for (idx, arg) in items.into_iter().enumerate() {
        let probed = state.get_probed_source(&arg.source_key);
        let lang = probed
            .as_ref()
            .and_then(|p| pick_subtitle_lang(&p.info.subtitles, arg.lang.as_deref()));
        snap_items.push(JobSnapshotItem {
            index: idx as u32,
            clip_id: None,
            source_key: Some(arg.source_key.clone()),
            output_dir: paths.transcripts_cache_dir(),
            output_name: format!("subs_{idx}.vtt"),
            estimated_bytes: None,
            payload: lang.clone().unwrap_or_default(),
        });
        resolved_items.push((arg.source_key, probed, lang));
    }
    let request = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::Transcripts,
            edl_rev: None,
            items: snap_items,
        },
        available_space_override: None,
    };
    let (job_id, is_new) = engine.register(&request)?;
    if is_new {
        let job_id_bg = job_id.clone();
        std::thread::spawn(move || {
            let _ = engine.execute_registered(&job_id_bg, None, |ctx, snap| {
                ctx.set_stage(JobState::Fetching)?;
                let (source_key, probed_opt, lang_opt) = &resolved_items[snap.index as usize];
                let Some(probed) = probed_opt else {
                    return Err(AppError {
                        code: ErrorCode::SourceNotProbed,
                        retryable: true,
                        detail_redacted: "source not probed".into(),
                    });
                };
                if probed.info.login_required {
                    return Err(AppError {
                        code: ErrorCode::TranscriptUnavailable,
                        retryable: false,
                        detail_redacted: "transcript unavailable for login-required source".into(),
                    });
                }
                let Some(lang) = lang_opt else {
                    return Err(AppError {
                        code: ErrorCode::TranscriptUnavailable,
                        retryable: false,
                        detail_redacted: "no subtitles available for this source".into(),
                    });
                };
                let src_url = SourceUrl::new(
                    probed.info.platform,
                    &probed.info.media_id,
                    &probed.info.url,
                )
                .ok_or_else(|| AppError {
                    code: ErrorCode::UrlUnsupported,
                    retryable: false,
                    detail_redacted: "invalid source URL".into(),
                })?;
                let ytdlp_cache = paths.ytdlp_cache_dir();
                let ws_dir = ctx.workspace_dir().to_path_buf();
                let js_ref = tools.js_runtime.as_ref().map(|(k, p)| (*k, p.as_path()));
                let ytdlp = YtDlp {
                    js_runtime: js_ref,
                    allow_remote_components: tools.allow_remote_components,
                    ffmpeg_dir: tools.ffmpeg.parent(),
                    cache_dir: &ytdlp_cache,
                    job_dir: &ws_dir,
                    paced: resolved_items.len() > 1,
                    bounded_requests: false,
                };
                let saved = app
                    .try_state::<AppState>()
                    .and_then(|state| state.get_fresh_probed_source(source_key))
                    .and_then(|recent| {
                        let file = ws_dir.join("lookup.info.json");
                        fs::write(&file, recent.raw_json).ok().map(|()| file)
                    });
                let fetch = |ctx: &mut ItemContext<'_>, lookup: Option<&Path>| {
                    download_captions(ctx, &tools, &ytdlp, &src_url, lang, lookup)
                };
                let mut downloaded = fetch(ctx, saved.as_deref());
                if let Some(file) = saved {
                    let _ = fs::remove_file(file);
                    if downloaded
                        .as_ref()
                        .is_err_and(|error| error.code == ErrorCode::TranscriptUnavailable)
                    {
                        downloaded = fetch(ctx, None);
                    }
                }
                let vtt_file = downloaded?;
                let raw = fs::read_to_string(&vtt_file).map_err(|_| AppError {
                    code: ErrorCode::TranscriptUnavailable,
                    retryable: false,
                    detail_redacted: "failed reading subtitle VTT".into(),
                })?;
                let _ = fs::remove_file(&vtt_file);
                let cues = parse_vtt(&raw);
                if let Some(app_state) = app.try_state::<AppState>() {
                    app_state.store_transcript(source_key.clone(), lang.clone(), cues);
                }
                Ok(ItemOutcome {
                    output_name: None,
                    actual_in_ms: None,
                    actual_out_ms: None,
                    qc: None,
                })
            });
        });
    }
    Ok(job_id)
}

fn download_captions(
    ctx: &mut ItemContext<'_>,
    tools: &ToolRuntime,
    ytdlp: &YtDlp<'_>,
    url: &SourceUrl,
    lang: &str,
    lookup: Option<&Path>,
) -> Result<PathBuf, AppError> {
    let args = ytdlp.subtitles(url, lang, lookup).ok_or_else(|| AppError {
        code: ErrorCode::TranscriptUnavailable,
        retryable: false,
        detail_redacted: "invalid subtitle language tag".into(),
    })?;
    let limit = Some(Duration::from_secs(60));
    let res = ctx.run_process(&tools.yt_dlp, args, limit, None, |_| {})?;
    if !res.status.success() {
        let private = Private {
            home: None,
            cookies: None,
        };
        let cause = ytdlp_error(&res.log, &private);
        if cause.code == ErrorCode::SourceRateLimited {
            return Err(cause);
        }
        return Err(AppError {
            code: ErrorCode::TranscriptUnavailable,
            retryable: true,
            detail_redacted: "failed downloading subtitles".into(),
        });
    }
    fs::read_dir(ytdlp.job_dir)
        .ok()
        .and_then(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .find(|p| p.extension().and_then(|e| e.to_str()) == Some("vtt"))
        })
        .ok_or_else(|| AppError {
            code: ErrorCode::TranscriptUnavailable,
            retryable: false,
            detail_redacted: "subtitle file was not produced".into(),
        })
}

#[tauri::command]
pub fn transcript_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
    source_key: String,
    lang: String,
    range: Option<TimeRangeArg>,
) -> Result<Vec<Cue>, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let cues = state
        .get_transcript(&source_key, &lang)
        .ok_or_else(|| AppError {
            code: ErrorCode::TranscriptUnavailable,
            retryable: true,
            detail_redacted: "transcript not loaded for this source".into(),
        })?;
    if let Some(r) = range {
        return Ok(cues
            .into_iter()
            .filter(|c| c.end_ms > r.in_ms && c.start_ms < r.out_ms)
            .collect());
    }
    Ok(cues)
}

#[tauri::command]
pub async fn transcript_export_srt(
    app: AppHandle,
    window: WebviewWindow,
    source_key: String,
    lang: Option<String>,
    range: Option<TimeRangeArg>,
) -> Result<bool, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    run_blocking(move || {
        let cues = app
            .state::<AppState>()
            .get_transcript(&source_key, lang.as_deref().unwrap_or(""))
            .ok_or_else(|| AppError {
                code: ErrorCode::TranscriptUnavailable,
                retryable: true,
                detail_redacted: "transcript not loaded for this source".into(),
            })?;
        let (in_ms, out_ms) = match range {
            Some(r) => (r.in_ms, r.out_ms),
            None => {
                let max_end = cues.iter().map(|c| c.end_ms).max().unwrap_or(0);
                (0, max_end)
            }
        };
        let srt = generate_range_srt(&cues, in_ms, out_ms);
        if srt.trim().is_empty() {
            return Err(AppError {
                code: ErrorCode::TranscriptUnavailable,
                retryable: false,
                detail_redacted: "no subtitle cues in requested range".into(),
            });
        }
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter(app.state::<AppState>().texts().file_srt, &["srt"])
            .set_file_name("clip.srt")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = picked.into_path().map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected save path is not a filesystem path".into(),
        })?;
        fs::write(path, srt.as_bytes()).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed writing SRT file".into(),
        })?;
        Ok(true)
    })
    .await
}

#[tauri::command]
pub fn transcript_search_local(
    window: WebviewWindow,
    state: State<'_, AppState>,
    source_key: String,
    terms: Vec<String>,
) -> Result<Vec<Hit>, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let cues = state.get_transcript(&source_key, "").unwrap_or_default();
    let chapters = state
        .get_probed_source(&source_key)
        .map(|p| p.info.chapters)
        .unwrap_or_default();
    Ok(search_local_transcript(&cues, &chapters, &terms))
}

#[tauri::command]
pub fn export_board(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    idempotency_key: String,
    base_rev: u64,
    only_clip_ids: Option<Vec<String>>,
) -> Result<Value, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.require_onboarding()?;
    let edl = state.board_snapshot()?;
    if edl.rev != base_rev {
        return Err(AppError {
            code: ErrorCode::EdlRevisionConflict,
            retryable: true,
            detail_redacted: "board revision changed; reload before exporting".into(),
        });
    }
    let wanted = clips_to_export(&edl.sequence, only_clip_ids.as_deref())?;
    let tools = state.resolve_tool_runtime()?;
    let paths = state.storage_paths();
    let output_dir = state.resolve_output_dir();
    let engine = state.job_engine();

    let mut clip_inputs: Vec<(QuickExportParams, CompositeClipInput)> = Vec::new();
    let mut snap_items: Vec<JobSnapshotItem> = Vec::new();

    // Numbered after the choice, because a retry finds its clips by these numbers.
    for (idx, clip_id) in wanted.iter().enumerate() {
        let clip = edl
            .clips
            .iter()
            .find(|c| &c.clip_id == clip_id)
            .ok_or_else(|| AppError {
                code: ErrorCode::EdlInvalid,
                retryable: false,
                detail_redacted: "sequence references missing clip".into(),
            })?;
        let edl_src = edl
            .sources
            .iter()
            .find(|s| s.source_id == clip.source_id)
            .ok_or_else(|| AppError {
                code: ErrorCode::EdlInvalid,
                retryable: false,
                detail_redacted: "clip references missing source".into(),
            })?;
        let source_key = format!(
            "{}:{}",
            match edl_src.platform {
                Platform::Youtube => "youtube",
                Platform::Tiktok => "tiktok",
                Platform::X => "x",
                Platform::Threads => "threads",
            },
            edl_src.media_id
        );
        let desc = describe_source(&app, &state, &source_key).unwrap_or(SourceDescriptor {
            source_key: source_key.clone(),
            platform: edl_src.platform,
            media_id: edl_src.media_id.clone(),
            canonical_url: edl_src.url.clone(),
            title: edl_src.title.clone(),
            duration_ms: edl_src.duration_ms,
            duration_precision: ask2clip_core::dto::DurationPrecision::Approx,
            preview_tier: ask2clip_core::preview::classify_preview_tier(edl_src.duration_ms, None),
            login_required: edl_src.login_required,
            has_hdr: None,
            saved_lookup: SavedLookup::Missing,
        });
        let cookie_file = state.platform_cookie_path(desc.platform);
        let out_name = board_clip_output_name(
            &clip.label,
            &desc.title,
            desc.platform,
            &desc.media_id,
            (clip.in_ms, clip.out_ms),
            "mp4",
        );
        snap_items.push(JobSnapshotItem {
            index: idx as u32,
            clip_id: Some(clip.clip_id.clone()),
            source_key: Some(source_key),
            output_dir: output_dir.clone(),
            output_name: out_name.clone(),
            estimated_bytes: None,
            payload: serde_json::json!({
                "in_ms": clip.in_ms,
                "out_ms": clip.out_ms,
                "cut": edl.export.cut,
                "quality": edl.export.quality,
                "normalize_loudness": edl.export.normalize_loudness.unwrap_or(false),
            })
            .to_string(),
        });
        clip_inputs.push((
            QuickExportParams {
                source: desc.clone(),
                range: Some((clip.in_ms, clip.out_ms)),
                cut: edl.export.cut,
                quality: edl.export.quality,
                format: ExportFormat::Video,
                at_ms: None,
                target_size: None,
                crop: None,
                speed: Speed::NORMAL,
                fade: Fade::NONE,
                normalize_loudness: edl.export.normalize_loudness.unwrap_or(false),
                cookie_file: cookie_file.clone(),
                output_dir: output_dir.clone(),
                output_name: out_name,
                tools: tools.clone(),
                paths: paths.clone(),
            },
            CompositeClipInput {
                clip_id: clip.clip_id.clone(),
                source: desc,
                in_ms: clip.in_ms,
                out_ms: clip.out_ms,
                cookie_file,
            },
        ));
    }

    match edl.export.mode {
        ExportMode::Individual => {
            let request = JobRequest {
                idempotency_key: Some(idempotency_key),
                parent_job_id: None,
                snapshot: JobSnapshot {
                    kind: JobKind::BoardIndividual,
                    edl_rev: Some(edl.rev),
                    items: snap_items,
                },
                available_space_override: None,
            };
            let (job_id, is_new) = engine.register(&request)?;
            if is_new {
                let params = (0u32..).zip(clip_inputs.into_iter().map(|(q, _)| q));
                let params = JobParams::Clips(params.collect());
                start_export_job(app.clone(), &state, job_id.clone(), params);
            }
            Ok(serde_json::json!({ "job_id": job_id, "resolved_export": edl.export }))
        }
        ExportMode::Composite => {
            let comp_name = composite_output_name(now_utc_secs());
            let request = JobRequest {
                idempotency_key: Some(idempotency_key),
                parent_job_id: None,
                snapshot: JobSnapshot {
                    kind: JobKind::BoardComposite,
                    edl_rev: Some(edl.rev),
                    items: vec![JobSnapshotItem {
                        index: 0,
                        clip_id: None,
                        source_key: None,
                        output_dir: output_dir.clone(),
                        output_name: comp_name,
                        estimated_bytes: None,
                        payload: serde_json::to_string(&edl.export).unwrap_or_default(),
                    }],
                },
                available_space_override: None,
            };
            let (job_id, is_new) = engine.register(&request)?;
            if is_new {
                let params = JobParams::Composite(Box::new(CompositeExportParams {
                    edl: (*edl).clone(),
                    clips: clip_inputs.into_iter().map(|(_, c)| c).collect(),
                    output_dir: output_dir.clone(),
                    tools,
                    paths,
                }));
                start_export_job(app.clone(), &state, job_id.clone(), params);
            }
            Ok(serde_json::json!({ "job_id": job_id, "resolved_export": edl.export }))
        }
    }
}

/// Each window retries its own kind of export.
fn check_retry_window(window_label: &str, kind: JobKind) -> Result<(), AppError> {
    let scope = match kind {
        JobKind::QuickExport => WindowScope::QuickOnly,
        _ => WindowScope::WorkbenchOnly,
    };
    check_window_allowed(window_label, scope)
}

#[tauri::command]
pub fn job_retry_failed(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    idempotency_key: String,
    job_id: String,
) -> Result<Value, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    let engine = state.job_engine();
    let parent = engine.summary(&job_id).ok_or_else(|| AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "parent job not found".into(),
    })?;
    check_retry_window(window.label(), parent.kind)?;
    let req = engine.build_retry_failed_request(&job_id, Some(idempotency_key))?;
    let mut params = state.get_job_params(&job_id).ok_or_else(|| AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "original job parameters unavailable for retry".into(),
    })?;
    // A repaired tool is often why it can work now.
    let tools = state.resolve_tool_runtime()?;
    match &mut params {
        JobParams::Clips(clips) => {
            for clip in clips.values_mut() {
                clip.tools = tools.clone();
                clip.cookie_file = state.platform_cookie_path(clip.source.platform);
            }
        }
        JobParams::Composite(composite) => {
            composite.tools = tools;
            for clip in &mut composite.clips {
                clip.cookie_file = state.platform_cookie_path(clip.source.platform);
            }
        }
    }
    let (new_id, is_new) = engine.register(&req)?;
    if is_new {
        start_export_job(app.clone(), &state, new_id.clone(), params);
    }
    Ok(serde_json::json!({ "job_id": new_id, "parent_job_id": job_id }))
}

/// The size of the cache, and the free space where the files are saved.
fn cache_usage_json(state: &AppState, usage: CacheUsage) -> Value {
    serde_json::json!({
        "sources_bytes": usage.sources_bytes,
        "proxies_bytes": usage.proxies_bytes,
        "transcripts_bytes": usage.transcripts_bytes,
        "ytdlp_bytes": usage.ytdlp_bytes,
        "total_bytes": usage.total_bytes(),
        "output_free_bytes": free_space(&state.resolve_output_dir()),
    })
}

#[tauri::command]
pub fn cache_get_usage(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Value, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    Ok(cache_usage_json(&state, state.cache_usage()))
}

#[tauri::command]
pub fn cache_clear(
    window: WebviewWindow,
    state: State<'_, AppState>,
    kind: Option<CacheKind>,
) -> Result<Value, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    Ok(cache_usage_json(&state, state.cache_clear(kind)))
}

#[tauri::command]
pub async fn diagnostics_export(app: AppHandle, window: WebviewWindow) -> Result<bool, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let bytes = app.state::<AppState>().export_diagnostics_json()?;
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter(app.state::<AppState>().texts().file_diagnostics, &["json"])
            .set_file_name("ask2clip-diagnostics.json")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = picked.into_path().map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: false,
            detail_redacted: "selected save path is not a filesystem path".into(),
        })?;
        fs::write(path, bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed writing diagnostics file".into(),
        })?;
        Ok(true)
    })
    .await
}

#[tauri::command]
pub async fn cookies_set_file(
    app: AppHandle,
    window: WebviewWindow,
    platform: Platform,
) -> Result<Option<Settings>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    run_blocking(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter(app.state::<AppState>().texts().file_cookies, &["txt"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|_| AppError {
            code: ErrorCode::CookieFileInvalid,
            retryable: false,
            detail_redacted: "selected cookie path is not a filesystem path".into(),
        })?;
        app.state::<AppState>()
            .set_cookie_file(platform, &path)
            .map(Some)
    })
    .await
}

#[tauri::command]
pub fn cookies_clear(
    window: WebviewWindow,
    state: State<'_, AppState>,
    platform: Platform,
) -> Result<Settings, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.clear_cookie_file(platform)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiScopeArg {
    pub source_keys: Vec<String>,
}

#[tauri::command]
pub fn secrets_has_key(
    window: WebviewWindow,
    state: State<'_, AppState>,
    provider: String,
) -> Result<bool, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.secrets_has_key(&provider)
}

#[tauri::command]
pub fn secrets_set_key(
    window: WebviewWindow,
    state: State<'_, AppState>,
    provider: String,
    key: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.secrets_set_key(&provider, &key)
}

#[tauri::command]
pub fn secrets_clear_key(
    window: WebviewWindow,
    state: State<'_, AppState>,
    provider: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.secrets_clear_key(&provider)
}

#[tauri::command]
pub fn ai_get_gate_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<BackendGateStatus>, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    Ok(state.ai_gate_status())
}

#[tauri::command]
pub fn ai_diagnose_backend(
    window: WebviewWindow,
    state: State<'_, AppState>,
    backend: String,
    live_probe: bool,
) -> Result<BackendGateStatus, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.ai_diagnose_backend(&backend, live_probe)
}

#[tauri::command]
pub fn ai_set_consent(
    window: WebviewWindow,
    state: State<'_, AppState>,
    backend: String,
    policy_version: u32,
    granted: bool,
) -> Result<Vec<BackendGateStatus>, AppError> {
    check_window_allowed(window.label(), WindowScope::WorkbenchOnly)?;
    state.ai_set_consent(&backend, policy_version, granted)
}

#[tauri::command]
pub fn ai_preview_request(
    window: WebviewWindow,
    state: State<'_, AppState>,
    kind: AiRequestKind,
    intent: String,
    scope: Option<AiScopeArg>,
    exclude_inspected: Option<bool>,
) -> Result<AiPreview, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.require_onboarding()?;
    if kind == AiRequestKind::SearchPlan && window.label() != "workbench" {
        return Err(AppError {
            code: ErrorCode::WindowNotAllowed,
            retryable: false,
            detail_redacted: "search_plan is only allowed in workbench window".into(),
        });
    }
    let keys = scope.map(|s| s.source_keys).unwrap_or_default();
    if window.label() == "quick" && keys.len() > 1 {
        return Err(AppError {
            code: ErrorCode::WindowNotAllowed,
            retryable: false,
            detail_redacted: "quick window only supports single-source AI requests".into(),
        });
    }
    state.ai_create_preview(kind, &intent, &keys, exclude_inspected.unwrap_or(false))
}

#[tauri::command]
pub fn ai_submit(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    preview_id: String,
) -> Result<String, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.require_onboarding()?;
    let (pending, api_key) = state.ai_take_for_submit(&preview_id)?;
    let rand_id = ask2clip_core::preview::generate_media_token()?;
    let request_id = format!("aireq_{rand_id}");
    let cancel = state.register_request(request_id.clone());
    let req_id_bg = request_id.clone();

    let _ = app.emit(
        "ai://state",
        serde_json::json!({ "request_id": req_id_bg, "state": "running" }),
    );
    std::thread::spawn(move || {
        let outcome = execute_mode1_blocking(&pending, api_key.as_deref(), req_id_bg.clone());
        let cancelled = cancel.is_cancelled();
        if let Some(app_state) = app.try_state::<AppState>() {
            app_state.finish_request(&req_id_bg);
            match outcome {
                Ok(result) if !cancelled => {
                    let dropped = result.dropped_count;
                    let mut by_source = std::collections::HashMap::new();
                    for (cref, ctx) in &pending.candidate_contexts {
                        if let Some(w) = pending.assembled.sent_windows.get(cref) {
                            by_source.insert(ctx.source_key.clone(), w.clone());
                        }
                    }
                    app_state.ai_store_result(result, by_source);
                    let _ = app.emit(
                        "ai://state",
                        serde_json::json!({
                            "request_id": req_id_bg,
                            "state": "completed",
                            "dropped_count": dropped,
                        }),
                    );
                }
                _ => {
                    let _ = app.emit(
                        "ai://state",
                        serde_json::json!({
                            "request_id": req_id_bg,
                            "state": if cancelled { "cancelled" } else { "failed" },
                            "outcome_uncertain": cancelled,
                        }),
                    );
                }
            }
        }
    });
    Ok(request_id)
}

#[tauri::command]
pub fn ai_get_result(
    window: WebviewWindow,
    state: State<'_, AppState>,
    request_id: String,
) -> Result<AiResult, AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.ai_get_result(&request_id).ok_or_else(|| AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "AI result not found for request_id".into(),
    })
}

#[tauri::command]
pub fn ai_cancel(
    window: WebviewWindow,
    state: State<'_, AppState>,
    request_id: String,
) -> Result<(), AppError> {
    check_window_allowed(window.label(), WindowScope::Common)?;
    state.cancel_request(&request_id);
    Ok(())
}

pub fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        app_get_bootstrap,
        app_get_status,
        app_open_link,
        window_open_workbench,
        window_hide_quick,
        window_open_quick,
        window_report_painted,
        onboarding_complete,
        detect_source_url,
        codec_probe_report,
        probe_source,
        fetch_storyboard,
        lookup_picture,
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
        edl_export_nle,
        edl_import_file,
        search_sources,
        request_cancel,
        fetch_transcripts,
        transcript_get,
        transcript_export_srt,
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
        job_copy_output,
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
    fn retry_is_limited_to_the_jobs_of_the_window() {
        assert!(check_retry_window("quick", JobKind::QuickExport).is_ok());
        for kind in [JobKind::BoardIndividual, JobKind::BoardComposite] {
            assert!(check_retry_window("workbench", kind).is_ok());
            assert_eq!(
                check_retry_window("quick", kind).unwrap_err().code,
                ErrorCode::WindowNotAllowed
            );
        }
        assert_eq!(
            check_retry_window("workbench", JobKind::QuickExport)
                .unwrap_err()
                .code,
            ErrorCode::WindowNotAllowed
        );
    }

    #[test]
    fn window_guards_enforce_exact_scope_for_all_commands() {
        assert_eq!(COMMAND_SCOPES.len(), 64);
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
