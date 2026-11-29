use crate::models::MeetingMetadata;
use anyhow::{Context, Result};
use directories::ProjectDirs;

pub(crate) fn initialize(meeting_id: &str, mic_device: &str, sys_device: &str) -> Result<()> {
    let proj_dirs = ProjectDirs::from("com", "orca", "LocalMeetingRecorder")
        .context("Failed to get application directories")?;
    let recordings_dir = proj_dirs.data_dir().join("recordings").join(meeting_id);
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
    Ok(())
}

pub(crate) fn update_status(meeting_id: &str, status: &str, duration_ms: Option<u64>) {
    let Some(proj_dirs) = ProjectDirs::from("com", "orca", "LocalMeetingRecorder") else {
        return;
    };

    let metadata_path = proj_dirs
        .data_dir()
        .join("recordings")
        .join(meeting_id)
        .join("recording_metadata.json");

    let Ok(contents) = std::fs::read_to_string(&metadata_path) else {
        return;
    };

    let Ok(metadata) = serde_json::from_str::<MeetingMetadata>(&contents) else {
        return;
    };

    let metadata = with_status(metadata, status, duration_ms);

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
}
