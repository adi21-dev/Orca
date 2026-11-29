use std::path::{Path, PathBuf};

use crate::models::MeetingMetadata;
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use tauri::Manager;

pub(crate) const MODEL_RESOURCE: &str = "models/whisper-base.en-Q5_K_M.gguf";

pub(crate) const MIN_FREE_SPACE_BYTES: u64 = 100 * 1024 * 1024;
pub(crate) const RECORDING_HEARTBEAT_TIMEOUT_MS: i64 = 30_000;

pub(crate) struct Database {
    connection: Connection,
}

impl Database {
    pub(crate) fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        Self::from_connection(Connection::open(data_dir.join("orca.sqlite"))?)
    }
    fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }
    fn from_connection(connection: Connection) -> Result<Self> {
        connection.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY); PRAGMA journal_mode=WAL;")?;
        let version: i64 = connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        if version < 1 {
            connection.execute_batch(r#"
            CREATE TABLE meetings (id TEXT PRIMARY KEY, title TEXT NOT NULL, start_time_ms INTEGER NOT NULL, duration_ms INTEGER NOT NULL, mic_device TEXT NOT NULL, sys_device TEXT NOT NULL, status TEXT NOT NULL, created_at_ms INTEGER NOT NULL);
            CREATE TABLE speakers (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, name TEXT NOT NULL, UNIQUE(meeting_id, name));
            CREATE TABLE audio_files (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, source TEXT NOT NULL, path TEXT NOT NULL, size_bytes INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL, UNIQUE(meeting_id, source));
            CREATE TABLE transcript_segments (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL, speaker TEXT NOT NULL, text TEXT NOT NULL);
            CREATE TABLE transcript_versions (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, created_at_ms INTEGER NOT NULL, reason TEXT NOT NULL, snapshot TEXT NOT NULL);
            CREATE TABLE processing_jobs (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, kind TEXT NOT NULL, status TEXT NOT NULL, error TEXT);
            CREATE INDEX idx_transcript_segments_meeting_time ON transcript_segments(meeting_id, start_ms);
            CREATE INDEX idx_processing_jobs_status ON processing_jobs(status);
            CREATE INDEX idx_audio_files_meeting ON audio_files(meeting_id);
            INSERT INTO schema_migrations(version) VALUES (1);
        "#)?;
        }
        if version < 2 {
            connection.execute_batch(
                "ALTER TABLE meetings ADD COLUMN heartbeat_at_ms INTEGER; INSERT INTO schema_migrations(version) VALUES (2);",
            )?;
        }
        Ok(Self { connection })
    }
    fn schema_version(&self) -> Result<i64> {
        Ok(self
            .connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })?)
    }
    fn table_exists(&self, name: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [name],
            |r| r.get(0),
        )?)
    }
    fn index_exists(&self, name: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)",
            [name],
            |r| r.get(0),
        )?)
    }
    pub(crate) fn upsert_meeting(&self, m: &MeetingMetadata) -> Result<()> {
        self.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms,heartbeat_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?3,CASE WHEN ?7='recording' THEN ?3 ELSE NULL END) ON CONFLICT(id) DO UPDATE SET title=excluded.title,duration_ms=excluded.duration_ms,status=excluded.status", params![m.meeting_id,m.title,m.start_time_ms,m.duration_ms,m.mic_device,m.sys_device,m.status])?;
        Ok(())
    }

    pub(crate) fn heartbeat(&self, meeting_id: &str, timestamp_ms: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE meetings SET heartbeat_at_ms=?2 WHERE id=?1 AND status='recording'",
            params![meeting_id, timestamp_ms],
        )?;
        Ok(())
    }
    fn meeting_status(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row("SELECT status FROM meetings WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub(crate) fn recover_interrupted_at(&self, now_ms: i64) -> Result<usize> {
        Ok(self.connection.execute(
            "UPDATE meetings SET status='interrupted' WHERE status='recording' AND (heartbeat_at_ms IS NULL OR heartbeat_at_ms < ?1 - ?2)",
            params![now_ms, RECORDING_HEARTBEAT_TIMEOUT_MS],
        )?)
    }

    pub(crate) fn recover_interrupted(&self) -> Result<usize> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64;
        self.recover_interrupted_at(now_ms)
    }
    fn integrity_check(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?
            == "ok")
    }
    fn clear_meetings(&self) -> Result<()> {
        self.connection.execute("DELETE FROM meetings", [])?;
        Ok(())
    }
    fn repair_from_metadata<I: IntoIterator<Item = MeetingMetadata>>(
        &self,
        metadata: I,
    ) -> Result<usize> {
        let mut n = 0;
        for m in metadata {
            self.upsert_meeting(&m)?;
            n += 1;
        }
        Ok(n)
    }
    fn replace_transcript(
        &self,
        meeting_id: &str,
        segments: &[(u64, u64, &str, &str)],
    ) -> Result<()> {
        self.connection.execute(
            "DELETE FROM transcript_segments WHERE meeting_id=?1",
            [meeting_id],
        )?;
        for (start, end, speaker, text) in segments {
            self.connection.execute("INSERT INTO transcript_segments(meeting_id,start_ms,end_ms,speaker,text) VALUES (?1,?2,?3,?4,?5)", params![meeting_id,start,end,speaker,text])?;
        }
        Ok(())
    }
    fn save_transcript_version(&self, meeting_id: &str, reason: &str) -> Result<()> {
        let mut statement = self.connection.prepare(
            "SELECT text FROM transcript_segments WHERE meeting_id=?1 ORDER BY start_ms",
        )?;
        let rows = statement.query_map([meeting_id], |r| r.get::<_, String>(0))?;
        let snapshot = rows.collect::<rusqlite::Result<Vec<_>>>()?.join("\n");
        self.connection.execute("INSERT INTO transcript_versions(meeting_id,created_at_ms,reason,snapshot) VALUES (?1,0,?2,?3)", params![meeting_id,reason,snapshot])?;
        Ok(())
    }
    fn version_count(&self, meeting_id: &str) -> Result<i64> {
        Ok(self.connection.query_row(
            "SELECT COUNT(*) FROM transcript_versions WHERE meeting_id=?1",
            [meeting_id],
            |r| r.get(0),
        )?)
    }
    fn transcript_text(&self, meeting_id: &str) -> Result<String> {
        let mut s = self.connection.prepare(
            "SELECT text FROM transcript_segments WHERE meeting_id=?1 ORDER BY start_ms",
        )?;
        Ok(s.query_map([meeting_id], |r| r.get::<_, String>(0))?
            .filter_map(Result::ok)
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

pub(crate) struct MeetingRecordingPaths {
    pub(crate) directory: PathBuf,
    pub(crate) microphone: PathBuf,
    pub(crate) system: PathBuf,
}

pub(crate) fn meeting_recording_paths(
    data_dir: &Path,
    meeting_id: &str,
) -> anyhow::Result<MeetingRecordingPaths> {
    validate_meeting_id(meeting_id)?;
    let recordings_dir = data_dir.join("recordings");
    let directory = recordings_dir.join(meeting_id);
    if !directory.starts_with(&recordings_dir) {
        anyhow::bail!("meeting path is outside the recordings directory");
    }
    Ok(MeetingRecordingPaths {
        microphone: directory.join(format!("microphone-{meeting_id}.wav")),
        system: directory.join(format!("system-{meeting_id}.wav")),
        directory,
    })
}

fn validate_meeting_id(meeting_id: &str) -> anyhow::Result<()> {
    if meeting_id.is_empty()
        || meeting_id == "."
        || meeting_id == ".."
        || meeting_id.contains(['/', '\\'])
        || meeting_id.chars().any(char::is_control)
    {
        anyhow::bail!("invalid meeting identifier");
    }
    Ok(())
}

pub(crate) fn resolve_model_path(app: &tauri::AppHandle) -> Result<PathBuf> {
    let path = app
        .path()
        .resolve(MODEL_RESOURCE, tauri::path::BaseDirectory::Resource)
        .context("failed to resolve Whisper model resource")?;
    validate_model_path(&path)?;
    Ok(path)
}

pub(crate) fn validate_model_path(path: &Path) -> Result<()> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| anyhow::anyhow!("model file unavailable: {error}"))?;
    if !metadata.is_file() || metadata.len() == 0 {
        anyhow::bail!("model file is empty or not a regular file");
    }
    Ok(())
}

pub(crate) fn has_sufficient_space(available_bytes: u64) -> bool {
    available_bytes >= MIN_FREE_SPACE_BYTES
}

#[cfg(windows)]
pub(crate) fn available_space(path: &Path) -> std::io::Result<u64> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(available)
    }
}

#[cfg(not(windows))]
pub(crate) fn available_space(_path: &Path) -> std::io::Result<u64> {
    Ok(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Database, MIN_FREE_SPACE_BYTES, has_sufficient_space, meeting_recording_paths};
    use crate::models::MeetingMetadata;

    #[test]
    fn sqlite_migrations_create_schema_and_indexes() {
        let db = Database::in_memory().expect("database");
        assert_eq!(db.schema_version().expect("version"), 2);
        assert!(db.table_exists("meetings").expect("table"));
        assert!(
            db.index_exists("idx_transcript_segments_meeting_time")
                .expect("index")
        );
    }

    #[test]
    fn sqlite_crud_and_interrupted_recovery_are_deterministic() {
        let db = Database::in_memory().expect("database");
        let metadata = MeetingMetadata {
            meeting_id: "m1".into(),
            title: "Meeting".into(),
            start_time_ms: 10,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "recording".into(),
        };
        db.upsert_meeting(&metadata).expect("insert");
        assert_eq!(
            db.meeting_status("m1").expect("status").as_deref(),
            Some("recording")
        );
        db.heartbeat("m1", 10).expect("heartbeat");
        assert_eq!(db.recover_interrupted_at(10).expect("recovery"), 0);
        assert_eq!(db.recover_interrupted_at(100_000).expect("recovery"), 1);
        assert_eq!(
            db.meeting_status("m1").expect("status").as_deref(),
            Some("interrupted")
        );
    }

    #[test]
    fn integrity_check_and_repair_rebuild_from_metadata() {
        let db = Database::in_memory().expect("database");
        let metadata = MeetingMetadata {
            meeting_id: "m2".into(),
            title: "Meeting".into(),
            start_time_ms: 10,
            duration_ms: 2,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "completed".into(),
        };
        db.upsert_meeting(&metadata).expect("insert");
        assert!(db.integrity_check().expect("integrity"));
        db.clear_meetings().expect("clear");
        assert_eq!(
            db.repair_from_metadata([metadata.clone()]).expect("repair"),
            1
        );
        assert_eq!(
            db.meeting_status("m2").expect("status").as_deref(),
            Some("completed")
        );
    }

    #[test]
    fn transcript_versions_preserve_previous_text_before_edit() {
        let db = Database::in_memory().expect("database");
        let metadata = MeetingMetadata {
            meeting_id: "m3".into(),
            title: "Meeting".into(),
            start_time_ms: 10,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "completed".into(),
        };
        db.upsert_meeting(&metadata).expect("insert");
        db.replace_transcript("m3", &[(0, 100, "Alice", "hello")])
            .expect("initial");
        db.save_transcript_version("m3", "before edit")
            .expect("version");
        db.replace_transcript("m3", &[(0, 100, "Alice", "edited")])
            .expect("edit");
        assert_eq!(db.version_count("m3").expect("count"), 1);
        assert_eq!(db.transcript_text("m3").expect("text"), "edited");
    }
    use std::path::Path;

    #[test]
    fn rejects_meeting_ids_that_escape_recordings_directory() {
        for meeting_id in ["..", "../outside", "..\\outside", "meeting/123", ""] {
            assert!(meeting_recording_paths(Path::new("C:\\data"), meeting_id).is_err());
        }
    }

    #[test]
    fn meeting_paths_are_scoped_and_meeting_specific() {
        let paths = match meeting_recording_paths(Path::new("C:\\data"), "meeting-123") {
            Ok(paths) => paths,
            Err(error) => panic!("valid meeting ID should resolve: {error}"),
        };
        assert_eq!(
            paths.directory,
            Path::new("C:\\data\\recordings\\meeting-123")
        );
        assert_eq!(
            paths.microphone,
            paths.directory.join("microphone-meeting-123.wav")
        );
        assert_eq!(paths.system, paths.directory.join("system-meeting-123.wav"));
    }

    #[test]
    fn free_space_check_requires_recording_reserve() {
        assert!(has_sufficient_space(MIN_FREE_SPACE_BYTES));
        assert!(!has_sufficient_space(MIN_FREE_SPACE_BYTES - 1));
    }
}
