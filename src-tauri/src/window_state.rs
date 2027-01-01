//! Remembers the main window's size, position, and maximized state between launches.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, WindowEvent};

const MAIN_WINDOW: &str = "main";
const STATE_FILE: &str = "window-state.json";
/// A saved window must overlap a monitor by at least this many pixels on each axis to be restored.
const MIN_VISIBLE_PX: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedWindow {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// Returns true when the saved window is visibly on one of the monitors.
pub(crate) fn is_on_screen(saved: &SavedWindow, monitors: &[Rect]) -> bool {
    let window = Rect {
        x: i64::from(saved.x),
        y: i64::from(saved.y),
        width: i64::from(saved.width),
        height: i64::from(saved.height),
    };
    monitors.iter().any(|monitor| {
        let horizontal = overlap(window.x, window.width, monitor.x, monitor.width);
        let vertical = overlap(window.y, window.height, monitor.y, monitor.height);
        horizontal >= MIN_VISIBLE_PX.min(window.width)
            && vertical >= MIN_VISIBLE_PX.min(window.height)
    })
}

fn overlap(start: i64, length: i64, other_start: i64, other_length: i64) -> i64 {
    (start + length).min(other_start + other_length) - start.max(other_start)
}

fn state_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join(STATE_FILE))
}

fn load(path: &PathBuf) -> Option<SavedWindow> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn monitor_rects(window: &WebviewWindow) -> Vec<Rect> {
    window
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|monitor| Rect {
            x: i64::from(monitor.position().x),
            y: i64::from(monitor.position().y),
            width: i64::from(monitor.size().width),
            height: i64::from(monitor.size().height),
        })
        .collect()
}

/// Applies the saved geometry, ignoring it when the window would be off-screen.
pub(crate) fn restore(app: &AppHandle) {
    let (Some(window), Some(path)) = (app.get_webview_window(MAIN_WINDOW), state_path(app)) else {
        return;
    };
    let Some(saved) = load(&path) else {
        return;
    };
    if !is_on_screen(&saved, &monitor_rects(&window)) {
        tracing::info!("ignoring saved window position that is off-screen");
        return;
    }
    let _ = window.set_size(PhysicalSize::new(saved.width, saved.height));
    let _ = window.set_position(PhysicalPosition::new(saved.x, saved.y));
    if saved.maximized {
        let _ = window.maximize();
    }
}

/// Saves the current geometry. Minimized windows and maximized windows keep their last normal bounds.
pub(crate) fn save(app: &AppHandle) {
    let (Some(window), Some(path)) = (app.get_webview_window(MAIN_WINDOW), state_path(app)) else {
        return;
    };
    if window.is_minimized().unwrap_or(true) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let previous = load(&path);
    let (Ok(position), Ok(size)) = (window.outer_position(), window.outer_size()) else {
        return;
    };
    let normal = match (maximized, previous) {
        (true, Some(previous)) => SavedWindow {
            maximized: true,
            ..previous
        },
        (true, None) => return,
        (false, _) => SavedWindow {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
            maximized: false,
        },
    };
    let Ok(json) = serde_json::to_string(&normal) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(&path, json) {
        tracing::warn!(%error, "unable to save window state");
    }
}

/// Saves the window geometry whenever it is closed (including hide-to-tray).
pub(crate) fn track(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::CloseRequested { .. }) {
            save(&handle);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Rect, SavedWindow, is_on_screen};

    const PRIMARY: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    fn window(x: i32, y: i32) -> SavedWindow {
        SavedWindow {
            x,
            y,
            width: 800,
            height: 600,
            maximized: false,
        }
    }

    #[test]
    fn accepts_window_visible_on_a_monitor() {
        assert!(is_on_screen(&window(100, 100), &[PRIMARY]));
    }

    #[test]
    fn rejects_window_left_on_a_disconnected_monitor() {
        assert!(!is_on_screen(&window(3000, 100), &[PRIMARY]));
        assert!(!is_on_screen(&window(-2000, 100), &[PRIMARY]));
    }

    #[test]
    fn accepts_window_on_a_secondary_monitor_at_negative_coordinates() {
        let left = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert!(is_on_screen(&window(-1500, 200), &[PRIMARY, left]));
        assert!(!is_on_screen(&window(-1500, 200), &[PRIMARY]));
    }

    #[test]
    fn rejects_window_with_only_a_sliver_visible() {
        assert!(!is_on_screen(&window(1900, 100), &[PRIMARY]));
    }
}
