//! Durable, versioned meeting records. The outbox is updated in the same
//! transaction as the data it describes; publication can be replayed.
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, types::ValueRef};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::OpenOptions, io::Write, path::Path};

/// Meeting tables that participate in publish and rebuild. Records written
/// before schema 11 have no `meeting_participants` key.
pub(crate) const MEETING_TABLES: &[&str] = &[
    "speakers",
    "audio_files",
    "transcript_segments",
    "transcript_versions",
    "recording_sources",
    "capture_events",
    "meeting_tags",
    "markers",
    "segments",
    "meeting_participants",
    "speaker_profiles",
];

/// Frozen schema 9 trigger set. Tables added later get their triggers from
/// their own migrations, so this list must not change.
const OUTBOX_V9_TABLES: &[&str] = &[
    "speakers",
    "audio_files",
    "transcript_segments",
    "transcript_versions",
    "recording_sources",
    "capture_events",
    "meeting_tags",
    "markers",
    "segments",
];

fn outbox_triggers(table: &str, key: &str) -> String {
    let mut sql = String::new();
    for (event, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
        sql.push_str(&format!("CREATE TRIGGER snapshot_{table}_{} AFTER {event} ON {table} BEGIN INSERT INTO snapshot_outbox(meeting_id,generation) VALUES ({row}.{key},1) ON CONFLICT(meeting_id) DO UPDATE SET generation=generation+1; END;", event.to_lowercase()));
    }
    sql
}

/// Triggers for a meeting-scoped table added after schema 9.
pub(crate) fn meeting_outbox_triggers(table: &str) -> String {
    outbox_triggers(table, "meeting_id")
}

pub(crate) fn outbox_schema() -> String {
    let mut sql = String::from(
        "CREATE TABLE snapshot_outbox (meeting_id TEXT PRIMARY KEY, generation INTEGER NOT NULL, published_generation INTEGER NOT NULL DEFAULT 0); INSERT INTO snapshot_outbox(meeting_id,generation) SELECT id, 1 FROM meetings;",
    );
    sql.push_str(&outbox_triggers("meetings", "id"));
    for table in OUTBOX_V9_TABLES {
        sql.push_str(&outbox_triggers(table, "meeting_id"));
    }
    for table in ["projects", "tags"] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            sql.push_str(&format!("CREATE TRIGGER snapshot_{table}_{} AFTER {event} ON {table} BEGIN INSERT INTO snapshot_outbox(meeting_id,generation) SELECT id,1 FROM meetings WHERE true ON CONFLICT(meeting_id) DO UPDATE SET generation=generation+1; END;", event.to_lowercase()));
        }
    }
    sql
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Payload {
    schema: u32,
    pub(crate) meeting_id: String,
    generation: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_inventory_sha256: Option<String>,
    pub(crate) tables: BTreeMap<String, Vec<Map<String, Value>>>,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    checksum: String,
    payload: Payload,
}

#[derive(Serialize)]
pub(crate) struct RebuildReport {
    pub candidate_database: Option<String>,
    pub meetings: usize,
    pub warnings: Vec<String>,
    pub can_activate: bool,
    #[serde(skip)]
    pub(crate) inventories: BTreeMap<String, String>,
}

pub(crate) fn read_record(entry: &std::fs::DirEntry) -> Result<Payload> {
    anyhow::ensure!(
        entry.file_type()?.is_file() && entry.metadata()?.len() <= 100 * 1024 * 1024,
        "record is not a regular file or exceeds the size limit"
    );
    let envelope: Envelope =
        serde_json::from_slice(&std::fs::read(entry.path())?).context("invalid JSON")?;
    let expected = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&envelope.payload)?)
    );
    anyhow::ensure!(
        envelope.payload.schema == 1,
        "unsupported record version {}",
        envelope.payload.schema
    );
    anyhow::ensure!(envelope.checksum == expected, "checksum mismatch");
    anyhow::ensure!(
        entry.file_name().to_string_lossy()
            == format!(
                "{:x}.json",
                Sha256::digest(envelope.payload.meeting_id.as_bytes())
            ),
        "identity does not match the filename"
    );
    Ok(envelope.payload)
}

fn sql_value(value: &Value) -> Result<rusqlite::types::Value> {
    use rusqlite::types::Value as Sql;
    Ok(match value {
        Value::Null => Sql::Null,
        Value::String(v) => Sql::Text(v.clone()),
        Value::Number(v) => {
            if let Some(n) = v.as_i64() {
                Sql::Integer(n)
            } else {
                Sql::Real(v.as_f64().context("invalid number")?)
            }
        }
        _ => anyhow::bail!("invalid value in meeting record"),
    })
}

pub(crate) fn insert_record(
    connection: &Connection,
    table: &str,
    row: &Map<String, Value>,
) -> Result<()> {
    let mut stmt = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Records from older schemas omit columns added later; those take their defaults.
    anyhow::ensure!(
        row.keys().all(|name| columns.contains(name)),
        "invalid columns in {table} record"
    );
    let present = columns
        .iter()
        .filter(|name| row.contains_key(*name))
        .collect::<Vec<_>>();
    if present.is_empty() {
        connection.execute(&format!("INSERT INTO {table} DEFAULT VALUES"), [])?;
        return Ok(());
    }
    let names = present
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(",");
    let placeholders = vec!["?"; present.len()].join(",");
    let values = present
        .iter()
        .map(|name| sql_value(&row[*name]))
        .collect::<Result<Vec<_>>>()?;
    connection.execute(
        &format!("INSERT INTO {table} ({names}) VALUES ({placeholders})"),
        rusqlite::params_from_iter(values),
    )?;
    Ok(())
}

pub(crate) fn restore_path(
    value: &str,
    paths: &crate::storage_settings::StoragePaths,
) -> Result<std::path::PathBuf> {
    let (root, relative) = if let Some(rest) = value.strip_prefix("recordings:") {
        (&paths.recordings, rest)
    } else if let Some(rest) = value.strip_prefix("data:") {
        (&paths.data_root, rest)
    } else {
        anyhow::bail!("recording path is outside the configured roots");
    };
    let relative = Path::new(relative);
    anyhow::ensure!(
        relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_))),
        "invalid relative recording path"
    );
    let path = root.join(relative);
    if path.exists() {
        anyhow::ensure!(
            path.canonicalize()?.starts_with(root.canonicalize()?),
            "recording resolves outside its configured root"
        );
    }
    Ok(path)
}

#[derive(Deserialize)]
struct NativeInventory {
    parts: Vec<NativePart>,
}

#[derive(Deserialize)]
struct NativePart {
    file: String,
    size_bytes: u64,
    sha256: String,
}

fn inventory_hash(
    paths: &crate::storage_settings::StoragePaths,
    id: &str,
) -> Result<Option<String>> {
    let dir = crate::storage::meeting_recording_paths_at(&paths.recordings, id)?.directory;
    let path = dir.join("native_inventory.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    anyhow::ensure!(
        path.canonicalize()?
            .starts_with(paths.recordings.canonicalize()?)
            && std::fs::symlink_metadata(&path)?.is_file(),
        "invalid inventory path"
    );
    Ok(Some(crate::audio::codec::sha256_file(&path)?))
}

pub(crate) fn validate_inventory(
    paths: &crate::storage_settings::StoragePaths,
    id: &str,
    expected: &str,
) -> Result<()> {
    let dir = crate::storage::meeting_recording_paths_at(&paths.recordings, id)?.directory;
    let path = dir.join("native_inventory.json");
    anyhow::ensure!(
        dir.canonicalize()?
            .starts_with(paths.recordings.canonicalize()?)
            && std::fs::symlink_metadata(&path)?.is_file(),
        "invalid native inventory"
    );
    let bytes = std::fs::read(path)?;
    anyhow::ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == expected,
        "native inventory changed"
    );
    let inventory: NativeInventory = serde_json::from_slice(&bytes)?;
    for part in inventory.parts {
        let name = Path::new(&part.file);
        anyhow::ensure!(
            name.file_name() == Some(name.as_os_str())
                && part.file.ends_with(".wav")
                && !part.file.contains(':'),
            "invalid native WAV path"
        );
        let file = dir.join(name);
        let meta = std::fs::symlink_metadata(&file)
            .with_context(|| format!("missing {}", file.display()))?;
        anyhow::ensure!(
            meta.is_file()
                && meta.len() == part.size_bytes
                && crate::audio::codec::sha256_file(&file)? == part.sha256,
            "native WAV checksum mismatch: {}",
            file.display()
        );
    }
    Ok(())
}

pub(crate) fn validate_candidate_audio(
    connection: &Connection,
    paths: &crate::storage_settings::StoragePaths,
) -> Result<()> {
    for (table, column, checksum_column) in [
        ("audio_files", "path", "NULL"),
        ("recording_sources", "file_path", "checksum"),
    ] {
        let mut statement =
            connection.prepare(&format!("SELECT {column},{checksum_column} FROM {table}"))?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (file, checksum) = row?;
            let file = Path::new(&file);
            anyhow::ensure!(
                file.is_file(),
                "recording became unavailable; rebuild and review recovery"
            );
            let resolved = file.canonicalize()?;
            let inside_root = [&paths.recordings, &paths.data_root].iter().any(|root| {
                root.canonicalize()
                    .is_ok_and(|root| resolved.starts_with(root))
            });
            anyhow::ensure!(inside_root, "recording resolves outside configured roots");
            if let Some(checksum) = checksum {
                anyhow::ensure!(
                    crate::audio::codec::sha256_file(file)? == checksum,
                    "recording changed since recovery review"
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn rebuild(paths: &crate::storage_settings::StoragePaths) -> Result<RebuildReport> {
    match rebuild_inner(paths) {
        Ok(report) => Ok(report),
        Err(error) => Ok(RebuildReport {
            candidate_database: None,
            meetings: 0,
            warnings: vec![format!("Recovery could not be completed: {error:#}")],
            can_activate: false,
            inventories: BTreeMap::new(),
        }),
    }
}

fn rebuild_inner(paths: &crate::storage_settings::StoragePaths) -> Result<RebuildReport> {
    let directory = paths.transcripts.join("meeting-records");
    let mut records = Vec::new();
    let mut inventories = BTreeMap::new();
    let mut warnings = Vec::new();
    for entry in std::fs::read_dir(&directory).context("no published meeting records found")? {
        let entry = entry?;
        if entry.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        match read_record(&entry) {
            Ok(payload) => records.push(payload),
            Err(error) => warnings.push(format!(
                "Could not restore record {}: {error:#}",
                entry.file_name().to_string_lossy()
            )),
        }
    }
    if records.is_empty() {
        if warnings.is_empty() {
            warnings.push("No published meeting records were found.".into());
        }
        return Ok(RebuildReport {
            candidate_database: None,
            meetings: 0,
            warnings,
            can_activate: false,
            inventories: BTreeMap::new(),
        });
    }
    let candidate_root = paths
        .backups
        .join(format!("rebuild-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&candidate_root)?;
    let mut db = crate::storage::Database::open(&candidate_root)?;
    let source_usable = if paths.database.is_file() {
        match Connection::open_with_flags(
            &paths.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) {
            Ok(source) => {
                let integrity =
                    source.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0));
                let version =
                    source.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                        row.get::<_, i64>(0)
                    });
                let candidate_version = db.connection.query_row(
                    "SELECT MAX(version) FROM schema_migrations",
                    [],
                    |row| row.get::<_, i64>(0),
                )?;
                matches!(integrity, Ok(ref status) if status == "ok")
                    && matches!(version, Ok(value) if value == candidate_version)
            }
            Err(_) => false,
        }
    } else {
        false
    };
    if source_usable {
        db.connection.execute(
            "ATTACH DATABASE ?1 AS operational",
            [paths.database.to_string_lossy().as_ref()],
        )?;
    } else {
        warnings.push("Queue, checkpoints, and application settings could not be copied from the original database.".into());
    }
    let tx = db.connection.transaction()?;
    tx.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    let mut globals: BTreeMap<(String, i64), Map<String, Value>> = BTreeMap::new();
    match Connection::open_with_flags(&paths.database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|source| source.query_row("SELECT COUNT(*) FROM snapshot_outbox WHERE generation>published_generation", [], |row| row.get::<_, i64>(0))) {
        Ok(count) if count > 0 => warnings.push(format!("{count} meeting records have unpublished changes; this copy may not contain the latest edits.")),
        Err(_) => warnings.push("Could not check for unpublished changes in the original database.".into()),
        _ => {}
    }
    let mut meetings = 0;
    for payload in &mut records {
        let meeting_rows = payload
            .tables
            .get("meetings")
            .context("missing meeting data")?;
        anyhow::ensure!(meeting_rows.len() <= 1, "conflicting meeting records");
        if meeting_rows.is_empty() {
            continue;
        }
        anyhow::ensure!(
            meeting_rows[0].get("id").and_then(Value::as_str) == Some(payload.meeting_id.as_str()),
            "meeting identity mismatch"
        );
        let id = &payload.meeting_id;
        let check = (|| -> Result<()> {
            let expected = match &payload.native_inventory_sha256 {
                Some(hash) => Some(hash.clone()),
                None => inventory_hash(paths, id)?,
            };
            if let Some(hash) = expected {
                validate_inventory(paths, id, &hash)?;
                inventories.insert(id.clone(), hash);
            }
            Ok(())
        })();
        if let Err(error) = check {
            warnings.push(format!("Native recordings for {id}: {error:#}"));
        }
        for table in ["projects", "tags"] {
            for row in payload
                .tables
                .get(table)
                .context("missing referenced data")?
            {
                let id = row
                    .get("id")
                    .and_then(Value::as_i64)
                    .context("invalid reference identity")?;
                if let Some(previous) = globals.insert((table.into(), id), row.clone()) {
                    anyhow::ensure!(
                        previous == *row,
                        "conflicting {table} records; allow snapshot publication to finish and retry"
                    );
                }
            }
        }
        for (table, column) in [("audio_files", "path"), ("recording_sources", "file_path")] {
            for row in payload
                .tables
                .get_mut(table)
                .context("missing recording data")?
            {
                let value = row
                    .get(column)
                    .and_then(Value::as_str)
                    .context("invalid recording path")?;
                let path = restore_path(value, paths)?;
                if !path.is_file() {
                    warnings.push(format!("Missing recording: {}", path.display()));
                } else if let Some(checksum) = row.get("checksum").and_then(Value::as_str) {
                    if crate::audio::codec::sha256_file(&path)? != checksum {
                        warnings.push(format!("Recording checksum mismatch: {}", path.display()));
                    }
                }
                row.insert(column.into(), path.to_string_lossy().into_owned().into());
            }
        }
        meetings += 1;
    }
    for ((table, _), row) in globals {
        insert_record(&tx, &table, &row)?;
    }
    for payload in &records {
        for row in payload.tables.get("meetings").context("missing meeting")? {
            insert_record(&tx, "meetings", row)?;
        }
    }
    for table in MEETING_TABLES {
        for payload in &records {
            let Some(rows) = payload.tables.get(*table) else {
                // Schema 10 records predate meeting_participants.
                anyhow::ensure!(
                    matches!(*table, "meeting_participants" | "speaker_profiles"),
                    "missing meeting table"
                );
                continue;
            };
            for row in rows {
                anyhow::ensure!(
                    row.get("meeting_id").and_then(Value::as_str)
                        == Some(payload.meeting_id.as_str()),
                    "record belongs to a different meeting"
                );
                insert_record(&tx, table, row)?;
            }
        }
    }
    if source_usable {
        tx.execute_batch(
            "DELETE FROM settings;
            INSERT INTO settings SELECT * FROM operational.settings;
            INSERT INTO model_registry SELECT * FROM operational.model_registry;
            INSERT INTO processing_jobs SELECT * FROM operational.processing_jobs;
            INSERT INTO jobs SELECT * FROM operational.jobs;
            INSERT INTO job_checkpoints SELECT * FROM operational.job_checkpoints;
            INSERT INTO job_checkpoint_metadata SELECT * FROM operational.job_checkpoint_metadata;",
        )
        .context("could not preserve original queue and settings")?;
    }
    tx.commit()
        .context("rebuilt database has conflicting references")?;
    anyhow::ensure!(
        db.integrity_check()?,
        "rebuilt database failed integrity check"
    );
    db.checkpoint()?;
    Ok(RebuildReport {
        candidate_database: Some(
            candidate_root
                .join("database")
                .join("meetings.db")
                .to_string_lossy()
                .into_owned(),
        ),
        meetings,
        warnings,
        can_activate: false,
        inventories,
    })
}

fn rows(connection: &Connection, sql: &str, id: Option<&str>) -> Result<Vec<Map<String, Value>>> {
    let mut statement = connection.prepare(sql)?;
    let names = statement
        .column_names()
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    let mut query = if let Some(id) = id {
        statement.query([id])?
    } else {
        statement.query([])?
    };
    let mut result = Vec::new();
    while let Some(row) = query.next()? {
        let mut values = Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(v) => v.into(),
                ValueRef::Real(v) => serde_json::Number::from_f64(v)
                    .context("non-finite database value")?
                    .into(),
                ValueRef::Text(v) => std::str::from_utf8(v)?.to_owned().into(),
                ValueRef::Blob(_) => anyhow::bail!("unsupported binary value in meeting record"),
            };
            values.insert(name.clone(), value);
        }
        result.push(values);
    }
    Ok(result)
}

/// Writes `bytes` to a temporary file beside `destination`, then atomically replaces it.
pub(crate) fn write_atomically(destination: &Path, bytes: &[u8]) -> Result<()> {
    let directory = destination
        .parent()
        .context("destination has no parent directory")?;
    let temporary = directory.join(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        crate::storage_settings::atomic_replace(&temporary, destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Self-describing copy of a published meeting row. Its core fields match `MeetingMetadata`,
/// so existing readers of `recording_metadata.json` keep working.
fn recording_metadata(row: &Map<String, Value>, generation: i64) -> Value {
    let text = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or("");
    let number = |key: &str| row.get(key).and_then(Value::as_u64).unwrap_or(0);
    serde_json::json!({
        "schema": 1,
        "meeting_id": text("id"),
        "title": text("title"),
        "start_time_ms": number("start_time_ms"),
        "duration_ms": number("duration_ms"),
        "mic_device": text("mic_device"),
        "sys_device": text("sys_device"),
        "status": text("status"),
        "generation": generation,
        "published_at_ms": crate::current_time_ms(),
    })
}

fn write_recording_metadata(
    paths: &crate::storage_settings::StoragePaths,
    meeting_id: &str,
    metadata: &Value,
) -> Result<()> {
    let recording = crate::storage::meeting_recording_paths_at(&paths.recordings, meeting_id)?;
    if !recording.directory.is_dir() {
        return Ok(());
    }
    write_atomically(
        &recording.directory.join("recording_metadata.json"),
        &serde_json::to_vec_pretty(metadata)?,
    )
}

pub(crate) fn publish_pending(
    db: &crate::storage::Database,
    paths: &crate::storage_settings::StoragePaths,
) -> Result<usize> {
    use fs2::FileExt;
    let directory = paths.transcripts.join("meeting-records");
    std::fs::create_dir_all(&directory)?;
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("publisher.lock"))?;
    if lease.try_lock_exclusive().is_err() {
        return Ok(0);
    }
    let mut count = 0;
    loop {
        let tx = db.connection.unchecked_transaction()?;
        let pending: Option<(String, i64)> = tx
            .query_row(
                "SELECT meeting_id,generation FROM snapshot_outbox WHERE generation>published_generation ORDER BY meeting_id LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((id, generation)) = pending else {
            break;
        };
        let mut tables = BTreeMap::new();
        tables.insert(
            "meetings".into(),
            rows(&tx, "SELECT * FROM meetings WHERE id=?1", Some(&id))?,
        );
        for table in MEETING_TABLES {
            tables.insert(
                (*table).into(),
                rows(
                    &tx,
                    &format!("SELECT * FROM {table} WHERE meeting_id=?1 ORDER BY rowid"),
                    Some(&id),
                )?,
            );
        }
        for table in ["projects", "tags"] {
            tables.insert(
                table.into(),
                rows(&tx, &format!("SELECT * FROM {table} ORDER BY id"), None)?,
            );
        }
        for (table, column) in [("audio_files", "path"), ("recording_sources", "file_path")] {
            if let Some(records) = tables.get_mut(table) {
                for record in records {
                    if let Some(Value::String(value)) = record.get_mut(column) {
                        let path = Path::new(value.as_str());
                        // Repaired WAV paths may carry the Windows verbatim prefix
                        // even when the configured root uses a drive letter.
                        for (label, root) in [
                            ("recordings", &paths.recordings),
                            ("data", &paths.data_root),
                        ] {
                            let relative = path
                                .strip_prefix(root)
                                .ok()
                                .map(Path::to_path_buf)
                                .or_else(|| {
                                    path.canonicalize()
                                        .ok()?
                                        .strip_prefix(root.canonicalize().ok()?)
                                        .ok()
                                        .map(Path::to_path_buf)
                                });
                            if let Some(relative) = relative {
                                *value = format!("{label}:{}", relative.to_string_lossy());
                                break;
                            }
                        }
                    }
                }
            }
        }
        tx.commit()?;
        let payload = Payload {
            schema: 1,
            meeting_id: id.clone(),
            generation,
            native_inventory_sha256: inventory_hash(paths, &id)?,
            tables,
        };
        let metadata = payload
            .tables
            .get("meetings")
            .and_then(|rows| rows.first())
            .map(|row| recording_metadata(row, generation));
        let checksum = format!("{:x}", Sha256::digest(serde_json::to_vec(&payload)?));
        let bytes = serde_json::to_vec(&Envelope { checksum, payload })?;
        let name = format!("{:x}.json", Sha256::digest(id.as_bytes()));
        write_atomically(&directory.join(name), &bytes)?;
        if let Some(metadata) = metadata {
            // The published record is the source of truth; a missing or unwritable
            // recording folder must not block publication.
            if let Err(error) = write_recording_metadata(paths, &id, &metadata) {
                tracing::warn!(%error, "failed to write recording metadata");
            }
        }
        db.connection.execute(
            "UPDATE snapshot_outbox SET published_generation=?2 WHERE meeting_id=?1 AND generation=?2",
            rusqlite::params![id, generation],
        )?;
        count += 1;
        // Bound work per pass, including when capture keeps changing a meeting.
        if count >= 32 {
            break;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Database;
    use crate::storage_settings::StorageManager;

    #[test]
    fn insert_record_defaults_columns_missing_from_older_records() {
        let connection = Connection::open_in_memory().expect("connection");
        connection
            .execute_batch(
                "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT NOT NULL DEFAULT '');",
            )
            .expect("table");
        let old_row = serde_json::json!({"id": 1, "name": "Alice"});
        insert_record(&connection, "t", old_row.as_object().expect("object")).expect("old row");
        let unknown = serde_json::json!({"id": 2, "name": "Bob", "missing": 1});
        assert!(insert_record(&connection, "t", unknown.as_object().expect("object")).is_err());
        let note: String = connection
            .query_row("SELECT note FROM t WHERE id=1", [], |row| row.get(0))
            .expect("note");
        assert_eq!(note, "");
    }

    #[test]
    fn rebuilds_meeting_data_when_database_copy_is_missing() {
        let root =
            std::env::temp_dir().join(format!("orca-missing-db-{}", uuid::Uuid::new_v4().simple()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&root.join("config"), &data).expect("settings");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms,notes) VALUES ('m','Recovered',0,0,'','','completed',0,'important note'); INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (7,'m',0,'test','original'); UPDATE meetings SET active_version_id=7 WHERE id='m'; INSERT INTO segments(meeting_id,version_id,source,start_ms,end_ms,text,original_text,is_edited) VALUES ('m',7,'system',0,100,'edited','original',1);").expect("fixture");
        publish_pending(&db, &paths).expect("publication");
        drop(db);
        std::fs::remove_file(&paths.database).expect("remove database copy");
        std::fs::write(data.join("orca.sqlite"), b"old legacy database")
            .expect("legacy placeholder");
        assert!(Database::open(&data).is_err());
        assert!(!paths.database.exists());
        let report = rebuild(&paths).expect("report");
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Queue, checkpoints"))
        );
        let candidate = Connection::open(report.candidate_database.expect("candidate"))
            .expect("candidate database");
        let (note, text, active): (String, String, i64) = candidate.query_row("SELECT m.notes,s.text,m.active_version_id FROM meetings m JOIN segments s ON s.meeting_id=m.id", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).expect("restored data");
        assert_eq!(
            (note, text, active),
            ("important note".into(), "edited".into(), 7)
        );
        assert!(!paths.database.exists());
        drop(candidate);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn reports_conflicting_shared_metadata_without_activating_a_candidate() {
        let root =
            std::env::temp_dir().join(format!("orca-conflict-{}", uuid::Uuid::new_v4().simple()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&root.join("config"), &data).expect("settings");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('a','A',0,0,'','','completed',0),('b','B',0,0,'','','completed',0); INSERT INTO tags(id,name) VALUES (1,'Old');").expect("fixture");
        publish_pending(&db, &paths).expect("first publication");
        let record = paths
            .transcripts
            .join("meeting-records")
            .join(format!("{:x}.json", Sha256::digest(b"a")));
        let old = std::fs::read(&record).expect("old record");
        db.connection
            .execute("UPDATE tags SET name='New' WHERE id=1", [])
            .expect("edit tag");
        publish_pending(&db, &paths).expect("second publication");
        std::fs::write(record, old).expect("simulate interrupted publication");
        let report = rebuild(&paths).expect("report");
        assert!(report.candidate_database.is_none());
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("conflicting tags"))
        );
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn publishes_and_replays_transactional_meeting_changes() {
        let root =
            std::env::temp_dir().join(format!("orca-snapshot-{}", uuid::Uuid::new_v4().simple()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&root.join("config"), &data).expect("settings");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Original',0,0,'','','completed',0)").expect("meeting");
        assert_eq!(publish_pending(&db, &paths).expect("publish"), 1);
        assert_eq!(publish_pending(&db, &paths).expect("no work"), 0);
        let name = format!("{:x}.json", Sha256::digest(b"m"));
        let path = paths.transcripts.join("meeting-records").join(name);
        let first: Envelope =
            serde_json::from_slice(&std::fs::read(&path).expect("record")).expect("parse");
        assert_eq!(first.payload.tables["meetings"][0]["title"], "Original");
        assert_eq!(
            first.checksum,
            format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&first.payload).expect("encode"))
            )
        );
        db.connection
            .execute_batch("BEGIN; UPDATE meetings SET title='Rolled back' WHERE id='m'; ROLLBACK;")
            .expect("rollback");
        assert_eq!(
            publish_pending(&db, &paths).expect("no rolled back publication"),
            0
        );
        db.connection
            .execute("UPDATE meetings SET title='Edited' WHERE id='m'", [])
            .expect("edit");
        drop(db);
        let reopened = Database::open(&data).expect("restart");
        assert_eq!(publish_pending(&reopened, &paths).expect("replay"), 1);
        let second: Envelope =
            serde_json::from_slice(&std::fs::read(path).expect("record")).expect("parse");
        assert!(second.payload.generation > first.payload.generation);
        assert_eq!(second.payload.tables["meetings"][0]["title"], "Edited");
        drop(reopened);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn publishes_recording_metadata_next_to_audio() {
        let root =
            std::env::temp_dir().join(format!("orca-rec-meta-{}", uuid::Uuid::new_v4().simple()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&root.join("config"), &data).expect("settings");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Original',5,0,'mic','sys','completed',0),('gone','Gone',0,0,'','','completed',0)").expect("meetings");
        let folder = crate::storage::meeting_recording_paths_at(&paths.recordings, "m")
            .expect("recording paths")
            .directory;
        std::fs::create_dir_all(&folder).expect("recording folder");
        assert_eq!(publish_pending(&db, &paths).expect("publish"), 2);
        let metadata_path = folder.join("recording_metadata.json");
        let first: crate::models::MeetingMetadata =
            serde_json::from_slice(&std::fs::read(&metadata_path).expect("metadata"))
                .expect("MeetingMetadata-compatible");
        assert_eq!(
            (first.meeting_id.as_str(), first.title.as_str()),
            ("m", "Original")
        );
        assert_eq!((first.mic_device.as_str(), first.start_time_ms), ("mic", 5));
        db.connection
            .execute("UPDATE meetings SET title='Edited' WHERE id='m'", [])
            .expect("edit");
        assert_eq!(publish_pending(&db, &paths).expect("republish"), 1);
        let edited: Value =
            serde_json::from_slice(&std::fs::read(&metadata_path).expect("metadata"))
                .expect("json");
        assert_eq!(edited["title"], "Edited");
        assert!(edited["generation"].as_i64() > Some(0));
        assert!(std::fs::read_dir(&folder).expect("folder").all(|entry| {
            !entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn rebuild_restores_edited_transcripts_and_rejects_damaged_records() {
        let root =
            std::env::temp_dir().join(format!("orca-rebuild-{}", uuid::Uuid::new_v4().simple()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&root.join("config"), &data).expect("settings");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms,notes) VALUES ('m','Meeting',0,0,'','','completed',0,'notes'); INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (7,'m',0,'test','original'); UPDATE meetings SET active_version_id=7 WHERE id='m'; INSERT INTO segments(meeting_id,version_id,source,start_ms,end_ms,text,original_text,is_edited) VALUES ('m',7,'system',0,100,'edited','original',1);").expect("fixture");
        std::fs::create_dir_all(&paths.recordings).expect("recordings");
        let audio = paths.recordings.join("audio.wav");
        std::fs::write(&audio, b"audio").expect("audio");
        let digest = crate::audio::codec::sha256_file(&audio).expect("checksum");
        db.connection.execute("INSERT INTO recording_sources(meeting_id,source,file_path,checksum) VALUES ('m','system',?1,?2)", rusqlite::params![audio.to_string_lossy(), digest]).expect("source");
        let job = db.enqueue_job("m", "{}").expect("queued job");
        db.claim_queued_job().expect("claim job");
        db.save_checkpoint_metadata(job, "identity", "{}")
            .expect("checkpoint metadata");
        db.set_idle_plugged_scheduling(true).expect("setting");
        assert_eq!(publish_pending(&db, &paths).expect("publish"), 1);
        let report = rebuild(&paths).expect("rebuild");
        assert_eq!(report.meetings, 1);
        assert!(report.warnings.is_empty());
        let rebuilt = Connection::open(report.candidate_database.as_ref().expect("candidate path"))
            .expect("candidate");
        let values: (String, i64, String, String) = rebuilt.query_row("SELECT m.notes,m.active_version_id,s.text,s.original_text FROM meetings m JOIN segments s ON s.meeting_id=m.id", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).expect("restored");
        assert_eq!(
            values,
            ("notes".into(), 7, "edited".into(), "original".into())
        );
        let restored_job: (String, String) = rebuilt.query_row("SELECT j.status,c.identity_json FROM jobs j JOIN job_checkpoint_metadata c ON c.job_id=j.id WHERE j.id=?1", [job], |row| Ok((row.get(0)?, row.get(1)?))).expect("restored queue");
        assert_eq!(restored_job, ("running".into(), "identity".into()));
        let setting: String = rebuilt
            .query_row(
                "SELECT value FROM settings WHERE key='idle_plugged_scheduling'",
                [],
                |row| row.get(0),
            )
            .expect("restored setting");
        assert_eq!(setting, "1");
        drop(rebuilt);
        std::fs::write(&audio, b"changed").expect("damage audio");
        assert!(
            rebuild(&paths)
                .expect("rebuild with warning")
                .warnings
                .iter()
                .any(|warning| warning.contains("checksum mismatch"))
        );
        let invalid = paths
            .transcripts
            .join("meeting-records")
            .join("unreadable.json");
        std::fs::write(&invalid, b"not json").expect("damaged second record");
        let partial = rebuild(&paths).expect("partial recovery");
        assert_eq!(partial.meetings, 1);
        assert!(partial.candidate_database.is_some());
        assert!(
            partial
                .warnings
                .iter()
                .any(|warning| warning.contains("unreadable.json"))
        );
        std::fs::remove_file(invalid).expect("remove damaged second record");
        let record = paths
            .transcripts
            .join("meeting-records")
            .join(format!("{:x}.json", Sha256::digest(b"m")));
        std::fs::write(record, b"damaged").expect("damage");
        let damaged_report = rebuild(&paths).expect("damaged record report");
        assert!(damaged_report.candidate_database.is_none());
        assert_eq!(damaged_report.meetings, 0);
        assert!(
            damaged_report
                .warnings
                .iter()
                .any(|warning| warning.contains("Could not restore record"))
        );
        let title: String = db
            .connection
            .query_row("SELECT title FROM meetings WHERE id='m'", [], |row| {
                row.get(0)
            })
            .expect("source intact");
        assert_eq!(title, "Meeting");
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
