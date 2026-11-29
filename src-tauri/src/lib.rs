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
        .run(tauri::generate_context!());

    if let Err(error) = result {
        tracing::error!(error = %error, "error while running Tauri application");
        std::process::exit(1);
    }
}
