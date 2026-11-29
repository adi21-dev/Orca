use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub(crate) struct RecorderState {
    pub is_running: Arc<AtomicBool>,
    pub is_paused: Arc<AtomicBool>,
    pub current_meeting_id: Arc<Mutex<Option<String>>>,
}

impl RecorderState {
    pub(crate) fn new() -> Self {
        Self {
            is_running: Arc::new(AtomicBool::new(false)),
            is_paused: Arc::new(AtomicBool::new(false)),
            current_meeting_id: Arc::new(Mutex::new(None)),
        }
    }
}
