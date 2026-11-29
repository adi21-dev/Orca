mod audio;
mod commands;
mod meetings;
mod models;
mod pipeline;
mod state;
mod transcription;

use commands::{
    get_audio_devices, pause_recording, resume_recording, start_recording, stop_recording,
};
use state::RecorderState;
// TAURI APPLICATION ENTRY POINT
// --------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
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
        eprintln!("error while running Tauri application: {error}");
        std::process::exit(1);
    }
}
