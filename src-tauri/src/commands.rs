use crate::models::{AudioDevice, MeetingMetadata};
use crate::pipeline::run_pipeline;
use crate::state::RecorderState;
use directories::ProjectDirs;
use std::sync::atomic::Ordering;
use std::thread;
use uuid::Uuid;
use wasapi::{DeviceEnumerator, Direction, initialize_mta};
// AUDIO DEVICE ENUMERATION
// --------------------------------------------------

#[tauri::command]
pub(crate) fn get_audio_devices()
-> std::result::Result<(Vec<AudioDevice>, Vec<AudioDevice>), String> {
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

            let mics = enumerate(Direction::Capture, &default_mic_id)?;
            let systems = enumerate(Direction::Render, &default_sys_id)?;

            Ok((mics, systems))
        },
    )
    .join()
    .map_err(|_| "Audio device enumeration thread panicked".to_string())?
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
) -> std::result::Result<String, String> {
    if state.is_running.load(Ordering::SeqCst) {
        return Ok("Already recording".to_string());
    }

    let meeting_id = Uuid::new_v4().to_string();

    {
        let mut current = state.current_meeting_id.lock().map_err(|e| e.to_string())?;

        *current = Some(meeting_id.clone());
    }

    let running = state.is_running.clone();
    let paused = state.is_paused.clone();

    running.store(true, Ordering::SeqCst);
    paused.store(false, Ordering::SeqCst);

    let thread_running = running.clone();
    let thread_paused = paused.clone();

    thread::spawn(move || {
        println!("[Recorder] Starting pipeline for meeting: {}", meeting_id);

        if let Err(e) = run_pipeline(
            app,
            meeting_id.clone(),
            mic_id,
            sys_id,
            thread_running.clone(),
            thread_paused.clone(),
        ) {
            eprintln!("[Recorder] Pipeline error: {:#}", e);

            update_meeting_status(&meeting_id, "failed", None);
        }

        thread_running.store(false, Ordering::SeqCst);
        thread_paused.store(false, Ordering::SeqCst);

        println!("[Recorder] Pipeline stopped.");
    });

    Ok("Recording started".to_string())
}

// --------------------------------------------------
// STOP RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn stop_recording(
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, String> {
    if !state.is_running.load(Ordering::SeqCst) {
        return Ok("Not recording".to_string());
    }

    state.is_running.store(false, Ordering::SeqCst);

    Ok("Stopping recording...".to_string())
}

// --------------------------------------------------
// PAUSE RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn pause_recording(
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, String> {
    if state.is_running.load(Ordering::SeqCst) {
        state.is_paused.store(true, Ordering::SeqCst);
        Ok("Paused".to_string())
    } else {
        Ok("Not recording".to_string())
    }
}

// --------------------------------------------------
// RESUME RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn resume_recording(
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, String> {
    if state.is_running.load(Ordering::SeqCst) {
        state.is_paused.store(false, Ordering::SeqCst);
        Ok("Resumed".to_string())
    } else {
        Ok("Not recording".to_string())
    }
}

// --------------------------------------------------
// UPDATE MEETING STATUS
// --------------------------------------------------

pub(crate) fn update_meeting_status(meeting_id: &str, status: &str, duration_ms: Option<u64>) {
    let Some(proj_dirs) = ProjectDirs::from("com", "orca", "LocalMeetingRecorder") else {
        return;
    };

    let metadata_path = proj_dirs
        .data_dir()
        .join("recordings")
        .join(meeting_id)
        .join("recording_metadata.json");

    let Ok(contents) = std::fs::read_to_string(&metadata_path) else {
        return;
    };

    let Ok(mut metadata) = serde_json::from_str::<MeetingMetadata>(&contents) else {
        return;
    };

    metadata.status = status.to_string();

    if let Some(duration) = duration_ms {
        metadata.duration_ms = duration;
    }

    if let Ok(json) = serde_json::to_string_pretty(&metadata) {
        let _ = std::fs::write(metadata_path, json);
    }
}

// --------------------------------------------------
