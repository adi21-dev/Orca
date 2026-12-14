use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/AudioDevice.ts")]
pub(crate) struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/TranscriptEvent.ts")]
pub(crate) struct TranscriptEvent {
    #[ts(type = "number")]
    pub time_ms: u64,
    pub source: String,
    pub speaker: String,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::TranscriptEvent;

    #[test]
    fn serializes_transcript_event_with_stable_fields() {
        let event = TranscriptEvent {
            time_ms: 1250,
            source: "microphone".into(),
            speaker: "You".into(),
            text: "hello".into(),
        };
        let json = match serde_json::to_value(event) {
            Ok(json) => json,
            Err(error) => panic!("transcript event should serialize: {error}"),
        };
        assert_eq!(json["time_ms"], 1250);
        assert_eq!(json["source"], "microphone");
        assert_eq!(json["speaker"], "You");
        assert_eq!(json["text"], "hello");
    }
}

#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/MeetingSummaryDto.ts")]
pub(crate) struct MeetingSummaryDto {
    pub meeting_id: String,
    pub title: String,
    #[ts(type = "number")]
    pub start_time_ms: u64,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub status: String,
    pub microphone_recording: Option<String>,
    pub system_recording: Option<String>,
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
