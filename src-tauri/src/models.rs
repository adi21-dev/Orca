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
    #[ts(type = "number")]
    pub end_ms: u64,
    pub source: String,
    pub speaker: String,
    pub text: String,
}

/// Unconfirmed text for an utterance still in progress. Never persisted.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/TranscriptPartialEvent.ts")]
pub(crate) struct TranscriptPartialEvent {
    #[ts(type = "number")]
    pub start_ms: u64,
    pub source: String,
    pub committed: String,
    pub tentative: String,
}

#[cfg(test)]
mod tests {
    use super::TranscriptEvent;

    #[test]
    fn serializes_transcript_event_with_stable_fields() {
        let event = TranscriptEvent {
            time_ms: 1250,
            end_ms: 3400,
            source: "microphone".into(),
            speaker: "You".into(),
            text: "hello".into(),
        };
        let json = match serde_json::to_value(event) {
            Ok(json) => json,
            Err(error) => panic!("transcript event should serialize: {error}"),
        };
        assert_eq!(json["time_ms"], 1250);
        assert_eq!(json["end_ms"], 3400);
        assert_eq!(json["source"], "microphone");
        assert_eq!(json["speaker"], "You");
        assert_eq!(json["text"], "hello");
    }
}

#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/MeetingSummaryDto.ts")]
pub(crate) struct MeetingSummaryDto {
    pub project: Option<String>,
    pub starred: bool,
    pub language: Option<String>,
    pub has_notes: bool,
    pub speakers: Vec<String>,
    pub meeting_id: String,
    pub title: String,
    #[ts(type = "number")]
    pub start_time_ms: u64,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub status: String,
    pub microphone_recording: Option<String>,
    pub system_recording: Option<String>,
    pub audio_codec: Option<String>,
    #[ts(type = "number")]
    pub total_size_bytes: u64,
    #[ts(type = "number | null")]
    pub active_version_id: Option<i64>,
    #[ts(type = "number")]
    pub version_count: u64,
    #[ts(type = "number")]
    pub word_count: u64,
    /// Approximation: latest of end time, start+duration, or newest transcript version.
    #[ts(type = "number")]
    pub last_modified_ms: u64,
    /// "none" | "draft" (live segments only) | "ready" (an active transcript version exists).
    pub transcript_state: String,
    #[ts(type = "number | null")]
    pub job_id: Option<i64>,
    pub job_type: Option<String>,
    pub job_status: Option<String>,
    pub job_progress: f64,
    pub job_error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/SearchHitDto.ts")]
pub(crate) struct SearchHitDto {
    pub meeting_id: String,
    pub kind: String,
    pub snippet: String,
    #[ts(type = "number | null")]
    pub start_ms: Option<i64>,
    pub source: Option<String>,
    pub speaker: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/ModelInfoDto.ts")]
pub(crate) struct ModelInfoDto {
    pub id: String,
    pub name: String,
    pub file_name: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub roles: Vec<String>,
    pub max_speakers: Option<u32>,
    // False when roles come from the filename because the model could not be loaded.
    pub capabilities_verified: bool,
    pub languages: Vec<String>,
    pub supports_streaming: bool,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/TranscriptVersionDto.ts")]
pub(crate) struct TranscriptVersionDto {
    #[ts(type = "number")]
    pub id: i64,
    pub meeting_id: String,
    #[ts(type = "number")]
    pub created_at_ms: u64,
    pub kind: String,
    pub reason: String,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub diarization_model_id: Option<String>,
    pub requested_speakers: Option<u32>,
    pub detected_speakers: Option<u32>,
    #[ts(type = "number")]
    pub segment_count: u64,
}

#[derive(Serialize)]
pub(crate) struct RecordingDetails {
    pub microphone_device: String,
    pub system_device: String,
    pub ended_at_ms: Option<i64>,
    pub active_duration_ms: i64,
    pub app_version: String,
    pub sources: Vec<RecordingSourceDetails>,
    pub capture_events: Vec<CaptureEventDetails>,
}

#[derive(Serialize)]
pub(crate) struct CaptureEventDetails {
    pub time_ms: i64,
    pub kind: String,
    pub detail: String,
}

#[derive(Serialize)]
pub(crate) struct RecordingSourceDetails {
    pub name: String,
    pub device: String,
    pub codec: String,
    pub size_bytes: i64,
    pub status: String,
    pub sample_rate: i64,
    pub channels: i64,
    pub original_size_bytes: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct RecordingFileEntry {
    pub name: String,
    pub size_bytes: u64,
}

pub(crate) type ParticipantSpeaker = (i64, String, String);
pub(crate) type MeetingParticipant = (String, Option<ParticipantSpeaker>);

#[derive(Deserialize)]
pub(crate) struct LibraryCatalogChange {
    pub kind: String,
    pub action: String,
    pub id: Option<i64>,
    pub target: Option<i64>,
    pub name: String,
    pub color: String,
}

#[derive(Deserialize)]
pub(crate) struct SegmentSplit {
    pub at_ms: i64,
    pub text_offset: usize,
    pub original_offset: Option<usize>,
    pub expected_text: String,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/TranscriptSegmentDto.ts")]
pub(crate) struct TranscriptSegmentDto {
    #[ts(type = "number")]
    pub id: i64,
    pub source: String,
    pub speaker: String,
    #[ts(type = "number")]
    pub start_ms: u64,
    #[ts(type = "number")]
    pub end_ms: u64,
    pub text: String,
    pub is_edited: bool,
    pub original_text: Option<String>,
    pub words_json: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/TranscriptDetailDto.ts")]
pub(crate) struct TranscriptDetailDto {
    #[ts(optional)]
    pub speaker_profiles: Option<Vec<(String, String, String, String)>>,
    pub meeting_id: String,
    #[ts(type = "number | null")]
    pub active_version_id: Option<i64>,
    pub selected_version: Option<TranscriptVersionDto>,
    pub versions: Vec<TranscriptVersionDto>,
    pub segments: Vec<TranscriptSegmentDto>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/RetranscribeRequestDto.ts")]
pub(crate) struct RetranscribeRequestDto {
    pub meeting_id: String,
    pub asr_model_id: String,
    pub diarization_model_id: Option<String>,
    #[ts(optional)]
    pub vad_model_id: Option<String>,
    pub num_speakers: Option<u32>,
    /// Overrides the meeting and global language for this run. `None` keeps the existing choice.
    #[serde(default)]
    #[ts(optional)]
    pub language: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/DiarizeRequestDto.ts")]
pub(crate) struct DiarizeRequestDto {
    pub meeting_id: String,
    pub diarization_model_id: String,
    pub num_speakers: Option<u32>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(
    export,
    export_to = "../../src/api/bindings/TranscriptionSettingsDto.ts"
)]
pub(crate) struct TranscriptionSettingsDto {
    #[serde(default)]
    #[ts(type = "'fast' | 'balanced' | 'accurate'")]
    pub preset: crate::transcription::options::Preset,
    pub punctuation: bool,
    pub language: Option<String>,
    pub vocabulary: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(
    export,
    export_to = "../../src/api/bindings/RetranscriptionProgressDto.ts"
)]
pub(crate) struct RetranscriptionProgressDto {
    #[ts(type = "number")]
    pub job_id: i64,
    pub meeting_id: String,
    pub phase: String,
    pub progress: f32,
    #[ts(type = "number | null")]
    pub version_id: Option<i64>,
    pub warning: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct NewSegment {
    pub source: String,
    pub speaker_label: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub words_json: Option<String>,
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
    pub level_peak: f32,
}
