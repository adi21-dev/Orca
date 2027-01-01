use crate::models::MeetingMetadata;
use crate::storage::{Database, meeting_recording_paths_at};
use crate::storage_settings::StoragePaths;
use anyhow::Result;
use fs2::FileExt;

const LEASE_NAME: &str = ".recording.lock";

pub(crate) fn acquire_recording_lease(directory: &std::path::Path) -> Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LEASE_NAME))?;
    file.try_lock_exclusive()?;
    Ok(file)
}

/// Recover abandoned recordings without disturbing capture in another process.
pub(crate) fn recover_abandoned(paths: &StoragePaths, db: &Database, now_ms: i64) -> Result<usize> {
    let mut recovered = 0;
    for (id, heartbeat) in db.recording_candidates()? {
        let recording = match meeting_recording_paths_at(&paths.recordings, &id) {
            Ok(path) => path,
            Err(error) => {
                tracing::warn!(%error, "invalid recording identifier");
                continue;
            }
        };
        let lease_path = recording.directory.join(LEASE_NAME);
        let lease = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lease_path)
        {
            Ok(file) => match file.try_lock_exclusive() {
                Ok(()) => Some(file),
                Err(error)
                    if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    continue;
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot check recording lease");
                    continue;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Older recordings have no lease and retain the heartbeat grace period.
                if heartbeat.is_some_and(|value| {
                    now_ms.saturating_sub(value) <= crate::storage::RECORDING_HEARTBEAT_TIMEOUT_MS
                }) {
                    continue;
                }
                None
            }
            Err(error) => {
                tracing::warn!(%error, "cannot open recording lease");
                continue;
            }
        };
        recovered += db.interrupt_recording(&id)?;
        drop(lease);
    }
    Ok(recovered)
}

pub(crate) fn initialize(
    paths: &StoragePaths,
    meeting_id: &str,
    mic_device: &str,
    sys_device: &str,
) -> Result<()> {
    let recording_paths = meeting_recording_paths_at(&paths.recordings, meeting_id)?;
    std::fs::create_dir_all(&recording_paths.directory)?;

    let metadata = MeetingMetadata {
        meeting_id: meeting_id.to_string(),
        title: default_meeting_title(),
        start_time_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as u64,
        duration_ms: 0,
        mic_device: mic_device.to_string(),
        sys_device: sys_device.to_string(),
        status: "recording".to_string(),
    };

    crate::snapshots::write_atomically(
        &recording_paths.directory.join("recording_metadata.json"),
        serde_json::to_string_pretty(&metadata)?.as_bytes(),
    )?;
    let database = Database::open(&paths.data_root)?;
    database.upsert_meeting(&metadata)?;
    database.add_recording_source(
        meeting_id,
        "microphone",
        mic_device,
        &recording_paths.microphone,
    )?;
    database.add_recording_source(meeting_id, "system", sys_device, &recording_paths.system)?;
    Ok(())
}

fn data_dir_db(paths: &StoragePaths) -> anyhow::Result<Database> {
    Database::open(&paths.data_root)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Formats a local date and time as "Meeting, 29 Nov 2026, 10:30".
fn format_default_title(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> String {
    let month = MONTHS
        .get(usize::from(month).wrapping_sub(1))
        .copied()
        .unwrap_or("???");
    format!("Meeting, {day} {month} {year}, {hour:02}:{minute:02}")
}

fn default_meeting_title() -> String {
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: GetLocalTime only writes the SYSTEMTIME struct we pass by mutable reference.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
    format_default_title(now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute)
}

#[cfg(test)]
mod default_title_tests {
    use super::format_default_title;

    #[test]
    fn default_title_is_dated_and_zero_pads_time() {
        assert_eq!(
            format_default_title(2026, 11, 29, 10, 5),
            "Meeting, 29 Nov 2026, 10:05"
        );
    }

    #[test]
    fn default_title_tolerates_invalid_month() {
        assert_eq!(
            format_default_title(2026, 0, 1, 9, 0),
            "Meeting, 1 ??? 2026, 09:00"
        );
    }
}

pub(crate) fn recover_recording_audio(paths: &StoragePaths, db: &Database) -> Result<usize> {
    let mut recovered_count = 0;
    let root = paths.recordings.canonicalize()?;
    for (meeting_id, source, path) in db.interrupted_sources()? {
        // Shutdown can mark a meeting interrupted while its capture thread is still
        // flushing. Do not inspect or repair its WAV until that thread releases it.
        let recording = match meeting_recording_paths_at(&paths.recordings, &meeting_id) {
            Ok(path) => path,
            Err(_) => continue,
        };
        let _lease = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(recording.directory.join(LEASE_NAME))
        {
            Ok(file) => match file.try_lock_exclusive() {
                Ok(()) => Some(file),
                Err(error)
                    if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    continue;
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot lock recording for repair");
                    continue;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                tracing::warn!(%error, "cannot open recording lease for repair");
                continue;
            }
        };
        let native = match source.as_str() {
            "microphone" => &recording.microphone_native,
            "system" => &recording.system_native,
            _ => continue,
        };
        if let (Some(base), Ok(entries), Ok(directory)) = (
            native.file_stem().and_then(|name| name.to_str()),
            std::fs::read_dir(&recording.directory),
            recording.directory.canonicalize(),
        ) {
            for entry in entries.flatten() {
                let filename = entry.file_name();
                let Some(name) = filename.to_str().and_then(|name| name.strip_suffix(".wav"))
                else {
                    continue;
                };
                let is_part = name
                    .strip_prefix(&format!("{base}-part-"))
                    .is_some_and(|part| {
                        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                    });
                if name != base && !is_part {
                    continue;
                }
                let Ok(native_path) = entry.path().canonicalize() else {
                    continue;
                };
                if !native_path.starts_with(&directory) || !native_path.starts_with(&root) {
                    continue;
                }
                if !matches!(
                    crate::audio::codec::wav_needs_recovery(&native_path),
                    Ok(true)
                ) {
                    continue;
                }
                let recovered = native_path.with_file_name(format!("{name}-recovered.wav"));
                if !recovered.exists() {
                    match crate::audio::codec::recover_interrupted_wav(&native_path, &recovered) {
                        Ok(()) => recovered_count += 1,
                        Err(error) => {
                            tracing::warn!(%error, meeting_id, source, "unable to recover native WAV")
                        }
                    }
                }
            }
        }
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if !path.starts_with(&root) || path.extension().and_then(|v| v.to_str()) != Some("wav") {
            continue;
        }
        match crate::audio::codec::wav_needs_recovery(&path) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => {
                tracing::warn!(%error, meeting_id, source, "cannot inspect WAV");
                continue;
            }
        }
        let recovered = path.with_file_name(format!("{}-recovered.wav", source));
        if !recovered.exists() {
            if let Err(error) = crate::audio::codec::recover_interrupted_wav(&path, &recovered) {
                tracing::warn!(%error, meeting_id, source, "unable to recover WAV");
                continue;
            }
        }
        if let Ok(reader) = hound::WavReader::open(&recovered) {
            if reader.duration() > 0 {
                db.finalize_recording_source(
                    &meeting_id,
                    &source,
                    &recovered,
                    "wav",
                    recovered.metadata()?.len(),
                    None,
                    None,
                )?;
                recovered_count += 1;
            }
        }
    }
    Ok(recovered_count)
}

pub(crate) fn heartbeat(paths: &StoragePaths, meeting_id: &str, active_ms: u64) {
    let timestamp_ms = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(_) => return,
    };
    if let Ok(db) = data_dir_db(paths) {
        let _ = db.heartbeat(meeting_id, timestamp_ms);
        let _ = db.save_active_duration(meeting_id, i64::try_from(active_ms).unwrap_or(i64::MAX));
    }
}

pub(crate) fn update_status(
    paths: &StoragePaths,
    meeting_id: &str,
    status: &str,
    duration_ms: Option<u64>,
) {
    let Ok(recording_paths) = meeting_recording_paths_at(&paths.recordings, meeting_id) else {
        tracing::warn!("refusing to update metadata for an invalid meeting identifier");
        return;
    };
    let metadata_path = recording_paths.directory.join("recording_metadata.json");

    let contents = match std::fs::read_to_string(&metadata_path) {
        Ok(contents) => contents,
        Err(error) => {
            tracing::warn!(error = %error, path = %metadata_path.display(), "failed to read meeting metadata");
            return;
        }
    };

    let metadata = match serde_json::from_str::<MeetingMetadata>(&contents) {
        Ok(metadata) => metadata,
        Err(error) => {
            tracing::warn!(error = %error, path = %metadata_path.display(), "failed to parse meeting metadata");
            return;
        }
    };

    let mut metadata = with_status(metadata, status, duration_ms);
    if let Ok(db) = data_dir_db(paths) {
        match db.update_capture_status(&metadata) {
            Ok(title) => metadata.title = title,
            Err(error) => tracing::warn!(%error, "failed to update meeting status in the database"),
        }
        let existing_paths = db
            .get_recording_source_paths(meeting_id)
            .unwrap_or_default();
        for (source, fallback_path) in [
            ("microphone", &recording_paths.microphone),
            ("system", &recording_paths.system),
        ] {
            let path = existing_paths.get(source).unwrap_or(fallback_path);
            let file = std::fs::metadata(path);
            let (source_status, size_bytes) = match file {
                Ok(file) => ("available", file.len()),
                Err(_) => ("missing", 0),
            };
            if let Err(error) =
                db.update_recording_source(meeting_id, source, source_status, size_bytes)
            {
                tracing::warn!(error = %error, source, "failed to update recording source status");
            }
        }
    } else {
        tracing::warn!("failed to open the database while updating meeting status");
    }

    match serde_json::to_string_pretty(&metadata) {
        Ok(json) => {
            if let Err(error) = crate::snapshots::write_atomically(&metadata_path, json.as_bytes())
            {
                tracing::warn!(error = %error, path = %metadata_path.display(), "failed to write meeting metadata");
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "failed to serialize meeting metadata");
        }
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
    use crate::models::MeetingMetadata;
    use crate::storage_settings::StoragePaths;

    #[test]
    fn recovery_respects_leases_and_legacy_heartbeats() {
        let root = std::env::temp_dir().join(format!("orca-lease-{}", uuid::Uuid::new_v4()));
        let paths = StoragePaths {
            database: root.join("database/meetings.db"),
            recordings: root.join("recordings"),
            transcripts: root.join("transcripts"),
            models: root.join("models"),
            trash: root.join("trash"),
            backups: root.join("backups"),
            data_root: root.clone(),
        };
        std::fs::create_dir_all(paths.recordings.join("active")).expect("directory");
        let lease =
            super::acquire_recording_lease(&paths.recordings.join("active")).expect("lease");
        super::initialize(&paths, "active", "mic", "sys").expect("meeting");
        super::initialize(&paths, "legacy", "mic", "sys").expect("legacy meeting");
        let db = crate::storage::Database::open(&root).expect("database");
        db.heartbeat("legacy", 100).expect("heartbeat");
        assert_eq!(
            super::recover_abandoned(&paths, &db, 30_100).expect("active recovery"),
            0
        );
        drop(lease);
        assert_eq!(
            super::recover_abandoned(&paths, &db, 30_100).expect("crash recovery"),
            1
        );
        assert_eq!(db.recording_candidates().expect("candidates").len(), 1);
        assert_eq!(
            super::recover_abandoned(&paths, &db, 30_101).expect("legacy recovery"),
            1
        );
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn recording_crash_releases_lease_and_repairs_both_sources() -> anyhow::Result<()> {
        use std::{env, fs, process};
        const KEY: &str = "ORCA_TEST_CRASH_RECORDING";
        let child = env::var_os(KEY);
        let root = child
            .clone()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                env::temp_dir().join(format!("orca-crash-{}", uuid::Uuid::new_v4()))
            });
        let paths = StoragePaths {
            database: root.join("database/meetings.db"),
            recordings: root.join("recordings"),
            transcripts: root.join("transcripts"),
            models: root.join("models"),
            trash: root.join("trash"),
            backups: root.join("backups"),
            data_root: root.clone(),
        };
        let files = crate::storage::meeting_recording_paths_at(&paths.recordings, "crash")?;
        if child.is_some() {
            fs::create_dir(&root)?;
            super::initialize(&paths, "crash", "mic", "sys")?;
            let _lease = super::acquire_recording_lease(&files.directory)?;
            let db = crate::storage::Database::open(&root)?;
            db.heartbeat("crash", 123)?;
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writers = Vec::new();
            for (path, sample) in [(&files.microphone, 1i16), (&files.system, -1i16)] {
                let mut writer = hound::WavWriter::new(fs::File::create_new(path)?, spec)?;
                writer.write_sample(sample)?;
                writer.flush()?;
                writer.write_sample(sample * 2)?;
                writers.push(writer);
            }
            // Bypass Drop, leaving the WAV headers one sample behind the data.
            process::exit(73);
        }
        let status = process::Command::new(env::current_exe()?)
            .args([
                "--exact",
                "meetings::tests::recording_crash_releases_lease_and_repairs_both_sources",
            ])
            .env(KEY, &root)
            .status()?;
        assert_eq!(status.code(), Some(73));
        let db = crate::storage::Database::open(&root)?;
        let before = [fs::read(&files.microphone)?, fs::read(&files.system)?];
        assert_eq!(super::recover_abandoned(&paths, &db, 124)?, 1);
        assert_eq!(super::recover_recording_audio(&paths, &db)?, 2);
        let sources = db.get_recording_source_paths("crash")?;
        for (source, sample) in [("microphone", 1i16), ("system", -1i16)] {
            let data = hound::WavReader::open(&sources[source])?
                .samples::<i16>()
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(data, [sample, sample * 2]);
        }
        assert_eq!(super::recover_abandoned(&paths, &db, 125)?, 0);
        assert_eq!(super::recover_recording_audio(&paths, &db)?, 0);
        assert_eq!(
            before,
            [fs::read(files.microphone)?, fs::read(files.system)?]
        );
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn repair_waits_for_recording_thread_to_release_lease() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("orca-repair-{}", uuid::Uuid::new_v4()));
        let paths = StoragePaths {
            database: root.join("database/meetings.db"),
            recordings: root.join("recordings"),
            transcripts: root.join("transcripts"),
            models: root.join("models"),
            trash: root.join("trash"),
            backups: root.join("backups"),
            data_root: root.clone(),
        };
        super::initialize(&paths, "meeting", "mic", "sys").expect("meeting");
        let recording = crate::storage::meeting_recording_paths_at(&paths.recordings, "meeting")
            .expect("paths");
        let lease = super::acquire_recording_lease(&recording.directory).expect("lease");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&recording.microphone, spec).expect("writer");
        writer.write_sample(1i16).expect("sample");
        writer.finalize().expect("finalize");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&recording.microphone)
            .expect("open")
            .write_all(&2i16.to_le_bytes())
            .expect("append");
        let native_spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut native = hound::WavWriter::create(&recording.microphone_native, native_spec)
            .expect("native writer");
        native.write_sample(0.25_f32).expect("native sample");
        native.finalize().expect("native finalize");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&recording.microphone_native)
            .expect("native open")
            .write_all(&0.5_f32.to_le_bytes())
            .expect("native append");
        let native_part = recording
            .directory
            .join("microphone-meeting-native-part-0001.wav");
        std::fs::copy(&recording.microphone_native, native_part).expect("native part");
        let db = crate::storage::Database::open(&root).expect("database");
        db.interrupt_recording("meeting").expect("interrupt");
        assert_eq!(
            super::recover_recording_audio(&paths, &db).expect("locked"),
            0
        );
        drop(lease);
        assert_eq!(
            super::recover_recording_audio(&paths, &db).expect("unlocked"),
            3
        );
        let recovered_native = recording
            .directory
            .join("microphone-meeting-native-recovered.wav");
        let native_samples = hound::WavReader::open(recovered_native)
            .expect("native reader")
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .expect("native samples");
        assert_eq!(native_samples, vec![0.25, 0.5]);
        assert!(
            recording
                .directory
                .join("microphone-meeting-native-part-0001-recovered.wav")
                .is_file()
        );
        let source = db
            .get_recording_source_paths("meeting")
            .expect("sources")
            .remove("microphone")
            .expect("mic");
        let samples = hound::WavReader::open(source)
            .expect("reader")
            .samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .expect("samples");
        assert_eq!(samples, vec![1, 2]);
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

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

    #[test]
    fn initialization_registers_recording_sources_and_finalization_updates_them() {
        let data_root =
            std::env::temp_dir().join(format!("orca-meeting-storage-{}", uuid::Uuid::new_v4()));
        let recordings_root = data_root.join("recordings");
        let paths = StoragePaths {
            database: data_root.join("database").join("meetings.db"),
            recordings: recordings_root.clone(),
            transcripts: data_root.join("transcripts"),
            models: data_root.join("models"),
            trash: data_root.join("trash"),
            backups: data_root.join("backups"),
            data_root: data_root.clone(),
        };
        super::initialize(&paths, "meeting-1", "mic-id", "system-id").expect("initialize meeting");
        let recording = crate::storage::meeting_recording_paths_at(&recordings_root, "meeting-1")
            .expect("recording paths");
        std::fs::write(&recording.microphone, [1u8, 2, 3]).expect("microphone file");
        std::fs::write(&recording.system, [4u8, 5]).expect("system file");

        super::update_status(&paths, "meeting-1", "completed", Some(500));

        let connection = rusqlite::Connection::open(&paths.database).expect("database");
        let available_sources: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM recording_sources
                 WHERE meeting_id='meeting-1' AND status='available' AND size_bytes > 0",
                [],
                |row| row.get(0),
            )
            .expect("available sources");
        assert_eq!(available_sources, 2);

        let metadata: MeetingMetadata = serde_json::from_slice(
            &std::fs::read(recording.directory.join("recording_metadata.json"))
                .expect("metadata file"),
        )
        .expect("metadata");
        assert_eq!(metadata.status, "completed");
        assert_eq!(metadata.duration_ms, 500);

        drop(connection);
        std::fs::remove_dir_all(data_root).expect("remove test storage");
    }
}
