#[cfg(test)]
mod acceptance;
mod audio;

/// Run the local CPU benchmark and return its JSON report.
pub fn benchmark_final_cpu(manifest: &std::path::Path) -> anyhow::Result<String> {
    transcription::run_benchmark(manifest)
}
mod cleanup;
mod commands;
mod diagnostics;
mod errors;
mod hotkeys;
mod library_backup;
mod logging;
mod meetings;
mod model_download;
mod models;
mod models_catalog;
mod pipeline;
mod search;
mod snapshots;
mod state;
mod storage;
mod storage_settings;
mod transcription;
mod tray;
mod window_state;

use commands::{
    add_meeting_marker, add_meeting_tag, add_recording_marker, cancel_retranscription,
    check_storage_location, confirm_storage_move_cleanup, delete_meeting_marker, delete_model,
    edit_transcript_segment, get_audio_devices, get_automatic_transcription,
    get_default_final_model, get_default_live_model, get_disk_guard, get_meeting_notes,
    get_meeting_transcript, get_storage_migration_state, get_storage_settings, import_model,
    list_meeting_files, list_meeting_markers, list_meeting_tags, list_meetings, list_models,
    meeting_jobs, merge_transcript_speakers, migrate_storage, open_meeting_folder, pause_recording,
    reassign_segment_speaker, rebuild_search_index, recording_playback_path, remove_meeting_tag,
    rename_meeting, rename_meeting_marker, rename_transcript_speaker, resume_recording,
    retry_retranscription, save_meeting_notes, save_storage_settings, search_meeting_content,
    set_active_transcript_version, set_automatic_transcription, set_default_final_model,
    set_default_live_model, set_disk_guard, start_recording, start_retranscription, stop_recording,
};
use state::RecorderState;
use storage_settings::StorageManager;
use tauri::{Emitter, Manager, RunEvent};
use transcription::retranscribe::RetranscriptionManager;

/// Meeting IDs of interrupted recordings found by recovery, kept so a UI that mounts late can still show the notice.
#[derive(Default)]
struct PendingRecoveryNotice(std::sync::Mutex<Vec<String>>);

#[tauri::command]
fn take_recovery_notice(pending: tauri::State<'_, PendingRecoveryNotice>) -> Vec<String> {
    std::mem::take(
        &mut *pending
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

fn current_time_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Entry point for the isolated inference process launched by this application.
pub fn run_transcription_worker_if_requested() -> bool {
    transcription::retranscribe::worker_entry_if_requested()
}

// TAURI APPLICATION ENTRY POINT
// --------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(model_download::Downloads::default())
        .manage(RecorderState::new())
        .manage(RetranscriptionManager::new())
        .setup(|app| {
            logging::init(app.path().app_log_dir().ok().as_deref());
            if let Err(error) = tray::install(app.handle()) {
                tracing::warn!(%error, "unable to install tray controls");
            }
            window_state::restore(app.handle());
            window_state::track(app.handle());
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            let config_dir =
                storage_settings::config_directory_outside_data_root(&config_dir, &data_dir)?;
            let storage = StorageManager::open(&config_dir, &data_dir)?;
            let paths = storage.paths()?;
            app.manage(storage);
            app.manage(hotkeys::start(app.handle().clone()));

            let startup_storage = app.state::<StorageManager>();
            let startup_guard = startup_storage.begin_recording();
            if paths.data_root.is_dir() && startup_guard.is_ok() {
                match storage::Database::open(&paths.data_root) {
                    Ok(database) => {
                        if let Err(error) = transcription::retranscribe::recover_abandoned(&paths.data_root, &database) {
                            tracing::warn!(%error, "failed to recover abandoned jobs");
                        }
                    }
                    Err(error) => {
                        tracing::error!(error = %error, "failed to open configured storage");
                    }
                }
            } else {
                tracing::warn!(path = %paths.data_root.display(), "configured data directory is unavailable or busy");
            }
            drop(startup_guard);
            cleanup::spawn_retention(app.handle().clone());
            transcription::retranscribe::spawn_scheduler(app.handle().clone(), app.state::<RetranscriptionManager>().inner().clone());

            let snapshot_handle = app.handle().clone();
            std::thread::spawn(move || loop {
                let result = (|| -> anyhow::Result<()> {
                    let storage = snapshot_handle.state::<StorageManager>();
                    if storage.has_active_recordings() { return Ok(()); }
                    let _guard = storage.begin_recording()?;
                    let paths = storage.paths()?;
                    let database = storage::Database::open(&paths.data_root)?;
                    snapshots::publish_pending(&database, &paths)?;
                    Ok(())
                })();
                if let Err(error) = result { tracing::warn!(%error, "meeting snapshot publication deferred"); }
                std::thread::sleep(std::time::Duration::from_secs(5));
            });

            // Recheck legacy heartbeats and recordings whose capture thread was
            // still flushing during startup. Never hold up the UI or a migration.
            app.manage(PendingRecoveryNotice::default());
            let handle = app.handle().clone();
            std::thread::spawn(move || loop {
                let result = (|| -> anyhow::Result<Vec<String>> {
                    let storage = handle.state::<StorageManager>();
                    let _guard = storage.begin_recording()?;
                    let paths = storage.paths()?;
                    let database = storage::Database::open(&paths.data_root)?;
                    let count = meetings::recover_abandoned(&paths, &database, current_time_ms())?;
                    let repaired = meetings::recover_recording_audio(&paths, &database)?;
                    if count + repaired == 0 {
                        return Ok(Vec::new());
                    }
                    Ok(database.interrupted_meeting_ids()?)
                })();
                match result {
                    Ok(meeting_ids) if !meeting_ids.is_empty() => {
                        *handle
                            .state::<PendingRecoveryNotice>()
                            .0
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = meeting_ids.clone();
                        let _ = handle.emit("recordings-recovered", meeting_ids);
                    }
                    Err(error) => tracing::debug!(%error, "recording recovery check deferred"),
                    _ => {}
                }
                std::thread::sleep(std::time::Duration::from_secs(31));
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_audio_devices,
            take_recovery_notice,
            hotkeys::get_recording_hotkeys,
            hotkeys::set_recording_hotkeys,
            get_default_final_model,
            set_default_final_model,
            get_default_live_model,
            set_default_live_model,
            commands::get_default_vad_model,
            commands::set_default_vad_model,
            commands::get_live_preview_enabled,
            commands::set_live_preview_enabled,
            commands::get_default_diarization_model,
            commands::set_default_diarization_model,
            commands::get_auto_diarize,
            commands::set_auto_diarize,
            commands::get_close_to_tray,
            commands::set_close_to_tray,
            commands::start_diarization,
            commands::get_meeting_diarization,
            commands::set_meeting_diarization,
            commands::get_transcription_settings,
            commands::set_transcription_settings,
            get_automatic_transcription,
            set_automatic_transcription,
            commands::get_idle_plugged_scheduling,
            commands::set_idle_plugged_scheduling,
            get_disk_guard,
            set_disk_guard,
            start_recording,
            add_recording_marker,
            commands::update_active_recording,
            list_meeting_markers,
            add_meeting_marker,
            rename_meeting_marker,
            delete_meeting_marker,
            list_meeting_files,
            open_meeting_folder,
            stop_recording,
            pause_recording,
            resume_recording,
            get_storage_settings,
            diagnostics::get_app_diagnostics,
            diagnostics::open_app_folder,
            commands::check_database_integrity,
            commands::get_storage_usage,
            commands::rebuild_meeting_records,
            commands::activate_recovery,
            commands::repair_recordings,
            commands::archive_database_files,
            list_meetings,
            commands::organize_meetings,
            commands::list_trash,
            cleanup::permanently_delete_meeting,
            cleanup::get_trash_retention,
            cleanup::set_trash_retention,
            cleanup::get_audio_retention_days,
            cleanup::set_audio_retention_days,
            cleanup::preview_audio_retention,
            library_backup::export_library_backup,
            library_backup::import_library_backup,
            cleanup::delete_meeting_audio,
            cleanup::get_meeting_storage_usage,
            cleanup::check_recording_playback_files,
            meeting_jobs,
            commands::processing_queue,
            commands::automatic_model_blocked_count,
            edit_transcript_segment,
            commands::revert_transcript,
            commands::edit_transcript_batch,
            commands::split_transcript_segment,
            commands::save_edit_version,
            commands::delete_previous_transcript_version,
            commands::save_transcript_exports,
            rename_transcript_speaker,
            merge_transcript_speakers,
            reassign_segment_speaker,
            commands::save_speaker_profile,
            commands::reassign_speaker_range,
            recording_playback_path,
            audio::export::export_meeting_audio,
            audio::export::mixed_playback_path,
            audio::waveform::recording_waveforms,
            list_meeting_tags,
            commands::list_library_catalog,
            commands::list_meeting_participants,
            commands::get_recording_details,
            commands::update_meeting_participant,
            commands::update_library_catalog,
            add_meeting_tag,
            remove_meeting_tag,
            search_meeting_content,
            rebuild_search_index,
            get_meeting_notes,
            save_meeting_notes,
            rename_meeting,
            list_models,
            delete_model,            import_model,
            model_download::downloadable_models,
            model_download::download_model,
            model_download::pause_model_download,
            get_meeting_transcript,
            set_active_transcript_version,
            start_retranscription,
            commands::start_library_retranscription,
            retry_retranscription,
            commands::pause_processing_job,
            commands::resume_processing_job,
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
                    window_state::save(app_handle);
                    let storage = app_handle.state::<StorageManager>();
                    if let Ok(_guard) = storage.begin_recording() && let Ok(paths) = storage.paths() {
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
                            meetings::update_status(&paths, &meeting_id, "interrupted", None);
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
