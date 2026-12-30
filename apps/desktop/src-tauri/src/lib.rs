pub mod app;
pub mod clipboard;
pub mod detect;
pub mod ipc;
pub mod keep_awake;
pub mod media_scheme;

use std::path::PathBuf;

use ask2clip_core::storage::StoragePaths;
use tauri::{Manager, WebviewWindowBuilder, WindowEvent};

use crate::app::shortcut::register_startup_shortcut;
use crate::app::window_state::{observe_window, restore_windows, save_windows};
use crate::app::{
    AppState, SecondInstanceAction, bring_up, parse_second_instance_args, request_quit, setup_tray,
    show_workbench,
};
#[cfg(target_os = "macos")]
use crate::app::{Reopen, WindowSeen, WorkbenchRoute, on_reopen};

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|handle, argv, _cwd| {
            if handle.try_state::<AppState>().is_none() {
                return;
            }
            match parse_second_instance_args(&argv) {
                SecondInstanceAction::FocusQuick => app::show_quick(handle, "second_instance"),
                SecondInstanceAction::OpenWorkbench(route) => show_workbench(handle, route),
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
            let windows_file = paths.windows_file();
            let state = AppState::load(paths);
            state.attach_job_events(app.handle().clone());
            let show_onboarding = !state.onboarding_done();
            let startup_shortcut = state.shortcut_global();
            app.manage(state);

            for window in &app.config().app.windows {
                WebviewWindowBuilder::from_config(app.handle(), window)?.build()?;
            }
            restore_windows(app.handle(), windows_file);

            setup_tray(app.handle())?;
            register_startup_shortcut(app.handle(), &startup_shortcut);

            let hidden_start = std::env::args().any(|arg| arg == "--hidden");
            if show_onboarding
                && !hidden_start
                && let Some(window) = app.get_webview_window("workbench")
            {
                bring_up(&window);
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
                save_windows(window.app_handle());
            }
            WindowEvent::Resized(_) => observe_window(window, false),
            WindowEvent::Moved(_) => observe_window(window, true),
            _ => {}
        })
        .invoke_handler(ipc::handler())
        .build(tauri::generate_context!())
        .expect("error while building ask2clip");

    app.run(|handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            let seen = |label| {
                let window = handle.get_webview_window(label);
                let is = |ask: fn(&tauri::WebviewWindow) -> tauri::Result<bool>| {
                    window.as_ref().is_some_and(|w| ask(w).unwrap_or(false))
                };
                WindowSeen {
                    visible: is(tauri::WebviewWindow::is_visible),
                    minimized: is(tauri::WebviewWindow::is_minimized),
                }
            };
            match on_reopen(seen("quick"), seen("workbench")) {
                Reopen::Restore(label) => {
                    if let Some(window) = handle.get_webview_window(label) {
                        bring_up(&window);
                    }
                }
                Reopen::OpenWorkbench => {
                    let route = handle
                        .try_state::<AppState>()
                        .filter(|state| !state.onboarding_done())
                        .map_or(WorkbenchRoute::Board, |_| WorkbenchRoute::Onboarding);
                    show_workbench(handle, route);
                }
                Reopen::Nothing => {}
            }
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
            save_windows(handle);
            if let Some(state) = handle.try_state::<AppState>() {
                state.cancel_all_jobs();
            }
        }
        _ => {}
    });
}
