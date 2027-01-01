use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

use crate::state::RecorderState;
use crate::storage::Database;
use crate::storage_settings::StorageManager;

const TRAY_ID: &str = "recording-controls";

struct Controls {
    start: MenuItem<tauri::Wry>,
    pause: MenuItem<tauri::Wry>,
    stop: MenuItem<tauri::Wry>,
    marker: MenuItem<tauri::Wry>,
}

pub(crate) fn install(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show Orca", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Orca", true, None::<&str>)?;
    let controls = Controls {
        start: MenuItem::with_id(app, "start", "Start recording", true, None::<&str>)?,
        pause: MenuItem::with_id(app, "pause", "Pause recording", false, None::<&str>)?,
        stop: MenuItem::with_id(app, "stop", "Stop recording", false, None::<&str>)?,
        marker: MenuItem::with_id(app, "marker", "Add marker", false, None::<&str>)?,
    };
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &controls.start,
            &controls.pause,
            &controls.stop,
            &controls.marker,
            &quit,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("Orca")
        .on_menu_event(|app, event| {
            let action = event.id().as_ref();
            if action == "show" {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            } else if action == "quit" {
                quit_after_finalizing(app.clone());
            } else if matches!(action, "start" | "pause" | "stop" | "marker") {
                let _ = app.emit("recording-control", action);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(controls);
    guard_main_window(app);
    Ok(())
}

// Closing during an active recording must not abandon it, so it always hides to the tray.
// When idle, the General setting decides between hiding to the tray and quitting.
fn guard_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let handle = app.clone();
    window.on_window_event(move |event| {
        let WindowEvent::CloseRequested { api, .. } = event else {
            return;
        };
        if !handle.state::<RecorderState>().is_active() && !close_to_tray_enabled(&handle) {
            return;
        }
        api.prevent_close();
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.hide();
        }
    });
}

fn close_to_tray_enabled(app: &AppHandle) -> bool {
    let storage = app.state::<StorageManager>();
    let enabled = (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.close_to_tray()
    })();
    enabled.unwrap_or_else(|error| {
        tracing::warn!(error = %error, "could not read close behavior; quitting on close");
        false
    })
}

// Stops any active recording and waits for finalization before exiting, so the
// shutdown path does not mark a complete recording as interrupted. There is no
// timeout: encoding a long meeting can take minutes.
fn quit_after_finalizing(app: AppHandle) {
    std::thread::spawn(move || {
        let state = app.state::<RecorderState>();
        if state
            .is_running
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            state
                .is_paused
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        while state.is_active() {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        app.exit(0);
    });
}

pub(crate) fn update(app: &AppHandle, title: &str, running: bool, paused: bool, finishing: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(title));
        if let Some(icon) = app.default_window_icon() {
            let icon = if running || finishing {
                badge_icon(
                    icon,
                    if paused || finishing {
                        [255, 190, 46, 255]
                    } else {
                        [240, 52, 64, 255]
                    },
                )
            } else {
                icon.clone()
            };
            let _ = tray.set_icon(Some(icon));
        }
    }
    if let Some(controls) = app.try_state::<Controls>() {
        let _ = controls.start.set_enabled(!finishing && !running);
        let _ = controls.pause.set_enabled(running);
        let _ = controls.pause.set_text(if paused {
            "Resume recording"
        } else {
            "Pause recording"
        });
        let _ = controls.stop.set_enabled(running);
        let _ = controls.marker.set_enabled(running);
    }
}

fn badge_icon(icon: &tauri::image::Image<'_>, color: [u8; 4]) -> tauri::image::Image<'static> {
    let (width, height) = (icon.width(), icon.height());
    let mut rgba = icon.rgba().to_vec();
    let radius = i64::from(width.min(height) / 5);
    let center_x = i64::from(width) - radius - 1;
    let center_y = i64::from(height) - radius - 1;
    for (index, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        let x = index as i64 % i64::from(width) - center_x;
        let y = index as i64 / i64::from(width) - center_y;
        let distance = x * x + y * y;
        if distance <= radius * radius {
            let edge = radius.saturating_sub(1);
            pixel.copy_from_slice(if distance <= edge * edge {
                &color
            } else {
                &[20, 20, 20, 255]
            });
        }
    }
    tauri::image::Image::new_owned(rgba, width, height)
}
