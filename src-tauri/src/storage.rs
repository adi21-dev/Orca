use std::path::{Path, PathBuf};

use crate::models::{MeetingMetadata, MeetingSummaryDto};
use anyhow::{Context, Result};
use rusqlite::backup::Backup;
use rusqlite::{Connection, OptionalExtension, params};
use std::time::Duration;
use tauri::Manager;

pub(crate) const MODEL_RESOURCE: &str = "models/whisper-base.en-Q5_K_M.gguf";

pub(crate) const MIN_FREE_SPACE_BYTES: u64 = 100 * 1024 * 1024;
pub(crate) const RECORDING_HEARTBEAT_TIMEOUT_MS: i64 = 30_000;
const CURRENT_SCHEMA_VERSION: i64 = 3;

pub(crate) struct Database {
    connection: Connection,
}

impl Database {
    pub(crate) fn open(data_root: &Path) -> Result<Self> {
        let database_dir = data_root.join("database");
        let backup_dir = data_root.join("backups");
        std::fs::create_dir_all(&database_dir)?;
        let database_path = database_dir.join("meetings.db");
        let legacy_path = data_root.join("orca.sqlite");

        if !database_path.exists() && legacy_path.is_file() {
            let source = Connection::open(&legacy_path).with_context(|| {
                format!("failed to open legacy database {}", legacy_path.display())
            })?;
            backup_database(&source, &database_path)?;
        }

        let connection = Connection::open(&database_path)
            .with_context(|| format!("failed to open database {}", database_path.display()))?;
        let version = read_schema_version(&connection)?;
        if version > 0 && version < CURRENT_SCHEMA_VERSION {
            std::fs::create_dir_all(&backup_dir)?;
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis();
            let backup_path = backup_dir.join(format!("meetings-pre-migration-{timestamp}.sqlite"));
            backup_database(&connection, &backup_path)?;
        }

        Self::from_connection(connection)
    }
    fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }
    fn from_connection(mut connection: Connection) -> Result<Self> {
        connection.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY); PRAGMA journal_mode=WAL;")?;
        let version: i64 = connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        if version < 1 {
            Self::apply_migration(
                &mut connection,
                1,
                r#"
            CREATE TABLE meetings (id TEXT PRIMARY KEY, title TEXT NOT NULL, start_time_ms INTEGER NOT NULL, duration_ms INTEGER NOT NULL, mic_device TEXT NOT NULL, sys_device TEXT NOT NULL, status TEXT NOT NULL, created_at_ms INTEGER NOT NULL);
            CREATE TABLE speakers (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, name TEXT NOT NULL, UNIQUE(meeting_id, name));
            CREATE TABLE audio_files (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, source TEXT NOT NULL, path TEXT NOT NULL, size_bytes INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL, UNIQUE(meeting_id, source));
            CREATE TABLE transcript_segments (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL, speaker TEXT NOT NULL, text TEXT NOT NULL);
            CREATE TABLE transcript_versions (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, created_at_ms INTEGER NOT NULL, reason TEXT NOT NULL, snapshot TEXT NOT NULL);
            CREATE TABLE processing_jobs (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, kind TEXT NOT NULL, status TEXT NOT NULL, error TEXT);
            CREATE INDEX idx_transcript_segments_meeting_time ON transcript_segments(meeting_id, start_ms);
            CREATE INDEX idx_processing_jobs_status ON processing_jobs(status);
            CREATE INDEX idx_audio_files_meeting ON audio_files(meeting_id);
        "#,
            )?;
        }
        if version < 2 {
            Self::apply_migration(
                &mut connection,
                2,
                "ALTER TABLE meetings ADD COLUMN heartbeat_at_ms INTEGER;",
            )?;
        }
        if version < 3 {
            Self::apply_migration(&mut connection, 3, M1_SCHEMA)?;
        }
        Ok(Self { connection })
    }

    fn apply_migration(connection: &mut Connection, version: i64, sql: &str) -> Result<()> {
        let transaction = connection.transaction()?;
        transaction.execute_batch(sql)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version) VALUES (?1)",
            [version],
        )?;
        transaction.commit()?;
        Ok(())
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

    pub(crate) fn meeting_summaries(&self) -> Result<Vec<MeetingSummaryDto>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, start_time_ms, duration_ms, status FROM meetings
             WHERE deleted_at_ms IS NULL ORDER BY start_time_ms DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut meetings = Vec::new();
        for row in rows {
            let (meeting_id, title, start_time_ms, duration_ms, status) = row?;
            let mut source_statement = self
                .connection
                .prepare("SELECT source, file_path FROM recording_sources WHERE meeting_id=?1")?;
            let sources = source_statement
                .query_map([&meeting_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        PathBuf::from(row.get::<_, String>(1)?),
                    ))
                })?
                .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
            let microphone_recording = sources
                .get("microphone")
                .filter(|path| path.is_file())
                .map(|path| path.to_string_lossy().into_owned());
            let system_recording = sources
                .get("system")
                .filter(|path| path.is_file())
                .map(|path| path.to_string_lossy().into_owned());
            meetings.push(MeetingSummaryDto {
                meeting_id,
                title,
                start_time_ms: start_time_ms as u64,
                duration_ms: duration_ms as u64,
                status,
                microphone_recording,
                system_recording,
            });
        }
        Ok(meetings)
    }

    pub(crate) fn add_recording_source(
        &self,
        meeting_id: &str,
        source: &str,
        device_name: &str,
        file_path: &Path,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO recording_sources(meeting_id, source, device_name, file_path, status)
             VALUES (?1, ?2, ?3, ?4, 'recording')
             ON CONFLICT(meeting_id, source) DO UPDATE SET
                device_name=excluded.device_name, file_path=excluded.file_path, status='recording'",
            params![
                meeting_id,
                source,
                device_name,
                file_path.to_string_lossy().as_ref()
            ],
        )?;
        Ok(())
    }

    pub(crate) fn update_recording_source(
        &self,
        meeting_id: &str,
        source: &str,
        status: &str,
        size_bytes: u64,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE recording_sources SET status=?3, size_bytes=?4
             WHERE meeting_id=?1 AND source=?2",
            params![meeting_id, source, status, size_bytes],
        )?;
        Ok(())
    }

    pub(crate) fn heartbeat(&self, meeting_id: &str, timestamp_ms: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE meetings SET heartbeat_at_ms=?2 WHERE id=?1 AND status='recording'",
            params![meeting_id, timestamp_ms],
        )?;
        Ok(())
    }
    pub(crate) fn checkpoint(&self) -> Result<()> {
        let busy = self
            .connection
            .query_row("PRAGMA wal_checkpoint(FULL)", [], |row| {
                row.get::<_, i64>(0)
            })?;
        if busy != 0 {
            anyhow::bail!("database checkpoint could not complete because the database is busy");
        }
        Ok(())
    }
    pub(crate) fn relocate_paths_under(
        &mut self,
        source_root: &Path,
        destination_root: &Path,
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for (table, column) in [("audio_files", "path"), ("recording_sources", "file_path")] {
            let mut statement =
                transaction.prepare(&format!("SELECT id, {column} FROM {table}"))?;
            let paths = statement
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);

            for (id, path) in paths {
                let path = PathBuf::from(path);
                if path.is_absolute()
                    && let Ok(relative) = path.strip_prefix(source_root)
                {
                    transaction.execute(
                        &format!("UPDATE {table} SET {column}=?1 WHERE id=?2"),
                        params![destination_root.join(relative).to_string_lossy(), id],
                    )?;
                }
            }
        }
        transaction.commit()?;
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

fn read_schema_version(connection: &Connection) -> Result<i64> {
    let has_migrations: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
        [],
        |row| row.get(0),
    )?;
    if !has_migrations {
        return Ok(0);
    }
    Ok(connection.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?)
}

fn backup_database(source: &Connection, target_path: &Path) -> Result<()> {
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut target = Connection::open(target_path)
        .with_context(|| format!("failed to create database backup {}", target_path.display()))?;
    Backup::new(source, &mut target)?.run_to_completion(5, Duration::from_millis(50), None)?;
    Ok(())
}

const M1_SCHEMA: &str = r#"
    ALTER TABLE meetings ADD COLUMN notes TEXT NOT NULL DEFAULT '';
    ALTER TABLE meetings ADD COLUMN project_id INTEGER;
    ALTER TABLE meetings ADD COLUMN ended_at_ms INTEGER;
    ALTER TABLE meetings ADD COLUMN active_duration_ms INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE meetings ADD COLUMN starred INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE meetings ADD COLUMN deleted_at_ms INTEGER;
    ALTER TABLE meetings ADD COLUMN app_version TEXT NOT NULL DEFAULT '';

    CREATE TABLE IF NOT EXISTS recording_sources (
        id INTEGER PRIMARY KEY,
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        source TEXT NOT NULL,
        device_name TEXT NOT NULL DEFAULT '',
        file_path TEXT NOT NULL,
        sample_rate INTEGER NOT NULL DEFAULT 16000,
        channels INTEGER NOT NULL DEFAULT 1,
        size_bytes INTEGER NOT NULL DEFAULT 0,
        checksum TEXT,
        status TEXT NOT NULL DEFAULT 'available',
        UNIQUE(meeting_id, source)
    );
    CREATE TABLE IF NOT EXISTS capture_events (
        id INTEGER PRIMARY KEY,
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        time_ms INTEGER NOT NULL,
        type TEXT NOT NULL,
        detail TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE IF NOT EXISTS projects (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        color TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE IF NOT EXISTS tags (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        color TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE IF NOT EXISTS meeting_tags (
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        PRIMARY KEY(meeting_id, tag_id)
    );
    CREATE TABLE IF NOT EXISTS markers (
        id INTEGER PRIMARY KEY,
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        time_ms INTEGER NOT NULL,
        note TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE IF NOT EXISTS jobs (
        id INTEGER PRIMARY KEY,
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        type TEXT NOT NULL,
        status TEXT NOT NULL,
        progress REAL NOT NULL DEFAULT 0,
        error TEXT,
        attempts INTEGER NOT NULL DEFAULT 0,
        created_at_ms INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS model_registry (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        version TEXT NOT NULL,
        path TEXT NOT NULL,
        license TEXT NOT NULL DEFAULT '',
        metadata_json TEXT NOT NULL DEFAULT '{}'
    );
    CREATE TABLE IF NOT EXISTS segments (
        id INTEGER PRIMARY KEY,
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        version_id INTEGER REFERENCES transcript_versions(id) ON DELETE CASCADE,
        source TEXT NOT NULL DEFAULT 'system',
        speaker_id INTEGER REFERENCES speakers(id) ON DELETE SET NULL,
        speaker_label TEXT NOT NULL DEFAULT '',
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        text TEXT NOT NULL,
        original_text TEXT,
        confidence REAL,
        is_edited INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS idx_recording_sources_meeting ON recording_sources(meeting_id);
    CREATE INDEX IF NOT EXISTS idx_capture_events_meeting_time ON capture_events(meeting_id, time_ms);
    CREATE INDEX IF NOT EXISTS idx_segments_meeting_time ON segments(meeting_id, start_ms);
    CREATE INDEX IF NOT EXISTS idx_jobs_status ON jobs(status);
    CREATE INDEX IF NOT EXISTS idx_meeting_tags_tag ON meeting_tags(tag_id);
    INSERT INTO recording_sources(meeting_id, source, device_name, file_path, size_bytes, status)
        SELECT audio.meeting_id, audio.source,
            CASE lower(audio.source)
                WHEN 'microphone' THEN meeting.mic_device
                WHEN 'system' THEN meeting.sys_device
                ELSE ''
            END,
            audio.path, audio.size_bytes, audio.status
        FROM audio_files AS audio
        JOIN meetings AS meeting ON meeting.id = audio.meeting_id;
    INSERT INTO segments(
        id, meeting_id, version_id, source, speaker_id, speaker_label,
        start_ms, end_ms, text, original_text, confidence, is_edited
    )
        SELECT legacy.id, legacy.meeting_id, NULL, 'legacy', speaker.id, legacy.speaker,
            legacy.start_ms, legacy.end_ms, legacy.text, NULL, NULL, 0
        FROM transcript_segments AS legacy
        LEFT JOIN speakers AS speaker
            ON speaker.meeting_id = legacy.meeting_id AND speaker.name = legacy.speaker;
    INSERT INTO jobs(id, meeting_id, type, status, error, progress, attempts, created_at_ms)
        SELECT id, meeting_id, kind, status, error,
            CASE WHEN status = 'completed' THEN 1.0 ELSE 0.0 END, 0, 0
        FROM processing_jobs;
    UPDATE meetings
        SET active_duration_ms = duration_ms,
            ended_at_ms = CASE
                WHEN status = 'completed' THEN start_time_ms + duration_ms
                ELSE NULL
            END;
"#;

pub(crate) struct MeetingRecordingPaths {
    pub(crate) directory: PathBuf,
    pub(crate) microphone: PathBuf,
    pub(crate) system: PathBuf,
}

#[cfg(test)]
pub(crate) fn meeting_recording_paths(
    data_dir: &Path,
    meeting_id: &str,
) -> anyhow::Result<MeetingRecordingPaths> {
    meeting_recording_paths_at(&data_dir.join("recordings"), meeting_id)
}

pub(crate) fn meeting_recording_paths_at(
    recordings_dir: &Path,
    meeting_id: &str,
) -> anyhow::Result<MeetingRecordingPaths> {
    validate_meeting_id(meeting_id)?;
    let directory = recordings_dir.join(meeting_id);
    if !directory.starts_with(recordings_dir) {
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
    let paths = app
        .state::<crate::storage_settings::StorageManager>()
        .paths()?;
    let model_name = Path::new(MODEL_RESOURCE)
        .file_name()
        .context("model resource has no file name")?;
    let configured_path = paths.models.join(model_name);
    if configured_path.is_file() {
        validate_model_path(&configured_path)?;
        return Ok(configured_path);
    }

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
        assert_eq!(db.schema_version().expect("version"), 3);
        assert!(db.table_exists("meetings").expect("table"));
        assert!(
            db.index_exists("idx_transcript_segments_meeting_time")
                .expect("index")
        );
    }

    #[test]
    fn failed_migration_rolls_back_schema_and_version() {
        let mut connection = rusqlite::Connection::open_in_memory().expect("connection");
        connection
            .execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY);")
            .expect("migration table");

        assert!(
            Database::apply_migration(
                &mut connection,
                1,
                "CREATE TABLE transient_table (id INTEGER); ALTER TABLE missing_table ADD COLUMN value TEXT;"
            )
            .is_err()
        );

        let transient_table_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='transient_table')",
                [],
                |row| row.get(0),
            )
            .expect("check rollback");
        let version: i64 = connection
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .expect("read migration version");

        assert!(!transient_table_exists);
        assert_eq!(version, 0);
    }

    #[test]
    fn m1_schema_migrates_v2_database_without_losing_meetings() {
        let connection = rusqlite::Connection::open_in_memory().expect("connection");
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY);
                 INSERT INTO schema_migrations(version) VALUES (1), (2);
                 CREATE TABLE meetings (
                    id TEXT PRIMARY KEY, title TEXT NOT NULL, start_time_ms INTEGER NOT NULL,
                    duration_ms INTEGER NOT NULL, mic_device TEXT NOT NULL, sys_device TEXT NOT NULL,
                    status TEXT NOT NULL, created_at_ms INTEGER NOT NULL,
                    heartbeat_at_ms INTEGER
                 );
                 INSERT INTO meetings VALUES
                    ('legacy-1', 'Old meeting', 10, 25, 'mic', 'sys', 'completed', 10, NULL);
                 CREATE TABLE transcript_versions (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, created_at_ms INTEGER NOT NULL,
                    reason TEXT NOT NULL, snapshot TEXT NOT NULL
                 );
                 CREATE TABLE speakers (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, name TEXT NOT NULL
                 );
                 INSERT INTO speakers VALUES (3, 'legacy-1', 'Speaker A');
                 CREATE TABLE audio_files (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, source TEXT NOT NULL,
                    path TEXT NOT NULL, size_bytes INTEGER NOT NULL, status TEXT NOT NULL
                 );
                 INSERT INTO audio_files VALUES
                    (4, 'legacy-1', 'microphone', 'recordings/legacy-1/mic.wav', 12, 'available');
                 CREATE TABLE transcript_segments (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, start_ms INTEGER NOT NULL,
                    end_ms INTEGER NOT NULL, speaker TEXT NOT NULL, text TEXT NOT NULL
                 );
                 INSERT INTO transcript_segments VALUES
                    (5, 'legacy-1', 100, 250, 'Speaker A', 'legacy words');
                 CREATE TABLE processing_jobs (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, kind TEXT NOT NULL,
                    status TEXT NOT NULL, error TEXT
                 );
                 INSERT INTO processing_jobs VALUES (6, 'legacy-1', 'transcribe', 'completed', NULL);",
            )
            .expect("legacy v2 schema");

        let db = Database::from_connection(connection).expect("migrate v2 database");

        assert_eq!(db.schema_version().expect("version"), 3);
        assert_eq!(
            db.meeting_status("legacy-1").expect("legacy meeting"),
            Some("completed".to_string())
        );
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM segments", [], |row| row
                    .get::<_, i64>(0))
                .expect("migrated segment count"),
            1
        );
        assert_eq!(
            db.connection
                .query_row(
                    "SELECT speaker_label || ':' || text FROM segments WHERE meeting_id='legacy-1'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .expect("migrated segment"),
            "Speaker A:legacy words"
        );
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM recording_sources", [], |row| row
                    .get::<_, i64>(0))
                .expect("migrated recording source count"),
            1
        );
        assert_eq!(
            db.connection
                .query_row(
                    "SELECT COUNT(*) FROM jobs WHERE type='transcribe'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .expect("migrated job count"),
            1
        );
        for table in [
            "recording_sources",
            "capture_events",
            "segments",
            "projects",
            "tags",
            "meeting_tags",
            "markers",
            "jobs",
            "settings",
            "model_registry",
        ] {
            assert!(db.table_exists(table).expect("M1 table"));
        }
    }

    #[test]
    fn meeting_summaries_expose_migrated_metadata_and_existing_recordings() {
        let db = Database::in_memory().expect("database");
        let metadata = MeetingMetadata {
            meeting_id: "legacy-1".into(),
            title: "Imported meeting".into(),
            start_time_ms: 10,
            duration_ms: 25,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "completed".into(),
        };
        db.upsert_meeting(&metadata).expect("insert meeting");

        let recordings_root =
            std::env::temp_dir().join(format!("orca-meeting-read-{}", uuid::Uuid::new_v4()));
        let meeting_dir = recordings_root.join("legacy-1");
        std::fs::create_dir_all(&meeting_dir).expect("meeting directory");
        let microphone = meeting_dir.join("migrated-microphone.wav");
        let system = meeting_dir.join("migrated-system.wav");
        std::fs::write(&microphone, b"mic audio").expect("microphone recording");
        std::fs::write(&system, b"system audio").expect("system recording");
        db.add_recording_source("legacy-1", "microphone", "mic", &microphone)
            .expect("microphone source");
        db.add_recording_source("legacy-1", "system", "sys", &system)
            .expect("system source");
        std::fs::remove_file(&system).expect("remove missing system recording");

        let migrated_metadata = serde_json::json!({
            "meeting_id": "legacy-1",
            "title": "Imported meeting",
            "start_time_ms": 10,
            "duration_ms": 25,
            "mic_device": "mic",
            "sys_device": "sys",
            "status": "completed"
        });
        std::fs::write(
            meeting_dir.join("recording_metadata.json"),
            migrated_metadata.to_string(),
        )
        .expect("recording metadata");
        let metadata = serde_json::from_slice::<MeetingMetadata>(
            &std::fs::read(meeting_dir.join("recording_metadata.json")).expect("read metadata"),
        )
        .expect("parse migrated metadata");
        db.upsert_meeting(&metadata)
            .expect("import migrated metadata");
        let meetings = db.meeting_summaries().expect("meeting summaries");

        assert_eq!(meetings.len(), 1);
        assert_eq!(meetings[0].meeting_id, "legacy-1");
        assert_eq!(meetings[0].title, "Imported meeting");
        assert_eq!(meetings[0].status, "completed");
        assert_eq!(
            meetings[0].microphone_recording.as_deref(),
            Some(microphone.to_str().expect("path"))
        );
        assert!(meetings[0].system_recording.is_none());

        let missing_recording_id = "legacy-2";
        db.upsert_meeting(&MeetingMetadata {
            meeting_id: missing_recording_id.into(),
            title: "Imported meeting without audio".into(),
            start_time_ms: 11,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "failed".into(),
        })
        .expect("insert meeting without audio");
        let meetings = db.meeting_summaries().expect("meeting summaries");
        assert_eq!(meetings.len(), 2);
        assert!(meetings[0].microphone_recording.is_none());
        assert!(meetings[0].system_recording.is_none());

        std::fs::remove_dir_all(recordings_root).expect("remove test recordings");
    }

    #[test]
    fn open_moves_legacy_database_to_prd_path_and_keeps_backup_and_source() {
        let data_root =
            std::env::temp_dir().join(format!("orca-legacy-db-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&data_root).expect("data root");
        let legacy_path = data_root.join("orca.sqlite");
        let connection = rusqlite::Connection::open(&legacy_path).expect("legacy database");
        connection
            .execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY);
                 INSERT INTO schema_migrations(version) VALUES (1), (2);
                 CREATE TABLE meetings (
                    id TEXT PRIMARY KEY, title TEXT NOT NULL, start_time_ms INTEGER NOT NULL,
                    duration_ms INTEGER NOT NULL, mic_device TEXT NOT NULL, sys_device TEXT NOT NULL,
                    status TEXT NOT NULL, created_at_ms INTEGER NOT NULL,
                    heartbeat_at_ms INTEGER
                 );
                 INSERT INTO meetings VALUES
                    ('legacy-2', 'Legacy', 10, 25, 'mic', 'sys', 'completed', 10, NULL);
                 CREATE TABLE speakers (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, name TEXT NOT NULL
                 );
                 CREATE TABLE audio_files (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, source TEXT NOT NULL,
                    path TEXT NOT NULL, size_bytes INTEGER NOT NULL, status TEXT NOT NULL
                 );
                 CREATE TABLE transcript_segments (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, start_ms INTEGER NOT NULL,
                    end_ms INTEGER NOT NULL, speaker TEXT NOT NULL, text TEXT NOT NULL
                 );
                 CREATE TABLE transcript_versions (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, created_at_ms INTEGER NOT NULL,
                    reason TEXT NOT NULL, snapshot TEXT NOT NULL
                 );
                 CREATE TABLE processing_jobs (
                    id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL, kind TEXT NOT NULL,
                    status TEXT NOT NULL, error TEXT
                 );",
            )
            .expect("legacy v2 data");
        drop(connection);

        let db = Database::open(&data_root).expect("open migrated database");
        let new_path = data_root.join("database").join("meetings.db");

        assert!(new_path.is_file());
        assert!(legacy_path.is_file());
        assert_eq!(
            db.meeting_status("legacy-2").expect("legacy meeting"),
            Some("completed".to_string())
        );
        assert_eq!(
            std::fs::read_dir(data_root.join("backups"))
                .expect("backup directory")
                .count(),
            1
        );

        drop(db);
        std::fs::remove_dir_all(data_root).expect("remove test root");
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
    fn storage_relocation_rewrites_only_absolute_paths_under_the_old_root() {
        let mut db = Database::in_memory().expect("database");
        let metadata = MeetingMetadata {
            meeting_id: "meeting".into(),
            title: "Meeting".into(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "system".into(),
            status: "completed".into(),
        };
        db.upsert_meeting(&metadata).expect("meeting");
        let source_root = std::path::PathBuf::from("C:\\OldOrca");
        let destination_root = std::path::PathBuf::from("D:\\NewOrca");
        let audio_path = source_root.join("recordings\\meeting\\mic.wav");
        let external_path = std::path::PathBuf::from("E:\\External\\recording.wav");
        db.connection
            .execute(
                "INSERT INTO audio_files(meeting_id, source, path, size_bytes, status)
                 VALUES ('meeting', 'microphone', ?1, 10, 'available')",
                [audio_path.to_string_lossy().as_ref()],
            )
            .expect("legacy audio file");
        db.connection
            .execute(
                "INSERT INTO recording_sources(meeting_id, source, file_path)
                 VALUES ('meeting', 'system', ?1), ('meeting', 'external', ?2)",
                rusqlite::params![
                    source_root
                        .join("recordings\\meeting\\system.wav")
                        .to_string_lossy()
                        .as_ref(),
                    external_path.to_string_lossy().as_ref()
                ],
            )
            .expect("recording sources");

        db.relocate_paths_under(&source_root, &destination_root)
            .expect("relocate file references");

        let migrated_audio_path: String = db
            .connection
            .query_row("SELECT path FROM audio_files", [], |row| row.get(0))
            .expect("migrated audio path");
        assert_eq!(
            std::path::PathBuf::from(migrated_audio_path),
            destination_root.join("recordings\\meeting\\mic.wav")
        );
        let migrated_sources: Vec<String> = db
            .connection
            .prepare("SELECT file_path FROM recording_sources ORDER BY source")
            .expect("source query")
            .query_map([], |row| row.get(0))
            .expect("source rows")
            .collect::<rusqlite::Result<_>>()
            .expect("source paths");
        assert_eq!(
            migrated_sources,
            vec![
                external_path.to_string_lossy().into_owned(),
                destination_root
                    .join("recordings\\meeting\\system.wav")
                    .to_string_lossy()
                    .into_owned(),
            ]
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
