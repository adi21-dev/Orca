use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::models::{
    MeetingMetadata, MeetingSummaryDto, NewSegment, SearchHitDto, TranscriptDetailDto,
    TranscriptSegmentDto, TranscriptVersionDto,
};
use crate::transcription::options::{TranscriptionSettings, vocabulary_from_json};
use anyhow::{Context, Result};
use rusqlite::backup::Backup;
use rusqlite::{Connection, OptionalExtension, params};
use std::time::Duration;
use tauri::Manager;

/// File name of the recommended speech model. It is used only when the user has installed it;
/// nothing is bundled with the application.
pub(crate) const RECOMMENDED_ASR_FILE_NAME: &str = "whisper-base.en-Q5_K_M.gguf";

/// Returned when no usable speech model is installed, so callers can tell it apart from I/O errors.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ModelMissing;

impl std::fmt::Display for ModelMissing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("no speech model is installed")
    }
}

impl std::error::Error for ModelMissing {}

pub(crate) const MIN_FREE_SPACE_BYTES: u64 = 100 * 1024 * 1024;
pub(crate) const MIB: u64 = 1024 * 1024;
pub(crate) const DEFAULT_DISK_WARNING_MIB: u64 = 500;
pub(crate) const DEFAULT_DISK_STOP_MIB: u64 = 100;
pub(crate) const RECORDING_HEARTBEAT_TIMEOUT_MS: i64 = 30_000;
const CURRENT_SCHEMA_VERSION: i64 = 14;

struct ScoredSearchHit {
    hit: SearchHitDto,
    rank: f64,
}

pub(crate) struct Database {
    pub(crate) connection: Connection,
}

pub(crate) struct JobChunkCheckpoint {
    pub source: String,
    pub chunk_index: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker_label: String,
    pub text: Option<String>,
    pub words_json: Option<String>,
}

pub(crate) struct VersionSegment {
    pub segment: NewSegment,
    pub is_edited: bool,
}

fn transcript_snapshot(segments: &[NewSegment]) -> String {
    segments
        .iter()
        .map(|s| format!("[{}] {}: {}", s.start_ms, s.speaker_label, s.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn insert_version_segments(
    tx: &rusqlite::Transaction<'_>,
    meeting_id: &str,
    version_id: i64,
    segments: &[NewSegment],
) -> Result<()> {
    for seg in segments {
        tx.execute(
            "INSERT INTO segments(
                meeting_id, version_id, source, speaker_label, speaker_id,
                start_ms, end_ms, text, is_edited, words_json
             ) VALUES (?1, ?2, ?3, ?4,
                (SELECT id FROM speakers WHERE meeting_id=?1 AND name=?4), ?5, ?6, ?7, 0, ?8)",
            params![
                meeting_id,
                version_id,
                seg.source,
                seg.speaker_label,
                seg.start_ms as i64,
                seg.end_ms as i64,
                seg.text,
                seg.words_json
            ],
        )?;
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub(crate) struct QueueJob {
    pub id: i64,
    pub meeting_id: String,
    pub meeting_title: String,
    pub status: String,
    pub phase: String,
    pub progress: f64,
    pub error: Option<String>,
    pub position: Option<i64>,
    pub job_type: String,
}

impl Database {
    pub(crate) fn open(data_root: &Path) -> Result<Self> {
        let database_dir = data_root.join("database");
        let backup_dir = data_root.join("backups");
        std::fs::create_dir_all(&database_dir)?;
        let database_path = database_dir.join("meetings.db");
        let legacy_path = data_root.join("orca.sqlite");

        if !database_path.exists() {
            anyhow::ensure!(
                crate::storage_settings::database_sidecars_absent(&database_path)?,
                "database is missing but SQLite sidecars remain. Preserve them before recovery"
            );
            let records = data_root.join("transcripts").join("meeting-records");
            if records.is_dir() {
                let mut has_records = false;
                for entry in std::fs::read_dir(&records)? {
                    if entry?.path().extension().and_then(|value| value.to_str()) == Some("json") {
                        has_records = true;
                        break;
                    }
                }
                anyhow::ensure!(
                    !has_records,
                    "database is missing while meeting records exist; use storage recovery"
                );
            }
        }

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
            let backup_path = backup_dir.join(format!("pre-{}.db", uuid::Uuid::new_v4().simple()));
            backup_database(&connection, &backup_path)?;
            let backup = Connection::open_with_flags(
                &backup_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .context("failed to open pre-migration backup")?;
            let integrity: String =
                backup.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            anyhow::ensure!(
                integrity == "ok",
                "pre-migration backup failed integrity check: {integrity}"
            );
            anyhow::ensure!(
                read_schema_version(&backup)? == version,
                "pre-migration backup schema version mismatch"
            );
        }

        let database = Self::from_connection(connection)?;
        database.backfill_v1_recording_sources(&data_root.join("recordings"))?;
        Ok(database)
    }
    fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }
    fn from_connection(mut connection: Connection) -> Result<Self> {
        let existing_version = read_schema_version(&connection)?;
        anyhow::ensure!(
            existing_version <= CURRENT_SCHEMA_VERSION,
            "database schema version {existing_version} is newer than supported version {CURRENT_SCHEMA_VERSION}"
        );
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
        if version < 4 {
            Self::apply_migration(&mut connection, 4, M4_SCHEMA)?;
        }
        if version < 5 {
            Self::apply_migration(
                &mut connection,
                5,
                "ALTER TABLE jobs ADD COLUMN request_json TEXT;",
            )?;
        }
        if version < 6 {
            Self::apply_migration(
                &mut connection,
                6,
                "ALTER TABLE jobs ADD COLUMN has_process_lease INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if version < 7 {
            Self::apply_migration(
                &mut connection,
                7,
                r#"
                ALTER TABLE jobs ADD COLUMN queue_managed INTEGER NOT NULL DEFAULT 0;
                CREATE TABLE job_checkpoints (
                    job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                    source TEXT NOT NULL,
                    chunk_index INTEGER NOT NULL,
                    start_ms INTEGER NOT NULL,
                    end_ms INTEGER NOT NULL,
                    speaker_label TEXT NOT NULL,
                    text TEXT,
                    PRIMARY KEY(job_id, source, chunk_index)
                );
                CREATE TABLE job_checkpoint_metadata (
                    job_id INTEGER PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
                    identity_json TEXT NOT NULL,
                    diarization_json TEXT NOT NULL
                );
                CREATE INDEX idx_jobs_queue ON jobs(queue_managed, status, id);
            "#,
            )?;
        }
        if version < 8 {
            Self::apply_migration(
                &mut connection,
                8,
                "ALTER TABLE jobs ADD COLUMN phase TEXT NOT NULL DEFAULT 'queued';",
            )?;
        }
        if version < 9 {
            Self::apply_migration(&mut connection, 9, &crate::snapshots::outbox_schema())?;
        }
        if version < 10 {
            let migration = format!("{FTS_SCHEMA}\n{FTS_BACKFILL}");
            Self::apply_migration(&mut connection, 10, &migration)?;
        }
        if version < 11 {
            let migration = format!(
                "{SCHEMA_11}\n{}",
                crate::snapshots::meeting_outbox_triggers("meeting_participants")
            );
            Self::apply_migration(&mut connection, 11, &migration)?;
        }
        if version < 12 {
            let migration = format!(
                "CREATE TABLE speaker_profiles (
                    meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
                    version_id INTEGER NOT NULL REFERENCES transcript_versions(id) ON DELETE CASCADE,
                    source TEXT NOT NULL, label TEXT NOT NULL, color TEXT NOT NULL, notes TEXT NOT NULL,
                    PRIMARY KEY(version_id, source, label)
                );\n{}",
                crate::snapshots::meeting_outbox_triggers("speaker_profiles")
            );
            Self::apply_migration(&mut connection, 12, &migration)?;
        }
        if version < 13 {
            Self::apply_migration(
                &mut connection,
                13,
                "ALTER TABLE meetings ADD COLUMN automatic_diarization INTEGER NOT NULL DEFAULT 1;
                 ALTER TABLE meetings ADD COLUMN expected_remote_speakers INTEGER;",
            )?;
        }
        if version < 14 {
            Self::apply_migration(&mut connection, 14,
                "ALTER TABLE meeting_participants ADD COLUMN speaker_version INTEGER REFERENCES transcript_versions(id) ON DELETE SET NULL;
                 ALTER TABLE meeting_participants ADD COLUMN speaker_source TEXT;
                 ALTER TABLE meeting_participants ADD COLUMN speaker_label TEXT;")?;
        }
        // Automatic processing applies only to recordings started after this
        // setting is initialized or re-enabled, never to a pre-existing library.
        connection.execute(
            "INSERT OR IGNORE INTO settings(key,value) VALUES ('automatic_transcription_since',?1)",
            [current_time_ms()?.to_string()],
        )?;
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

    pub(crate) fn update_capture_status(&self, metadata: &MeetingMetadata) -> Result<String> {
        // Wall-clock end time is recorded when capture stops; duration_ms stays the captured (active) length.
        Ok(self.connection.query_row(
            "UPDATE meetings SET status=?2, duration_ms=?3, active_duration_ms=?3, app_version=?4,
                ended_at_ms=CASE WHEN ?2='recording' THEN ended_at_ms ELSE ?5 END
             WHERE id=?1 RETURNING title",
            params![
                metadata.meeting_id,
                metadata.status,
                metadata.duration_ms,
                env!("CARGO_PKG_VERSION"),
                current_time_ms()?
            ],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn rename_meeting(&self, meeting_id: &str, title: &str) -> Result<()> {
        let title = title.trim();
        anyhow::ensure!(
            !title.is_empty() && title.chars().count() <= 200,
            "Invalid meeting title"
        );
        let changed = self.connection.execute(
            "UPDATE meetings SET title = ?1 WHERE id = ?2",
            rusqlite::params![title, meeting_id],
        )?;
        anyhow::ensure!(changed == 1, "Meeting not found");
        Ok(())
    }

    pub(crate) fn meeting_notes(&self, id: &str) -> Result<String> {
        Ok(self
            .connection
            .query_row("SELECT notes FROM meetings WHERE id = ?1", [id], |row| {
                row.get(0)
            })?)
    }

    pub(crate) fn save_meeting_notes(&self, id: &str, notes: &str) -> Result<()> {
        anyhow::ensure!(notes.len() <= 100_000, "Notes are too long");
        let changed = self.connection.execute(
            "UPDATE meetings SET notes = ?1 WHERE id = ?2",
            params![notes, id],
        )?;
        anyhow::ensure!(changed == 1, "Meeting not found");
        Ok(())
    }

    pub(crate) fn search_meeting_content(&self, query: &str) -> Result<Vec<SearchHitDto>> {
        let Some(parsed) = crate::search::parse_query(query) else {
            return Ok(Vec::new());
        };
        let result = (|| -> rusqlite::Result<Vec<ScoredSearchHit>> {
            let mut hits = Vec::new();
            match parsed.scope {
                crate::search::Scope::All => {
                    hits.extend(self.search_segment_hits(
                        &format!("text : ({})", parsed.fts),
                        0,
                        "Transcript",
                    )?);
                    hits.extend(self.search_segment_hits(
                        &format!("speaker_label : ({})", parsed.fts),
                        1,
                        "Speaker",
                    )?);
                }
                crate::search::Scope::Speaker => hits.extend(self.search_segment_hits(
                    &format!("speaker_label : ({})", parsed.fts),
                    1,
                    "Speaker",
                )?),
                crate::search::Scope::Transcript => hits.extend(self.search_segment_hits(
                    &format!("text : ({})", parsed.fts),
                    0,
                    "Transcript",
                )?),
                _ => {}
            }

            let meta_kind = match parsed.scope {
                crate::search::Scope::Title => Some("title"),
                crate::search::Scope::Notes => Some("notes"),
                crate::search::Scope::Tag => Some("tag"),
                crate::search::Scope::Marker => Some("marker"),
                crate::search::Scope::All
                | crate::search::Scope::Speaker
                | crate::search::Scope::Transcript => None,
            };
            if !matches!(
                parsed.scope,
                crate::search::Scope::Speaker | crate::search::Scope::Transcript
            ) {
                hits.extend(self.search_meta_hits(&format!("body : ({})", parsed.fts), meta_kind)?);
            }
            Ok(hits)
        })();

        let mut hits = match result {
            Ok(hits) => hits,
            Err(error) if is_fts_query_error(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        hits.sort_by(|left, right| {
            search_hit_priority(&left.hit.kind)
                .cmp(&search_hit_priority(&right.hit.kind))
                .then_with(|| left.rank.total_cmp(&right.rank))
                .then_with(|| left.hit.meeting_id.cmp(&right.hit.meeting_id))
        });
        let mut meeting_ids = HashSet::new();
        hits.retain(|scored| {
            meeting_ids.contains(&scored.hit.meeting_id)
                || (meeting_ids.len() < 200 && meeting_ids.insert(scored.hit.meeting_id.clone()))
        });
        Ok(hits.into_iter().map(|scored| scored.hit).collect())
    }

    fn search_segment_hits(
        &self,
        match_query: &str,
        snippet_column: i64,
        kind: &str,
    ) -> rusqlite::Result<Vec<ScoredSearchHit>> {
        let mut statement = self.connection.prepare(
            "WITH matches AS MATERIALIZED (
                 SELECT s.meeting_id, s.start_ms, s.source, s.speaker_label,
                        snippet(segments_fts, ?2, char(1), char(2), '…', 12) AS snippet,
                        bm25(segments_fts) AS score, segments_fts.rowid AS segment_id
                 FROM segments_fts
                 JOIN segments s ON s.id = segments_fts.rowid
                 JOIN meetings m ON m.id = s.meeting_id
                 WHERE segments_fts MATCH ?1
                   AND m.deleted_at_ms IS NULL
                   AND s.version_id IS m.active_version_id
             ),
             ranked AS (
                 SELECT *, ROW_NUMBER() OVER (
                     PARTITION BY meeting_id ORDER BY score, start_ms, segment_id
                 ) AS meeting_hit_rank
                 FROM matches
             )
             SELECT meeting_id, start_ms, source, speaker_label, snippet, score
             FROM ranked
             WHERE meeting_hit_rank <= 3
             ORDER BY score, meeting_id, start_ms, segment_id",
        )?;
        let rows = statement.query_map(params![match_query, snippet_column], |row| {
            Ok(ScoredSearchHit {
                hit: SearchHitDto {
                    meeting_id: row.get(0)?,
                    kind: kind.to_string(),
                    start_ms: row.get(1)?,
                    source: row.get(2)?,
                    speaker: row.get(3)?,
                    snippet: row.get(4)?,
                },
                rank: row.get(5)?,
            })
        })?;
        rows.collect()
    }

    fn search_meta_hits(
        &self,
        match_query: &str,
        kind_filter: Option<&str>,
    ) -> rusqlite::Result<Vec<ScoredSearchHit>> {
        let mut statement = self.connection.prepare(
            "WITH matches AS MATERIALIZED (
                 SELECT f.meeting_id, f.kind, CAST(f.start_ms AS INTEGER) AS start_ms,
                        f.ref_id, snippet(meta_fts, 4, char(1), char(2), '…', 12) AS snippet,
                        bm25(meta_fts) AS score
                 FROM meta_fts f
                 JOIN meetings m ON m.id = f.meeting_id
                 WHERE meta_fts MATCH ?1
                   AND m.deleted_at_ms IS NULL
                   AND (?2 IS NULL OR f.kind = ?2)
             ),
             ranked AS (
                 SELECT *, ROW_NUMBER() OVER (
                     PARTITION BY meeting_id ORDER BY score, kind, start_ms, ref_id
                 ) AS meeting_hit_rank
                 FROM matches
             )
             SELECT meeting_id, kind, start_ms, snippet, score
             FROM ranked
             WHERE meeting_hit_rank <= 3
             ORDER BY score",
        )?;
        let rows = statement.query_map(params![match_query, kind_filter], |row| {
            let kind: String = row.get(1)?;
            Ok(ScoredSearchHit {
                hit: SearchHitDto {
                    meeting_id: row.get(0)?,
                    kind: match kind.as_str() {
                        "title" => "Title".to_string(),
                        "notes" => "Notes".to_string(),
                        "tag" => "Tag".to_string(),
                        "marker" => "Marker".to_string(),
                        _ => kind,
                    },
                    start_ms: row.get(2)?,
                    source: None,
                    speaker: None,
                    snippet: row.get(3)?,
                },
                rank: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub(crate) fn rebuild_search_index(&self) -> Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute_batch(FTS_BACKFILL)?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn list_meeting_tags(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.connection.prepare("SELECT mt.meeting_id, t.name FROM meeting_tags mt JOIN tags t ON t.id = mt.tag_id JOIN meetings m ON m.id = mt.meeting_id WHERE m.deleted_at_ms IS NULL ORDER BY t.name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn add_meeting_tag(&mut self, meeting_id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        anyhow::ensure!(
            !name.is_empty() && name.chars().count() <= 50,
            "Invalid tag name"
        );
        let tx = self.connection.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM meetings WHERE id=?1 AND deleted_at_ms IS NULL)",
            [meeting_id],
            |row| row.get(0),
        )?;
        anyhow::ensure!(exists, "Meeting not found");
        tx.execute("INSERT INTO tags(name) SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM tags WHERE name = ?1 COLLATE NOCASE)", [name])?;
        tx.execute("INSERT OR IGNORE INTO meeting_tags(meeting_id, tag_id) SELECT ?1, id FROM tags WHERE name = ?2 COLLATE NOCASE LIMIT 1", params![meeting_id, name])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn remove_meeting_tag(&self, meeting_id: &str, name: &str) -> Result<()> {
        self.connection.execute("DELETE FROM meeting_tags WHERE meeting_id=?1 AND tag_id IN (SELECT id FROM tags WHERE name=?2)", params![meeting_id, name])?;
        Ok(())
    }

    pub(crate) fn recording_details(
        &self,
        meeting: &str,
    ) -> Result<crate::models::RecordingDetails> {
        let mut details = self.connection.query_row(
            "SELECT mic_device,sys_device,ended_at_ms,active_duration_ms,app_version FROM meetings WHERE id=?1 AND deleted_at_ms IS NULL",
            [meeting], |r| Ok(crate::models::RecordingDetails {
                microphone_device: r.get(0)?, system_device: r.get(1)?, ended_at_ms: r.get(2)?,
                active_duration_ms: r.get(3)?, app_version: r.get(4)?, sources: Vec::new(), capture_events: Vec::new(),
            }),
        )?;
        let mut stmt = self.connection.prepare(
            "SELECT source,device_name,codec,size_bytes,status,sample_rate,channels,original_size_bytes FROM recording_sources WHERE meeting_id=?1 ORDER BY source",
        )?;
        let rows = stmt.query_map([meeting], |r| {
            Ok(crate::models::RecordingSourceDetails {
                name: r.get(0)?,
                device: r.get(1)?,
                codec: r.get(2)?,
                size_bytes: r.get(3)?,
                status: r.get(4)?,
                sample_rate: r.get(5)?,
                channels: r.get(6)?,
                original_size_bytes: r.get(7)?,
            })
        })?;
        details.sources = rows.collect::<rusqlite::Result<_>>()?;
        let mut stmt = self.connection.prepare(
            "SELECT time_ms,type,detail FROM capture_events WHERE meeting_id=?1 ORDER BY time_ms,id",
        )?;
        let events = stmt.query_map([meeting], |r| {
            Ok(crate::models::CaptureEventDetails {
                time_ms: r.get(0)?,
                kind: r.get(1)?,
                detail: r.get(2)?,
            })
        })?;
        details.capture_events = events.collect::<rusqlite::Result<_>>()?;
        Ok(details)
    }

    // Replaces the capture-log rows so re-running finalization cannot duplicate them.
    // Cleanup-written `audio_removed` rows are owned by another path and are kept.
    pub(crate) fn replace_capture_events(
        &self,
        meeting: &str,
        events: &[(i64, String, String)],
    ) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM capture_events WHERE meeting_id=?1 AND type<>'audio_removed'",
            [meeting],
        )?;
        for (time_ms, kind, detail) in events {
            tx.execute(
                "INSERT INTO capture_events(meeting_id,time_ms,type,detail) VALUES(?1,?2,?3,?4)",
                rusqlite::params![meeting, time_ms, kind, detail],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn meeting_participants(
        &self,
        meeting: &str,
    ) -> Result<Vec<crate::models::MeetingParticipant>> {
        let mut stmt = self.connection.prepare(
            "SELECT name,speaker_version,speaker_source,speaker_label FROM meeting_participants WHERE meeting_id=?1 ORDER BY name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([meeting], |r| {
            let version: Option<i64> = r.get(1)?;
            let source: Option<String> = r.get(2)?;
            let label: Option<String> = r.get(3)?;
            Ok((
                r.get(0)?,
                version.zip(source.zip(label)).map(|(v, (s, l))| (v, s, l)),
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn update_participant(
        &self,
        meeting: &str,
        previous: Option<&str>,
        participant: Option<&crate::models::MeetingParticipant>,
    ) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM meetings WHERE id=?1 AND deleted_at_ms IS NULL)",
            [meeting],
            |r| r.get::<_, bool>(0),
        )?;
        anyhow::ensure!(exists, "Meeting unavailable");
        if let Some((name, link)) = participant {
            let name = name.trim();
            anyhow::ensure!(
                !name.is_empty()
                    && name.chars().count() <= 100
                    && !name.chars().any(char::is_control),
                "Invalid participant name"
            );
            let duplicate = tx.query_row("SELECT EXISTS(SELECT 1 FROM meeting_participants WHERE meeting_id=?1 AND name=?2 COLLATE NOCASE AND name IS NOT ?3)",params![meeting,name,previous],|r|r.get::<_,bool>(0))?;
            anyhow::ensure!(!duplicate, "A participant with that name already exists");
            let (version, source, label) = if let Some((version, source, label)) = link {
                let found = tx.query_row("SELECT EXISTS(SELECT 1 FROM segments WHERE meeting_id=?1 AND version_id=?2 AND source=?3 AND speaker_label=?4)",
                    params![meeting,version,source,label],|r|r.get::<_,bool>(0))?;
                anyhow::ensure!(found, "Speaker is unavailable in that transcript version");
                (Some(*version), Some(source.as_str()), Some(label.as_str()))
            } else {
                (None, None, None)
            };
            if let Some(previous) = previous {
                let changed = tx.execute("UPDATE meeting_participants SET name=?3,speaker_version=?4,speaker_source=?5,speaker_label=?6 WHERE meeting_id=?1 AND name=?2",
                    params![meeting,previous,name,version,source,label])?;
                anyhow::ensure!(changed == 1, "Participant unavailable");
            } else {
                tx.execute("INSERT INTO meeting_participants(meeting_id,name,speaker_version,speaker_source,speaker_label) VALUES(?1,?2,?3,?4,?5)",
                    params![meeting,name,version,source,label])?;
            }
        } else {
            let changed = tx.execute(
                "DELETE FROM meeting_participants WHERE meeting_id=?1 AND name=?2",
                params![meeting, previous],
            )?;
            anyhow::ensure!(changed == 1, "Participant unavailable");
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn library_catalog(&self, kind: &str) -> Result<Vec<(i64, String, String, i64)>> {
        let sql = match kind {
            "project" => "SELECT p.id,p.name,p.color,
                (SELECT COUNT(*) FROM meetings m WHERE m.project_id=p.id AND m.deleted_at_ms IS NULL)
                FROM projects p ORDER BY p.name COLLATE NOCASE,p.id",
            "tag" => "SELECT t.id,t.name,t.color,
                (SELECT COUNT(*) FROM meeting_tags mt JOIN meetings m ON m.id=mt.meeting_id WHERE mt.tag_id=t.id AND m.deleted_at_ms IS NULL)
                FROM tags t ORDER BY t.name COLLATE NOCASE,t.id",
            _ => anyhow::bail!("Invalid catalog"),
        };
        let mut statement = self.connection.prepare(sql)?;
        let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn update_library_catalog(
        &self,
        request: crate::models::LibraryCatalogChange,
    ) -> Result<()> {
        let (table, max) = match request.kind.as_str() {
            "project" => ("projects", 100),
            "tag" => ("tags", 50),
            _ => anyhow::bail!("Invalid catalog"),
        };
        let tx = self.connection.unchecked_transaction()?;
        let exists = |id: i64| {
            tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
                [id],
                |r| r.get::<_, bool>(0),
            )
        };
        if request.action == "save" {
            let name = request.name.trim();
            let color = &request.color;
            anyhow::ensure!(
                !name.is_empty()
                    && name.chars().count() <= max
                    && !name.chars().any(char::is_control),
                "Invalid name"
            );
            anyhow::ensure!(
                color.is_empty()
                    || (color.len() == 7
                        && color.starts_with('#')
                        && color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)),
                "Invalid color"
            );
            let duplicate = tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE name=?1 COLLATE NOCASE AND id IS NOT ?2)"),params![name,request.id],|r|r.get::<_,bool>(0))?;
            anyhow::ensure!(!duplicate, "That name already exists");
            if let Some(id) = request.id {
                anyhow::ensure!(exists(id)?, "Item unavailable");
                tx.execute(
                    &format!("UPDATE {table} SET name=?1,color=?2 WHERE id=?3"),
                    params![name, color, id],
                )?;
            } else {
                tx.execute(
                    &format!("INSERT INTO {table}(name,color) VALUES (?1,?2)"),
                    params![name, color],
                )?;
            }
        } else {
            let id = request.id.context("Select an item")?;
            anyhow::ensure!(exists(id)?, "Item unavailable");
            match (request.kind.as_str(), request.action.as_str()) {
                ("project", "delete") => {
                    tx.execute(
                        "UPDATE meetings SET project_id=NULL WHERE project_id=?1",
                        [id],
                    )?;
                }
                ("tag", "delete") => {}
                (kind, "merge") => {
                    let target = request.target.context("Select a merge destination")?;
                    anyhow::ensure!(id != target && exists(target)?, "Invalid merge destination");
                    if kind == "project" {
                        tx.execute(
                            "UPDATE meetings SET project_id=?2 WHERE project_id=?1",
                            params![id, target],
                        )?;
                    } else {
                        tx.execute(
                            "INSERT OR IGNORE INTO meeting_tags(meeting_id,tag_id)
                            SELECT meeting_id,?2 FROM meeting_tags WHERE tag_id=?1",
                            params![id, target],
                        )?;
                    }
                }
                _ => anyhow::bail!("Invalid catalog action"),
            }
            tx.execute(&format!("DELETE FROM {table} WHERE id=?1"), [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn organize(&mut self, ids: &[String], action: &str, value: &str) -> Result<()> {
        anyhow::ensure!(!ids.is_empty() && ids.len() <= 10_000, "Invalid selection");
        let value = value.trim();
        anyhow::ensure!(
            value.chars().count() <= 100 && !value.chars().any(char::is_control),
            "Invalid name"
        );
        let tx = self.connection.transaction()?;
        if action == "project" && !value.is_empty() {
            tx.execute("INSERT INTO projects(name) SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM projects WHERE name=?1 COLLATE NOCASE)", [value])?;
        }
        if action == "tag" {
            anyhow::ensure!(
                !value.is_empty() && value.chars().count() <= 50,
                "Invalid tag"
            );
            tx.execute("INSERT INTO tags(name) SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM tags WHERE name=?1 COLLATE NOCASE)",[value])?;
        }
        for id in ids {
            let changed = match action {
                "star" | "unstar" => tx.execute("UPDATE meetings SET starred=?2 WHERE id=?1 AND deleted_at_ms IS NULL",params![id,action=="star"])?,
                "project" => tx.execute("UPDATE meetings SET project_id=(SELECT id FROM projects WHERE name=?2 COLLATE NOCASE AND ?2<>'' LIMIT 1) WHERE id=?1 AND deleted_at_ms IS NULL",params![id,value])?,
                "tag" => {
                    anyhow::ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM meetings WHERE id=?1 AND deleted_at_ms IS NULL)",[id],|r|r.get::<_,bool>(0))?, "Missing meeting");
                    tx.execute("INSERT OR IGNORE INTO meeting_tags(meeting_id,tag_id) SELECT ?1,id FROM tags WHERE name=?2 COLLATE NOCASE LIMIT 1",params![id,value])?;
                    continue;
                }
                "trash" => tx.execute("UPDATE meetings SET deleted_at_ms=?2 WHERE id=?1 AND status!='recording' AND deleted_at_ms IS NULL AND NOT EXISTS(SELECT 1 FROM jobs WHERE meeting_id=?1 AND status IN ('running','queued','paused','pausing','cancelling'))",params![id,current_time_ms()?])?,
                "restore" => tx.execute("UPDATE meetings SET deleted_at_ms=NULL WHERE id=?1 AND deleted_at_ms IS NOT NULL",[id])?,
                _ => anyhow::bail!("Unknown library action"),
            };
            anyhow::ensure!(changed == 1, "Meeting unavailable or busy");
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn trash(&self) -> Result<Vec<(String, String)>> {
        let mut stmt=self.connection.prepare("SELECT id,title FROM meetings WHERE deleted_at_ms IS NOT NULL ORDER BY deleted_at_ms DESC")?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn meeting_summaries(&self) -> Result<Vec<MeetingSummaryDto>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, start_time_ms, duration_ms, status, active_version_id,
                    (SELECT COUNT(*) FROM transcript_versions tv WHERE tv.meeting_id = meetings.id),
                    (SELECT name FROM projects WHERE id=meetings.project_id), starred,
                    COALESCE((SELECT language FROM transcript_versions WHERE id=meetings.active_version_id),language),
                    length(trim(notes))>0,
                    (SELECT json_group_array(DISTINCT speaker_label) FROM segments WHERE meeting_id=meetings.id AND version_id=meetings.active_version_id),
                    COALESCE((SELECT SUM(LENGTH(TRIM(text))-LENGTH(REPLACE(TRIM(text),' ',''))+1) FROM segments WHERE meeting_id=meetings.id AND version_id IS meetings.active_version_id AND TRIM(text)<>''),0),
                    MAX(COALESCE(ended_at_ms, start_time_ms+duration_ms), COALESCE((SELECT MAX(created_at_ms) FROM transcript_versions tv WHERE tv.meeting_id=meetings.id),0)),
                    EXISTS(SELECT 1 FROM segments WHERE meeting_id=meetings.id AND version_id IS NULL)
             FROM meetings
             WHERE deleted_at_ms IS NULL ORDER BY start_time_ms DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, bool>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, bool>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, i64>(12)?,
                row.get::<_, i64>(13)?,
                row.get::<_, bool>(14)?,
            ))
        })?;
        let mut meetings = Vec::new();
        for row in rows {
            let (
                meeting_id,
                title,
                start_time_ms,
                duration_ms,
                status,
                active_version_id,
                version_count,
                project,
                starred,
                language,
                has_notes,
                speakers,
                word_count,
                last_modified_ms,
                has_draft,
            ) = row?;
            let latest_job = self
                .connection
                .prepare(
                    "SELECT id, type, status, progress, error FROM jobs WHERE meeting_id=?1 ORDER BY id DESC LIMIT 1",
                )?
                .query_map([&meeting_id], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, f64>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                })?
                .next()
                .transpose()?;
            let transcript_state = if active_version_id.is_some() {
                "ready"
            } else if has_draft {
                "draft"
            } else {
                "none"
            };
            let mut source_statement = self.connection.prepare(
                "SELECT source, file_path, codec, size_bytes FROM recording_sources WHERE meeting_id=?1",
            )?;
            let mut microphone_recording = None;
            let mut system_recording = None;
            let mut total_size_bytes = 0u64;
            let mut audio_codec: Option<String> = None;

            let source_rows = source_statement.query_map([&meeting_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    PathBuf::from(row.get::<_, String>(1)?),
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            for source_row in source_rows {
                let (source, path, codec, size_bytes) = source_row?;
                if path.is_file() {
                    let path_str = path.to_string_lossy().into_owned();
                    let actual_size = std::fs::metadata(&path)
                        .map(|m| m.len())
                        .unwrap_or(size_bytes.max(0) as u64);
                    total_size_bytes = total_size_bytes.saturating_add(actual_size);
                    if audio_codec.is_none() {
                        audio_codec = Some(codec);
                    }
                    match source.as_str() {
                        "microphone" => microphone_recording = Some(path_str),
                        "system" => system_recording = Some(path_str),
                        _ => {}
                    }
                }
            }
            meetings.push(MeetingSummaryDto {
                project,
                starred,
                language,
                has_notes,
                speakers: serde_json::from_str(&speakers)?,
                meeting_id,
                title,
                start_time_ms: start_time_ms as u64,
                duration_ms: duration_ms as u64,
                status,
                microphone_recording,
                system_recording,
                audio_codec,
                total_size_bytes,
                active_version_id,
                version_count: version_count.max(0) as u64,
                word_count: word_count.max(0) as u64,
                last_modified_ms: last_modified_ms.max(0) as u64,
                transcript_state: transcript_state.to_string(),
                job_id: latest_job.as_ref().map(|job| job.0),
                job_type: latest_job.as_ref().map(|job| job.1.clone()),
                job_status: latest_job.as_ref().map(|job| job.2.clone()),
                job_progress: latest_job.as_ref().map_or(0.0, |job| job.3),
                job_error: latest_job.and_then(|job| job.4),
            });
        }
        Ok(meetings)
    }

    pub(crate) fn get_recording_source_paths(
        &self,
        meeting_id: &str,
    ) -> Result<std::collections::HashMap<String, PathBuf>> {
        let mut statement = self
            .connection
            .prepare("SELECT source, file_path FROM recording_sources WHERE meeting_id=?1")?;
        let map = statement
            .query_map([meeting_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    PathBuf::from(row.get::<_, String>(1)?),
                ))
            })?
            .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
        Ok(map)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finalize_recording_source(
        &self,
        meeting_id: &str,
        source: &str,
        file_path: &Path,
        codec: &str,
        size_bytes: u64,
        original_size_bytes: Option<u64>,
        checksum: Option<&str>,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE recording_sources
             SET file_path=?3, codec=?4, size_bytes=?5, original_size_bytes=?6,
                 checksum=?7, status='available'
             WHERE meeting_id=?1 AND source=?2",
            params![
                meeting_id,
                source,
                file_path.to_string_lossy().as_ref(),
                codec,
                size_bytes as i64,
                original_size_bytes.map(|v| v as i64),
                checksum
            ],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_transcript_version(
        &self,
        meeting_id: &str,
        kind: &str,
        reason: &str,
        model_id: Option<&str>,
        model_name: Option<&str>,
        diarization_model_id: Option<&str>,
        requested_speakers: Option<u32>,
        detected_speakers: Option<u32>,
        settings_json: &str,
    ) -> Result<i64> {
        let created_at_ms = current_time_ms()?;
        self.connection.execute(
            "INSERT INTO transcript_versions(
                meeting_id, created_at_ms, reason, snapshot, kind,
                model_id, model_name, diarization_model_id,
                requested_speakers, detected_speakers, settings_json
             ) VALUES (?1, ?2, ?3, '', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                meeting_id,
                created_at_ms,
                reason,
                kind,
                model_id,
                model_name,
                diarization_model_id,
                requested_speakers.map(i64::from),
                detected_speakers.map(i64::from),
                settings_json
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    pub(crate) fn save_edit_version(&self, meeting: &str, source: i64, label: &str) -> Result<i64> {
        let label = label.trim();
        anyhow::ensure!(
            !label.is_empty() && label.chars().count() <= 100,
            "Enter a version name of up to 100 characters"
        );
        let tx = self.connection.unchecked_transaction()?;
        let added = tx.execute(
            "INSERT INTO transcript_versions(meeting_id, created_at_ms, reason, snapshot, kind, model_id, model_name, diarization_model_id, requested_speakers, detected_speakers, settings_json)
             SELECT v.meeting_id, ?3, ?4, v.snapshot, 'edit', v.model_id, v.model_name, v.diarization_model_id, v.requested_speakers, v.detected_speakers, v.settings_json
             FROM transcript_versions v JOIN meetings m ON m.id=v.meeting_id
             WHERE v.meeting_id=?1 AND v.id=?2 AND m.deleted_at_ms IS NULL AND m.status!='recording'",
            params![meeting, source, current_time_ms()?, label],
        )?;
        anyhow::ensure!(added == 1, "Transcript version unavailable");
        let id = tx.last_insert_rowid();
        tx.execute("INSERT INTO segments(meeting_id, version_id, source, speaker_id, speaker_label, start_ms, end_ms, text, original_text, confidence, is_edited, words_json)
                    SELECT meeting_id, ?3, source, speaker_id, speaker_label, start_ms, end_ms, text, original_text, confidence, is_edited, words_json
                    FROM segments WHERE meeting_id=?1 AND version_id=?2 ORDER BY id", params![meeting, source, id])?;
        tx.execute("INSERT INTO speaker_profiles(meeting_id,version_id,source,label,color,notes)
            SELECT meeting_id,?3,source,label,color,notes FROM speaker_profiles WHERE meeting_id=?1 AND version_id=?2",
            params![meeting, source, id])?;
        tx.execute(
            "UPDATE meetings SET active_version_id=?2 WHERE id=?1",
            params![meeting, id],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub(crate) fn delete_previous_transcript_version(
        &self,
        meeting: &str,
        version: i64,
    ) -> Result<()> {
        let removed = self.connection.execute(
            "DELETE FROM transcript_versions WHERE meeting_id=?1 AND id=?2
             AND EXISTS(SELECT 1 FROM meetings WHERE id=?1 AND active_version_id<>?2 AND deleted_at_ms IS NULL AND status!='recording')",
            params![meeting, version],
        )?;
        anyhow::ensure!(
            removed == 1,
            "Only an inactive transcript version can be deleted"
        );
        Ok(())
    }

    pub(crate) fn insert_segment(
        &self,
        meeting_id: &str,
        version_id: i64,
        segment: &NewSegment,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO segments(
                meeting_id, version_id, source, speaker_label,
                start_ms, end_ms, text, is_edited, words_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
            params![
                meeting_id,
                version_id,
                segment.source,
                segment.speaker_label,
                segment.start_ms as i64,
                segment.end_ms as i64,
                segment.text,
                segment.words_json
            ],
        )?;
        Ok(())
    }

    pub(crate) fn set_active_transcript_version(
        &self,
        meeting_id: &str,
        version_id: i64,
    ) -> Result<()> {
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_versions WHERE id=?1 AND meeting_id=?2)",
            params![version_id, meeting_id],
            |row| row.get(0),
        )?;
        if !exists {
            anyhow::bail!(
                "transcript version {version_id} does not belong to meeting {meeting_id}"
            );
        }
        self.connection.execute(
            "UPDATE meetings SET active_version_id=?2 WHERE id=?1",
            params![meeting_id, version_id],
        )?;
        Ok(())
    }

    pub(crate) fn set_active_version_if_unset(
        &self,
        meeting_id: &str,
        version_id: i64,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE meetings SET active_version_id=?2 WHERE id=?1 AND active_version_id IS NULL",
            params![meeting_id, version_id],
        )?;
        Ok(())
    }

    pub(crate) fn list_transcript_versions(
        &self,
        meeting_id: &str,
    ) -> Result<Vec<TranscriptVersionDto>> {
        let mut stmt = self.connection.prepare(
            "SELECT tv.id, tv.meeting_id, tv.created_at_ms, tv.kind, tv.reason,
                    tv.model_id, tv.model_name, tv.diarization_model_id,
                    tv.requested_speakers, tv.detected_speakers,
                    (SELECT COUNT(*) FROM segments s WHERE s.version_id = tv.id)
             FROM transcript_versions tv
             WHERE tv.meeting_id = ?1
             ORDER BY tv.created_at_ms DESC, tv.id DESC",
        )?;
        let rows = stmt
            .query_map([meeting_id], |row| {
                Ok(TranscriptVersionDto {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    created_at_ms: row.get::<_, i64>(2)?.max(0) as u64,
                    kind: row.get(3)?,
                    reason: row.get(4)?,
                    model_id: row.get(5)?,
                    model_name: row.get(6)?,
                    diarization_model_id: row.get(7)?,
                    requested_speakers: row.get::<_, Option<i64>>(8)?.map(|v| v.max(0) as u32),
                    detected_speakers: row.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u32),
                    segment_count: row.get::<_, i64>(10)?.max(0) as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn save_speaker_profile(
        &self,
        meeting: &str,
        version: i64,
        source: &str,
        label: &str,
        color: &str,
        notes: &str,
    ) -> Result<()> {
        anyhow::ensure!(
            color.len() == 7
                && color.starts_with('#')
                && color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit),
            "Invalid speaker color"
        );
        anyhow::ensure!(
            notes.chars().count() <= 4000,
            "Speaker notes must be at most 4,000 characters"
        );
        let changed = self.connection.execute(
            "INSERT INTO speaker_profiles(meeting_id,version_id,source,label,color,notes)
             SELECT ?1,?2,?3,?4,?5,?6 WHERE EXISTS(SELECT 1 FROM segments s JOIN meetings m ON m.id=s.meeting_id
                WHERE s.meeting_id=?1 AND s.version_id=?2 AND s.source=?3 AND s.speaker_label=?4 AND m.deleted_at_ms IS NULL)
             ON CONFLICT(version_id,source,label) DO UPDATE SET color=excluded.color,notes=excluded.notes",
             params![meeting,version,source,label,color,notes],
        )?;
        anyhow::ensure!(changed == 1, "Speaker is no longer in this version");
        Ok(())
    }

    pub(crate) fn reassign_speaker_range(
        &self,
        meeting: &str,
        version: i64,
        source: &str,
        start: i64,
        end: i64,
        speaker: &str,
    ) -> Result<usize> {
        let speaker = speaker.trim();
        anyhow::ensure!(
            start >= 0 && end > start && matches!(source, "microphone" | "system"),
            "Invalid time range or audio source"
        );
        anyhow::ensure!(
            !speaker.is_empty()
                && speaker.chars().count() <= 100
                && !speaker.chars().any(char::is_control),
            "Invalid speaker name"
        );
        let count = self.connection.execute(
            "UPDATE segments SET speaker_label=?6, speaker_id=NULL
             WHERE meeting_id=?1 AND version_id=?2 AND source=?3 AND start_ms<?5 AND end_ms>?4
               AND speaker_label<>?6 AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=?1 AND m.deleted_at_ms IS NULL)",
            params![meeting, version, source, start, end, speaker],
        )?;
        Ok(count)
    }

    pub(crate) fn reassign_segment_speaker(
        &self,
        meeting_id: &str,
        version_id: i64,
        segment_id: i64,
        speaker: &str,
    ) -> Result<()> {
        let changed = self.connection.execute(
            "UPDATE segments SET speaker_label=?1 WHERE meeting_id=?2 AND version_id=?3 AND id=?4 AND EXISTS (SELECT 1 FROM segments target WHERE target.meeting_id=?2 AND target.version_id=?3 AND target.source=segments.source AND target.speaker_label=?1)",
            params![speaker, meeting_id, version_id, segment_id],
        )?;
        anyhow::ensure!(changed == 1, "Segment or target speaker not found");
        Ok(())
    }

    pub(crate) fn merge_transcript_speakers(
        &self,
        meeting_id: &str,
        version_id: i64,
        source: &str,
        from: &str,
        into: &str,
    ) -> Result<()> {
        anyhow::ensure!(
            !from.is_empty() && !into.is_empty() && from != into,
            "Invalid speaker merge"
        );
        let transaction = self.connection.unchecked_transaction()?;
        let changed = transaction.execute(
            "UPDATE segments SET speaker_label=?1 WHERE meeting_id=?2 AND version_id=?3 AND source=?4 AND speaker_label=?5 AND EXISTS (SELECT 1 FROM segments target WHERE target.meeting_id=?2 AND target.version_id=?3 AND target.source=?4 AND target.speaker_label=?1)",
            params![into, meeting_id, version_id, source, from],
        )?;
        anyhow::ensure!(changed > 0, "Source or target speaker not found");
        transaction.execute("UPDATE meeting_participants SET speaker_label=?1 WHERE meeting_id=?2 AND speaker_version=?3 AND speaker_source=?4 AND speaker_label=?5",
            params![into,meeting_id,version_id,source,from])?;
        transaction.execute("UPDATE OR IGNORE speaker_profiles SET label=?1 WHERE meeting_id=?2 AND version_id=?3 AND source=?4 AND label=?5",
            params![into,meeting_id,version_id,source,from])?;
        transaction.execute("DELETE FROM speaker_profiles WHERE meeting_id=?1 AND version_id=?2 AND source=?3 AND label=?4",
            params![meeting_id,version_id,source,from])?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn rename_transcript_speaker(
        &mut self,
        meeting_id: &str,
        version_id: i64,
        source: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<()> {
        let name = new_name.trim();
        anyhow::ensure!(
            !name.is_empty() && name.chars().count() <= 100,
            "Invalid speaker name"
        );
        anyhow::ensure!(
            !source.is_empty() && !old_name.is_empty(),
            "Invalid speaker"
        );
        let tx = self.connection.transaction()?;
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM segments WHERE meeting_id=?1 AND version_id=?2 AND speaker_label=?3 AND NOT (source=?4 AND speaker_label=?5))", params![meeting_id, version_id, name, source, old_name], |r| r.get(0))?;
        anyhow::ensure!(!exists, "Speaker name already used");
        let changed = tx.execute("UPDATE segments SET speaker_label=?1 WHERE meeting_id=?2 AND version_id=?3 AND source=?4 AND speaker_label=?5", params![name, meeting_id, version_id, source, old_name])?;
        anyhow::ensure!(changed > 0, "Speaker not found");
        tx.execute("UPDATE meeting_participants SET speaker_label=?1 WHERE meeting_id=?2 AND speaker_version=?3 AND speaker_source=?4 AND speaker_label=?5",
            params![name,meeting_id,version_id,source,old_name])?;
        tx.execute("UPDATE OR REPLACE speaker_profiles SET label=?1 WHERE meeting_id=?2 AND version_id=?3 AND source=?4 AND label=?5",
            params![name, meeting_id, version_id, source, old_name])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn edit_transcript_segment(
        &self,
        meeting_id: &str,
        version_id: i64,
        segment_id: i64,
        text: Option<&str>,
    ) -> Result<()> {
        if let Some(value) = text {
            anyhow::ensure!(
                !value.trim().is_empty() && value.len() <= 100_000,
                "Invalid transcript text"
            );
            let changed = self.connection.execute("UPDATE segments SET original_text = COALESCE(original_text, text), text = ?1, is_edited = CASE WHEN ?1 = COALESCE(original_text, text) THEN 0 ELSE 1 END WHERE meeting_id = ?2 AND version_id = ?3 AND id = ?4", params![value, meeting_id, version_id, segment_id])?;
            anyhow::ensure!(changed == 1, "Segment not found");
        } else {
            let changed = self.connection.execute("UPDATE segments SET text = original_text, is_edited = 0 WHERE meeting_id = ?1 AND version_id = ?2 AND id = ?3 AND original_text IS NOT NULL", params![meeting_id, version_id, segment_id])?;
            anyhow::ensure!(changed == 1, "Original text not found");
        }
        Ok(())
    }

    pub(crate) fn split_transcript_segment(
        &self,
        meeting: &str,
        version: i64,
        id: i64,
        split: &crate::models::SegmentSplit,
    ) -> Result<()> {
        fn cut(text: &str, point: usize) -> Result<(&str, &str)> {
            let index = text
                .char_indices()
                .nth(point)
                .map(|(index, _)| index)
                .context("Place the cursor inside the segment text")?;
            let (left, right) = text.split_at(index);
            anyhow::ensure!(
                !left.trim().is_empty() && !right.trim().is_empty(),
                "Both parts must contain text"
            );
            Ok((left, right))
        }
        let tx = self.connection.unchecked_transaction()?;
        let (start, end, text, original, words): (i64, i64, String, Option<String>, Option<String>) = tx.query_row(
            "SELECT s.start_ms,s.end_ms,s.text,s.original_text,s.words_json FROM segments s JOIN meetings m ON m.id=s.meeting_id
             WHERE s.meeting_id=?1 AND s.version_id=?2 AND s.id=?3 AND m.deleted_at_ms IS NULL",
             params![meeting,version,id],
             |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
        )?;
        anyhow::ensure!(
            split.at_ms > start && split.at_ms < end,
            "Split time must be inside the segment"
        );
        anyhow::ensure!(
            split.expected_text == text,
            "The segment changed. Reload it and try again"
        );
        let (left, right) = cut(&text, split.text_offset)?;
        let (left_original, right_original) = if let Some(original) = original.as_deref() {
            let point = if original == text {
                split.text_offset
            } else {
                split
                    .original_offset
                    .context("Choose where to split the original wording")?
            };
            let (left, right) = cut(original, point)?;
            (Some(left), Some(right))
        } else {
            (None, None)
        };
        let (left_words, right_words) = if let Some(words) = words {
            let words: Vec<serde_json::Value> =
                serde_json::from_str(&words).context("Invalid segment word timings")?;
            let (left, right): (Vec<_>, Vec<_>) = words.into_iter().partition(|word| {
                let start = word["t0_ms"].as_i64().unwrap_or(split.at_ms);
                let end = word["t1_ms"].as_i64().unwrap_or(start);
                (i128::from(start) + i128::from(end)) / 2 < i128::from(split.at_ms)
            });
            (
                Some(serde_json::to_string(&left)?),
                Some(serde_json::to_string(&right)?),
            )
        } else {
            (None, None)
        };
        tx.execute(
            "INSERT INTO segments(meeting_id,version_id,source,speaker_id,speaker_label,start_ms,end_ms,text,original_text,confidence,is_edited,words_json)
             SELECT meeting_id,version_id,source,speaker_id,speaker_label,?4,end_ms,?5,?6,confidence,?7,?8
             FROM segments WHERE meeting_id=?1 AND version_id=?2 AND id=?3",
             params![meeting,version,id,split.at_ms,right,right_original,right_original.is_some_and(|value| value != right),right_words],
        )?;
        tx.execute("UPDATE segments SET end_ms=?4,text=?5,original_text=?6,is_edited=?7,words_json=?8 WHERE meeting_id=?1 AND version_id=?2 AND id=?3",
            params![meeting,version,id,split.at_ms,left,left_original,left_original.is_some_and(|value| value != left),left_words])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn edit_transcript_batch(
        &self,
        meeting_id: &str,
        version_id: i64,
        changes: &[(i64, Option<String>)],
    ) -> Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        for (id, text) in changes {
            self.edit_transcript_segment(meeting_id, version_id, *id, text.as_deref())?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn revert_transcript(&self, meeting_id: &str, version_id: i64) -> Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        let exists = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_versions v JOIN meetings m ON m.id=v.meeting_id WHERE v.id=?1 AND m.id=?2 AND m.deleted_at_ms IS NULL)",
            params![version_id, meeting_id], |row| row.get::<_, bool>(0),
        )?;
        anyhow::ensure!(exists, "Transcript version not found");
        transaction.execute(
            "UPDATE segments SET text=original_text, is_edited=0 WHERE meeting_id=?1 AND version_id=?2 AND is_edited=1 AND original_text IS NOT NULL",
            params![meeting_id, version_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn get_meeting_transcript(
        &self,
        meeting_id: &str,
        requested_version_id: Option<i64>,
    ) -> Result<TranscriptDetailDto> {
        let active_version_id: Option<i64> = self
            .connection
            .query_row(
                "SELECT active_version_id FROM meetings WHERE id=?1 AND deleted_at_ms IS NULL",
                [meeting_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        let versions = self.list_transcript_versions(meeting_id)?;
        let selected_version = requested_version_id
            .and_then(|vid| versions.iter().find(|v| v.id == vid).cloned())
            .or_else(|| {
                active_version_id.and_then(|vid| versions.iter().find(|v| v.id == vid).cloned())
            })
            .or_else(|| versions.first().cloned());

        let segments = if let Some(version) = &selected_version {
            let mut stmt = self.connection.prepare(
                "SELECT id, source, speaker_label, start_ms, end_ms, text, is_edited, original_text, words_json
                 FROM segments
                 WHERE meeting_id=?1 AND version_id=?2
                 ORDER BY start_ms ASC, id ASC",
            )?;
            let rows = stmt
                .query_map(params![meeting_id, version.id], |row| {
                    Ok(TranscriptSegmentDto {
                        id: row.get(0)?,
                        source: row.get(1)?,
                        speaker: row.get(2)?,
                        start_ms: row.get::<_, i64>(3)?.max(0) as u64,
                        end_ms: row.get::<_, i64>(4)?.max(0) as u64,
                        text: row.get(5)?,
                        is_edited: row.get(6)?,
                        original_text: row.get(7)?,
                        words_json: row.get(8)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        } else {
            Vec::new()
        };

        let speaker_profiles = if let Some(version) = &selected_version {
            let mut statement = self.connection.prepare("SELECT source,label,color,notes FROM speaker_profiles WHERE meeting_id=?1 AND version_id=?2 ORDER BY source,label")?;
            let rows = statement.query_map(params![meeting_id, version.id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            Some(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        } else {
            None
        };
        Ok(TranscriptDetailDto {
            speaker_profiles,
            meeting_id: meeting_id.to_string(),
            active_version_id,
            selected_version,
            versions,
            segments,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn save_retranscription_result(
        &mut self,
        meeting_id: &str,
        job_id: i64,
        model_id: &str,
        model_name: &str,
        diarization_model_id: Option<&str>,
        requested_speakers: Option<u32>,
        detected_speakers: Option<u32>,
        settings_json: &str,
        language: Option<&str>,
        segments: &[NewSegment],
    ) -> Result<i64> {
        let created_at_ms = current_time_ms()?;
        let snapshot = transcript_snapshot(segments);

        let tx = self.connection.transaction()?;
        // Claim completion inside the same transaction as the new transcript.
        // A worker finishing after shutdown or cancellation must not publish it.
        let updated = tx.execute(
            "UPDATE jobs SET status='completed', progress=1.0, error=NULL WHERE id=?1 AND meeting_id=?2 AND status='running'",
            params![job_id, meeting_id],
        )?;
        anyhow::ensure!(updated == 1, "job is no longer running");
        tx.execute(
            "INSERT INTO transcript_versions(
                meeting_id, created_at_ms, reason, snapshot, kind,
                model_id, model_name, diarization_model_id,
                requested_speakers, detected_speakers, settings_json, language
             ) VALUES (?1, ?2, 'retranscribe', ?3, 'retranscribe', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                meeting_id,
                created_at_ms,
                snapshot,
                model_id,
                model_name,
                diarization_model_id,
                requested_speakers.map(i64::from),
                detected_speakers.map(i64::from),
                settings_json,
                language
            ],
        )?;
        let version_id = tx.last_insert_rowid();
        insert_version_segments(&tx, meeting_id, version_id, segments)?;

        tx.execute(
            "UPDATE meetings SET active_version_id=?2 WHERE id=?1",
            params![meeting_id, version_id],
        )?;
        tx.execute("DELETE FROM job_checkpoints WHERE job_id=?1", [job_id])?;
        tx.execute(
            "DELETE FROM job_checkpoint_metadata WHERE job_id=?1",
            [job_id],
        )?;
        #[cfg(test)]
        crate::acceptance::interrupt("publishing");
        tx.commit()?;
        Ok(version_id)
    }

    /// Publishes relabeled segments as a new version derived from the active one, without
    /// changing its ASR model or settings.
    pub(crate) fn save_diarization_result(
        &mut self,
        meeting_id: &str,
        job_id: i64,
        diarization_model_id: &str,
        detected_speakers: Option<u32>,
        analysis: &serde_json::Value,
        segments: &[NewSegment],
    ) -> Result<i64> {
        let created_at_ms = current_time_ms()?;
        let snapshot = transcript_snapshot(segments);

        let tx = self.connection.transaction()?;
        let updated = tx.execute(
            "UPDATE jobs SET status='completed', progress=1.0, error=NULL WHERE id=?1 AND meeting_id=?2 AND status='running'",
            params![job_id, meeting_id],
        )?;
        anyhow::ensure!(updated == 1, "job is no longer running");
        let inserted = tx.execute(
            "INSERT INTO transcript_versions(
                meeting_id, created_at_ms, reason, snapshot, kind,
                model_id, model_name, diarization_model_id,
                requested_speakers, detected_speakers, settings_json, language
             )
             SELECT v.meeting_id, ?2, 'diarize', ?3, 'diarize',
                v.model_id, v.model_name, ?4, json_extract(?6,'$.expected_speakers'), ?5,
                json_set(CASE WHEN json_valid(v.settings_json) THEN v.settings_json ELSE '{}' END, '$.speaker_analysis', json(?6)), v.language
             FROM transcript_versions v JOIN meetings m ON m.active_version_id=v.id
             WHERE m.id=?1",
            params![
                meeting_id,
                created_at_ms,
                snapshot,
                diarization_model_id,
                detected_speakers.map(i64::from),
                analysis.to_string()
            ],
        )?;
        anyhow::ensure!(inserted == 1, "meeting has no transcript to relabel");
        let version_id = tx.last_insert_rowid();
        insert_version_segments(&tx, meeting_id, version_id, segments)?;
        // Relabeling leaves edited segments intact. Preserve their original wording
        // in the new version so Revert still works after speaker identification.
        tx.execute(
            "UPDATE segments AS target SET (original_text,is_edited) = (
                SELECT old.original_text,old.is_edited FROM segments old JOIN meetings m ON m.active_version_id=old.version_id
                WHERE m.id=?1 AND old.source=target.source AND old.start_ms=target.start_ms
                AND old.end_ms=target.end_ms AND old.text=target.text AND old.speaker_label=target.speaker_label
                AND old.is_edited=1 ORDER BY old.id LIMIT 1
             ) WHERE target.meeting_id=?1 AND target.version_id=?2 AND EXISTS (
                SELECT 1 FROM segments old JOIN meetings m ON m.active_version_id=old.version_id
                WHERE m.id=?1 AND old.source=target.source AND old.start_ms=target.start_ms
                AND old.end_ms=target.end_ms AND old.text=target.text AND old.speaker_label=target.speaker_label AND old.is_edited=1
             )", params![meeting_id,version_id],
        )?;
        tx.execute(
            "INSERT INTO speaker_profiles (meeting_id,version_id,source,label,color,notes)
             SELECT p.meeting_id,?2,p.source,p.label,p.color,p.notes
             FROM speaker_profiles p JOIN meetings m ON m.active_version_id=p.version_id
             WHERE m.id=?1 AND p.source='microphone'",
            params![meeting_id, version_id],
        )?;
        tx.execute(
            "UPDATE meetings SET active_version_id=?2 WHERE id=?1",
            params![meeting_id, version_id],
        )?;
        tx.execute("DELETE FROM job_checkpoints WHERE job_id=?1", [job_id])?;
        tx.execute(
            "DELETE FROM job_checkpoint_metadata WHERE job_id=?1",
            [job_id],
        )?;
        tx.commit()?;
        Ok(version_id)
    }

    /// Segments of the active transcript version, with whether a user edited them.
    pub(crate) fn active_version_segments(&self, meeting_id: &str) -> Result<Vec<VersionSegment>> {
        let mut statement = self.connection.prepare(
            "SELECT s.source, s.speaker_label, s.start_ms, s.end_ms, s.text, s.is_edited, s.words_json
             FROM segments s JOIN meetings m ON m.active_version_id=s.version_id
             WHERE m.id=?1 ORDER BY s.start_ms, s.id",
        )?;
        let rows = statement.query_map([meeting_id], |row| {
            Ok(VersionSegment {
                segment: NewSegment {
                    source: row.get(0)?,
                    speaker_label: row.get(1)?,
                    start_ms: row.get::<_, i64>(2)?.max(0) as u64,
                    end_ms: row.get::<_, i64>(3)?.max(0) as u64,
                    text: row.get(4)?,
                    words_json: row.get(6)?,
                },
                is_edited: row.get::<_, i64>(5)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Speaker turns `(speaker_id, t0_ms, t1_ms)` stored by the active version's last
    /// identification run. Empty when that version was never diarized.
    pub(crate) fn active_speaker_turns(&self, meeting_id: &str) -> Result<Vec<(i32, i64, i64)>> {
        let settings: Option<String> = self
            .connection
            .query_row(
                "SELECT v.settings_json FROM transcript_versions v JOIN meetings m ON m.active_version_id=v.id WHERE m.id=?1",
                [meeting_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(settings) = settings else {
            return Ok(Vec::new());
        };
        let value: serde_json::Value = serde_json::from_str(&settings).unwrap_or_default();
        let turns = value
            .pointer("/speaker_analysis/turns")
            .cloned()
            .unwrap_or_default();
        Ok(serde_json::from_value(turns).unwrap_or_default())
    }

    pub(crate) fn recover_abandoned_jobs(&self) -> Result<usize> {
        Ok(self.connection.execute(
            "UPDATE jobs SET status='interrupted', error='Processing stopped unexpectedly' WHERE status='running' AND type IN ('retranscribe','diarize') AND has_process_lease=1", [],
        )?)
    }

    pub(crate) fn meeting_jobs(
        &self,
        meeting_id: &str,
    ) -> Result<Vec<(i64, String, String, f64, Option<String>, bool, Option<i64>)>> {
        let mut statement = self.connection.prepare(
            "SELECT j.id, j.type, j.status, j.progress, j.error, j.request_json IS NOT NULL, CASE WHEN j.status='queued' AND j.queue_managed=1 THEN (SELECT COUNT(*) FROM jobs q WHERE q.queue_managed=1 AND q.status='queued' AND q.id<=j.id) ELSE NULL END FROM jobs j WHERE j.meeting_id=?1 ORDER BY j.id DESC LIMIT 50"
        )?;
        let rows = statement.query_map([meeting_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn processing_queue(&self) -> Result<Vec<QueueJob>> {
        let mut statement = self.connection.prepare(
            "SELECT j.id,j.meeting_id,m.title,j.status,j.phase,j.progress,j.error, CASE WHEN j.status='queued' THEN (SELECT COUNT(*) FROM jobs q WHERE q.queue_managed=1 AND q.status='queued' AND q.id<=j.id) ELSE NULL END, j.type FROM jobs j JOIN meetings m ON m.id=j.meeting_id WHERE j.queue_managed=1 ORDER BY CASE WHEN j.status IN ('running','pausing','cancelling') THEN 0 WHEN j.status='queued' THEN 1 WHEN j.status IN ('paused','interrupted') THEN 2 ELSE 3 END, CASE WHEN j.status='queued' THEN j.id ELSE -j.id END LIMIT 200"
        )?;
        let rows = statement.query_map([], |row| {
            Ok(QueueJob {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                meeting_title: row.get(2)?,
                status: row.get(3)?,
                phase: row.get(4)?,
                progress: row.get(5)?,
                error: row.get(6)?,
                position: row.get(7)?,
                job_type: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn create_job(
        &self,
        meeting_id: &str,
        job_type: &str,
        request_json: Option<&str>,
    ) -> Result<i64> {
        let created_at_ms = current_time_ms()?;
        self.connection.execute(
            "INSERT INTO jobs(meeting_id, type, status, progress, attempts, created_at_ms, request_json, has_process_lease)
             VALUES (?1, ?2, 'running', 0.0, 1, ?3, ?4, 1)",
            params![meeting_id, job_type, created_at_ms, request_json],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    pub(crate) fn add_marker(&self, meeting_id: &str, time_ms: u64, note: &str) -> Result<i64> {
        anyhow::ensure!(note.chars().count() <= 500, "marker note is too long");
        let time_ms = i64::try_from(time_ms)?;
        let changed = self.connection.execute(
            "INSERT INTO markers(meeting_id,time_ms,note) SELECT id,?2,?3 FROM meetings WHERE id=?1 AND status='recording' AND deleted_at_ms IS NULL",
            params![meeting_id, time_ms, note.trim()],
        )?;
        anyhow::ensure!(changed == 1, "recording is no longer active");
        Ok(self.connection.last_insert_rowid())
    }

    pub(crate) fn meeting_markers(&self, meeting_id: &str) -> Result<Vec<(i64, u64, String)>> {
        let mut stmt = self.connection.prepare(
            "SELECT id,time_ms,note FROM markers WHERE meeting_id=?1 ORDER BY time_ms,id",
        )?;
        let rows = stmt.query_map([meeting_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Marker edits from the saved-recording view; live markers use `add_marker` instead.
    pub(crate) fn add_saved_marker(
        &self,
        meeting_id: &str,
        time_ms: u64,
        note: &str,
    ) -> Result<i64> {
        anyhow::ensure!(note.chars().count() <= 500, "marker note is too long");
        let time_ms = i64::try_from(time_ms)?;
        let changed = self.connection.execute(
            "INSERT INTO markers(meeting_id,time_ms,note) SELECT id,?2,?3 FROM meetings WHERE id=?1 AND status<>'recording' AND deleted_at_ms IS NULL",
            params![meeting_id, time_ms, note.trim()],
        )?;
        anyhow::ensure!(changed == 1, "recording is unavailable");
        Ok(self.connection.last_insert_rowid())
    }

    pub(crate) fn rename_saved_marker(
        &self,
        meeting_id: &str,
        marker_id: i64,
        note: &str,
    ) -> Result<()> {
        anyhow::ensure!(note.chars().count() <= 500, "marker note is too long");
        let changed = self.connection.execute(
            "UPDATE markers SET note=?3 WHERE id=?2 AND meeting_id=?1 AND EXISTS(SELECT 1 FROM meetings WHERE id=?1 AND status<>'recording' AND deleted_at_ms IS NULL)",
            params![meeting_id, marker_id, note.trim()],
        )?;
        anyhow::ensure!(changed == 1, "marker not found");
        Ok(())
    }

    pub(crate) fn delete_saved_marker(&self, meeting_id: &str, marker_id: i64) -> Result<()> {
        let changed = self.connection.execute(
            "DELETE FROM markers WHERE id=?2 AND meeting_id=?1 AND EXISTS(SELECT 1 FROM meetings WHERE id=?1 AND status<>'recording' AND deleted_at_ms IS NULL)",
            params![meeting_id, marker_id],
        )?;
        anyhow::ensure!(changed == 1, "marker not found");
        Ok(())
    }

    pub(crate) fn recording_hotkeys(&self) -> Result<[u8; 4]> {
        let value: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='recording_hotkeys'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default())
    }

    pub(crate) fn save_recording_hotkeys(&self, bindings: [u8; 4]) -> Result<()> {
        let value = serde_json::to_string(&bindings)?;
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('recording_hotkeys',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [value],
        )?;
        Ok(())
    }

    pub(crate) fn disk_guard_mib(&self) -> Result<(u64, u64)> {
        let saved: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='disk_guard_mib'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match saved {
            Some(value) => {
                let (warning, stop): (u64, u64) = serde_json::from_str(&value)?;
                validate_disk_guard(warning, stop)?;
                Ok((warning, stop))
            }
            None => Ok((DEFAULT_DISK_WARNING_MIB, DEFAULT_DISK_STOP_MIB)),
        }
    }

    pub(crate) fn set_disk_guard_mib(&self, warning: u64, stop: u64) -> Result<()> {
        validate_disk_guard(warning, stop)?;
        let value = serde_json::to_string(&(warning, stop))?;
        self.connection.execute("INSERT INTO settings(key,value) VALUES ('disk_guard_mib',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [value])?;
        Ok(())
    }

    pub(crate) fn default_final_model(&self) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='default_final_model'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn set_default_final_model(&self, id: Option<&str>) -> Result<()> {
        if let Some(id) = id {
            self.connection.execute("INSERT INTO settings(key,value) VALUES ('default_final_model',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [id])?;
        } else {
            self.connection
                .execute("DELETE FROM settings WHERE key='default_final_model'", [])?;
        }
        Ok(())
    }

    pub(crate) fn default_live_model(&self) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='default_live_model'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn set_default_live_model(&self, id: Option<&str>) -> Result<()> {
        if let Some(id) = id {
            self.connection.execute("INSERT INTO settings(key,value) VALUES ('default_live_model',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [id])?;
        } else {
            self.connection
                .execute("DELETE FROM settings WHERE key='default_live_model'", [])?;
        }
        Ok(())
    }

    pub(crate) fn default_vad_model(&self) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='default_vad_model'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn transcription_settings(&self) -> Result<TranscriptionSettings> {
        let read = |key: &str| -> Result<Option<String>> {
            Ok(self
                .connection
                .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                    row.get(0)
                })
                .optional()?)
        };
        let defaults = TranscriptionSettings::default();
        let punctuation = match read("transcription_punctuation")?.as_deref() {
            Some("0") => false,
            Some("1") => true,
            _ => defaults.punctuation,
        };
        let language = read("transcription_language")?.filter(|value| !value.is_empty());
        let vocabulary = vocabulary_from_json(read("custom_vocabulary")?.as_deref())?;
        Ok(TranscriptionSettings {
            preset: read("transcription_preset")?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
            punctuation,
            language,
            vocabulary,
        })
    }

    pub(crate) fn set_transcription_settings(
        &self,
        settings: &TranscriptionSettings,
    ) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        tx.execute("INSERT INTO settings(key,value) VALUES ('transcription_preset',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [serde_json::to_string(&settings.preset)?])?;
        let vocabulary = serde_json::to_string(&settings.vocabulary)?;
        let punctuation = if settings.punctuation { "1" } else { "0" };
        tx.execute("INSERT INTO settings(key,value) VALUES ('transcription_punctuation',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [punctuation])?;
        tx.execute("INSERT INTO settings(key,value) VALUES ('custom_vocabulary',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [vocabulary])?;
        match settings.language.as_deref() {
            Some(language) => {
                tx.execute("INSERT INTO settings(key,value) VALUES ('transcription_language',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [language])?;
            }
            None => {
                tx.execute(
                    "DELETE FROM settings WHERE key='transcription_language'",
                    [],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn meeting_language(&self, meeting_id: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT language FROM meetings WHERE id=?1",
                [meeting_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    pub(crate) fn set_default_vad_model(&self, id: Option<&str>) -> Result<()> {
        if let Some(id) = id {
            self.connection.execute("INSERT INTO settings(key,value) VALUES ('default_vad_model',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [id])?;
        } else {
            self.connection
                .execute("DELETE FROM settings WHERE key='default_vad_model'", [])?;
        }
        Ok(())
    }

    /// Live preview is on unless the user turned it off; capture never depends on it.
    pub(crate) fn live_preview_enabled(&self) -> Result<bool> {
        let value: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='live_preview_enabled'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.as_deref() != Some("0"))
    }

    pub(crate) fn set_live_preview_enabled(&self, enabled: bool) -> Result<()> {
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('live_preview_enabled',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [if enabled { "1" } else { "0" }],
        )?;
        Ok(())
    }

    pub(crate) fn default_diarization_model(&self) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='default_diarization_model'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn set_default_diarization_model(&self, id: Option<&str>) -> Result<()> {
        if let Some(id) = id {
            self.connection.execute("INSERT INTO settings(key,value) VALUES ('default_diarization_model',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [id])?;
        } else {
            self.connection.execute(
                "DELETE FROM settings WHERE key='default_diarization_model'",
                [],
            )?;
        }
        Ok(())
    }

    /// Clears every default role that points at `model_id`. Returns how many were cleared.
    pub(crate) fn clear_default_models_for(&self, model_id: &str) -> Result<usize> {
        Ok(self.connection.execute(
            "DELETE FROM settings WHERE value=?1 AND key IN ('default_final_model','default_live_model','default_vad_model','default_diarization_model')",
            [model_id],
        )?)
    }

    /// True when a queued, running, paused or interrupted job still refers to `model_id`
    /// anywhere in its request, so deleting the file would break that job.
    pub(crate) fn model_referenced_by_active_jobs(&self, model_id: &str) -> Result<bool> {
        let mut statement = self.connection.prepare(
            "SELECT request_json FROM jobs WHERE status IN ('queued','running','pausing','cancelling','paused','interrupted') AND request_json IS NOT NULL",
        )?;
        let requests = statement.query_map([], |row| row.get::<_, String>(0))?;
        for request in requests {
            let value: serde_json::Value = serde_json::from_str(&request?)?;
            if json_contains_string(&value, model_id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Automatic jobs identify speakers unless the user turned this off.
    pub(crate) fn auto_diarize(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT value='1' FROM settings WHERE key='auto_diarize'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(true))
    }

    pub(crate) fn set_auto_diarize(&self, enabled: bool) -> Result<()> {
        self.connection.execute("INSERT INTO settings(key,value) VALUES ('auto_diarize',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [if enabled { "1" } else { "0" }])?;
        Ok(())
    }

    /// Whether closing the main window hides it to the tray (true) or quits the app when idle (false).
    /// Closing during an active recording always hides, regardless of this setting.
    pub(crate) fn close_to_tray(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT value='1' FROM settings WHERE key='close_to_tray'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub(crate) fn set_close_to_tray(&self, enabled: bool) -> Result<()> {
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('close_to_tray',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [if enabled { "1" } else { "0" }],
        )?;
        Ok(())
    }

    pub(crate) fn automatic_transcription_enabled(&self) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT CAST(value AS INTEGER) >= 0 FROM settings WHERE key='automatic_transcription_since'", [], |row| row.get(0),
        )?)
    }

    pub(crate) fn idle_plugged_scheduling(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT value='1' FROM settings WHERE key='idle_plugged_scheduling'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub(crate) fn set_idle_plugged_scheduling(&self, enabled: bool) -> Result<()> {
        self.connection.execute("INSERT INTO settings(key,value) VALUES ('idle_plugged_scheduling',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [if enabled { "1" } else { "0" }])?;
        Ok(())
    }

    pub(crate) fn set_queued_phase(&self, phase: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET phase=?1 WHERE queue_managed=1 AND status='queued' AND phase<>?1",
            [phase],
        )?;
        Ok(())
    }

    pub(crate) fn set_automatic_transcription(&self, enabled: bool) -> Result<()> {
        let since = if enabled { current_time_ms()? } else { -1 };
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('automatic_transcription_since',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [since.to_string()],
        )?;
        Ok(())
    }

    pub(crate) fn pending_automatic_meeting(&self) -> Result<Option<String>> {
        Ok(self.connection.query_row(
            "SELECT m.id FROM meetings m JOIN settings s ON s.key='automatic_transcription_since' WHERE CAST(s.value AS INTEGER)>=0 AND m.start_time_ms>=CAST(s.value AS INTEGER) AND m.status='completed' AND m.deleted_at_ms IS NULL AND NOT EXISTS(SELECT 1 FROM capture_events c WHERE c.meeting_id=m.id AND c.type='audio_removed') AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id AND j.type='retranscribe') AND NOT EXISTS(SELECT 1 FROM transcript_versions v WHERE v.meeting_id=m.id AND v.kind='retranscribe') ORDER BY m.start_time_ms,m.id LIMIT 1", [], |row| row.get(0),
        ).optional()?)
    }

    pub(crate) fn pending_automatic_count(&self) -> Result<i64> {
        Ok(self.connection.query_row("SELECT COUNT(*) FROM meetings m JOIN settings s ON s.key='automatic_transcription_since' WHERE CAST(s.value AS INTEGER)>=0 AND m.start_time_ms>=CAST(s.value AS INTEGER) AND m.status='completed' AND m.deleted_at_ms IS NULL AND NOT EXISTS(SELECT 1 FROM capture_events c WHERE c.meeting_id=m.id AND c.type='audio_removed') AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id AND j.type='retranscribe') AND NOT EXISTS(SELECT 1 FROM transcript_versions v WHERE v.meeting_id=m.id AND v.kind='retranscribe')", [], |row| row.get(0))?)
    }

    pub(crate) fn enqueue_automatic_job(
        &self,
        meeting_id: &str,
        request_json: &str,
    ) -> Result<Option<i64>> {
        let changed = self.connection.execute(
            "INSERT INTO jobs(meeting_id,type,status,progress,attempts,created_at_ms,request_json,has_process_lease,queue_managed) SELECT m.id,'retranscribe','queued',0.0,0,?2,?3,1,1 FROM meetings m JOIN settings s ON s.key='automatic_transcription_since' WHERE m.id=?1 AND m.status='completed' AND m.deleted_at_ms IS NULL AND CAST(s.value AS INTEGER)>=0 AND m.start_time_ms>=CAST(s.value AS INTEGER) AND NOT EXISTS(SELECT 1 FROM capture_events c WHERE c.meeting_id=m.id AND c.type='audio_removed') AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id AND j.type='retranscribe') AND NOT EXISTS(SELECT 1 FROM transcript_versions v WHERE v.meeting_id=m.id AND v.kind='retranscribe')",
            params![meeting_id, current_time_ms()?, request_json],
        )?;
        Ok((changed == 1).then(|| self.connection.last_insert_rowid()))
    }

    /// Automatic transcripts that have not yet been relabeled with speaker identification.
    pub(crate) fn meeting_diarization(&self, meeting: &str) -> Result<(bool, Option<u32>)> {
        Ok(self.connection.query_row(
            "SELECT automatic_diarization,expected_remote_speakers FROM meetings WHERE id=?1 AND deleted_at_ms IS NULL",
            [meeting], |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub(crate) fn set_meeting_diarization(
        &self,
        meeting: &str,
        automatic: bool,
        expected: Option<u32>,
    ) -> Result<()> {
        anyhow::ensure!(
            expected.is_none_or(|count| (1..=32).contains(&count)),
            "Enter a speaker count from 1 to 32"
        );
        let changed = self.connection.execute(
            "UPDATE meetings SET automatic_diarization=?2,expected_remote_speakers=?3 WHERE id=?1 AND deleted_at_ms IS NULL",
            params![meeting,automatic,expected],
        )?;
        anyhow::ensure!(changed == 1, "Meeting unavailable");
        Ok(())
    }

    pub(crate) fn pending_automatic_diarization(&self) -> Result<Option<String>> {
        Ok(self.connection.query_row(
            "SELECT m.id FROM meetings m JOIN settings s ON s.key='automatic_transcription_since' JOIN transcript_versions v ON v.id=m.active_version_id WHERE CAST(s.value AS INTEGER)>=0 AND m.start_time_ms>=CAST(s.value AS INTEGER) AND m.status='completed' AND m.deleted_at_ms IS NULL AND v.kind='retranscribe' AND m.automatic_diarization=1 AND NOT EXISTS(SELECT 1 FROM capture_events c WHERE c.meeting_id=m.id AND c.type='audio_removed') AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id AND j.type='diarize') ORDER BY m.start_time_ms,m.id LIMIT 1", [], |row| row.get(0),
        ).optional()?)
    }

    /// Queues speaker identification for a meeting that has a transcript. Returns `None` when
    /// the meeting has no transcript or a diarize job is already waiting or running.
    pub(crate) fn enqueue_diarize_job(
        &self,
        meeting_id: &str,
        request_json: &str,
    ) -> Result<Option<i64>> {
        let changed = self.connection.execute(
            "INSERT INTO jobs(meeting_id,type,status,progress,attempts,created_at_ms,request_json,has_process_lease,queue_managed) SELECT m.id,'diarize','queued',0.0,0,?2,?3,1,1 FROM meetings m WHERE m.id=?1 AND m.status='completed' AND m.deleted_at_ms IS NULL AND m.active_version_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id AND j.type='diarize' AND j.status IN ('queued','running','interrupted','paused','pausing','cancelling'))",
            params![meeting_id, current_time_ms()?, request_json],
        )?;
        Ok((changed == 1).then(|| self.connection.last_insert_rowid()))
    }

    pub(crate) fn job_type(&self, job_id: i64) -> Result<String> {
        Ok(self
            .connection
            .query_row("SELECT type FROM jobs WHERE id=?1", [job_id], |row| {
                row.get(0)
            })?)
    }

    pub(crate) fn enqueue_library_batch(
        &self,
        requests: &[(String, String)],
    ) -> Result<Vec<(String, i64)>> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut queued = Vec::new();
        let now = current_time_ms()?;
        for (meeting, request) in requests {
            let inserted = transaction.execute(
                "INSERT INTO jobs(meeting_id,type,status,progress,attempts,created_at_ms,request_json,has_process_lease,queue_managed)
                 SELECT id,'retranscribe','queued',0.0,0,?2,?3,1,1 FROM meetings
                 WHERE id=?1 AND deleted_at_ms IS NULL AND status!='recording'
                 AND NOT EXISTS(SELECT 1 FROM jobs WHERE meeting_id=?1 AND type='retranscribe'
                    AND status IN ('queued','running','paused','pausing','cancelling','interrupted'))",
                params![meeting,now,request],
            )?;
            if inserted == 1 {
                queued.push((meeting.clone(), transaction.last_insert_rowid()));
            }
        }
        transaction.commit()?;
        Ok(queued)
    }

    pub(crate) fn enqueue_job(&self, meeting_id: &str, request_json: &str) -> Result<i64> {
        self.connection.execute(
            "INSERT INTO jobs(meeting_id,type,status,progress,attempts,created_at_ms,request_json,has_process_lease,queue_managed) VALUES (?1,'retranscribe','queued',0.0,0,?2,?3,1,1)",
            params![meeting_id, current_time_ms()?, request_json],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// The caller must hold the exclusive process lease for this data root.
    pub(crate) fn recover_queue(&self) -> Result<usize> {
        self.connection.execute("UPDATE jobs SET status='paused', phase='paused' WHERE queue_managed=1 AND status='pausing'", [])?;
        self.connection.execute(
            "UPDATE jobs SET status='cancelled' WHERE queue_managed=1 AND status='cancelling'",
            [],
        )?;
        Ok(self.connection.execute(
            "UPDATE jobs SET status='queued', error=NULL WHERE queue_managed=1 AND status IN ('running','interrupted')", [],
        )?)
    }

    /// Atomically claims the oldest queued job. An external process lease limits
    /// execution to one worker across all application instances.
    pub(crate) fn claim_queued_job(&self) -> Result<Option<(i64, String, String)>> {
        Ok(self.connection.query_row(
            "UPDATE jobs SET status='running', attempts=attempts+1, error=NULL WHERE id=(SELECT id FROM jobs WHERE queue_managed=1 AND status='queued' ORDER BY id LIMIT 1) AND status='queued' RETURNING id, meeting_id, request_json",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?)
    }

    pub(crate) fn request_job_cancel(&self, job_id: i64) -> Result<Option<(String, String)>> {
        Ok(self.connection.query_row(
            "UPDATE jobs SET status=CASE WHEN status IN ('queued','interrupted','paused') THEN 'cancelled' ELSE 'cancelling' END, error='Cancelled by user' WHERE id=?1 AND queue_managed=1 AND status IN ('queued','running','interrupted','paused','pausing') RETURNING meeting_id, status", [job_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }

    pub(crate) fn job_cancellation_requested(&self, job_id: i64) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE id=?1 AND status IN ('cancelling','interrupted','pausing'))", [job_id], |row| row.get(0))?)
    }

    pub(crate) fn pause_job(&self, meeting_id: &str, job_id: i64) -> Result<bool> {
        Ok(self.connection.execute("UPDATE jobs SET status=CASE WHEN status='running' THEN 'pausing' ELSE 'paused' END, phase=CASE WHEN status='running' THEN 'pausing' ELSE 'paused' END WHERE id=?1 AND meeting_id=?2 AND queue_managed=1 AND status IN ('queued','running','interrupted')", params![job_id, meeting_id])? == 1)
    }

    pub(crate) fn finish_job_pause(&self, job_id: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET status='paused', phase='paused' WHERE id=?1 AND status='pausing'",
            [job_id],
        )?;
        Ok(())
    }

    pub(crate) fn resume_job(&self, meeting_id: &str, job_id: i64) -> Result<bool> {
        Ok(self.connection.execute("UPDATE jobs SET status='queued', phase='queued', error=NULL WHERE id=?1 AND meeting_id=?2 AND queue_managed=1 AND status='paused'", params![job_id, meeting_id])? == 1)
    }

    pub(crate) fn checkpoint_metadata(&self, job_id: i64) -> Result<Option<(String, String)>> {
        Ok(self.connection.query_row(
            "SELECT identity_json, diarization_json FROM job_checkpoint_metadata WHERE job_id=?1", [job_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }

    pub(crate) fn discard_stale_checkpoints(&self, job_id: i64, identity: &str) -> Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let deleted = tx.execute(
            "DELETE FROM job_checkpoint_metadata WHERE job_id=?1 AND identity_json=?2 AND EXISTS(SELECT 1 FROM jobs WHERE id=?1 AND status='running')",
            params![job_id, identity],
        )?;
        anyhow::ensure!(
            deleted == 1,
            "job or checkpoint changed while resetting stale work"
        );
        tx.execute("DELETE FROM job_checkpoints WHERE job_id=?1", [job_id])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn save_checkpoint_metadata(
        &self,
        job_id: i64,
        identity: &str,
        diarization: &str,
    ) -> Result<()> {
        let changed = self.connection.execute(
            "INSERT INTO job_checkpoint_metadata(job_id,identity_json,diarization_json) SELECT ?1,?2,?3 WHERE EXISTS(SELECT 1 FROM jobs WHERE id=?1 AND status='running')",
            params![job_id, identity, diarization],
        )?;
        anyhow::ensure!(changed == 1, "job is no longer running");
        Ok(())
    }

    pub(crate) fn job_checkpoints(&self, job_id: i64) -> Result<Vec<JobChunkCheckpoint>> {
        let mut statement = self.connection.prepare(
            "SELECT source, chunk_index, start_ms, end_ms, speaker_label, text, words_json FROM job_checkpoints WHERE job_id=?1 ORDER BY source, chunk_index",
        )?;
        let rows = statement.query_map([job_id], |row| {
            Ok(JobChunkCheckpoint {
                source: row.get(0)?,
                chunk_index: row.get(1)?,
                start_ms: row.get(2)?,
                end_ms: row.get(3)?,
                speaker_label: row.get(4)?,
                text: row.get(5)?,
                words_json: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn save_job_checkpoint(
        &self,
        job_id: i64,
        chunk: &JobChunkCheckpoint,
    ) -> Result<()> {
        let changed = self.connection.execute(
            "INSERT INTO job_checkpoints(job_id,source,chunk_index,start_ms,end_ms,speaker_label,text,words_json) SELECT ?1,?2,?3,?4,?5,?6,?7,?8 WHERE EXISTS(SELECT 1 FROM jobs WHERE id=?1 AND status='running')",
            params![job_id, chunk.source, chunk.chunk_index as i64, chunk.start_ms as i64, chunk.end_ms as i64, chunk.speaker_label, chunk.text, chunk.words_json],
        )?;
        anyhow::ensure!(changed == 1, "job is no longer running");
        Ok(())
    }

    pub(crate) fn requeue_job(&self, meeting_id: &str, job_id: i64) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE jobs SET status='queued', error=NULL WHERE id=?1 AND meeting_id=?2 AND queue_managed=1 AND status IN ('failed','interrupted','cancelled') AND request_json IS NOT NULL",
            params![job_id, meeting_id],
        )? == 1)
    }

    pub(crate) fn retry_job_request(&self, meeting_id: &str, job_id: i64) -> Result<String> {
        Ok(self.connection.query_row(
            "SELECT request_json FROM jobs WHERE id=?1 AND meeting_id=?2 AND type IN ('retranscribe','diarize') AND status IN ('failed','interrupted','cancelled') AND request_json IS NOT NULL",
            params![job_id, meeting_id], |row| row.get(0),
        )?)
    }

    pub(crate) fn job_status_progress(&self, job_id: i64) -> Result<(String, String, f64)> {
        Ok(self.connection.query_row(
            "SELECT status, phase, progress FROM jobs WHERE id=?1",
            [job_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?)
    }

    pub(crate) fn update_job_phase(&self, job_id: i64, phase: &str, progress: f32) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET phase=?2, progress=MAX(progress,?3) WHERE id=?1 AND status='running'",
            params![job_id, phase, f64::from(progress.clamp(0.0, 1.0))],
        )?;
        Ok(())
    }

    pub(crate) fn update_job_progress(&self, job_id: i64, progress: f32) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET progress=MAX(progress, ?2) WHERE id=?1 AND status='running'",
            params![job_id, f64::from(progress.clamp(0.0, 1.0))],
        )?;
        Ok(())
    }

    pub(crate) fn interrupt_running_job(&self, job_id: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET status='interrupted', error='Application closed during processing' WHERE id=?1 AND status='running'",
            [job_id],
        )?;
        Ok(())
    }

    pub(crate) fn finish_job_error(&self, job_id: i64, status: &str, error: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE jobs SET status=?2, error=?3 WHERE id=?1 AND status IN ('running','cancelling')",
            params![job_id, status, error],
        )?;
        Ok(())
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

    /// V1 wrote WAV files under `recordings/<id>/` but never registered them, so
    /// meetings without source rows are matched to existing files. Files are only
    /// read, never moved or deleted, and reruns insert nothing new.
    pub(crate) fn backfill_v1_recording_sources(&self, recordings_dir: &Path) -> Result<usize> {
        let meetings: Vec<(String, String, String)> = {
            let mut statement = self.connection.prepare(
                "SELECT m.id, m.mic_device, m.sys_device FROM meetings m
                 WHERE NOT EXISTS (SELECT 1 FROM recording_sources s WHERE s.meeting_id=m.id)",
            )?;
            let rows =
                statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut registered = 0;
        for (meeting_id, mic_device, sys_device) in meetings {
            let Ok(paths) = meeting_recording_paths_at(recordings_dir, &meeting_id) else {
                continue;
            };
            let candidates = [
                ("microphone", mic_device, paths.microphone),
                ("system", sys_device, paths.system),
            ];
            for (source, device, path) in candidates {
                let Ok(metadata) = std::fs::metadata(&path) else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                registered += self.connection.execute(
                    "INSERT OR IGNORE INTO recording_sources(meeting_id, source, device_name, file_path, codec, size_bytes, status)
                     VALUES (?1, ?2, ?3, ?4, 'wav', ?5, 'available')",
                    params![
                        meeting_id,
                        source,
                        device,
                        path.to_string_lossy().as_ref(),
                        metadata.len() as i64
                    ],
                )?;
            }
        }
        Ok(registered)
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
    pub(crate) fn save_active_duration(&self, meeting_id: &str, active_ms: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE meetings SET duration_ms=?2, active_duration_ms=?2 WHERE id=?1 AND status='recording'",
            params![meeting_id, active_ms],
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
    pub(crate) fn meeting_ids(&self) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare("SELECT id FROM meetings")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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

    pub(crate) fn has_active_recording(&self) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS(SELECT 1 FROM meetings WHERE status='recording' AND deleted_at_ms IS NULL)", [], |row| row.get(0))?)
    }

    pub(crate) fn recording_candidates(&self) -> Result<Vec<(String, Option<i64>)>> {
        let mut statement = self.connection.prepare(
            "SELECT id, heartbeat_at_ms FROM meetings WHERE status='recording' AND deleted_at_ms IS NULL",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn interrupt_recording(&self, id: &str) -> Result<usize> {
        Ok(self.connection.execute(
            // Heartbeats continue while paused, so wall time is only a fallback for the end of capture.
            "UPDATE meetings SET status='interrupted',
                ended_at_ms=COALESCE(heartbeat_at_ms, start_time_ms),
                duration_ms=CASE WHEN active_duration_ms>0 THEN active_duration_ms ELSE MAX(duration_ms, COALESCE(heartbeat_at_ms, start_time_ms) - start_time_ms) END,
                active_duration_ms=CASE WHEN active_duration_ms>0 THEN active_duration_ms ELSE MAX(0, COALESCE(heartbeat_at_ms, start_time_ms) - start_time_ms) END
             WHERE id=?1 AND status='recording'",
            [id],
        )?)
    }

    pub(crate) fn interrupted_sources(&self) -> Result<Vec<(String, String, PathBuf)>> {
        let mut statement = self.connection.prepare(
            "SELECT s.meeting_id, s.source, s.file_path FROM recording_sources s JOIN meetings m ON m.id=s.meeting_id WHERE m.status IN ('interrupted', 'failed') AND m.deleted_at_ms IS NULL"
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                PathBuf::from(row.get::<_, String>(2)?),
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn interrupted_meeting_ids(&self) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT id FROM meetings WHERE status='interrupted' AND deleted_at_ms IS NULL ORDER BY start_time_ms DESC",
        )?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    }

    pub(crate) fn recover_interrupted(&self) -> Result<usize> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64;
        self.recover_interrupted_at(now_ms)
    }
    pub(crate) fn integrity_check(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?
            == "ok")
    }

    pub(crate) fn check_file_integrity(path: &Path) -> Result<bool> {
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let result: String =
            connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        Ok(result == "ok")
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

/// Rolls a schema 11 database back to schema 10 so upgrade tests can start from
/// real schema 10 data.
#[cfg(test)]
pub(crate) fn downgrade_to_schema_10(connection: &Connection) {
    connection
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
             DROP INDEX speakers_meeting_name;
             ALTER TABLE meetings DROP COLUMN automatic_diarization;
             ALTER TABLE meetings DROP COLUMN expected_remote_speakers;
             DROP TABLE IF EXISTS speaker_profiles;
             DROP TABLE meeting_participants;
             ALTER TABLE speakers DROP COLUMN color;
             ALTER TABLE speakers DROP COLUMN note;
             ALTER TABLE meetings DROP COLUMN language;
             ALTER TABLE transcript_versions DROP COLUMN language;
             ALTER TABLE segments DROP COLUMN words_json;
             ALTER TABLE job_checkpoints DROP COLUMN words_json;
             DELETE FROM schema_migrations WHERE version>=11;
             PRAGMA foreign_keys=ON;",
        )
        .expect("downgrade to schema 10");
}

const SCHEMA_11: &str = r#"
    ALTER TABLE meetings ADD COLUMN language TEXT;
    ALTER TABLE transcript_versions ADD COLUMN language TEXT;
    ALTER TABLE speakers ADD COLUMN color TEXT;
    ALTER TABLE speakers ADD COLUMN note TEXT NOT NULL DEFAULT '';
    ALTER TABLE segments ADD COLUMN words_json TEXT;
    ALTER TABLE job_checkpoints ADD COLUMN words_json TEXT;
    -- speakers already has UNIQUE(meeting_id, name) from schema 1; this dedupe
    -- and index keep the guarantee explicit for any database that lacks it.
    -- Repoint segments to the kept speaker before deleting duplicates so no
    -- segment loses its speaker through ON DELETE SET NULL.
    UPDATE segments SET speaker_id = (
        SELECT MIN(k.id) FROM speakers d
        JOIN speakers k ON k.meeting_id = d.meeting_id AND k.name = d.name
        WHERE d.id = segments.speaker_id
    )
    WHERE speaker_id IN (
        SELECT d.id FROM speakers d
        WHERE EXISTS (
            SELECT 1 FROM speakers k
            WHERE k.meeting_id = d.meeting_id AND k.name = d.name AND k.id < d.id
        )
    );
    DELETE FROM speakers WHERE EXISTS (
        SELECT 1 FROM speakers k
        WHERE k.meeting_id = speakers.meeting_id AND k.name = speakers.name AND k.id < speakers.id
    );
    CREATE UNIQUE INDEX IF NOT EXISTS speakers_meeting_name ON speakers(meeting_id, name);
    CREATE TABLE meeting_participants (
        meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        PRIMARY KEY(meeting_id, name)
    );
"#;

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

fn current_time_ms() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64)
}

fn is_fts_query_error(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(_, Some(message))
            if message.to_ascii_lowercase().contains("fts5: syntax error")
    )
}

fn search_hit_priority(kind: &str) -> u8 {
    match kind {
        "Title" => 0,
        "Tag" => 1,
        "Transcript" | "Speaker" => 2,
        "Notes" => 3,
        "Marker" => 4,
        _ => 5,
    }
}

const FTS_SCHEMA: &str = r#"
    CREATE VIRTUAL TABLE segments_fts USING fts5(
        text, speaker_label,
        content='segments', content_rowid='id',
        tokenize='unicode61 remove_diacritics 2'
    );
    CREATE TRIGGER fts_segments_ai AFTER INSERT ON segments BEGIN
        INSERT INTO segments_fts(rowid, text, speaker_label)
        VALUES (new.id, new.text, new.speaker_label);
    END;
    CREATE TRIGGER fts_segments_ad AFTER DELETE ON segments BEGIN
        INSERT INTO segments_fts(segments_fts, rowid, text, speaker_label)
        VALUES ('delete', old.id, old.text, old.speaker_label);
    END;
    CREATE TRIGGER fts_segments_au AFTER UPDATE OF text, speaker_label ON segments BEGIN
        INSERT INTO segments_fts(segments_fts, rowid, text, speaker_label)
        VALUES ('delete', old.id, old.text, old.speaker_label);
        INSERT INTO segments_fts(rowid, text, speaker_label)
        VALUES (new.id, new.text, new.speaker_label);
    END;

    CREATE VIRTUAL TABLE meta_fts USING fts5(
        kind UNINDEXED, meeting_id UNINDEXED, ref_id UNINDEXED,
        start_ms UNINDEXED, body,
        tokenize='unicode61 remove_diacritics 2'
    );
    CREATE TRIGGER fts_meetings_ai AFTER INSERT ON meetings BEGIN
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        VALUES ('title', new.id, '0', NULL, new.title);
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        VALUES ('notes', new.id, '0', NULL, COALESCE(new.notes, ''));
    END;
    CREATE TRIGGER fts_meetings_au AFTER UPDATE OF title, notes ON meetings BEGIN
        DELETE FROM meta_fts
        WHERE meeting_id = old.id AND kind IN ('title', 'notes');
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        VALUES ('title', new.id, '0', NULL, new.title);
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        VALUES ('notes', new.id, '0', NULL, COALESCE(new.notes, ''));
    END;
    CREATE TRIGGER fts_meetings_ad AFTER DELETE ON meetings BEGIN
        DELETE FROM meta_fts WHERE meeting_id = old.id;
    END;

    CREATE TRIGGER fts_meeting_tags_ai AFTER INSERT ON meeting_tags BEGIN
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'tag', new.meeting_id, CAST(new.tag_id AS TEXT), NULL, name
        FROM tags WHERE id = new.tag_id;
    END;
    CREATE TRIGGER fts_meeting_tags_ad AFTER DELETE ON meeting_tags BEGIN
        DELETE FROM meta_fts
        WHERE kind = 'tag'
          AND meeting_id = old.meeting_id
          AND CAST(ref_id AS INTEGER) = old.tag_id;
    END;
    CREATE TRIGGER fts_tags_au AFTER UPDATE OF name ON tags BEGIN
        DELETE FROM meta_fts
        WHERE kind = 'tag' AND CAST(ref_id AS INTEGER) = old.id;
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'tag', meeting_id, CAST(new.id AS TEXT), NULL, new.name
        FROM meeting_tags WHERE tag_id = new.id;
    END;

    CREATE TRIGGER fts_markers_ai AFTER INSERT ON markers WHEN new.note <> '' BEGIN
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        VALUES ('marker', new.meeting_id, CAST(new.id AS TEXT),
                CAST(new.time_ms AS TEXT), new.note);
    END;
    CREATE TRIGGER fts_markers_au AFTER UPDATE OF note, time_ms ON markers BEGIN
        DELETE FROM meta_fts
        WHERE kind = 'marker' AND CAST(ref_id AS INTEGER) = old.id;
        INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'marker', new.meeting_id, CAST(new.id AS TEXT),
               CAST(new.time_ms AS TEXT), new.note
        WHERE new.note <> '';
    END;
    CREATE TRIGGER fts_markers_ad AFTER DELETE ON markers BEGIN
        DELETE FROM meta_fts
        WHERE kind = 'marker' AND CAST(ref_id AS INTEGER) = old.id;
    END;
"#;

const FTS_BACKFILL: &str = r#"
    INSERT INTO segments_fts(segments_fts) VALUES ('rebuild');
    DELETE FROM meta_fts;
    INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'title', id, '0', NULL, title FROM meetings;
    INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'notes', id, '0', NULL, COALESCE(notes, '') FROM meetings;
    INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'tag', mt.meeting_id, CAST(mt.tag_id AS TEXT), NULL, t.name
        FROM meeting_tags mt JOIN tags t ON t.id = mt.tag_id;
    INSERT INTO meta_fts(kind, meeting_id, ref_id, start_ms, body)
        SELECT 'marker', meeting_id, CAST(id AS TEXT), CAST(time_ms AS TEXT), note
        FROM markers WHERE note <> '';
"#;

const M4_SCHEMA: &str = r#"
    ALTER TABLE recording_sources ADD COLUMN codec TEXT NOT NULL DEFAULT 'wav';
    ALTER TABLE recording_sources ADD COLUMN original_size_bytes INTEGER;

    ALTER TABLE transcript_versions ADD COLUMN kind TEXT NOT NULL DEFAULT 'live';
    ALTER TABLE transcript_versions ADD COLUMN model_id TEXT;
    ALTER TABLE transcript_versions ADD COLUMN model_name TEXT;
    ALTER TABLE transcript_versions ADD COLUMN diarization_model_id TEXT;
    ALTER TABLE transcript_versions ADD COLUMN requested_speakers INTEGER;
    ALTER TABLE transcript_versions ADD COLUMN detected_speakers INTEGER;
    ALTER TABLE transcript_versions ADD COLUMN settings_json TEXT NOT NULL DEFAULT '{}';

    ALTER TABLE meetings ADD COLUMN active_version_id INTEGER REFERENCES transcript_versions(id) ON DELETE SET NULL;
    CREATE INDEX IF NOT EXISTS idx_segments_version_time ON segments(version_id, start_ms);
"#;

pub(crate) struct MeetingRecordingPaths {
    pub(crate) directory: PathBuf,
    pub(crate) microphone: PathBuf,
    pub(crate) system: PathBuf,
    pub(crate) microphone_flac: PathBuf,
    pub(crate) system_flac: PathBuf,
    pub(crate) microphone_native: PathBuf,
    pub(crate) system_native: PathBuf,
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
        microphone_flac: directory.join(format!("microphone-{meeting_id}.flac")),
        system_flac: directory.join(format!("system-{meeting_id}.flac")),
        microphone_native: directory.join(format!("microphone-{meeting_id}-native.wav")),
        system_native: directory.join(format!("system-{meeting_id}-native.wav")),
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
    let configured = Database::open(&paths.data_root)?
        .default_final_model()?
        .and_then(|id| crate::models_catalog::resolve_model_by_id(app, &id).ok())
        .map(|model| model.path);
    pick_model_path(configured, &paths.models)
}

/// The live model is the configured live default when it is installed, else the ASR default.
pub(crate) fn resolve_live_model_path(app: &tauri::AppHandle) -> Result<PathBuf> {
    let paths = app
        .state::<crate::storage_settings::StorageManager>()
        .paths()?;
    let configured = Database::open(&paths.data_root)?
        .default_live_model()?
        .and_then(|id| crate::models_catalog::resolve_model_by_id(app, &id).ok())
        .map(|model| model.path)
        .filter(|path| validate_model_path(path).is_ok());
    match configured {
        Some(path) => Ok(path),
        None => resolve_model_path(app),
    }
}

/// Prefers the configured default, then the recommended model if it is installed.
pub(crate) fn pick_model_path(configured: Option<PathBuf>, models_dir: &Path) -> Result<PathBuf> {
    let recommended = models_dir.join(RECOMMENDED_ASR_FILE_NAME);
    configured
        .into_iter()
        .chain(std::iter::once(recommended))
        .find(|candidate| validate_model_path(candidate).is_ok())
        .ok_or_else(|| ModelMissing.into())
}

pub(crate) fn validate_model_path(path: &Path) -> Result<()> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| anyhow::anyhow!("model file unavailable: {error}"))?;
    if !metadata.is_file() || metadata.len() == 0 {
        anyhow::bail!("model file is empty or not a regular file");
    }
    Ok(())
}

fn json_contains_string(value: &serde_json::Value, needle: &str) -> bool {
    match value {
        serde_json::Value::String(text) => text == needle,
        serde_json::Value::Array(items) => {
            items.iter().any(|item| json_contains_string(item, needle))
        }
        serde_json::Value::Object(fields) => fields
            .values()
            .any(|field| json_contains_string(field, needle)),
        _ => false,
    }
}

pub(crate) fn has_sufficient_space(available_bytes: u64) -> bool {
    available_bytes >= MIN_FREE_SPACE_BYTES
}

fn validate_disk_guard(warning: u64, stop: u64) -> Result<()> {
    anyhow::ensure!(
        stop >= DEFAULT_DISK_STOP_MIB && warning > stop && warning <= 1_000_000,
        "invalid disk thresholds"
    );
    Ok(())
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
    use super::{
        Database, MIN_FREE_SPACE_BYTES, downgrade_to_schema_10, has_sufficient_space,
        meeting_recording_paths,
    };
    use crate::models::MeetingMetadata;
    use rusqlite::params;

    #[test]
    fn missing_models_return_a_typed_error_without_a_bundled_fallback() {
        let folder = std::env::temp_dir().join(format!("orca-models-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).expect("folder");
        let error = super::pick_model_path(None, &folder).expect_err("no model");
        assert!(error.downcast_ref::<super::ModelMissing>().is_some());
        std::fs::remove_dir_all(folder).expect("cleanup");
    }

    #[test]
    fn configured_model_wins_over_the_recommended_file() {
        let folder = std::env::temp_dir().join(format!("orca-models-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).expect("folder");
        let recommended = folder.join(super::RECOMMENDED_ASR_FILE_NAME);
        let configured = folder.join("custom.gguf");
        std::fs::write(&recommended, b"gguf").expect("recommended");
        std::fs::write(&configured, b"gguf").expect("configured");
        assert_eq!(
            super::pick_model_path(Some(configured.clone()), &folder).expect("configured"),
            configured
        );
        assert_eq!(
            super::pick_model_path(None, &folder).expect("recommended"),
            recommended
        );
        std::fs::remove_dir_all(folder).expect("cleanup");
    }

    #[test]
    fn deleting_a_model_clears_only_its_defaults_and_detects_active_jobs() {
        let db = Database::in_memory().expect("database");
        let meeting = MeetingMetadata {
            meeting_id: "m".into(),
            title: "Untitled".into(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "system".into(),
            status: "completed".into(),
        };
        db.upsert_meeting(&meeting).expect("meeting");
        db.connection
            .execute_batch(
                "INSERT INTO settings(key,value) VALUES
                    ('default_final_model','local:a.gguf'),
                    ('default_live_model','local:b.gguf'),
                    ('default_vad_model','local:c.gguf');
                 INSERT INTO jobs(meeting_id,type,status,progress,attempts,created_at_ms,request_json,has_process_lease)
                    VALUES ('m','transcribe','completed',1.0,0,1,'{\"selection\":{\"asr\":\"local:a.gguf\"}}',0),
                           ('m','transcribe','queued',0.0,0,2,'{\"selection\":{\"asr\":\"local:b.gguf\"}}',0);",
            )
            .expect("fixtures");

        assert_eq!(
            db.clear_default_models_for("local:a.gguf").expect("clear"),
            1
        );
        assert_eq!(
            db.clear_default_models_for("local:a.gguf")
                .expect("clear again"),
            0
        );
        let remaining: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM settings WHERE key='default_live_model'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(remaining, 1, "other roles keep their default");

        assert!(
            !db.model_referenced_by_active_jobs("local:a.gguf")
                .expect("completed job")
        );
        assert!(
            db.model_referenced_by_active_jobs("local:b.gguf")
                .expect("queued job")
        );
    }

    #[test]
    fn json_reference_search_matches_exact_strings_at_any_depth() {
        let value = serde_json::json!({"a": [{"b": "local:x.gguf"}], "c": "local:x.gguf2"});
        assert!(super::json_contains_string(&value, "local:x.gguf"));
        assert!(!super::json_contains_string(&value, "local:x"));
    }

    #[test]
    fn finalization_preserves_a_title_edited_during_capture() {
        let db = Database::in_memory().expect("database");
        let mut meeting = MeetingMetadata {
            meeting_id: "m".into(),
            title: "Untitled".into(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "system".into(),
            status: "recording".into(),
        };
        db.upsert_meeting(&meeting).expect("recording");
        db.rename_meeting("m", "Planning").expect("title");
        meeting.status = "completed".into();
        meeting.duration_ms = 1200;
        assert_eq!(
            db.update_capture_status(&meeting).expect("finalize"),
            "Planning"
        );
        let saved = &db.meeting_summaries().expect("meetings")[0];
        assert_eq!(saved.title, "Planning");
        assert_eq!(saved.duration_ms, 1200);
    }

    #[test]
    fn retry_requires_saved_request_and_terminal_status() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let id = db
            .create_job("m", "retranscribe", Some("saved request"))
            .expect("job");
        assert!(db.retry_job_request("m", id).is_err());
        db.finish_job_error(id, "failed", "error").expect("fail");
        assert_eq!(
            db.retry_job_request("m", id).expect("request"),
            "saved request"
        );
        assert!(db.retry_job_request("another meeting", id).is_err());
        let old = db
            .create_job("m", "retranscribe", None)
            .expect("legacy job");
        db.finish_job_error(old, "failed", "error").expect("fail");
        assert!(db.retry_job_request("m", old).is_err());
    }

    #[test]
    fn shutdown_interrupts_only_running_job_and_preserves_interrupted_status() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let running = db.create_job("m", "retranscribe", None).expect("job");
        let completed = db.create_job("m", "retranscribe", None).expect("job");
        db.connection
            .execute(
                "UPDATE jobs SET status='completed' WHERE id=?1",
                [completed],
            )
            .expect("complete");
        db.interrupt_running_job(running).expect("interrupt");
        db.interrupt_running_job(completed)
            .expect("ignore completed");
        db.finish_job_error(running, "cancelled", "cancelled")
            .expect("finish");
        let jobs = db.meeting_jobs("m").expect("jobs");
        assert_eq!(
            jobs.iter().find(|job| job.0 == running).expect("running").2,
            "interrupted"
        );
        assert_eq!(
            jobs.iter()
                .find(|job| job.0 == completed)
                .expect("completed")
                .2,
            "completed"
        );
    }

    #[test]
    fn queued_jobs_are_claimed_in_order_cancelled_and_recovered() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let first = db.enqueue_job("m", "one").expect("enqueue");
        let second = db.enqueue_job("m", "two").expect("enqueue");
        let third = db.enqueue_job("m", "three").expect("enqueue");
        assert!(db.request_job_cancel(second).expect("cancel").is_some());
        assert_eq!(db.claim_queued_job().expect("claim").expect("job").0, first);

        assert_eq!(db.recover_queue().expect("recover"), 1);
        assert_eq!(
            db.claim_queued_job().expect("reclaim").expect("job").0,
            first
        );
        db.finish_job_error(first, "failed", "test")
            .expect("finish");
        assert_eq!(db.claim_queued_job().expect("claim").expect("job").0, third);
        assert!(db.claim_queued_job().expect("empty").is_none());
    }

    #[test]
    fn processing_queue_reports_jobs_across_meetings_in_queue_order() {
        let db = Database::in_memory().expect("database");
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('a','First',0,0,'','','completed',0),('b','Second',0,0,'','','completed',0)").expect("meetings");
        let first = db.enqueue_job("a", "{}").expect("first job");
        let second = db.enqueue_job("b", "{}").expect("second job");
        let queue = db.processing_queue().expect("queue");
        assert_eq!(queue.len(), 2);
        assert_eq!((queue[0].id, queue[0].position), (first, Some(1)));
        assert_eq!((queue[1].id, queue[1].position), (second, Some(2)));
        assert_eq!(queue[1].meeting_title, "Second");
        db.claim_queued_job().expect("claim");
        let queue = db.processing_queue().expect("queue");
        assert_eq!(queue[0].status, "running");
        assert_eq!(queue[1].position, Some(1));
    }

    #[test]
    fn final_model_default_can_be_saved_and_cleared() {
        let db = Database::in_memory().expect("database");
        assert_eq!(db.default_final_model().expect("default"), None);
        db.set_default_final_model(Some("local:model.gguf"))
            .expect("set");
        assert_eq!(
            db.default_final_model().expect("get").as_deref(),
            Some("local:model.gguf")
        );
        db.set_default_final_model(None).expect("clear");
        assert_eq!(db.default_final_model().expect("get"), None);
    }

    #[test]
    fn automatic_jobs_apply_only_to_new_recordings_and_enqueue_once() {
        let db = Database::in_memory().expect("database");
        db.set_automatic_transcription(true).expect("enable");
        let now = super::current_time_ms().expect("time");
        for (id, start) in [("old", now - 10_000), ("new", now + 1)] {
            let meeting = crate::models::MeetingMetadata {
                meeting_id: id.into(),
                title: "meeting".into(),
                start_time_ms: start as u64,
                duration_ms: 1,
                mic_device: "m".into(),
                sys_device: "s".into(),
                status: "completed".into(),
            };
            db.upsert_meeting(&meeting).expect("meeting");
        }
        assert_eq!(
            db.pending_automatic_meeting().expect("pending").as_deref(),
            Some("new")
        );
        assert_eq!(db.pending_automatic_count().expect("count"), 1);
        assert!(
            db.enqueue_automatic_job("new", "{}")
                .expect("enqueue")
                .is_some()
        );
        assert!(
            db.enqueue_automatic_job("new", "{}")
                .expect("duplicate")
                .is_none()
        );
        assert!(db.pending_automatic_meeting().expect("none").is_none());
        assert_eq!(db.pending_automatic_count().expect("count"), 0);
        db.set_automatic_transcription(false).expect("disable");
        assert!(!db.automatic_transcription_enabled().expect("disabled"));
    }

    #[test]
    fn disk_guard_thresholds_are_validated_and_persisted() {
        let db = Database::in_memory().expect("database");
        assert_eq!(db.disk_guard_mib().expect("default"), (500, 100));
        db.set_disk_guard_mib(900, 250).expect("set");
        assert_eq!(db.disk_guard_mib().expect("saved"), (900, 250));
        assert!(db.set_disk_guard_mib(300, 300).is_err());
        assert!(db.set_disk_guard_mib(200, 99).is_err());
        assert!(db.set_disk_guard_mib(1_000_001, 100).is_err());
        assert_eq!(db.disk_guard_mib().expect("unchanged"), (900, 250));
    }

    #[test]
    fn recording_markers_persist_in_timeline_order_and_reject_inactive_meetings() {
        let db = Database::in_memory().expect("database");
        let meeting = crate::models::MeetingMetadata {
            meeting_id: "m".into(),
            title: "meeting".into(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "m".into(),
            sys_device: "s".into(),
            status: "recording".into(),
        };
        db.upsert_meeting(&meeting).expect("meeting");
        let later = db.add_marker("m", 1250, " later ").expect("marker");
        let earlier = db.add_marker("m", 500, "").expect("marker");
        assert_eq!(
            db.meeting_markers("m").expect("markers"),
            vec![(earlier, 500, "".into()), (later, 1250, "later".into())]
        );
        assert!(db.add_marker("m", 0, &"x".repeat(501)).is_err());
        db.connection
            .execute("UPDATE meetings SET status='completed' WHERE id='m'", [])
            .expect("stop");
        assert!(db.add_marker("m", 2000, "late").is_err());
    }

    #[test]
    fn saved_markers_can_be_added_renamed_and_deleted_only_for_finished_meetings() {
        let db = Database::in_memory().expect("database");
        let meeting = crate::models::MeetingMetadata {
            meeting_id: "m".into(),
            title: "meeting".into(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "m".into(),
            sys_device: "s".into(),
            status: "recording".into(),
        };
        db.upsert_meeting(&meeting).expect("meeting");
        assert!(db.add_saved_marker("m", 10, "live").is_err());
        db.connection
            .execute("UPDATE meetings SET status='completed' WHERE id='m'", [])
            .expect("stop");
        let id = db.add_saved_marker("m", 1500, "  first ").expect("marker");
        db.rename_saved_marker("m", id, "renamed").expect("rename");
        assert_eq!(
            db.meeting_markers("m").expect("markers"),
            vec![(id, 1500, "renamed".into())]
        );
        assert!(db.rename_saved_marker("other", id, "x").is_err());
        assert!(db.delete_saved_marker("other", id).is_err());
        db.delete_saved_marker("m", id).expect("delete");
        assert!(db.meeting_markers("m").expect("markers").is_empty());
        db.connection
            .execute("UPDATE meetings SET deleted_at_ms=5 WHERE id='m'", [])
            .expect("trash");
        assert!(db.add_saved_marker("m", 2000, "trashed").is_err());
    }

    #[test]
    fn detects_recordings_before_scheduling_processing() {
        let db = Database::in_memory().expect("database");
        assert!(!db.has_active_recording().expect("none"));
        let meeting = crate::models::MeetingMetadata {
            meeting_id: "m".into(),
            title: "meeting".into(),
            start_time_ms: 1,
            duration_ms: 0,
            mic_device: "m".into(),
            sys_device: "s".into(),
            status: "recording".into(),
        };
        db.upsert_meeting(&meeting).expect("meeting");
        assert!(db.has_active_recording().expect("active"));
        db.connection
            .execute("UPDATE meetings SET status='completed' WHERE id='m'", [])
            .expect("stop");
        assert!(!db.has_active_recording().expect("completed"));
    }

    #[test]
    fn checkpoints_survive_retry_and_are_removed_only_after_success() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let job = db.enqueue_job("m", "{}").expect("enqueue");
        db.claim_queued_job().expect("claim");
        db.save_checkpoint_metadata(job, "identity", "diarization")
            .expect("metadata");
        let checkpoint = super::JobChunkCheckpoint {
            source: "microphone".into(),
            chunk_index: 0,
            start_ms: 0,
            end_ms: 30_000,
            speaker_label: "You".into(),
            text: Some("first".into()),
            words_json: None,
        };
        db.save_job_checkpoint(job, &checkpoint)
            .expect("checkpoint");
        db.finish_job_error(job, "failed", "failure")
            .expect("failure");
        assert!(db.save_job_checkpoint(job, &checkpoint).is_err());
        assert!(db.requeue_job("m", job).expect("retry"));
        assert_eq!(db.claim_queued_job().expect("claim").expect("job").0, job);
        assert_eq!(
            db.checkpoint_metadata(job)
                .expect("metadata")
                .expect("saved")
                .0,
            "identity"
        );
        let chunks = db.job_checkpoints(job).expect("checkpoints");
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text.as_deref(), Some("first"));
        let segment = crate::models::NewSegment {
            source: "microphone".into(),
            speaker_label: "You".into(),
            start_ms: 0,
            end_ms: 30_000,
            text: "first".into(),
            words_json: None,
        };
        db.save_retranscription_result(
            "m",
            job,
            "model",
            "model",
            None,
            None,
            None,
            "{}",
            None,
            &[segment],
        )
        .expect("publish");
        assert!(db.job_checkpoints(job).expect("checkpoints").is_empty());
        assert!(db.checkpoint_metadata(job).expect("metadata").is_none());
        assert!(!db.requeue_job("m", job).expect("completed"));
    }

    #[test]
    fn diarization_settings_default_on_and_round_trip() {
        let db = Database::in_memory().expect("database");
        assert!(db.auto_diarize().expect("default"));
        assert_eq!(db.default_diarization_model().expect("model"), None);
        db.set_auto_diarize(false).expect("disable");
        assert!(!db.auto_diarize().expect("disabled"));
        db.set_default_diarization_model(Some("sortformer"))
            .expect("set");
        assert_eq!(
            db.default_diarization_model().expect("model").as_deref(),
            Some("sortformer")
        );
        db.set_default_diarization_model(None).expect("clear");
        assert_eq!(db.default_diarization_model().expect("model"), None);
    }

    #[test]
    fn diarize_job_publishes_relabeled_version_and_is_recovered() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('empty','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        assert!(
            db.enqueue_diarize_job("empty", "{}")
                .expect("enqueue")
                .is_none()
        );

        let job = db.enqueue_job("m", "{}").expect("enqueue");
        db.claim_queued_job().expect("claim");
        let segment = crate::models::NewSegment {
            source: "system".into(),
            speaker_label: "Remote".into(),
            start_ms: 0,
            end_ms: 1_000,
            text: "hello".into(),
            words_json: None,
        };
        db.save_retranscription_result(
            "m",
            job,
            "asr",
            "asr",
            None,
            None,
            None,
            "{}",
            None,
            &[segment],
        )
        .expect("transcript");

        let diarize = db
            .enqueue_diarize_job("m", "{}")
            .expect("enqueue")
            .expect("queued");
        assert!(db.enqueue_diarize_job("m", "{}").expect("second").is_none());
        assert_eq!(
            db.claim_queued_job().expect("claim").expect("job").0,
            diarize
        );
        assert_eq!(db.job_type(diarize).expect("type"), "diarize");
        assert_eq!(db.recover_abandoned_jobs().expect("recover"), 1);
        assert_eq!(
            db.job_status_progress(diarize).expect("status").0,
            "interrupted"
        );
        assert_eq!(db.retry_job_request("m", diarize).expect("retry"), "{}");
        db.requeue_job("m", diarize).expect("requeue");
        assert_eq!(
            db.claim_queued_job().expect("claim").expect("job").0,
            diarize
        );

        let relabeled = crate::models::NewSegment {
            source: "system".into(),
            speaker_label: "Remote 1".into(),
            start_ms: 0,
            end_ms: 1_000,
            text: "hello".into(),
            words_json: None,
        };
        let version = db
            .save_diarization_result(
                "m",
                diarize,
                "sortformer",
                Some(2),
                &serde_json::json!({"expected_speakers":2,"turns":[[1,0,100]]}),
                &[relabeled],
            )
            .expect("publish");
        let active = db.active_version_segments("m").expect("segments");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].segment.speaker_label, "Remote 1");
        assert!(!active[0].is_edited);
        let (kind, model): (String, String) = db
            .connection
            .query_row(
                "SELECT kind, diarization_model_id FROM transcript_versions WHERE id=?1",
                [version],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("version");
        assert_eq!((kind.as_str(), model.as_str()), ("diarize", "sortformer"));
    }

    #[test]
    fn automatic_diarization_targets_each_automatic_transcript_once() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',10,0,'','','completed',0)", []).expect("meeting");
        db.connection
            .execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES ('automatic_transcription_since','0')",
                [],
            )
            .expect("setting");
        let job = db.enqueue_job("m", "{}").expect("enqueue");
        db.claim_queued_job().expect("claim");
        db.save_retranscription_result("m", job, "asr", "asr", None, None, None, "{}", None, &[])
            .expect("transcript");

        db.set_meeting_diarization("m", false, Some(2)).unwrap();
        assert_eq!(db.meeting_diarization("m").unwrap(), (false, Some(2)));
        assert!(db.pending_automatic_diarization().unwrap().is_none());
        db.set_meeting_diarization("m", true, Some(2)).unwrap();
        assert_eq!(
            db.pending_automatic_diarization()
                .expect("pending")
                .as_deref(),
            Some("m")
        );
        assert!(
            db.enqueue_diarize_job("m", "{}")
                .expect("enqueue")
                .is_some()
        );
        assert!(
            db.pending_automatic_diarization()
                .expect("pending")
                .is_none()
        );
    }

    #[test]
    fn queue_positions_and_running_cancellation_are_persistent() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let first = db.enqueue_job("m", "first").expect("enqueue");
        let second = db.enqueue_job("m", "second").expect("enqueue");
        let jobs = db.meeting_jobs("m").expect("jobs");
        assert_eq!(
            jobs.iter().find(|row| row.0 == second).expect("second").6,
            Some(2)
        );
        db.claim_queued_job().expect("claim");
        let jobs = db.meeting_jobs("m").expect("jobs");
        assert_eq!(
            jobs.iter().find(|row| row.0 == second).expect("second").6,
            Some(1)
        );
        assert_eq!(
            db.request_job_cancel(first)
                .expect("request")
                .expect("running")
                .1,
            "cancelling"
        );
        assert!(db.job_cancellation_requested(first).expect("requested"));
        assert!(
            db.save_retranscription_result(
                "m",
                first,
                "model",
                "model",
                None,
                None,
                None,
                "{}",
                None,
                &[]
            )
            .is_err()
        );
        db.recover_queue().expect("recover");
        assert_eq!(
            db.meeting_jobs("m")
                .expect("jobs")
                .iter()
                .find(|row| row.0 == first)
                .expect("first")
                .2,
            "cancelled"
        );
    }

    #[test]
    fn transcription_settings_round_trip_and_meeting_language_wins_lookup() {
        use crate::transcription::options::TranscriptionSettings;
        let db = Database::in_memory().expect("database");
        assert_eq!(
            db.transcription_settings().expect("defaults"),
            TranscriptionSettings::default()
        );
        let settings = TranscriptionSettings {
            preset: crate::transcription::options::Preset::Accurate,
            punctuation: false,
            language: Some("de".into()),
            vocabulary: vec!["Orca".into()],
        };
        db.set_transcription_settings(&settings).expect("save");
        assert_eq!(db.transcription_settings().expect("reload"), settings);
        db.set_transcription_settings(&TranscriptionSettings::default())
            .expect("reset");
        assert_eq!(
            db.transcription_settings().expect("reset reload"),
            TranscriptionSettings::default()
        );
    }

    #[test]
    fn deferred_job_can_be_cancelled_before_it_restarts() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let job = db.enqueue_job("m", "{}").expect("enqueue");
        db.claim_queued_job().expect("claim");
        db.interrupt_running_job(job).expect("defer");
        assert_eq!(
            db.request_job_cancel(job)
                .expect("cancel")
                .expect("cancelled")
                .1,
            "cancelled"
        );
        assert_eq!(db.recover_queue().expect("recover"), 0);
    }

    #[test]
    fn interrupted_job_cannot_publish_a_late_transcript() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let id = db
            .create_job("m", "retranscribe", Some("{} "))
            .expect("job");
        db.interrupt_running_job(id).expect("interrupt");
        assert!(
            db.save_retranscription_result(
                "m",
                id,
                "model",
                "model",
                None,
                None,
                None,
                "{}",
                None,
                &[]
            )
            .is_err()
        );
        let count: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM transcript_versions WHERE meeting_id='m'",
                [],
                |row| row.get(0),
            )
            .expect("versions");
        assert_eq!(count, 0);
        assert_eq!(db.meeting_jobs("m").expect("jobs")[0].2, "interrupted");
    }

    #[test]
    fn search_tracks_titles_tags_and_active_speaker_changes() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Planning',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','')", []).expect("version");
        db.connection
            .execute("UPDATE meetings SET active_version_id=1 WHERE id='m'", [])
            .expect("active version");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',1,'system','Remote 1',0,1,'initial')", []).expect("segment");
        db.add_meeting_tag("m", "Roadmap").expect("tag");
        assert!(
            db.search_meeting_content("road*")
                .expect("prefix search")
                .iter()
                .any(|hit| hit.kind == "Tag")
        );
        assert_eq!(
            db.search_meeting_content("planning").expect("title")[0].kind,
            "Title"
        );
        assert_eq!(
            db.search_meeting_content("roadmap").expect("tag")[0].kind,
            "Tag"
        );
        db.rename_transcript_speaker("m", 1, "system", "Remote 1", "Alice")
            .expect("rename");
        assert_eq!(
            db.search_meeting_content("alice").expect("speaker")[0].kind,
            "Speaker"
        );
        assert_eq!(
            db.search_meeting_content("speaker:alice").expect("scoped")[0].kind,
            "Speaker"
        );
        assert!(
            db.search_meeting_content("notes:alice")
                .expect("other field")
                .is_empty()
        );
        assert!(
            db.search_meeting_content("speaker:")
                .expect("empty")
                .is_empty()
        );
        assert!(
            db.search_meeting_content("Remote 1")
                .expect("old")
                .is_empty()
        );
        db.remove_meeting_tag("m", "Roadmap").expect("remove");
        assert!(
            db.search_meeting_content("roadmap")
                .expect("removed")
                .is_empty()
        );
    }

    #[test]
    fn search_returns_notes_transcripts_and_marker_timestamps() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Planning',0,0,'','','recording',0)", []).expect("meeting");
        db.save_meeting_notes("m", "Alice will review the project notes")
            .expect("notes");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'microphone','Alice',90000,100000,'Discuss the roadmap milestone')", []).expect("segment");
        db.connection
            .execute(
                "INSERT INTO markers(meeting_id,time_ms,note) VALUES ('m',125000,'Review deadline')",
                [],
            )
            .expect("marker");

        let notes = db
            .search_meeting_content("notes:alice")
            .expect("notes search");
        assert_eq!(notes[0].kind, "Notes");
        let transcript = db
            .search_meeting_content("transcript:roadmap")
            .expect("transcript");
        assert_eq!(transcript[0].kind, "Transcript");
        assert_eq!(transcript[0].start_ms, Some(90_000));
        assert_eq!(transcript[0].source.as_deref(), Some("microphone"));
        assert_eq!(transcript[0].speaker.as_deref(), Some("Alice"));
        let marker = db
            .search_meeting_content("marker:deadline")
            .expect("marker search");
        assert_eq!(marker[0].kind, "Marker");
        assert_eq!(marker[0].start_ms, Some(125_000));
    }

    #[test]
    fn search_keeps_best_ranked_segment_hits_over_earlier_rows() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Planning',0,0,'','','recording',0)", []).expect("meeting");
        for start in [0, 1_000, 2_000, 3_000] {
            db.connection.execute(
                "INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'microphone','Bob',?1,?1,'roadmap came up briefly while the team discussed budget hiring and many other unrelated topics today')",
                [start],
            ).expect("weak segment");
        }
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'microphone','Bob',10000,10000,'roadmap roadmap roadmap')", []).expect("strong segment");

        let hits = db
            .search_meeting_content("transcript:roadmap")
            .expect("transcript search");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].start_ms, Some(10_000));
    }

    #[test]
    fn search_limits_hits_per_meeting_without_hiding_other_meetings() {
        let db = Database::in_memory().expect("database");
        for meeting_id in ["long", "short"] {
            db.connection.execute(
                "INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES (?1,'Other title',0,0,'','','completed',0)",
                [meeting_id],
            ).expect("meeting");
        }
        for index in 0..300 {
            db.connection.execute(
                "INSERT INTO segments(meeting_id,source,speaker_label,start_ms,end_ms,text) VALUES ('long','system','Remote',?1,?1+1,'common token')",
                [index],
            ).expect("long segment");
        }
        db.connection.execute(
            "INSERT INTO segments(meeting_id,source,speaker_label,start_ms,end_ms,text) VALUES ('short','system','Remote',0,1,'common token')",
            [],
        ).expect("short segment");

        let hits = db.search_meeting_content("common").expect("search");
        let long_hits = hits.iter().filter(|hit| hit.meeting_id == "long").count();
        assert!(long_hits <= 3, "long meeting returned {long_hits} hits");
        assert!(hits.iter().any(|hit| hit.meeting_id == "short"));
    }

    #[test]
    fn search_tracks_edits_deletes_and_active_transcript_versions() {
        let mut db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Old title',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test',''),(2,'m',0,'test','')", []).expect("versions");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',1,'system','Alice',0,1,'first version'),('m',2,'system','Bob',1,2,'second version')", []).expect("segments");
        db.connection
            .execute("UPDATE meetings SET active_version_id=1 WHERE id='m'", [])
            .expect("active version");
        assert!(
            !db.search_meeting_content("first")
                .expect("first")
                .is_empty()
        );
        assert!(
            db.search_meeting_content("second")
                .expect("second")
                .is_empty()
        );

        db.edit_transcript_segment("m", 1, 1, Some("edited content"))
            .expect("edit");
        assert!(
            db.search_meeting_content("first")
                .expect("old text")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("edited")
                .expect("new text")
                .is_empty()
        );
        db.rename_transcript_speaker("m", 1, "system", "Alice", "Carol")
            .expect("speaker rename");
        assert!(
            db.search_meeting_content("alice")
                .expect("old speaker")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("carol")
                .expect("new speaker")
                .is_empty()
        );

        db.connection
            .execute("UPDATE meetings SET active_version_id=2 WHERE id='m'", [])
            .expect("switch version");
        assert!(
            db.search_meeting_content("edited")
                .expect("old version")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("second")
                .expect("active version")
                .is_empty()
        );
        db.connection
            .execute("UPDATE meetings SET deleted_at_ms=1 WHERE id='m'", [])
            .expect("soft delete");
        assert!(
            db.search_meeting_content("second")
                .expect("deleted")
                .is_empty()
        );
    }

    #[test]
    fn search_tracks_meeting_title_and_notes_updates() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Old title',0,0,'','','completed',0)", []).expect("meeting");
        assert!(
            !db.search_meeting_content("old")
                .expect("old title")
                .is_empty()
        );
        db.rename_meeting("m", "New title").expect("rename");
        assert!(
            db.search_meeting_content("old")
                .expect("old title")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("new")
                .expect("new title")
                .is_empty()
        );
        db.save_meeting_notes("m", "fresh note")
            .expect("save notes");
        assert!(
            !db.search_meeting_content("notes:fresh")
                .expect("new notes")
                .is_empty()
        );
    }

    #[test]
    fn rebuild_search_index_restores_hits() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Rebuild title',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'system','Alice',0,1,'transcriptonly')", []).expect("segment");
        assert!(
            !db.search_meeting_content("rebuild")
                .expect("initial")
                .is_empty()
        );
        db.connection
            .execute("DELETE FROM meta_fts", [])
            .expect("clear metadata index");
        db.connection
            .execute(
                "INSERT INTO segments_fts(segments_fts) VALUES ('delete-all')",
                [],
            )
            .expect("clear transcript index");
        assert!(
            db.search_meeting_content("rebuild")
                .expect("cleared")
                .is_empty()
        );
        assert!(
            db.search_meeting_content("transcriptonly")
                .expect("transcript index cleared")
                .is_empty()
        );
        db.rebuild_search_index().expect("rebuild index");
        assert!(
            !db.search_meeting_content("rebuild")
                .expect("rebuilt")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("transcriptonly")
                .expect("transcript rebuilt")
                .is_empty()
        );
    }

    #[test]
    fn search_sanitizes_fts_syntax_and_supports_phrases_and_boolean_queries() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Project roadmap',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'system','Alice',0,1,'remote 1 planning')", []).expect("segment");

        assert!(
            !db.search_meeting_content("\"remote 1\"")
                .expect("phrase")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("road*")
                .expect("prefix")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("road")
                .expect("partial word")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("remote AND planning")
                .expect("and")
                .is_empty()
        );
        assert!(
            db.search_meeting_content("remote NOT planning")
                .expect("not")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("remote AND NOT missing")
                .expect("and not")
                .is_empty()
        );
        for query in ["\"", ")", "AND", "*", "NEAR("] {
            assert!(db.search_meeting_content(query).is_ok(), "{query}");
        }
    }

    #[test]
    #[ignore = "manual 1,000-meeting FTS performance check"]
    fn fts_search_stays_under_200ms_for_1000_meetings() {
        let mut db = Database::in_memory().expect("database");
        {
            let transaction = db.connection.transaction().expect("transaction");
            {
                let mut meeting_statement = transaction
                    .prepare("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES (?1,'Meeting',0,0,'','','completed',0)")
                    .expect("meeting statement");
                let mut segment_statement = transaction
                    .prepare("INSERT INTO segments(meeting_id,start_ms,end_ms,text) VALUES (?1,?2,?2+1,'sharedtoken searchable text')")
                    .expect("segment statement");
                for meeting in 0..1_000 {
                    let meeting_id = format!("meeting-{meeting}");
                    meeting_statement
                        .execute([&meeting_id])
                        .expect("insert meeting");
                    for segment in 0..200 {
                        segment_statement
                            .execute(params![meeting_id, segment])
                            .expect("insert segment");
                    }
                }
            }
            transaction.commit().expect("commit");
        }

        let started = std::time::Instant::now();
        let hits = db
            .search_meeting_content("sharedtoken")
            .expect("FTS search");
        let elapsed = started.elapsed();
        let meeting_ids = hits
            .iter()
            .map(|hit| hit.meeting_id.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(meeting_ids.len(), 200);
        assert_eq!(hits.len(), 600);
        assert!(hits.iter().all(|hit| {
            hits.iter()
                .filter(|candidate| candidate.meeting_id == hit.meeting_id)
                .count()
                <= 3
        }));
        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "search took {elapsed:?}"
        );
    }

    #[test]
    fn speaker_merge_is_scoped_to_source_and_version() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test',''),(2,'m',0,'test','')", []).expect("versions");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',1,'system','A',0,1,'a'),('m',1,'system','B',1,2,'b'),('m',2,'system','A',0,1,'c'),('m',1,'microphone','A',0,1,'d')", []).expect("segments");
        assert!(
            db.merge_transcript_speakers("m", 1, "system", "A", "missing")
                .is_err()
        );
        db.merge_transcript_speakers("m", 1, "system", "A", "B")
            .expect("merge");
        let count: i64 = db
            .connection
            .query_row(
                "SELECT count(*) FROM segments WHERE speaker_label='A'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(count, 2);
    }

    #[test]
    fn speaker_rename_is_scoped_and_prevents_merges() {
        let db = Database::in_memory().expect("database");
        let mut db = db;
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test',''),(2,'m',0,'test','')", []).expect("versions");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',1,'system','Remote 1',0,1,'a'),('m',1,'system','Remote 2',1,2,'b'),('m',2,'system','Remote 1',0,1,'c')", []).expect("segments");
        assert!(db.reassign_segment_speaker("m", 2, 1, "Remote 2").is_err());
        let first_id: i64 = db
            .connection
            .query_row(
                "SELECT id FROM segments WHERE version_id=1 AND text='a'",
                [],
                |r| r.get(0),
            )
            .expect("id");
        db.reassign_segment_speaker("m", 1, first_id, "Remote 2")
            .expect("reassign");
        let assigned: String = db
            .connection
            .query_row(
                "SELECT speaker_label FROM segments WHERE id=?1",
                [first_id],
                |r| r.get(0),
            )
            .expect("speaker");
        assert_eq!(assigned, "Remote 2");
        db.reassign_segment_speaker("m", 1, first_id, "Remote 1")
            .expect_err("speaker no longer exists");
        db.connection
            .execute(
                "UPDATE segments SET speaker_label='Remote 1' WHERE id=?1",
                [first_id],
            )
            .expect("reset");
        assert!(
            db.rename_transcript_speaker("m", 1, "system", "Remote 1", "Remote 2")
                .is_err()
        );
        db.rename_transcript_speaker("m", 1, "system", "Remote 1", "Alice")
            .expect("rename");
        let name: String = db
            .connection
            .query_row(
                "SELECT speaker_label FROM segments WHERE version_id=2",
                [],
                |r| r.get(0),
            )
            .expect("read");
        assert_eq!(name, "Remote 1");
        let name: String = db
            .connection
            .query_row(
                "SELECT speaker_label FROM segments WHERE version_id=1 AND text='a'",
                [],
                |r| r.get(0),
            )
            .expect("read");
        assert_eq!(name, "Alice");
    }

    #[test]
    fn splitting_preserves_original_wording_and_recorded_word_times() {
        let db = Database::in_memory().unwrap();
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0);
          INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','');
          INSERT INTO segments(id,meeting_id,version_id,start_ms,end_ms,text,original_text,is_edited,words_json) VALUES
          (1,'m',1,0,200,'नमस्ते world','Hello world',1,'[{\"t0_ms\":0,\"t1_ms\":90,\"text\":\"Hello\"},{\"t0_ms\":110,\"t1_ms\":200,\"text\":\"world\"}]');").unwrap();
        let split = crate::models::SegmentSplit {
            at_ms: 100,
            text_offset: "नमस्ते ".chars().count(),
            original_offset: Some(6),
            expected_text: "नमस्ते world".into(),
        };
        db.split_transcript_segment("m", 1, 1, &split).unwrap();
        let detail = db.get_meeting_transcript("m", Some(1)).unwrap();
        assert_eq!(detail.segments[0].text, "नमस्ते ");
        assert_eq!(detail.segments[0].original_text.as_deref(), Some("Hello "));
        assert_eq!(detail.segments[1].text, "world");
        assert_eq!(detail.segments[1].start_ms, 100);
        assert!(
            detail.segments[1]
                .words_json
                .as_deref()
                .unwrap()
                .contains("110")
        );
        db.revert_transcript("m", 1).unwrap();
        assert_eq!(
            db.get_meeting_transcript("m", Some(1)).unwrap().segments[0].text,
            "Hello "
        );
    }

    #[test]
    fn speaker_range_changes_only_overlapping_segments_on_the_requested_source() {
        let db = Database::in_memory().unwrap();
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0);
          INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','');
          INSERT INTO segments(id,meeting_id,version_id,source,start_ms,end_ms,text,speaker_label) VALUES
          (1,'m',1,'system',0,100,'first','Remote'), (2,'m',1,'system',100,200,'next','Remote'),
          (3,'m',1,'microphone',0,200,'local','You');").unwrap();
        assert_eq!(
            db.reassign_speaker_range("m", 1, "system", 80, 100, "Alex")
                .unwrap(),
            1
        );
        let detail = db.get_meeting_transcript("m", Some(1)).unwrap();
        let labels: Vec<_> = detail
            .segments
            .iter()
            .map(|line| line.speaker.as_str())
            .collect();
        assert_eq!(labels, ["Alex", "You", "Remote"]);
    }

    #[test]
    fn edit_snapshot_is_independent_and_active_version_cannot_be_deleted() {
        let db = Database::in_memory().unwrap();
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0);
            INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','');
            INSERT INTO segments(id,meeting_id,version_id,start_ms,end_ms,text,original_text,is_edited) VALUES (1,'m',1,0,1,'edited','original',1);").unwrap();
        db.save_speaker_profile("m", 1, "system", "", "#112233", "Facilitator")
            .unwrap();
        let saved = db.save_edit_version("m", 1, "Review").unwrap();
        assert_eq!(
            db.get_meeting_transcript("m", Some(saved))
                .unwrap()
                .speaker_profiles
                .unwrap()[0]
                .3,
            "Facilitator"
        );

        assert!(db.delete_previous_transcript_version("m", saved).is_err());
        db.revert_transcript("m", saved).unwrap();
        assert_eq!(
            db.get_meeting_transcript("m", Some(1)).unwrap().segments[0].text,
            "edited"
        );
        assert_eq!(
            db.get_meeting_transcript("m", Some(saved))
                .unwrap()
                .segments[0]
                .text,
            "original"
        );
        db.delete_previous_transcript_version("m", 1).unwrap();
        assert_eq!(
            db.get_meeting_transcript("m", None).unwrap().versions.len(),
            1
        );
    }

    #[test]
    fn transcript_edits_preserve_and_restore_original_per_version() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','')", []).expect("version");
        db.connection.execute("INSERT INTO segments(id,meeting_id,version_id,start_ms,end_ms,text) VALUES (1,'m',1,0,1,'original')", []).expect("segment");
        db.edit_transcript_segment("m", 1, 1, Some("first"))
            .expect("edit");
        db.edit_transcript_segment("m", 1, 1, Some("second"))
            .expect("edit again");
        assert!(
            db.edit_transcript_segment("m", 2, 1, Some("wrong version"))
                .is_err()
        );
        assert!(db.revert_transcript("m", 2).is_err());
        db.revert_transcript("m", 1).expect("restore");
        let result: (String, bool) = db
            .connection
            .query_row("SELECT text, is_edited FROM segments WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .expect("read");
        assert_eq!(result, ("original".into(), false));
    }

    #[test]
    fn sqlite_migrations_create_schema_and_indexes() {
        let db = Database::in_memory().expect("database");
        assert_eq!(
            db.schema_version().expect("version"),
            super::CURRENT_SCHEMA_VERSION
        );
        assert!(db.table_exists("meetings").expect("table"));
        assert!(db.table_exists("segments_fts").expect("FTS table"));
        assert!(db.table_exists("meta_fts").expect("metadata FTS table"));
        assert!(
            db.index_exists("idx_transcript_segments_meeting_time")
                .expect("index")
        );
        assert!(db.index_exists("idx_segments_version_time").expect("index"));
    }

    #[test]
    fn fts_migration_backfills_a_v9_database() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','V9 title',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'system','Alice',0,1,'legacy phrase')", []).expect("segment");
        downgrade_to_schema_10(&db.connection);
        db.connection
            .execute_batch(
                "DROP TRIGGER fts_segments_ai;
                 DROP TRIGGER fts_segments_ad;
                 DROP TRIGGER fts_segments_au;
                 DROP TRIGGER fts_meetings_ai;
                 DROP TRIGGER fts_meetings_au;
                 DROP TRIGGER fts_meetings_ad;
                 DROP TRIGGER fts_meeting_tags_ai;
                 DROP TRIGGER fts_meeting_tags_ad;
                 DROP TRIGGER fts_tags_au;
                 DROP TRIGGER fts_markers_ai;
                 DROP TRIGGER fts_markers_au;
                 DROP TRIGGER fts_markers_ad;
                 DROP TABLE segments_fts;
                 DROP TABLE meta_fts;
                 DELETE FROM schema_migrations WHERE version=10;",
            )
            .expect("reset to v9");

        let db = Database::from_connection(db.connection).expect("migrate v9");
        assert_eq!(
            db.schema_version().expect("version"),
            super::CURRENT_SCHEMA_VERSION
        );
        assert!(
            !db.search_meeting_content("title:v9")
                .expect("title")
                .is_empty()
        );
        assert!(
            !db.search_meeting_content("legacy")
                .expect("legacy segment")
                .is_empty()
        );
    }

    #[test]
    fn schema_11_upgrade_keeps_schema_10_data() {
        let db = Database::in_memory().expect("database");
        downgrade_to_schema_10(&db.connection);
        db.connection.execute_batch(
            "INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Kept',0,0,'','','completed',0);
             INSERT INTO speakers(id,meeting_id,name) VALUES (5,'m','Alice');
             INSERT INTO segments(meeting_id,version_id,source,speaker_id,speaker_label,start_ms,end_ms,text) VALUES ('m',NULL,'system',5,'Alice',0,1,'kept words');",
        )
        .expect("schema 10 data");

        let db = Database::from_connection(db.connection).expect("upgrade to schema 11");

        assert_eq!(
            db.schema_version().expect("version"),
            super::CURRENT_SCHEMA_VERSION
        );
        assert!(db.table_exists("meeting_participants").expect("table"));
        assert!(db.index_exists("speakers_meeting_name").expect("index"));
        let (name, note, color): (String, String, Option<String>) = db
            .connection
            .query_row(
                "SELECT name, note, color FROM speakers WHERE id=5",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("speaker");
        assert_eq!((name.as_str(), note.as_str(), color), ("Alice", "", None));
        let segment: (i64, String) = db
            .connection
            .query_row(
                "SELECT speaker_id, text FROM segments WHERE meeting_id='m'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("segment");
        assert_eq!(segment, (5, "kept words".to_string()));

        let before: i64 = db
            .connection
            .query_row(
                "SELECT generation FROM snapshot_outbox WHERE meeting_id='m'",
                [],
                |row| row.get(0),
            )
            .expect("generation");
        db.connection
            .execute(
                "INSERT INTO meeting_participants(meeting_id,name) VALUES ('m','Bob')",
                [],
            )
            .expect("participant");
        let after: i64 = db
            .connection
            .query_row(
                "SELECT generation FROM snapshot_outbox WHERE meeting_id='m'",
                [],
                |row| row.get(0),
            )
            .expect("generation");
        assert!(after > before, "participant changes must be published");
    }

    #[test]
    fn schema_11_dedupes_duplicate_speakers_and_repoints_segments() {
        let db = Database::in_memory().expect("database");
        downgrade_to_schema_10(&db.connection);
        // Replace speakers with a shape that lacks the UNIQUE(meeting_id, name)
        // constraint so the duplicates a legacy database could hold can be created.
        db.connection
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
                 CREATE TABLE speakers_without_unique (id INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE, name TEXT NOT NULL);
                 DROP TABLE speakers;
                 ALTER TABLE speakers_without_unique RENAME TO speakers;
                 PRAGMA foreign_keys=ON;
                 INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Dupes',0,0,'','','completed',0);
                 INSERT INTO speakers(id,meeting_id,name) VALUES (1,'m','Alice'),(2,'m','Alice'),(3,'m','Bob'),(4,'m','Alice');
                 INSERT INTO segments(meeting_id,version_id,source,speaker_id,speaker_label,start_ms,end_ms,text) VALUES
                    ('m',NULL,'system',2,'Alice',0,1,'first'),
                    ('m',NULL,'system',4,'Alice',1,2,'second'),
                    ('m',NULL,'system',3,'Bob',2,3,'third');",
            )
            .expect("legacy duplicate speakers");

        let db = Database::from_connection(db.connection).expect("upgrade to schema 11");

        let speakers: Vec<(i64, String)> = db
            .connection
            .prepare("SELECT id, name FROM speakers WHERE meeting_id='m' ORDER BY id")
            .expect("prepare")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert_eq!(speakers, vec![(1, "Alice".into()), (3, "Bob".into())]);
        let segment_speakers: Vec<i64> = db
            .connection
            .prepare("SELECT speaker_id FROM segments ORDER BY start_ms")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert_eq!(segment_speakers, vec![1, 1, 3]);
        assert!(
            db.connection
                .execute(
                    "INSERT INTO speakers(meeting_id,name) VALUES ('m','Bob')",
                    []
                )
                .is_err(),
            "unique index must reject a repeated speaker name"
        );
    }

    #[test]
    fn file_integrity_check_does_not_create_missing_database() {
        let root = std::env::temp_dir().join(format!("orca-integrity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("directory");
        let path = root.join("missing.sqlite");
        assert!(Database::check_file_integrity(&path).is_err());
        assert!(!path.exists());
        let connection = rusqlite::Connection::open(&path).expect("create database");
        connection
            .execute_batch("CREATE TABLE sample(value TEXT)")
            .expect("schema");
        drop(connection);
        assert!(Database::check_file_integrity(&path).expect("integrity"));
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn v1_backfill_registers_existing_wav_files_idempotently() {
        let root = std::env::temp_dir().join(format!("orca-v1-backfill-{}", uuid::Uuid::new_v4()));
        let recordings = root.join("recordings");
        let meeting_dir = recordings.join("v1-meeting");
        std::fs::create_dir_all(&meeting_dir).expect("meeting directory");
        let mic = meeting_dir.join("microphone-v1-meeting.wav");
        std::fs::write(&mic, [1u8, 2, 3, 4]).expect("microphone file");
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('v1-meeting','V1',0,0,'Mic','Speakers','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('no-files','Empty',0,0,'','','completed',0)", []).expect("meeting");

        assert_eq!(
            db.backfill_v1_recording_sources(&recordings)
                .expect("first run"),
            1
        );
        assert_eq!(
            db.backfill_v1_recording_sources(&recordings)
                .expect("second run"),
            0
        );

        let paths = db
            .get_recording_source_paths("v1-meeting")
            .expect("sources");
        assert_eq!(paths["microphone"], mic);
        assert!(!paths.contains_key("system"));
        assert!(
            db.get_recording_source_paths("no-files")
                .expect("sources")
                .is_empty()
        );
        assert_eq!(std::fs::read(&mic).expect("file kept"), [1u8, 2, 3, 4]);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn paused_jobs_preserve_checkpoints_and_do_not_restart_automatically() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let job = db.enqueue_job("m", "{}").expect("enqueue");
        assert!(db.pause_job("m", job).expect("pause queued"));
        db.recover_queue().expect("recover");
        assert!(db.claim_queued_job().expect("claim").is_none());
        assert!(!db.resume_job("other", job).expect("wrong meeting"));
        assert!(db.resume_job("m", job).expect("resume"));
        assert_eq!(db.claim_queued_job().expect("claim").expect("job").0, job);
        let chunk = super::JobChunkCheckpoint {
            source: "system".into(),
            chunk_index: 0,
            start_ms: 0,
            end_ms: 1000,
            speaker_label: "Remote".into(),
            text: Some("text".into()),
            words_json: None,
        };
        db.save_job_checkpoint(job, &chunk).expect("chunk");

        assert!(db.pause_job("m", job).expect("pause running"));
        assert!(db.job_cancellation_requested(job).expect("worker notified"));
        db.recover_queue().expect("crash recovery");
        assert_eq!(db.job_status_progress(job).expect("status").0, "paused");
        assert_eq!(db.job_checkpoints(job).expect("checkpoints").len(), 1);
        assert!(db.resume_job("m", job).expect("resume"));
        assert_eq!(db.claim_queued_job().expect("claim").expect("job").0, job);
    }

    #[test]
    fn stale_checkpoints_are_discarded_only_for_the_running_matching_job() {
        let db = Database::in_memory().expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let job = db.enqueue_job("m", "{}").expect("enqueue");
        db.claim_queued_job().expect("claim");
        db.save_checkpoint_metadata(job, "old", "{}")
            .expect("metadata");
        let chunk = super::JobChunkCheckpoint {
            source: "microphone".into(),
            chunk_index: 0,
            start_ms: 0,
            end_ms: 100,
            speaker_label: "speaker".into(),
            text: Some("saved".into()),
            words_json: None,
        };
        db.save_job_checkpoint(job, &chunk).expect("chunk");

        assert!(db.discard_stale_checkpoints(job, "wrong").is_err());
        assert_eq!(db.job_checkpoints(job).expect("chunks").len(), 1);
        db.discard_stale_checkpoints(job, "old").expect("discard");
        assert!(db.checkpoint_metadata(job).expect("metadata").is_none());
        assert!(db.job_checkpoints(job).expect("chunks").is_empty());
    }

    #[test]
    fn rejects_newer_schema_without_mutating_database() {
        let root =
            std::env::temp_dir().join(format!("orca-future-schema-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("database")).expect("directory");
        let path = root.join("database/meetings.db");
        let connection = rusqlite::Connection::open(&path).expect("connection");
        connection.execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY); INSERT INTO schema_migrations VALUES (999);").expect("future schema");
        drop(connection);
        assert!(Database::open(&root).is_err());
        let connection = rusqlite::Connection::open(&path).expect("reopen");
        assert_eq!(
            super::read_schema_version(&connection).expect("version"),
            999
        );
        let settings: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='settings'",
                [],
                |row| row.get(0),
            )
            .expect("settings");
        assert_eq!(settings, 0);
        drop(connection);
        std::fs::remove_dir_all(root).expect("cleanup");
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

        assert_eq!(
            db.schema_version().expect("version"),
            super::CURRENT_SCHEMA_VERSION
        );
        assert!(
            !db.search_meeting_content("legacy")
                .expect("legacy FTS backfill")
                .is_empty()
        );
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
    fn participant_link_follows_speaker_rename_and_detaches_on_version_delete() -> anyhow::Result<()>
    {
        let mut db = Database::in_memory()?;
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Review',0,0,'','','completed',0);
            INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test',''),(2,'m',0,'test','');
            UPDATE meetings SET active_version_id=2 WHERE id='m';
            INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text)
                VALUES ('m',1,'system','Remote 1',0,500,'hello');")?;
        db.update_participant(
            "m",
            None,
            Some(&("Alex".into(), Some((1, "system".into(), "Remote 1".into())))),
        )?;
        db.rename_transcript_speaker("m", 1, "system", "Remote 1", "Presenter")?;
        assert_eq!(
            db.meeting_participants("m")?[0].1.as_ref().unwrap().2,
            "Presenter"
        );
        db.delete_previous_transcript_version("m", 1)?;
        assert_eq!(db.meeting_participants("m")?, vec![("Alex".into(), None)]);
        Ok(())
    }

    #[test]
    fn catalog_merge_preserves_existing_tag_links() -> anyhow::Result<()> {
        let db = Database::in_memory()?;
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Review',0,0,'','','completed',0)", [])?;
        db.connection.execute_batch(
            "INSERT INTO tags(id,name) VALUES (1,'Old'),(2,'Destination');
            INSERT INTO meeting_tags(meeting_id,tag_id) VALUES ('m',1),('m',2);",
        )?;
        db.update_library_catalog(crate::models::LibraryCatalogChange {
            kind: "tag".into(),
            action: "merge".into(),
            id: Some(1),
            target: Some(2),
            name: String::new(),
            color: String::new(),
        })?;
        assert_eq!(
            db.list_meeting_tags()?,
            vec![("m".into(), "Destination".into())]
        );
        assert_eq!(db.library_catalog("tag")?[0].3, 1);
        Ok(())
    }

    #[test]
    fn organizes_and_restores_without_partial_bulk_changes()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = Database::in_memory()?;
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms,notes) VALUES ('m','Budget',0,0,'','','completed',0,'review');")?;
        let ids = ["m".to_string()];
        db.organize(&ids, "project", "Orca")?;
        db.organize(&ids, "star", "")?;
        db.organize(&ids, "tag", "Prep")?;
        assert!(
            db.organize(&["m".into(), "missing".into()], "unstar", "")
                .is_err()
        );
        db.organize(&ids, "trash", "")?;
        assert!(db.meeting_summaries()?.is_empty());
        assert_eq!(db.trash()?.len(), 1);
        db.organize(&ids, "restore", "")?;
        let saved = db.meeting_summaries()?.remove(0);
        assert_eq!(saved.project.as_deref(), Some("Orca"));
        assert!(saved.starred && saved.has_notes);
        assert_eq!(db.list_meeting_tags()?.len(), 1);
        Ok(())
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
    fn crash_recovery_ends_recording_at_last_heartbeat_with_real_duration() {
        let db = Database::in_memory().expect("database");
        db.upsert_meeting(&MeetingMetadata {
            meeting_id: "crashed".into(),
            title: "Meeting".into(),
            start_time_ms: 1_000,
            duration_ms: 0,
            mic_device: "mic".into(),
            sys_device: "sys".into(),
            status: "recording".into(),
        })
        .expect("insert");
        db.heartbeat("crashed", 61_000).expect("heartbeat");
        // Paused for 20 of those 60 seconds.
        db.save_active_duration("crashed", 40_000)
            .expect("progress");

        assert_eq!(db.interrupt_recording("crashed").expect("interrupt"), 1);

        let (ended, duration, active): (Option<i64>, i64, i64) = db
            .connection
            .query_row(
                "SELECT ended_at_ms, duration_ms, active_duration_ms FROM meetings WHERE id='crashed'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("row");
        assert_eq!(ended, Some(61_000));
        assert_eq!(duration, 40_000);
        assert_eq!(active, 40_000);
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
