mod audio;
mod commands;
mod errors;
mod meetings;
mod models;
mod pipeline;
mod state;
mod storage;
mod transcription;

use commands::{
    get_audio_devices, pause_recording, resume_recording, start_recording, stop_recording,
};
use state::RecorderState;
use tauri::{Manager, RunEvent};
// TAURI APPLICATION ENTRY POINT
// --------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt().with_target(true).try_init();

    let result = tauri::Builder::default()
        .manage(RecorderState::new())
        .invoke_handler(tauri::generate_handler![
            get_audio_devices,
            start_recording,
            stop_recording,
            pause_recording,
            resume_recording
        ])
        .build(tauri::generate_context!())
        .map_err(|error| {
            tracing::error!(error = %error, "failed to build Tauri application");
            error
        })
        .map(|app| {
            if let Ok(data_dir) = app.path().app_data_dir() {
                if let Ok(database) = storage::Database::open(&data_dir) {
                    if let Err(error) = database.recover_interrupted() {
                        tracing::warn!(error = %error, "failed to recover interrupted recordings");
                    }
                }
            }
            app.run(|app_handle, event| {
                if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                    let state = app_handle.state::<RecorderState>();
                    if let Some(meeting_id) = state.stop_for_lifecycle() {
                        if let Ok(data_dir) = app_handle.path().app_data_dir() {
                            meetings::update_status(&data_dir, &meeting_id, "failed", None);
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
