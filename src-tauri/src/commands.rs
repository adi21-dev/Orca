use crate::errors::{CommandError, ErrorCode};
use crate::meetings;
use crate::models::{
    AudioDevice, DiarizeRequestDto, MeetingSummaryDto, ModelInfoDto, RetranscribeRequestDto,
    SearchHitDto, TranscriptDetailDto, TranscriptionSettingsDto,
};
use crate::models_catalog;
use crate::storage::Database;
use crate::storage_settings::{
    StorageLocationValidationDto, StorageManager, StorageMigrationMode,
    StorageMigrationProgressDto, StorageMigrationStateDto, StorageSettingsDto,
    validate_storage_location,
};
use crate::transcription::options::{
    TranscriptionSettings, validate_language, validate_vocabulary,
};
use crate::transcription::retranscribe::{self, RetranscriptionManager};
use anyhow::Context;
use std::path::PathBuf;
use tauri::Emitter;
use tauri_plugin_dialog::DialogExt;

#[cfg(test)]
mod tests {
    use super::{mark_default_devices, recording_state_message, recording_window_title};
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

    #[test]
    fn window_title_reports_recording_lifecycle() {
        assert_eq!(
            recording_window_title(true, false, true),
            "Orca — Recording"
        );
        assert_eq!(
            recording_window_title(true, true, true),
            "Orca — Recording paused"
        );
        assert_eq!(
            recording_window_title(false, false, true),
            "Orca — Finishing recording"
        );
        assert_eq!(recording_window_title(false, false, false), "Orca");
    }

    #[test]
    fn meeting_folder_accepts_only_ids_inside_recordings_root() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("meeting-folder-{}", uuid::Uuid::new_v4()));
        let recordings = root.join("recordings");
        std::fs::create_dir_all(recordings.join("abc-1")).expect("meeting folder");
        std::fs::write(root.join("secret.txt"), b"x").expect("outside file");
        assert!(super::meeting_folder(&recordings, "abc-1").is_ok());
        assert!(super::meeting_folder(&recordings, "../").is_err());
        assert!(super::meeting_folder(&recordings, "..").is_err());
        assert!(super::meeting_folder(&recordings, "abc/../../").is_err());
        assert!(super::meeting_folder(&recordings, "").is_err());
        assert!(super::meeting_folder(&recordings, "missing").is_err());
        std::fs::remove_dir_all(root).expect("cleanup");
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

fn recording_window_title(running: bool, paused: bool, finishing: bool) -> &'static str {
    if running && paused {
        "Orca — Recording paused"
    } else if running {
        "Orca — Recording"
    } else if finishing {
        "Orca — Finishing recording"
    } else {
        "Orca"
    }
}

fn refresh_recording_title(app: &tauri::AppHandle, state: &RecorderState) {
    let running = state.is_running.load(Ordering::SeqCst);
    let paused = state.is_paused.load(Ordering::SeqCst);
    let finishing = state
        .current_meeting_id
        .lock()
        .map(|id| id.is_some())
        .unwrap_or(false);
    let title = recording_window_title(running, paused, finishing);
    crate::tray::update(app, title, running, paused, finishing);
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_title(title) {
            tracing::warn!(%error, "unable to update recording title");
        }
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
    let storage = app.state::<StorageManager>().inner().clone();
    let storage_guard = storage
        .begin_recording()
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "start_recording", error))?;
    let meeting_id = Uuid::new_v4().to_string();
    if !state.try_start(meeting_id.clone()) {
        return Err(CommandError {
            code: "recording".into(),
            message:
                "A recording is active or still finishing. Please wait before starting another."
                    .into(),
        });
    }
    refresh_recording_title(&app, state.inner());

    let running = state.is_running.clone();
    let paused = state.is_paused.clone();
    let recorder_state = state.inner().clone();

    let thread_running = running.clone();
    let thread_paused = paused.clone();

    thread::spawn(move || {
        let _storage_guard = storage_guard;
        tracing::info!("recording pipeline started");

        let pipeline_result = run_pipeline(
            app.clone(),
            meeting_id.clone(),
            mic_id,
            sys_id,
            thread_running.clone(),
            thread_paused.clone(),
        );
        let failed = pipeline_result.is_err();
        let low_disk = pipeline_result
            .as_ref()
            .err()
            .is_some_and(|e| e.downcast_ref::<crate::audio::LowDiskStop>().is_some());
        let disk_full = pipeline_result
            .as_ref()
            .err()
            .is_some_and(crate::audio::disk_full);
        let sleep_interrupted = pipeline_result
            .as_ref()
            .err()
            .is_some_and(|e| e.downcast_ref::<crate::audio::SleepInterrupted>().is_some());
        if let Err(e) = pipeline_result {
            tracing::error!(error = %e, "recording pipeline stopped");
            if !low_disk
                && !sleep_interrupted
                && let Ok(paths) = app.state::<StorageManager>().paths()
            {
                meetings::update_status(&paths, &meeting_id, "failed", None);
            }
        }

        recorder_state.finish(&meeting_id);
        refresh_recording_title(&app, &recorder_state);
        if low_disk || disk_full {
            let _ = app.emit("recording-low-disk", ());
        } else if sleep_interrupted {
            let _ = app.emit("recording-sleep-stop", ());
        } else if failed {
            let _ = app.emit("recording-failed", ());
        }

        tracing::info!("recording pipeline stopped");
    });

    Ok("Recording started".to_string())
}

#[tauri::command]
pub(crate) fn get_disk_guard(
    storage: tauri::State<'_, StorageManager>,
) -> std::result::Result<(u64, u64), CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.disk_guard_mib()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_disk_guard", error))
}

#[tauri::command]
pub(crate) fn set_disk_guard(
    storage: tauri::State<'_, StorageManager>,
    state: tauri::State<'_, RecorderState>,
    warning_mib: u64,
    stop_mib: u64,
) -> std::result::Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        anyhow::ensure!(
            !state.is_running.load(Ordering::SeqCst),
            "cannot change thresholds while recording"
        );
        Database::open(&storage.paths()?.data_root)?.set_disk_guard_mib(warning_mib, stop_mib)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "set_disk_guard", error))
}

#[tauri::command]
pub(crate) fn update_active_recording(
    storage: tauri::State<'_, StorageManager>,
    state: tauri::State<'_, RecorderState>,
    field: String,
    value: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let current = state
            .current_meeting_id
            .lock()
            .map_err(|_| anyhow::anyhow!("recording state unavailable"))?;
        anyhow::ensure!(
            state.is_running.load(Ordering::SeqCst),
            "no active recording"
        );
        let id = current.as_deref().context("no active recording")?;
        let mut db = Database::open(&storage.paths()?.data_root)?;
        match field.as_str() {
            "title" => db.rename_meeting(id, &value),
            "tag" => db.add_meeting_tag(id, &value),
            _ => anyhow::bail!("invalid metadata field"),
        }
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Recording, "update_active_recording", error)
    })
}

#[tauri::command]
pub(crate) fn add_recording_marker(
    storage: tauri::State<'_, StorageManager>,
    state: tauri::State<'_, RecorderState>,
    note: String,
) -> std::result::Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let current = state
            .current_meeting_id
            .lock()
            .map_err(|_| anyhow::anyhow!("recording state unavailable"))?;
        anyhow::ensure!(
            state.is_running.load(Ordering::SeqCst),
            "no active recording"
        );
        let meeting_id = current
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("no active recording"))?;
        let time_ms = state.captured_ms.load(Ordering::Relaxed);
        Database::open(&storage.paths()?.data_root)?.add_marker(meeting_id, time_ms, &note)?;
        Ok(())
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Recording, "add_recording_marker", error))
}

#[tauri::command]
pub(crate) fn list_meeting_markers(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> std::result::Result<Vec<(i64, u64, String)>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.meeting_markers(&meeting_id)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "list_meeting_markers", error))
}

#[tauri::command]
pub(crate) fn add_meeting_marker(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    time_ms: u64,
    note: String,
) -> std::result::Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.add_saved_marker(
            &meeting_id,
            time_ms,
            &note,
        )?;
        Ok(())
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "add_meeting_marker", error))
}

#[tauri::command]
pub(crate) fn rename_meeting_marker(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    marker_id: i64,
    note: String,
) -> std::result::Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.rename_saved_marker(
            &meeting_id,
            marker_id,
            &note,
        )
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "rename_meeting_marker", error))
}

#[tauri::command]
pub(crate) fn delete_meeting_marker(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    marker_id: i64,
) -> std::result::Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.delete_saved_marker(&meeting_id, marker_id)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "delete_meeting_marker", error))
}

#[tauri::command]
pub(crate) async fn list_meetings(
    storage: tauri::State<'_, StorageManager>,
) -> std::result::Result<Vec<MeetingSummaryDto>, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<Vec<MeetingSummaryDto>> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.meeting_summaries()
    })
    .await
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "list_meetings", error))?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "list_meetings", error))
}

#[tauri::command]
pub(crate) fn organize_meetings(
    storage: tauri::State<'_, StorageManager>,
    ids: Vec<String>,
    action: String,
    value: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.organize(&ids, &action, &value)
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "organize_meetings", e))
}

#[tauri::command]
pub(crate) fn list_trash(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Vec<(String, String)>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.trash()
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "list_trash", e))
}

#[tauri::command]
pub(crate) fn rename_meeting(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    title: String,
) -> Result<(), CommandError> {
    let result = (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        let paths = storage.paths()?;
        Database::open(&paths.data_root)?.rename_meeting(&meeting_id, &title)
    })();
    result.map_err(|error| CommandError::from_error(ErrorCode::Storage, "rename_meeting", error))
}

#[tauri::command]
pub(crate) fn get_meeting_notes(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> Result<String, CommandError> {
    (|| -> anyhow::Result<String> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.meeting_notes(&meeting_id)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_meeting_notes", error))
}

#[tauri::command]
pub(crate) fn save_meeting_notes(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    notes: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.save_meeting_notes(&meeting_id, &notes)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "save_meeting_notes", error))
}

#[tauri::command]
pub(crate) async fn search_meeting_content(
    storage: tauri::State<'_, StorageManager>,
    query: String,
) -> Result<Vec<SearchHitDto>, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<Vec<SearchHitDto>> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.search_meeting_content(&query)
    })
    .await
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "search_meeting_content", error))?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "search_meeting_content", error))
}

#[tauri::command]
pub(crate) async fn rebuild_search_index(
    storage: tauri::State<'_, StorageManager>,
) -> Result<(), CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.rebuild_search_index()
    })
    .await
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "rebuild_search_index", error))?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "rebuild_search_index", error))
}

#[tauri::command]
pub(crate) fn get_recording_details(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> Result<crate::models::RecordingDetails, String> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.recording_details(&meeting_id)
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn list_meeting_participants(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> Result<Vec<crate::models::MeetingParticipant>, String> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.meeting_participants(&meeting_id)
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn update_meeting_participant(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    previous: Option<String>,
    participant: Option<crate::models::MeetingParticipant>,
) -> Result<(), String> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.update_participant(
            &meeting_id,
            previous.as_deref(),
            participant.as_ref(),
        )
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn list_library_catalog(
    storage: tauri::State<'_, StorageManager>,
    kind: String,
) -> Result<Vec<(i64, String, String, i64)>, String> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.library_catalog(&kind)
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn update_library_catalog(
    storage: tauri::State<'_, StorageManager>,
    request: crate::models::LibraryCatalogChange,
) -> Result<(), String> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.update_library_catalog(request)
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn list_meeting_tags(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Vec<(String, String)>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.list_meeting_tags()
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "list_meeting_tags", e))
}
#[tauri::command]
pub(crate) fn add_meeting_tag(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    name: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.add_meeting_tag(&meeting_id, &name)
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "add_meeting_tag", e))
}
#[tauri::command]
pub(crate) fn remove_meeting_tag(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    name: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.remove_meeting_tag(&meeting_id, &name)
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "remove_meeting_tag", e))
}

#[tauri::command]
pub(crate) fn recording_playback_path(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    source: String,
) -> Result<String, CommandError> {
    (|| -> anyhow::Result<String> {
        let _guard = storage.begin_recording()?;
        anyhow::ensure!(
            source == "microphone" || source == "system",
            "Invalid source"
        );
        let paths = storage.paths()?;
        let database = Database::open(&paths.data_root)?;
        let sources = database.get_recording_source_paths(&meeting_id)?;
        let path = sources
            .get(&source)
            .ok_or_else(|| anyhow::anyhow!("Recording unavailable"))?
            .canonicalize()?;
        let root = paths.recordings.canonicalize()?;
        anyhow::ensure!(
            path.starts_with(root) && path.is_file(),
            "Recording outside storage root"
        );
        anyhow::ensure!(
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(
                    |ext| ext.eq_ignore_ascii_case("flac") || ext.eq_ignore_ascii_case("wav")
                ),
            "Unsupported audio format"
        );
        app.asset_protocol_scope().allow_file(&path)?;
        Ok(path.to_string_lossy().into_owned())
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "recording_playback_path", error))
}

/// Resolves a meeting's folder under the recordings root. Only UUID-like ids are accepted,
/// and the canonical path must stay inside the root, so callers never pass raw paths.
fn meeting_folder(
    recordings: &std::path::Path,
    meeting_id: &str,
) -> anyhow::Result<std::path::PathBuf> {
    anyhow::ensure!(
        !meeting_id.is_empty()
            && meeting_id.len() <= 128
            && meeting_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid meeting id"
    );
    let folder = recordings.join(meeting_id).canonicalize()?;
    anyhow::ensure!(
        folder.starts_with(recordings.canonicalize()?) && folder.is_dir(),
        "Recording folder unavailable"
    );
    Ok(folder)
}

#[tauri::command]
pub(crate) fn list_meeting_files(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> std::result::Result<Vec<crate::models::RecordingFileEntry>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        let recordings = storage.paths()?.recordings;
        let folder = meeting_folder(&recordings, &meeting_id)?;
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            files.push(crate::models::RecordingFileEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                size_bytes: entry.metadata()?.len(),
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "list_meeting_files", error))
}

#[tauri::command]
pub(crate) fn open_meeting_folder(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> std::result::Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        let folder = meeting_folder(&storage.paths()?.recordings, &meeting_id)?;
        reveal_folder(&folder)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "open_meeting_folder", error))
}

fn reveal_folder(folder: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    let (program, argument) = {
        // explorer.exe does not accept the `\\?\` verbatim prefix that canonicalize adds.
        let display = folder.to_string_lossy();
        (
            "explorer",
            display
                .strip_prefix(r"\\?\")
                .unwrap_or(&display)
                .to_string(),
        )
    };
    #[cfg(target_os = "macos")]
    let (program, argument) = ("open", folder.to_string_lossy().into_owned());
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let (program, argument) = ("xdg-open", folder.to_string_lossy().into_owned());
    std::process::Command::new(program).arg(argument).spawn()?;
    Ok(())
}

#[derive(serde::Deserialize)]
pub(crate) struct TranscriptExportFile {
    name: String,
    content: String,
}

#[tauri::command]
pub(crate) async fn save_transcript_exports(
    app: tauri::AppHandle,
    files: Vec<TranscriptExportFile>,
) -> Result<Option<String>, CommandError> {
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<Option<String>> {
        use std::io::Write;
        anyhow::ensure!(!files.is_empty(), "No transcripts to export");
        for file in &files {
            let (stem, extension) = file.name.split_once('.').unwrap_or_default();
            anyhow::ensure!(
                stem.as_bytes().first().is_some_and(u8::is_ascii_digit)
                    && stem.len() <= 100
                    && stem
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    && matches!(extension, "txt" | "md" | "json" | "srt" | "vtt"),
                "Invalid export filename"
            );
        }
        let Some(folder) = app
            .dialog()
            .file()
            .set_title("Choose transcript export folder")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let folder = folder.into_path()?.join(format!(
            "Orca-transcripts-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&folder)?;
        for file in files {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(folder.join(file.name))?
                .write_all(file.content.as_bytes())?;
        }
        Ok(Some(folder.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "save_transcript_exports", error)
    })?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "save_transcript_exports", error))
}

#[tauri::command]
pub(crate) fn save_edit_version(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    label: String,
) -> Result<i64, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.save_edit_version(
            &meeting_id,
            version_id,
            &label,
        )
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "save_edit_version", e))
}

#[tauri::command]
pub(crate) fn delete_previous_transcript_version(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?
            .delete_previous_transcript_version(&meeting_id, version_id)
    })()
    .map_err(|e| {
        CommandError::from_error(ErrorCode::Storage, "delete_previous_transcript_version", e)
    })
}

#[tauri::command]
pub(crate) fn split_transcript_segment(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    segment_id: i64,
    split: crate::models::SegmentSplit,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.split_transcript_segment(
            &meeting_id,
            version_id,
            segment_id,
            &split,
        )
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "split_transcript_segment", e))
}

#[tauri::command]
pub(crate) fn edit_transcript_batch(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    changes: Vec<(i64, Option<String>)>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.edit_transcript_batch(
            &meeting_id,
            version_id,
            &changes,
        )
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "edit_transcript_batch", e))
}

#[tauri::command]
pub(crate) fn revert_transcript(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.revert_transcript(&meeting_id, version_id)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "revert_transcript", error))
}

#[tauri::command]
pub(crate) fn edit_transcript_segment(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    segment_id: i64,
    text: Option<String>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.edit_transcript_segment(
            &meeting_id,
            version_id,
            segment_id,
            text.as_deref(),
        )
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "edit_transcript_segment", error))
}

#[tauri::command]
pub(crate) fn save_speaker_profile(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    profile: (String, String, String, String),
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        let (source, label, color, notes) = profile;
        Database::open(&storage.paths()?.data_root)?.save_speaker_profile(
            &meeting_id,
            version_id,
            &source,
            &label,
            &color,
            &notes,
        )
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "save_speaker_profile", e))
}

#[tauri::command]
pub(crate) fn reassign_speaker_range(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    range: (String, i64, i64, String),
) -> Result<usize, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        let (source, start, end, speaker) = range;
        Database::open(&storage.paths()?.data_root)?.reassign_speaker_range(
            &meeting_id,
            version_id,
            &source,
            start,
            end,
            &speaker,
        )
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "reassign_speaker_range", e))
}

#[tauri::command]
pub(crate) fn reassign_segment_speaker(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    segment_id: i64,
    speaker: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.reassign_segment_speaker(
            &meeting_id,
            version_id,
            segment_id,
            &speaker,
        )
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "reassign_segment_speaker", error)
    })
}

#[tauri::command]
pub(crate) fn merge_transcript_speakers(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    source: String,
    from: String,
    into: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.merge_transcript_speakers(
            &meeting_id,
            version_id,
            &source,
            &from,
            &into,
        )
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "merge_transcript_speakers", error)
    })
}

#[tauri::command]
pub(crate) fn rename_transcript_speaker(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
    source: String,
    old_name: String,
    new_name: String,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.rename_transcript_speaker(
            &meeting_id,
            version_id,
            &source,
            &old_name,
            &new_name,
        )
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "rename_transcript_speaker", error)
    })
}

#[tauri::command]
pub(crate) async fn import_model(app: tauri::AppHandle) -> Result<bool, CommandError> {
    let picker_app = app.clone();
    let picked =
        tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<Option<PathBuf>> {
            let Some(file) = picker_app
                .dialog()
                .file()
                .set_title("Import GGUF model")
                .add_filter("GGUF model", &["gguf"])
                .blocking_pick_file()
            else {
                return Ok(None);
            };
            let path = file
                .into_path()
                .map_err(|error| anyhow::anyhow!("selected file is not a local path: {error}"))?;
            Ok(Some(path))
        })
        .await
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "import_model", error))?
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "import_model", error))?;

    let Some(path) = picked else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || models_catalog::import_model(&app, &path))
        .await
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "import_model", error))?
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "import_model", error))?;
    Ok(true)
}

#[tauri::command]
pub(crate) fn get_default_final_model(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Option<String>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.default_final_model()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_default_final_model", error))
}

#[tauri::command]
pub(crate) fn set_default_final_model(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    model_id: Option<String>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        if let Some(id) = model_id.as_deref() {
            let model = crate::models_catalog::resolve_model_by_id(&app, id)?;
            anyhow::ensure!(
                model.info.roles.iter().any(|role| role == "asr"),
                "Model is not listed as a speech model"
            );
        }
        Database::open(&storage.paths()?.data_root)?.set_default_final_model(model_id.as_deref())
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "set_default_final_model", error))
}

#[tauri::command]
pub(crate) fn get_default_live_model(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Option<String>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.default_live_model()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_default_live_model", error))
}

#[tauri::command]
pub(crate) fn set_default_live_model(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    model_id: Option<String>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        if let Some(id) = model_id.as_deref() {
            let model = crate::models_catalog::resolve_model_by_id(&app, id)?;
            anyhow::ensure!(
                model.info.roles.iter().any(|role| role == "asr"),
                "Model is not listed as a speech model"
            );
        }
        Database::open(&storage.paths()?.data_root)?.set_default_live_model(model_id.as_deref())
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "set_default_live_model", error))
}

#[tauri::command]
pub(crate) fn get_default_vad_model(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Option<String>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.default_vad_model()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_default_vad_model", error))
}

#[tauri::command]
pub(crate) fn set_default_vad_model(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    model_id: Option<String>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        if let Some(id) = model_id.as_deref() {
            let model = crate::models_catalog::resolve_model_by_id(&app, id)?;
            anyhow::ensure!(
                model.info.roles.iter().any(|role| role == "vad"),
                "Model is not listed as a speech detection model"
            );
        }
        Database::open(&storage.paths()?.data_root)?.set_default_vad_model(model_id.as_deref())
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "set_default_vad_model", error))
}

#[tauri::command]
pub(crate) fn get_live_preview_enabled(
    storage: tauri::State<'_, StorageManager>,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        Database::open(&storage.paths()?.data_root)?.live_preview_enabled()
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_live_preview_enabled", error)
    })
}

#[tauri::command]
pub(crate) fn set_live_preview_enabled(
    storage: tauri::State<'_, StorageManager>,
    enabled: bool,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.set_live_preview_enabled(enabled)
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_live_preview_enabled", error)
    })
}

#[tauri::command]
pub(crate) fn get_transcription_settings(
    storage: tauri::State<'_, StorageManager>,
) -> Result<TranscriptionSettingsDto, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        let settings = Database::open(&storage.paths()?.data_root)?.transcription_settings()?;
        Ok(TranscriptionSettingsDto {
            preset: settings.preset,
            punctuation: settings.punctuation,
            language: settings.language,
            vocabulary: settings.vocabulary,
        })
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_transcription_settings", error)
    })
}

#[tauri::command]
pub(crate) fn set_transcription_settings(
    storage: tauri::State<'_, StorageManager>,
    settings: TranscriptionSettingsDto,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        let settings = TranscriptionSettings {
            preset: settings.preset,
            punctuation: settings.punctuation,
            language: validate_language(settings.language)?,
            vocabulary: validate_vocabulary(settings.vocabulary)?,
        };
        Database::open(&storage.paths()?.data_root)?.set_transcription_settings(&settings)
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_transcription_settings", error)
    })
}

#[tauri::command]
pub(crate) fn get_automatic_transcription(
    storage: tauri::State<'_, StorageManager>,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.automatic_transcription_enabled()
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_automatic_transcription", error)
    })
}

#[tauri::command]
pub(crate) fn set_automatic_transcription(
    storage: tauri::State<'_, StorageManager>,
    enabled: bool,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.set_automatic_transcription(enabled)
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_automatic_transcription", error)
    })
}

#[tauri::command]
pub(crate) fn get_default_diarization_model(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Option<String>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.default_diarization_model()
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_default_diarization_model", error)
    })
}

#[tauri::command]
pub(crate) fn set_default_diarization_model(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    model_id: Option<String>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        if let Some(id) = model_id.as_deref() {
            let model = crate::models_catalog::resolve_model_by_id(&app, id)?;
            anyhow::ensure!(
                model.info.roles.iter().any(|role| role == "diarize"),
                "Model is not listed as a speaker identification model"
            );
        }
        Database::open(&storage.paths()?.data_root)?
            .set_default_diarization_model(model_id.as_deref())
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_default_diarization_model", error)
    })
}

#[tauri::command]
pub(crate) fn get_auto_diarize(
    storage: tauri::State<'_, StorageManager>,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.auto_diarize()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_auto_diarize", error))
}

#[tauri::command]
pub(crate) fn set_auto_diarize(
    storage: tauri::State<'_, StorageManager>,
    enabled: bool,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.set_auto_diarize(enabled)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "set_auto_diarize", error))
}

#[tauri::command]
pub(crate) fn get_close_to_tray(
    storage: tauri::State<'_, StorageManager>,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.close_to_tray()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_close_to_tray", error))
}

#[tauri::command]
pub(crate) fn set_close_to_tray(
    storage: tauri::State<'_, StorageManager>,
    enabled: bool,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.set_close_to_tray(enabled)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "set_close_to_tray", error))
}

#[tauri::command]
pub(crate) fn get_meeting_diarization(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> Result<(bool, Option<u32>), CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.meeting_diarization(&meeting_id)
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "get_meeting_diarization", e))
}

#[tauri::command]
pub(crate) fn set_meeting_diarization(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    automatic: bool,
    expected: Option<u32>,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.set_meeting_diarization(
            &meeting_id,
            automatic,
            expected,
        )
    })()
    .map_err(|e| CommandError::from_error(ErrorCode::Storage, "set_meeting_diarization", e))
}

#[tauri::command]
pub(crate) fn start_diarization(
    app: tauri::AppHandle,
    request: DiarizeRequestDto,
) -> Result<i64, CommandError> {
    retranscribe::start_diarization(app, request)
        .map_err(|error| CommandError::from_error(ErrorCode::Recording, "start_diarization", error))
}

#[tauri::command]
pub(crate) fn meeting_jobs(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
) -> Result<Vec<(i64, String, String, f64, Option<String>, bool, Option<i64>)>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        let paths = storage.paths()?;
        let db = Database::open(&paths.data_root)?;
        retranscribe::recover_abandoned(&paths.data_root, &db)?;
        db.meeting_jobs(&meeting_id)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "meeting_jobs", error))
}

#[tauri::command]
pub(crate) fn list_models(
    app: tauri::AppHandle,
) -> std::result::Result<Vec<ModelInfoDto>, CommandError> {
    models_catalog::list_models(&app)
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "list_models", error))
}

#[tauri::command]
pub(crate) fn delete_model(
    app: tauri::AppHandle,
    model_id: String,
) -> std::result::Result<(), CommandError> {
    models_catalog::delete_model(&app, &model_id)
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "delete_model", error))
}

#[tauri::command]
pub(crate) async fn get_meeting_transcript(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: Option<i64>,
) -> std::result::Result<TranscriptDetailDto, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<TranscriptDetailDto> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.get_meeting_transcript(&meeting_id, version_id)
    })
    .await
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_meeting_transcript", error))?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_meeting_transcript", error))
}

#[tauri::command]
pub(crate) fn set_active_transcript_version(
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    version_id: i64,
) -> std::result::Result<(), CommandError> {
    let _guard = storage.begin_recording().map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_active_transcript_version", error)
    })?;
    let paths = storage.paths().map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_active_transcript_version", error)
    })?;
    let database = Database::open(&paths.data_root).map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_active_transcript_version", error)
    })?;
    database
        .set_active_transcript_version(&meeting_id, version_id)
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "set_active_transcript_version", error)
        })
}

#[tauri::command]
pub(crate) async fn start_library_retranscription(
    app: tauri::AppHandle,
    ids: Vec<String>,
    model: String,
) -> Result<(usize, usize), String> {
    tauri::async_runtime::spawn_blocking(move || retranscribe::start_library_batch(app, ids, model))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) async fn start_retranscription(
    app: tauri::AppHandle,
    manager: tauri::State<'_, RetranscriptionManager>,
    request: RetranscribeRequestDto,
) -> std::result::Result<i64, CommandError> {
    let manager = manager.inner().clone();
    tauri::async_runtime::spawn_blocking(move || retranscribe::start(app, manager, request))
        .await
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Recording, "start_retranscription", error)
        })?
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Recording, "start_retranscription", error)
        })
}

#[tauri::command]
pub(crate) fn retry_retranscription(
    app: tauri::AppHandle,
    manager: tauri::State<'_, RetranscriptionManager>,
    meeting_id: String,
    job_id: i64,
) -> Result<i64, CommandError> {
    (|| -> anyhow::Result<i64> {
        let storage = app.state::<StorageManager>();
        let _guard = storage.begin_recording()?;
        let paths = storage.paths()?;
        let db = Database::open(&paths.data_root)?;
        if db.requeue_job(&meeting_id, job_id)? {
            retranscribe::emit_progress(&app, job_id, &meeting_id, "queued", 0.0, None, None, None);
            return Ok(job_id);
        }
        let json = db.retry_job_request(&meeting_id, job_id)?;
        let request: RetranscribeRequestDto = serde_json::from_str(&json)?;
        anyhow::ensure!(request.meeting_id == meeting_id, "invalid job meeting");
        retranscribe::start(app, manager.inner().clone(), request)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Recording, "retry_retranscription", error))
}

#[tauri::command]
pub(crate) fn get_idle_plugged_scheduling(
    storage: tauri::State<'_, StorageManager>,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.idle_plugged_scheduling()
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_idle_plugged_scheduling", error)
    })
}

#[tauri::command]
pub(crate) fn set_idle_plugged_scheduling(
    storage: tauri::State<'_, StorageManager>,
    enabled: bool,
) -> Result<(), CommandError> {
    (|| -> anyhow::Result<()> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.set_idle_plugged_scheduling(enabled)
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "set_idle_plugged_scheduling", error)
    })
}

#[tauri::command]
pub(crate) fn automatic_model_blocked_count(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
) -> Result<i64, CommandError> {
    (|| -> anyhow::Result<i64> {
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        let count = db.pending_automatic_count()?;
        if count == 0 {
            return Ok(0);
        }
        let preferred = db.default_final_model()?;
        let models = crate::models_catalog::list_models(&app)?;
        let vad = db.default_vad_model()?;
        let has_vad = vad.is_none_or(|id| {
            models
                .iter()
                .any(|model| model.id == id && model.roles.iter().any(|role| role == "vad"))
        });
        let has_model = models.iter().any(|model| {
            model.roles.iter().any(|role| role == "asr")
                && preferred.as_ref().is_none_or(|id| id == &model.id)
        });
        Ok(if has_model && has_vad { 0 } else { count })
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "automatic_model_blocked_count", error)
    })
}

#[tauri::command]
pub(crate) fn processing_queue(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Vec<crate::storage::QueueJob>, CommandError> {
    (|| -> anyhow::Result<_> {
        let _guard = storage.begin_recording()?;
        Database::open(&storage.paths()?.data_root)?.processing_queue()
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "processing_queue", error))
}

#[tauri::command]
pub(crate) fn pause_processing_job(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    job_id: i64,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        let changed = db.pause_job(&meeting_id, job_id)?;
        if changed {
            let (status, _, progress) = db.job_status_progress(job_id)?;
            retranscribe::emit_progress(
                &app,
                job_id,
                &meeting_id,
                &status,
                progress as f32,
                None,
                None,
                None,
            );
        }
        Ok(changed)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "pause_processing_job", error))
}

#[tauri::command]
pub(crate) fn resume_processing_job(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    meeting_id: String,
    job_id: i64,
) -> Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        let changed = db.resume_job(&meeting_id, job_id)?;
        if changed {
            let (_, _, progress) = db.job_status_progress(job_id)?;
            retranscribe::emit_progress(
                &app,
                job_id,
                &meeting_id,
                "queued",
                progress as f32,
                None,
                None,
                None,
            );
        }
        Ok(changed)
    })()
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "resume_processing_job", error))
}

#[tauri::command]
pub(crate) fn cancel_retranscription(
    app: tauri::AppHandle,
    manager: tauri::State<'_, RetranscriptionManager>,
    storage: tauri::State<'_, StorageManager>,
    job_id: i64,
) -> std::result::Result<bool, CommandError> {
    (|| -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        let Some((meeting_id, status)) = db.request_job_cancel(job_id)? else {
            return Ok(false);
        };
        if status == "cancelled" {
            retranscribe::emit_progress(
                &app,
                job_id,
                &meeting_id,
                "cancelled",
                0.0,
                None,
                None,
                None,
            );
        } else {
            manager.cancel(job_id);
        }
        Ok(true)
    })()
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Recording, "cancel_retranscription", error)
    })
}

#[tauri::command]
pub(crate) async fn check_database_integrity(
    storage: tauri::State<'_, StorageManager>,
) -> Result<bool, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<bool> {
        let _guard = storage.begin_recording()?;
        let paths = storage.paths()?;
        anyhow::ensure!(paths.database.is_file(), "database is unavailable");
        Database::check_file_integrity(&paths.database)
    })
    .await
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "check_database_integrity", error)
    })?
    .map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "check_database_integrity", error)
    })
}

#[tauri::command]
pub(crate) async fn get_storage_usage(
    storage: tauri::State<'_, StorageManager>,
) -> Result<Vec<crate::storage_settings::StorageUsageDto>, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || storage.usage())
        .await
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_storage_usage", error))?
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "get_storage_usage", error))
}

#[tauri::command]
pub(crate) async fn repair_recordings(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
) -> Result<usize, CommandError> {
    let storage = storage.inner().clone();
    let count = tauri::async_runtime::spawn_blocking(move || storage.repair_recordings())
        .await
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "repair_recordings", error))?
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "repair_recordings", error)
        })?;
    let _ = app.emit("recordings-recovered", ());
    Ok(count)
}

#[tauri::command]
pub(crate) async fn archive_database_files(
    storage: tauri::State<'_, StorageManager>,
) -> Result<String, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || storage.archive_database_files())
        .await
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "archive_database_files", error)
        })?
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "archive_database_files", error)
        })
}

#[tauri::command]
pub(crate) async fn activate_recovery(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
) -> Result<crate::storage_settings::RecoveryActivation, CommandError> {
    let storage = storage.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || storage.activate_recovery())
        .await
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "activate_recovery", error))?
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "activate_recovery", error)
        })?;
    let _ = app.emit("recordings-recovered", ());
    Ok(result)
}

#[tauri::command]
pub(crate) async fn rebuild_meeting_records(
    storage: tauri::State<'_, StorageManager>,
) -> Result<crate::snapshots::RebuildReport, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || storage.rebuild_from_records())
        .await
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "rebuild_meeting_records", error)
        })?
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "rebuild_meeting_records", error)
        })
}

#[tauri::command]
pub(crate) fn get_storage_settings(
    storage: tauri::State<'_, StorageManager>,
) -> std::result::Result<StorageSettingsDto, CommandError> {
    storage.settings_dto().map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_storage_settings", error)
    })
}

#[tauri::command]
pub(crate) fn save_storage_settings(
    storage: tauri::State<'_, StorageManager>,
    settings: StorageSettingsDto,
) -> std::result::Result<StorageSettingsDto, CommandError> {
    storage.update_overrides(settings).map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "save_storage_settings", error)
    })
}

#[tauri::command]
pub(crate) async fn check_storage_location(
    path: String,
) -> std::result::Result<StorageLocationValidationDto, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        validate_storage_location(std::path::Path::new(&path))
    })
    .await
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "check_storage_location", error))?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "check_storage_location", error))
}

#[tauri::command]
pub(crate) fn get_storage_migration_state(
    storage: tauri::State<'_, StorageManager>,
) -> std::result::Result<Option<StorageMigrationStateDto>, CommandError> {
    storage.migration_state().map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_storage_migration_state", error)
    })
}

#[tauri::command]
pub(crate) async fn migrate_storage(
    app: tauri::AppHandle,
    storage: tauri::State<'_, StorageManager>,
    destination: String,
    mode: StorageMigrationMode,
) -> std::result::Result<StorageSettingsDto, CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        storage.migrate_data_root(std::path::Path::new(&destination), mode, |progress| {
            if let Err(error) =
                app.emit::<StorageMigrationProgressDto>("storage-migration-progress", progress)
            {
                tracing::warn!(error = ?error, "failed to emit storage migration progress");
            }
            Ok(())
        })
    })
    .await
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "migrate_storage", error))?
    .map_err(|error| CommandError::from_error(ErrorCode::Storage, "migrate_storage", error))
}

#[tauri::command]
pub(crate) async fn confirm_storage_move_cleanup(
    storage: tauri::State<'_, StorageManager>,
) -> std::result::Result<(), CommandError> {
    let storage = storage.inner().clone();
    tauri::async_runtime::spawn_blocking(move || storage.confirm_move_cleanup())
        .await
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "confirm_storage_move_cleanup", error)
        })?
        .map_err(|error| {
            CommandError::from_error(ErrorCode::Storage, "confirm_storage_move_cleanup", error)
        })
}

// --------------------------------------------------
// STOP RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn stop_recording(
    app: tauri::AppHandle,
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, CommandError> {
    let running = state.is_running.load(Ordering::SeqCst);
    if !running {
        return Ok(recording_state_message(false, "stop").to_string());
    }

    state.is_running.store(false, Ordering::SeqCst);
    state.is_paused.store(false, Ordering::SeqCst);
    refresh_recording_title(&app, state.inner());

    Ok(recording_state_message(true, "stop").to_string())
}

// --------------------------------------------------
// PAUSE RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn pause_recording(
    app: tauri::AppHandle,
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, CommandError> {
    let running = state.is_running.load(Ordering::SeqCst);
    if running {
        state.is_paused.store(true, Ordering::SeqCst);
        refresh_recording_title(&app, state.inner());
    }
    Ok(recording_state_message(running, "pause").to_string())
}

// --------------------------------------------------
// RESUME RECORDING
// --------------------------------------------------

#[tauri::command]
pub(crate) fn resume_recording(
    app: tauri::AppHandle,
    state: tauri::State<'_, RecorderState>,
) -> std::result::Result<String, CommandError> {
    let running = state.is_running.load(Ordering::SeqCst);
    if running {
        state.is_paused.store(false, Ordering::SeqCst);
        refresh_recording_title(&app, state.inner());
    }
    Ok(recording_state_message(running, "resume").to_string())
}

// --------------------------------------------------
