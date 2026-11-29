mod commands;
mod models;
mod pipeline;
mod state;

use commands::{
    get_audio_devices, pause_recording, resume_recording, start_recording, stop_recording,
};
use state::RecorderState;
// TAURI APPLICATION ENTRY POINT
// --------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(RecorderState::new())
        .invoke_handler(tauri::generate_handler![
            get_audio_devices,
            start_recording,
            stop_recording,
            pause_recording,
            resume_recording
        ])
        .run(tauri::generate_context!())
        .expect("error while running Tauri application");
}
