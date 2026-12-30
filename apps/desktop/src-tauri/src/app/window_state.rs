//! Size and place of the windows from one run to the next, kept in `windows.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ask2clip_core::storage::atomic::write_atomic;
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    WebviewWindow, Window,
};

use super::placement::{Point, Rect, Screen, Size, fit_window};

const WORKBENCH: &str = "workbench";
const QUICK: &str = "quick";

/// Positions are physical pixels on Windows. macOS has one space of logical points for all
/// screens, which physical pixels of screens with different scale factors do not have.
const LOGICAL_DESKTOP: bool = cfg!(target_os = "macos");

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    pub workbench: Option<Bounds>,
    pub quick: Option<Bounds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    /// Only the workbench keeps its place. The popup opens at the cursor.
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    /// Inner size in logical pixels.
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

/// What a window reports when it was moved or resized.
#[derive(Debug, Clone, Copy)]
pub struct Sight {
    pub minimized: bool,
    pub fullscreen: bool,
    pub maximized: bool,
    pub moved_only: bool,
    pub position: Point,
    /// Logical inner size.
    pub size: Size,
}

/// What to remember after `sight`. A minimized window has no real bounds, and the bounds of a
/// maximized one are not the size to go back to.
pub fn observe(known: Option<Bounds>, sight: Sight, keeps_place: bool) -> Option<Bounds> {
    if sight.minimized || sight.fullscreen || sight.size.width == 0 || sight.size.height == 0 {
        return known;
    }
    if sight.maximized {
        return known.map(|bounds| Bounds {
            maximized: keeps_place,
            ..bounds
        });
    }
    // Windows reports the move of maximizing before it says that the window is maximized.
    if sight.moved_only
        && known.is_some_and(|b| (b.width, b.height) != (sight.size.width, sight.size.height))
    {
        return known;
    }
    Some(Bounds {
        x: keeps_place.then_some(sight.position.x),
        y: keeps_place.then_some(sight.position.y),
        width: sight.size.width,
        height: sight.size.height,
        maximized: false,
    })
}

/// Drops what cannot have been a window.
fn sensible(bounds: Option<Bounds>) -> Option<Bounds> {
    let is_size = |value: u32| (100..=20_000).contains(&value);
    let is_place = |value: Option<i32>| value.is_none_or(|v| v.unsigned_abs() <= 100_000);
    bounds.filter(|b| is_size(b.width) && is_size(b.height) && is_place(b.x) && is_place(b.y))
}

fn read(file: &Path) -> Remembered {
    let saved: Remembered = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    Remembered {
        workbench: sensible(saved.workbench),
        quick: sensible(saved.quick),
    }
}

fn write(file: &Path, windows: &Remembered) -> bool {
    serde_json::to_vec_pretty(windows).is_ok_and(|bytes| write_atomic(file, &bytes).is_ok())
}

/// Smallest logical inner size, the same as in `tauri.conf.json`.
fn minimum(label: &str) -> Size {
    let (width, height) = if label == QUICK {
        (420, 480)
    } else {
        (800, 560)
    };
    Size { width, height }
}

pub struct WindowMemory {
    file: PathBuf,
    /// What the windows are like now, and what the file holds.
    windows: Mutex<(Remembered, Remembered)>,
}

impl WindowMemory {
    fn update(&self, label: &str, sight: Sight) {
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        match label {
            WORKBENCH => windows.0.workbench = observe(windows.0.workbench, sight, true),
            QUICK => windows.0.quick = observe(windows.0.quick, sight, false),
            _ => {}
        }
    }

    fn save(&self) {
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        if windows.0 != windows.1 {
            if write(&self.file, &windows.0) {
                windows.1 = windows.0;
            } else {
                tracing::warn!("could not save the window sizes");
            }
        }
    }
}

/// Puts the windows where `file` says they were. Call it while they are still hidden.
pub fn restore_windows(app: &AppHandle, file: PathBuf) {
    let saved = read(&file);
    let screens = screens(app);
    let mut now = saved;
    for (label, bounds, known) in [
        (WORKBENCH, saved.workbench, &mut now.workbench),
        (QUICK, saved.quick, &mut now.quick),
    ] {
        let Some(window) = app.get_webview_window(label) else {
            continue;
        };
        match bounds {
            Some(bounds) => apply(&window, bounds, &screens),
            // A window that is maximized first needs a size to go back to.
            None => {
                *known = sight(&window.as_ref().window(), false)
                    .and_then(|sight| observe(None, sight, label == WORKBENCH));
            }
        }
    }
    app.manage(WindowMemory {
        file,
        windows: Mutex::new((now, saved)),
    });
}

pub fn observe_window(window: &Window, moved_only: bool) {
    if let Some(memory) = window.try_state::<WindowMemory>()
        && let Some(sight) = sight(window, moved_only)
    {
        memory.update(window.label(), sight);
    }
}

pub fn save_windows(app: &AppHandle) {
    if let Some(memory) = app.try_state::<WindowMemory>() {
        memory.save();
    }
}

fn sight(window: &Window, moved_only: bool) -> Option<Sight> {
    let scale = window.scale_factor().ok()?;
    let position = window.outer_position().ok()?;
    let size = window.inner_size().ok()?.to_logical::<u32>(scale);
    let position = if LOGICAL_DESKTOP {
        position.to_logical::<i32>(scale).into()
    } else {
        (position.x, position.y)
    };
    Some(Sight {
        minimized: window.is_minimized().ok()?,
        fullscreen: window.is_fullscreen().ok()?,
        maximized: window.is_maximized().ok()?,
        moved_only,
        position: Point {
            x: position.0,
            y: position.1,
        },
        size: Size {
            width: size.width,
            height: size.height,
        },
    })
}

/// The primary screen first.
fn screens(app: &AppHandle) -> Vec<Screen> {
    let mut monitors = app.available_monitors().unwrap_or_default();
    if let Ok(Some(primary)) = app.primary_monitor() {
        monitors.sort_by_key(|monitor| monitor.position() != primary.position());
    }
    monitors
        .iter()
        .map(|monitor| {
            let scale = monitor.scale_factor();
            let per_physical = if LOGICAL_DESKTOP { 1.0 / scale } else { 1.0 };
            let area = monitor.work_area();
            let at = |value: i32| (f64::from(value) * per_physical).round() as i32;
            let length = |value: u32| (f64::from(value) * per_physical).round() as u32;
            Screen {
                work_area: Rect {
                    x: at(area.position.x),
                    y: at(area.position.y),
                    width: length(area.size.width),
                    height: length(area.size.height),
                },
                scale: if LOGICAL_DESKTOP { 1.0 } else { scale },
            }
        })
        .collect()
}

fn apply(window: &WebviewWindow, bounds: Bounds, screens: &[Screen]) {
    let keeps_place = window.label() == WORKBENCH;
    let position = bounds
        .x
        .zip(bounds.y)
        .filter(|_| keeps_place)
        .map(|(x, y)| Point { x, y });
    let per_physical = match window.scale_factor() {
        Ok(scale) if LOGICAL_DESKTOP => 1.0 / scale,
        _ => 1.0,
    };
    let frame = match (window.outer_size(), window.inner_size()) {
        (Ok(outer), Ok(inner)) => {
            let added = |outer: u32, inner: u32| {
                (f64::from(outer.saturating_sub(inner)) * per_physical).round() as u32
            };
            Size {
                width: added(outer.width, inner.width),
                height: added(outer.height, inner.height),
            }
        }
        _ => Size {
            width: 0,
            height: 0,
        },
    };
    let size = Size {
        width: bounds.width,
        height: bounds.height,
    };
    let Some((position, fitted, screen)) =
        fit_window(position, size, minimum(window.label()), frame, screens)
    else {
        return;
    };
    let move_there = |at: Point| {
        let _ = if LOGICAL_DESKTOP {
            window.set_position(LogicalPosition::new(at.x, at.y))
        } else {
            window.set_position(PhysicalPosition::new(at.x, at.y))
        };
    };
    match position {
        Some(at) => {
            move_there(at);
            let _ = if LOGICAL_DESKTOP {
                window.set_size(LogicalSize::new(fitted.width, fitted.height))
            } else {
                window.set_size(PhysicalSize::new(fitted.width, fitted.height))
            };
            // Arriving on a screen with another scale factor may have shifted the window.
            move_there(at);
        }
        // The popup moves to the cursor later, so its size stays logical.
        None => {
            let _ = window.set_size(LogicalSize::new(
                f64::from(fitted.width) / screen.scale,
                f64::from(fitted.height) / screen.scale,
            ));
        }
    }
    if keeps_place && bounds.maximized {
        let _ = window.maximize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: Bounds = Bounds {
        x: Some(100),
        y: Some(80),
        width: 1120,
        height: 760,
        maximized: false,
    };

    fn sight(x: i32, y: i32, width: u32, height: u32) -> Sight {
        Sight {
            minimized: false,
            fullscreen: false,
            maximized: false,
            moved_only: false,
            position: Point { x, y },
            size: Size { width, height },
        }
    }

    #[test]
    fn the_bounds_of_minimized_and_maximized_windows_are_not_the_normal_ones() {
        let minimized = Sight {
            minimized: true,
            ..sight(-32000, -32000, 160, 28)
        };
        assert_eq!(observe(Some(NORMAL), minimized, true), Some(NORMAL));

        let maximized = Sight {
            maximized: true,
            ..sight(-8, -8, 1920, 1017)
        };
        let remembered = Bounds {
            maximized: true,
            ..NORMAL
        };
        assert_eq!(observe(Some(NORMAL), maximized, true), Some(remembered));
        // Minimizing a maximized window keeps it maximized.
        assert_eq!(observe(Some(remembered), minimized, true), Some(remembered));

        let early_move = Sight {
            moved_only: true,
            ..sight(-8, -8, 1920, 1017)
        };
        assert_eq!(observe(Some(NORMAL), early_move, true), Some(NORMAL));
    }

    #[test]
    fn moving_and_resizing_are_remembered() {
        let moved = Sight {
            moved_only: true,
            ..sight(300, 200, 1120, 760)
        };
        let after = observe(Some(NORMAL), moved, true).unwrap();
        assert_eq!((after.x, after.y), (Some(300), Some(200)));

        let resized = sight(300, 200, 900, 600);
        let after = observe(Some(after), resized, true).unwrap();
        assert_eq!((after.width, after.height), (900, 600));

        // The popup keeps its size only.
        let popup = observe(None, resized, false).unwrap();
        assert_eq!((popup.x, popup.y, popup.width), (None, None, 900));
    }

    #[test]
    fn a_missing_damaged_or_senseless_file_means_the_built_in_sizes() {
        let folder = std::env::temp_dir().join(format!(
            "ask2clip-windows-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = folder.join("windows.json");
        assert_eq!(read(&file), Remembered::default());

        let windows = Remembered {
            workbench: Some(NORMAL),
            quick: None,
        };
        assert!(write(&file, &windows));
        assert_eq!(read(&file), windows);

        for broken in [
            "{broken",
            r#"{"workbench":{"width":"wide","height":1}}"#,
            r#"{"workbench":{"width":0,"height":0},"quick":{"x":900000,"width":500,"height":500}}"#,
        ] {
            fs::write(&file, broken).unwrap();
            assert_eq!(read(&file), Remembered::default(), "{broken}");
        }
        let _ = fs::remove_dir_all(folder);
    }
}
