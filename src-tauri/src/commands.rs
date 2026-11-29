use crate::errors::{CommandError, ErrorCode};
use crate::meetings;
use crate::models::AudioDevice;

#[cfg(test)]
mod tests {
    use super::{mark_default_devices, recording_state_message};
    use crate::models::AudioDevice;

    #[test]
    fn selects_only_matching_default_device() {
        let devices = vec![
            AudioDevice {
                id: "a".into(),
                name: "A".into(),
                is_default: false,
            },
            AudioDevice {
                id: "b".into(),
                name: "B".into(),
                is_default: true,
            },
        ];
        let devices = mark_default_devices(devices, Some("a"));
        assert!(devices[0].is_default);
        assert!(!devices[1].is_default);
    }

    #[test]
    fn invalid_recording_actions_are_safe_and_deterministic() {
        assert_eq!(recording_state_message(false, "pause"), "Not recording");
        assert_eq!(recording_state_message(false, "resume"), "Not recording");
        assert_eq!(recording_state_message(false, "stop"), "Not recording");
        assert_eq!(recording_state_message(true, "pause"), "Paused");
        assert_eq!(recording_state_message(true, "resume"), "Resumed");
    }
}
use crate::pipeline::run_pipeline;
use crate::state::RecorderState;
use std::sync::atomic::Ordering;
use std::thread;
use tauri::Manager;
use uuid::Uuid;
use wasapi::{DeviceEnumerator, Direction, initialize_mta};

fn mark_default_devices(
    mut devices: Vec<AudioDevice>,
    default_id: Option<&str>,
) -> Vec<AudioDevice> {
    for device in &mut devices {
        device.is_default = default_id == Some(device.id.as_str());
    }
    devices
}

fn recording_state_message(running: bool, action: &str) -> &'static str {
    match (action, running) {
        ("stop", true) => "Stopping recording...",
        ("stop", false) => "Not recording",
        ("pause", true) => "Paused",
        ("pause", false) => "Not recording",
        ("resume", true) => "Resumed",
        ("resume", false) => "Not recording",
        _ => "",
    }
}
// AUDIO DEVICE ENUMERATION
// --------------------------------------------------

#[tauri::command]
pub(crate) fn get_audio_devices()
-> std::result::Result<(Vec<AudioDevice>, Vec<AudioDevice>), CommandError> {
    thread::spawn(
        || -> std::result::Result<(Vec<AudioDevice>, Vec<AudioDevice>), String> {
            // Initialize COM on this dedicated thread.
            let hr = initialize_mta();

            if hr.is_err() {
                return Err(format!("COM initialization failed: {:?}", hr));
            }

            let enumerator = DeviceEnumerator::new()
                .map_err(|e| format!("Device enumeration failed: {:?}", e))?;

            let default_mic_id = enumerator
                .get_default_device(Direction::Capture)
                .ok()
                .and_then(|d| d.get_id().ok());

            let default_sys_id = enumerator
                .get_default_device(Direction::Render)
                .ok()
                .and_then(|d| d.get_id().ok());

            let enumerate = |direction: Direction,
                             default_id: &Option<String>|
             -> std::result::Result<Vec<AudioDevice>, String> {
                let collection = enumerator
                    .get_device_collection(direction)
                    .map_err(|e| format!("Failed to get devices: {:?}", e))?;

                let count = collection
                    .get_nbr_devices()
                    .map_err(|e| format!("Failed to get device count: {:?}", e))?;

                let mut devices = Vec::new();

                for i in 0..count {
                    let device = collection
                        .get_device_at_index(i)
                        .map_err(|e| format!("Failed to get device: {:?}", e))?;

                    let id = device
                        .get_id()
                        .map_err(|e| format!("Failed to get device ID: {:?}", e))?;

                    let name = device
                        .get_friendlyname()
                        .map_err(|e| format!("Failed to get device name: {:?}", e))?;

                    devices.push(AudioDevice {
                        is_default: default_id.as_ref() == Some(&id),
                        id,
                        name,
                    });
                }

                Ok(devices)
            };

            let mics = mark_default_devices(
                enumerate(Direction::Capture, &default_mic_id)?,
                default_mic_id.as_deref(),
            );
            let systems = mark_default_devices(
                enumerate(Direction::Render, &default_sys_id)?,
                default_sys_id.as_deref(),
            );

            Ok((mics, systems))
        },
    )
    .join()
    .map_err(|_| {
        CommandError::from_error(
            ErrorCode::AudioDevices,
            "enumerate_audio_devices",
            "worker thread panicked",
        )
    })?
    .map_err(|error| {
        CommandError::from_error(ErrorCode::AudioDevices, "enumerate_audio_devices", error)
    })
}

// --------------------------------------------------
// START RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn start_recording(
    app: tauri::AppHandle,
    state: tauri::State<'_, RecorderState>,
    mic_id: String,
    sys_id: String,
) -> std::result::Result<String, CommandError> {
    if state.is_running.load(Ordering::SeqCst) {
        return Ok("Already recording".to_string());
    }

    let meeting_id = Uuid::new_v4().to_string();

    {
        let mut current = state.current_meeting_id.lock().map_err(|error| {
            CommandError::from_error(ErrorCode::Recording, "start_recording", error)
        })?;

        *current = Some(meeting_id.clone());
    }

    let running = state.is_running.clone();
    let paused = state.is_paused.clone();

    running.store(true, Ordering::SeqCst);
    paused.store(false, Ordering::SeqCst);

    let thread_running = running.clone();
    let thread_paused = paused.clone();

    thread::spawn(move || {
        tracing::info!("recording pipeline started");

        if let Err(e) = run_pipeline(
            app.clone(),
            meeting_id.clone(),
            mic_id,
            sys_id,
            thread_running.clone(),
            thread_paused.clone(),
        ) {
            tracing::error!(error = %e, "recording pipeline failed");
            if let Ok(data_dir) = app.path().app_data_dir() {
                meetings::update_status(&data_dir, &meeting_id, "failed", None);
            }
        }

        thread_running.store(false, Ordering::SeqCst);
        thread_paused.store(false, Ordering::SeqCst);

        tracing::info!("recording pipeline stopped");
    });

    Ok("Recording started".to_string())
}

// --------------------------------------------------
// STOP RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn stop_recording(
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, CommandError> {
    let running = state.is_running.load(Ordering::SeqCst);
    if !running {
        return Ok(recording_state_message(false, "stop").to_string());
    }

    state.is_running.store(false, Ordering::SeqCst);

    Ok(recording_state_message(true, "stop").to_string())
}

// --------------------------------------------------
// PAUSE RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn pause_recording(
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, CommandError> {
    let running = state.is_running.load(Ordering::SeqCst);
    if running {
        state.is_paused.store(true, Ordering::SeqCst);
    }
    Ok(recording_state_message(running, "pause").to_string())
}

// --------------------------------------------------
// RESUME RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn resume_recording(
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, CommandError> {
    let running = state.is_running.load(Ordering::SeqCst);
    if running {
        state.is_paused.store(false, Ordering::SeqCst);
    }
    Ok(recording_state_message(running, "resume").to_string())
}

// --------------------------------------------------
