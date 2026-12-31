use crate::storage::Database;
use crate::storage_settings::StorageManager;
use std::sync::mpsc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_F1,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY};

type Bindings = [u8; 4];
/// One optional message per action, in `ACTIONS` order; `None` means registered or off.
type Failures = [Option<String>; 4];
type Update = (Bindings, mpsc::Sender<Result<Failures, String>>);
const ACTIONS: [&str; 4] = ["start", "stop", "pause", "marker"];
const LABELS: [&str; 4] = ["Start", "Stop", "Pause or resume", "Add marker"];

pub(crate) struct Hotkeys(mpsc::Sender<Update>);

fn validate(bindings: Bindings) -> Result<(), String> {
    for (index, key) in bindings.into_iter().enumerate() {
        if key > 11 || (key != 0 && bindings[..index].contains(&key)) {
            return Err("Choose distinct shortcuts from Ctrl+Alt+F1 through Ctrl+Alt+F11.".into());
        }
    }
    Ok(())
}

fn register(id: i32, key: u8) -> bool {
    // NULL registers the shortcut on this thread, whose message queue is polled below.
    unsafe {
        RegisterHotKey(
            std::ptr::null_mut(),
            id,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            u32::from(VK_F1) + u32::from(key - 1),
        ) != 0
    }
}

fn unregister(id: i32) {
    // These IDs were registered on the same thread.
    unsafe {
        UnregisterHotKey(std::ptr::null_mut(), id);
    }
}

/// Registers each shortcut independently so one taken key does not block the others.
/// Failed actions are reported and stored as `Off` in `current`.
fn apply(current: &mut Bindings, requested: Bindings) -> Result<Failures, String> {
    validate(requested)?;
    // Use the function key itself as the ID so unchanged shortcuts stay registered
    // and swapping two actions does not release or re-register either key.
    let mut failures: Failures = Default::default();
    let mut next: Bindings = [0; 4];
    for (index, key) in requested.into_iter().enumerate() {
        if key == 0 {
            continue;
        }
        if current.contains(&key) || register(i32::from(key), key) {
            next[index] = key;
        } else {
            failures[index] = Some(format!(
                "{} shortcut Ctrl+Alt+F{key} is unavailable. Choose another key.",
                LABELS[index]
            ));
        }
    }
    for key in *current {
        if key != 0 && !next.contains(&key) {
            unregister(i32::from(key));
        }
    }
    *current = next;
    Ok(failures)
}

fn log_failures(failures: &Failures) {
    for failure in failures.iter().flatten() {
        tracing::warn!(%failure, "recording shortcut not registered");
    }
}

pub(crate) fn start(app: AppHandle) -> Hotkeys {
    let (send, receive) = mpsc::channel::<Update>();
    std::thread::spawn(move || {
        let mut current = [0; 4];
        let load = (|| -> anyhow::Result<_> {
            let storage = app.state::<StorageManager>();
            let _guard = storage.begin_recording()?;
            Database::open(&storage.paths()?.data_root)?.recording_hotkeys()
        })();
        if let Ok(saved) = load {
            match apply(&mut current, saved) {
                Ok(failures) => log_failures(&failures),
                Err(error) => tracing::warn!(%error, "unable to restore saved recording shortcuts"),
            }
        }
        loop {
            match receive.recv_timeout(Duration::from_millis(25)) {
                Ok((requested, reply)) => {
                    let previous = current;
                    let result = apply(&mut current, requested).and_then(|failures| {
                        let saved = (|| -> anyhow::Result<()> {
                            let storage = app.state::<StorageManager>();
                            let _guard = storage.begin_recording()?;
                            Database::open(&storage.paths()?.data_root)?
                                .save_recording_hotkeys(requested)
                        })();
                        if let Err(error) = saved {
                            tracing::warn!(%error, "unable to persist recording shortcuts");
                            let _ = apply(&mut current, previous);
                            return Err("Could not save recording shortcuts.".into());
                        }
                        log_failures(&failures);
                        Ok(failures)
                    });
                    let _ = reply.send(result);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let mut message = MSG::default();
            // Get messages addressed to this thread without blocking command handling.
            while unsafe {
                PeekMessageW(
                    &mut message,
                    std::ptr::null_mut(),
                    WM_HOTKEY,
                    WM_HOTKEY,
                    PM_REMOVE,
                )
            } != 0
            {
                if let Some(index) = current
                    .iter()
                    .position(|key| *key != 0 && usize::from(*key) == message.wParam)
                {
                    let _ = app.emit("recording-control", ACTIONS[index]);
                }
            }
        }
    });
    Hotkeys(send)
}

#[tauri::command]
pub(crate) fn get_recording_hotkeys(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Bindings, String> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.recording_hotkeys()
    })()
    .map_err(|_| "Could not load recording shortcuts.".into())
}

#[tauri::command]
pub(crate) async fn set_recording_hotkeys(
    hotkeys: tauri::State<'_, Hotkeys>,
    bindings: Bindings,
) -> Result<Failures, String> {
    let send = hotkeys.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (reply, response) = mpsc::channel();
        send.send((bindings, reply))
            .map_err(|_| "Recording shortcuts are unavailable.".to_string())?;
        response
            .recv()
            .map_err(|_| "Recording shortcuts are unavailable.".to_string())?
    })
    .await
    .map_err(|_| "Recording shortcuts are unavailable.".to_string())?
}

#[cfg(test)]
mod tests {
    #[test]
    fn duplicate_and_reserved_keys_are_rejected_before_registration() {
        assert!(super::validate([0, 0, 1, 11]).is_ok());
        assert!(super::validate([1, 0, 1, 0]).is_err());
        assert!(super::validate([0, 12, 0, 0]).is_err());
    }

    #[test]
    fn off_bindings_need_no_registration_and_report_no_failures() {
        let mut current = [0; 4];
        let failures = super::apply(&mut current, [0; 4]).expect("apply");
        assert_eq!(current, [0; 4]);
        assert!(failures.iter().all(Option::is_none));
    }
}
