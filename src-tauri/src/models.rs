use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Serialize)]
pub(crate) struct TranscriptEvent {
    pub time_ms: u64,
    pub source: String,
    pub speaker: String,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct MeetingMetadata {
    pub meeting_id: String,
    pub title: String,
    pub start_time_ms: u64,
    pub duration_ms: u64,
    pub mic_device: String,
    pub sys_device: String,
    pub status: String,
}

pub(crate) enum AudioMessage {
    Chunk {
        source: &'static str,
        speaker: &'static str,
        time_ms: u64,
        samples: Vec<f32>,
    },
    Stop,
}

pub(crate) struct StreamState {
    pub accum: Vec<f32>,
    pub transcribe_buf: Vec<f32>,
    pub time_ms: u64,
    pub source_name: &'static str,
    pub speaker_name: &'static str,
}
