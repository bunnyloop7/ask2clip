pub mod app;
pub mod clipboard;
pub mod detect;
pub mod ipc;
pub mod media_scheme;

use std::path::PathBuf;

use ask2clip_core::storage::StoragePaths;
use tauri::{Emitter, Manager, WebviewWindowBuilder, WindowEvent};

use crate::app::shortcut::register_startup_shortcut;
use crate::app::{
    AppState, SecondInstanceAction, parse_second_instance_args, request_quit, setup_tray,
};
#[cfg(target_os = "macos")]
use crate::app::{WorkbenchRoute, show_workbench};

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|handle, argv, _cwd| {
            let Some(state) = handle.try_state::<AppState>() else {
                return;
            };
            match parse_second_instance_args(&argv) {
                SecondInstanceAction::FocusQuick => {
                    let show_id = state.next_show_id();
                    if let Some(window) = handle.get_webview_window("quick") {
                        let _ = window.show();
                        let _ = window.set_focus();
                        let _ = window.emit(
                            "window://shown",
                            serde_json::json!({ "show_id": show_id, "reason": "second_instance" }),
                        );
                    }
                }
                SecondInstanceAction::OpenWorkbench(route) => {
                    if let Some(window) = handle.get_webview_window("workbench") {
                        let _ = window.show();
                        let _ = window.set_focus();
                        let _ =
                            window.emit("workbench://route", serde_json::json!({ "route": route }));
                    }
                }
                SecondInstanceAction::Ignore => {}
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("a2cmedia", |ctx, request, responder| {
            let handle = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let response = match handle.try_state::<AppState>() {
                    Some(state) => state.serve_media(&request),
                    None => tauri::http::Response::builder()
                        .status(503)
                        .body(Vec::new())
                        .unwrap_or_default(),
                };
                responder.respond(response);
            });
        })
        .setup(|app| {
            let config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| PathBuf::from("."));
            let data_dir = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| config_dir.clone());
            let cache_dir = app
                .path()
                .app_cache_dir()
                .unwrap_or_else(|_| data_dir.clone());
            let paths = StoragePaths::new(config_dir, data_dir, cache_dir);
            let state = AppState::load(paths);
            state.attach_job_events(app.handle().clone());
            let show_onboarding = !state.onboarding_done();
            let startup_shortcut = state.shortcut_global();
            app.manage(state);

            for window in &app.config().app.windows {
                WebviewWindowBuilder::from_config(app.handle(), window)?.build()?;
            }

            setup_tray(app.handle())?;
            register_startup_shortcut(app.handle(), &startup_shortcut);

            let hidden_start = std::env::args().any(|arg| arg == "--hidden");
            if show_onboarding
                && !hidden_start
                && let Some(window) = app.get_webview_window("workbench")
            {
                let _ = window.show();
                let _ = window.set_focus();
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(ipc::handler())
        .build(tauri::generate_context!())
        .expect("error while building ask2clip");

    app.run(|handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => {
            let route = handle
                .try_state::<AppState>()
                .filter(|state| !state.onboarding_done())
                .map_or(WorkbenchRoute::Board, |_| WorkbenchRoute::Onboarding);
            show_workbench(handle, route);
        }
        tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            if let Some(state) = handle.try_state::<AppState>()
                && state.active_jobs() > 0
            {
                api.prevent_exit();
                request_quit(handle);
            }
        }
        tauri::RunEvent::Exit => {
            if let Some(state) = handle.try_state::<AppState>() {
                state.cancel_all_jobs();
            }
        }
        _ => {}
    });
}
