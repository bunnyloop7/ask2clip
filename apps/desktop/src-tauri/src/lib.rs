pub mod app;
pub mod detect;
pub mod ipc;

use std::path::PathBuf;

use tauri::{Emitter, Manager, WindowEvent};

use crate::app::shortcut::register_startup_shortcut;
use crate::app::{AppState, SecondInstanceAction, parse_second_instance_args, setup_tray};

pub fn run() {
    tauri::Builder::default()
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
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| PathBuf::from("."));
            let settings_path = config_dir.join("settings.json");
            let state = AppState::load(settings_path);
            let show_onboarding = !state.onboarding_done();
            let startup_shortcut = state.shortcut_global();
            app.manage(state);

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
        .run(tauri::generate_context!())
        .expect("error while running ask2clip");
}
