use ask2clip_core::dto::{AppError, ErrorCode};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use super::placement::{Point, Rect, Size, place_popup};
use super::{AppState, show_quick};

pub fn register_startup_shortcut(app: &AppHandle, accelerator: &str) -> bool {
    match bind_shortcut(app, accelerator) {
        Ok(()) => {
            if let Some(state) = app.try_state::<AppState>() {
                state.set_shortcut_registered(true);
            }
            true
        }
        Err(reason) => {
            if let Some(state) = app.try_state::<AppState>() {
                state.set_shortcut_registered(false);
            }
            let _ = app.emit("shortcut://failed", serde_json::json!({ "reason": reason }));
            false
        }
    }
}

pub fn rebind_shortcut(app: &AppHandle, previous: &str, next: &str) -> Result<(), AppError> {
    let parsed_next: Shortcut = next.parse().map_err(|_| AppError {
        code: ErrorCode::ShortcutRegistrationFailed,
        retryable: false,
        detail_redacted: "invalid shortcut accelerator syntax".into(),
    })?;

    if let Ok(parsed_prev) = previous.parse::<Shortcut>() {
        let _ = app.global_shortcut().unregister(parsed_prev);
    }

    if let Err(error) = bind_parsed_shortcut(app, parsed_next) {
        if let Ok(parsed_prev) = previous.parse::<Shortcut>() {
            let _ = bind_parsed_shortcut(app, parsed_prev);
        }
        let _ = app.emit(
            "shortcut://failed",
            serde_json::json!({ "reason": error.clone() }),
        );
        return Err(AppError {
            code: ErrorCode::ShortcutRegistrationFailed,
            retryable: false,
            detail_redacted: error,
        });
    }

    Ok(())
}

fn bind_shortcut(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let shortcut: Shortcut = accelerator
        .parse()
        .map_err(|_| "invalid shortcut accelerator".to_owned())?;
    bind_parsed_shortcut(app, shortcut)
}

fn bind_parsed_shortcut(app: &AppHandle, shortcut: Shortcut) -> Result<(), String> {
    app.global_shortcut()
        .on_shortcut(shortcut, |handle, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                position_quick_near_cursor(handle);
                show_quick(handle, "hotkey");
            }
        })
        .map_err(|_| "OS rejected global shortcut registration".to_owned())
}

pub fn position_quick_near_cursor(app: &AppHandle) {
    let Some(window) = app.get_webview_window("quick") else {
        return;
    };
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    // A minimized window has no size of its own to place.
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    let Ok(popup_size) = window.outer_size() else {
        return;
    };
    let monitor = app
        .monitor_from_point(cursor.x, cursor.y)
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let area = monitor.work_area();
    let placed = place_popup(
        Point {
            x: cursor.x.round() as i32,
            y: cursor.y.round() as i32,
        },
        Size {
            width: popup_size.width,
            height: popup_size.height,
        },
        Rect {
            x: area.position.x,
            y: area.position.y,
            width: area.size.width,
            height: area.size.height,
        },
    );
    let _ = window.set_position(PhysicalPosition::new(placed.x, placed.y));
}
