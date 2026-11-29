use crate::models::MeetingMetadata;
use crate::storage::{Database, meeting_recording_paths};
use anyhow::Result;
use std::path::Path;

pub(crate) fn initialize(
    data_dir: &Path,
    meeting_id: &str,
    mic_device: &str,
    sys_device: &str,
) -> Result<()> {
    let recordings_dir = meeting_recording_paths(data_dir, meeting_id)?.directory;
    std::fs::create_dir_all(&recordings_dir)?;

    let metadata = MeetingMetadata {
        meeting_id: meeting_id.to_string(),
        title: "Untitled Meeting".to_string(),
        start_time_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as u64,
        duration_ms: 0,
        mic_device: mic_device.to_string(),
        sys_device: sys_device.to_string(),
        status: "recording".to_string(),
    };

    std::fs::write(
        recordings_dir.join("recording_metadata.json"),
        serde_json::to_string_pretty(&metadata)?,
    )?;
    Database::open(data_dir)?.upsert_meeting(&metadata)?;
    Ok(())
}

fn data_dir_db(data_dir: &Path) -> anyhow::Result<Database> {
    Database::open(data_dir)
}

pub(crate) fn heartbeat(data_dir: &Path, meeting_id: &str) {
    let timestamp_ms = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(_) => return,
    };
    if let Ok(db) = data_dir_db(data_dir) {
        let _ = db.heartbeat(meeting_id, timestamp_ms);
    }
}

pub(crate) fn update_status(
    data_dir: &Path,
    meeting_id: &str,
    status: &str,
    duration_ms: Option<u64>,
) {
    let Ok(metadata_path) = meeting_recording_paths(data_dir, meeting_id)
        .map(|paths| paths.directory.join("recording_metadata.json"))
    else {
        tracing::warn!("refusing to update metadata for an invalid meeting identifier");
        return;
    };

    let Ok(contents) = std::fs::read_to_string(&metadata_path) else {
        return;
    };

    let Ok(metadata) = serde_json::from_str::<MeetingMetadata>(&contents) else {
        return;
    };

    let metadata = with_status(metadata, status, duration_ms);
    if let Ok(db) = data_dir_db(data_dir) {
        let _ = db.upsert_meeting(&metadata);
    }

    if let Ok(json) = serde_json::to_string_pretty(&metadata) {
        let _ = std::fs::write(metadata_path, json);
    }
}

fn with_status(
    mut metadata: MeetingMetadata,
    status: &str,
    duration_ms: Option<u64>,
) -> MeetingMetadata {
    metadata.status = status.to_string();

    if let Some(duration) = duration_ms {
        metadata.duration_ms = duration;
    }

    metadata
}

#[cfg(test)]
mod tests {
    #[test]
    fn status_transition_updates_status_and_duration() {
        let metadata = super::MeetingMetadata {
            meeting_id: "meeting".to_string(),
            title: "Untitled Meeting".to_string(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "mic".to_string(),
            sys_device: "sys".to_string(),
            status: "recording".to_string(),
        };

        let updated = super::with_status(metadata, "completed", Some(42));

        assert_eq!(updated.status, "completed");
        assert_eq!(updated.duration_ms, 42);
    }

    #[test]
    fn status_transition_preserves_duration_when_omitted() {
        let metadata = super::MeetingMetadata {
            meeting_id: "meeting".into(),
            title: "Untitled Meeting".into(),
            start_time_ms: 1,
            duration_ms: 42,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "recording".into(),
        };
        let updated = super::with_status(metadata, "failed", None);
        assert_eq!(updated.status, "failed");
        assert_eq!(updated.duration_ms, 42);
    }
}
