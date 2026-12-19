mod audio;
mod commands;
mod errors;
mod meetings;
mod models;
mod models_catalog;
mod pipeline;
mod state;
mod storage;
mod storage_settings;
mod transcription;

use commands::{
    reassign_segment_speaker, rename_transcript_speaker, edit_transcript_segment, recording_playback_path, list_meeting_tags, add_meeting_tag, remove_meeting_tag, search_meeting_content, cancel_retranscription, check_storage_location, confirm_storage_move_cleanup, get_meeting_notes, save_meeting_notes,
    get_audio_devices, get_meeting_transcript, get_storage_migration_state, get_storage_settings,
    retry_retranscription, meeting_jobs, import_model, list_meetings, list_models, migrate_storage, pause_recording, rename_meeting, resume_recording,
    save_storage_settings, set_active_transcript_version, start_recording, start_retranscription,
    stop_recording,
};
use state::RecorderState;
use storage_settings::StorageManager;
use tauri::{Manager, RunEvent};
use transcription::retranscribe::RetranscriptionManager;
// TAURI APPLICATION ENTRY POINT
// --------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt().with_target(true).try_init();

    let result = tauri::Builder::default()
        .manage(RecorderState::new())
        .manage(RetranscriptionManager::new())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            let config_dir =
                storage_settings::config_directory_outside_data_root(&config_dir, &data_dir)?;
            let storage = StorageManager::open(&config_dir, &data_dir)?;
            let paths = storage.paths()?;
            app.manage(storage);

            if paths.data_root.is_dir() {
                match storage::Database::open(&paths.data_root) {
                    Ok(database) => {
                        if let Err(error) = transcription::retranscribe::recover_abandoned(&paths.data_root, &database) {
                            tracing::warn!(%error, "failed to recover abandoned jobs");
                        }
                        if let Err(error) = database.recover_interrupted() {
                            tracing::warn!(error = %error, "failed to mark interrupted recordings");
                        }
                        if let Err(error) = meetings::recover_recording_audio(&paths, &database) {
                            tracing::warn!(error = %error, "failed to recover interrupted audio");
                        }
                    }
                    Err(error) => {
                        tracing::error!(error = %error, "failed to open configured storage");
                    }
                }
            } else {
                tracing::warn!(path = %paths.data_root.display(), "configured data directory is unavailable");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_audio_devices,
            start_recording,
            stop_recording,
            pause_recording,
            resume_recording,
            get_storage_settings,
            list_meetings,
            meeting_jobs,
            edit_transcript_segment,
            rename_transcript_speaker,
            reassign_segment_speaker,
            recording_playback_path,
            list_meeting_tags,
            add_meeting_tag,
            remove_meeting_tag,
            search_meeting_content,
            get_meeting_notes,
            save_meeting_notes,
            rename_meeting,
            list_models,
            import_model,
            get_meeting_transcript,
            set_active_transcript_version,
            start_retranscription,
            retry_retranscription,
            cancel_retranscription,
            save_storage_settings,
            check_storage_location,
            get_storage_migration_state,
            migrate_storage,
            confirm_storage_move_cleanup
        ])
        .build(tauri::generate_context!())
        .map_err(|error| {
            tracing::error!(error = %error, "failed to build Tauri application");
            error
        })
        .map(|app| {
            app.run(|app_handle, event| {
                if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                    if let Ok(paths) = app_handle.state::<StorageManager>().paths() {
                        match storage::Database::open(&paths.data_root) {
                            Ok(database) => {
                                if let Err(error) = app_handle.state::<RetranscriptionManager>().interrupt_all(&database) {
                                    tracing::warn!(%error, "failed to interrupt processing jobs");
                                }
                            }
                            Err(error) => tracing::warn!(%error, "failed to open job database during shutdown"),
                        }
                    }
                    let state = app_handle.state::<RecorderState>();
                    if let Some(meeting_id) = state.stop_for_lifecycle() {
                        if let Ok(paths) = app_handle.state::<StorageManager>().paths() {
                            meetings::update_status(&paths, &meeting_id, "failed", None);
                        }
                        tracing::warn!(meeting_id = %meeting_id, "recording stopped during application shutdown; partial recording preserved");
                    }
                }
            });

        });

    if let Err(error) = result {
        tracing::error!(error = %error, "error while running Tauri application");
        std::process::exit(1);
    }
}
