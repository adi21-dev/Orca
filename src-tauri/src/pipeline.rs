use anyhow::Result;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(crate) fn run_pipeline(
    app: tauri::AppHandle,
    meeting_id: String,
    mic_id: String,
    sys_id: String,
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) -> Result<()> {
    crate::audio::run_pipeline(app, meeting_id, mic_id, sys_id, running, paused)
}
