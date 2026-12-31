use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct RecorderState {
    pub is_running: Arc<AtomicBool>,
    pub is_paused: Arc<AtomicBool>,
    pub current_meeting_id: Arc<Mutex<Option<String>>>,
    pub captured_ms: Arc<AtomicU64>,
}

impl RecorderState {
    pub(crate) fn new() -> Self {
        Self {
            is_running: Arc::new(AtomicBool::new(false)),
            is_paused: Arc::new(AtomicBool::new(false)),
            current_meeting_id: Arc::new(Mutex::new(None)),
            captured_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(crate) fn try_start(&self, meeting_id: String) -> bool {
        let Ok(mut current) = self.current_meeting_id.lock() else {
            return false;
        };
        // Stop clears `is_running` before the previous pipeline finishes.
        if current.is_some() {
            return false;
        }
        if self
            .is_running
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_err()
        {
            return false;
        }

        self.is_paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.captured_ms
            .store(0, std::sync::atomic::Ordering::SeqCst);
        *current = Some(meeting_id);
        true
    }

    // Also true while a stopped recording is still being finalized.
    pub(crate) fn is_active(&self) -> bool {
        self.current_meeting_id
            .lock()
            .map(|current| current.is_some())
            .unwrap_or(false)
    }

    pub(crate) fn stop_for_lifecycle(&self) -> Option<String> {
        let Ok(mut current) = self.current_meeting_id.lock() else {
            return None;
        };
        let meeting_id = current.take()?;
        self.is_running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.is_paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
        Some(meeting_id)
    }

    pub(crate) fn finish(&self, meeting_id: &str) {
        let Ok(mut current) = self.current_meeting_id.lock() else {
            return;
        };
        if current.as_deref() != Some(meeting_id) {
            return;
        }
        self.is_running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.is_paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::RecorderState;

    #[test]
    fn duplicate_starts_are_rejected_until_finished() {
        let state = RecorderState::new();
        assert!(state.try_start("one".into()));
        assert!(!state.try_start("two".into()));
        state.finish("one");
        assert!(state.try_start("two".into()));
    }

    #[test]
    fn new_recording_waits_until_previous_pipeline_finishes() {
        let state = RecorderState::new();
        assert!(state.try_start("one".into()));
        state
            .is_running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(!state.try_start("two".into()));
        state.finish("one");
        assert!(state.try_start("two".into()));
    }

    #[test]
    fn lifecycle_stop_returns_active_meeting_and_is_idempotent() {
        let state = RecorderState::new();
        assert!(state.try_start("one".into()));
        assert_eq!(state.stop_for_lifecycle().as_deref(), Some("one"));
        assert_eq!(state.stop_for_lifecycle(), None);
        assert!(!state.is_running.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn is_active_covers_running_and_finalizing_recordings() {
        let state = RecorderState::new();
        assert!(!state.is_active());
        assert!(state.try_start("one".into()));
        assert!(state.is_active());
        state
            .is_running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(state.is_active());
        state.finish("one");
        assert!(!state.is_active());
    }

    #[test]
    fn finish_is_idempotent_and_does_not_clear_new_recording() {
        let state = RecorderState::new();
        assert!(state.try_start("one".into()));
        state.finish("one");
        state.finish("one");
        assert!(state.try_start("two".into()));
        state.finish("one");
        assert!(state.is_running.load(std::sync::atomic::Ordering::SeqCst));
        state.finish("two");
    }
}
