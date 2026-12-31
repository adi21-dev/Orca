//! Portable library backups. A backup is a folder holding the published meeting
//! records, each meeting's recording folder, and a manifest. Import only adds meetings
//! that do not exist yet; it never overwrites or deletes existing data.
use crate::snapshots::{self, Payload};
use crate::storage::{Database, meeting_recording_paths_at};
use crate::storage_settings::{StorageManager, StoragePaths};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};
use tauri::Manager;

const MANIFEST: &str = "orca-backup.json";
const FORMAT: &str = "orca-library-backup";
const VERSION: u32 = 1;
const RECORDS: &str = "meeting-records";
const RECORDINGS: &str = "recordings";
const IMPORT_MARKER: &str = ".orca-import";
const PATH_COLUMNS: [(&str, &str); 2] =
    [("audio_files", "path"), ("recording_sources", "file_path")];

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    created_at_ms: i64,
    meetings: Vec<String>,
}

#[derive(Serialize, Default, Debug, PartialEq, Eq)]
pub(crate) struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
}

fn export_to(paths: &StoragePaths, destination: &Path) -> Result<PathBuf> {
    ensure!(
        destination.is_absolute() && destination.is_dir(),
        "Choose an existing folder for the backup"
    );
    let db = Database::open(&paths.data_root)?;
    // Publication is bounded per pass, so repeat until every record is current.
    while snapshots::publish_pending(&db, paths)? > 0 {}
    let pending: i64 = db.connection.query_row(
        "SELECT COUNT(*) FROM snapshot_outbox o JOIN meetings m ON m.id=o.meeting_id
         WHERE o.generation>o.published_generation",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        pending == 0,
        "Meeting records are still being saved. Try again in a moment."
    );
    let target = destination.join(format!("orca-library-{}", crate::current_time_ms()));
    ensure!(!target.exists(), "Backup folder already exists");
    let result = write_backup(paths, &db.meeting_ids()?, &target);
    if result.is_err() {
        let _ = fs::remove_dir_all(&target);
    }
    result.map(|()| target)
}

fn write_backup(paths: &StoragePaths, known: &[String], target: &Path) -> Result<()> {
    let records = target.join(RECORDS);
    let recordings = target.join(RECORDINGS);
    fs::create_dir_all(&records)?;
    fs::create_dir_all(&recordings)?;
    let mut meetings = Vec::new();
    for entry in fs::read_dir(paths.transcripts.join(RECORDS))
        .context("no published meeting records found")?
    {
        let entry = entry?;
        if entry.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let payload = snapshots::read_record(&entry)?;
        if !known.contains(&payload.meeting_id) {
            continue;
        }
        fs::copy(entry.path(), records.join(entry.file_name()))?;
        let source = meeting_recording_paths_at(&paths.recordings, &payload.meeting_id)?.directory;
        let destination = recordings.join(&payload.meeting_id);
        if source.is_dir() {
            copy_tree(&source, &destination)?;
        }
        // Older libraries keep audio outside the meeting folder; carry it in with the meeting.
        for (table, column) in PATH_COLUMNS {
            for row in payload.tables.get(table).into_iter().flatten() {
                let Some(value) = row.get(column).and_then(Value::as_str) else {
                    continue;
                };
                let file = snapshots::restore_path(value, paths)?;
                let target = destination.join(meeting_relative(value, &payload.meeting_id)?);
                if file.is_file() && !target.exists() {
                    fs::create_dir_all(target.parent().context("invalid recording path")?)?;
                    fs::copy(file, target)?;
                }
            }
        }
        meetings.push(payload.meeting_id);
    }
    let manifest = Manifest {
        format: FORMAT.into(),
        version: VERSION,
        created_at_ms: crate::current_time_ms(),
        meetings,
    };
    fs::write(target.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        ensure!(
            !kind.is_symlink(),
            "Recording folders with links cannot be backed up"
        );
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Rejects records that reference anything outside their own meeting folder, so a
/// crafted backup cannot write or read files elsewhere in the library.
fn validate_payload(root: &Path, manifest: &Manifest, payload: &Payload) -> Result<()> {
    meeting_recording_paths_at(root, &payload.meeting_id)?;
    ensure!(
        manifest.meetings.contains(&payload.meeting_id),
        "Backup record is not listed in its manifest"
    );
    let meetings = payload
        .tables
        .get("meetings")
        .context("Backup record has no meeting")?;
    ensure!(
        meetings.len() == 1
            && meetings[0].get("id").and_then(Value::as_str) == Some(payload.meeting_id.as_str()),
        "Backup record identity does not match"
    );
    for (table, rows) in &payload.tables {
        if matches!(table.as_str(), "meetings" | "projects" | "tags") {
            continue;
        }
        // Table names come from the file, so only meeting data may be written.
        ensure!(
            snapshots::MEETING_TABLES.contains(&table.as_str()),
            "Backup record contains an unsupported table"
        );
        for row in rows {
            ensure!(
                row.get("meeting_id").and_then(Value::as_str) == Some(payload.meeting_id.as_str()),
                "Backup record contains rows for another meeting"
            );
        }
    }
    for (table, column) in PATH_COLUMNS {
        for row in payload.tables.get(table).into_iter().flatten() {
            let value = row
                .get(column)
                .and_then(Value::as_str)
                .context("invalid recording path")?;
            meeting_relative(value, &payload.meeting_id)?;
        }
    }
    Ok(())
}

/// The location of a published recording path inside its meeting folder. Accepts files in
/// that folder and the legacy layout with files directly in the recordings root.
fn meeting_relative(value: &str, meeting_id: &str) -> Result<PathBuf> {
    let (in_data_root, rest) = match value.strip_prefix("recordings:") {
        Some(rest) => (false, rest),
        None => (
            true,
            value
                .strip_prefix("data:")
                .context("Recording path is outside the library")?,
        ),
    };
    let mut parts = Vec::new();
    for part in Path::new(rest).components() {
        let Component::Normal(part) = part else {
            anyhow::bail!("invalid relative recording path");
        };
        parts.push(part);
    }
    if in_data_root && parts.len() > 1 {
        ensure!(
            parts.remove(0) == RECORDINGS,
            "Recording path is outside its meeting folder"
        );
    }
    if parts.len() > 1 {
        ensure!(
            parts.remove(0) == meeting_id,
            "Recording path is outside its meeting folder"
        );
    }
    ensure!(!parts.is_empty(), "invalid recording path");
    Ok(parts.iter().collect())
}

fn meeting_exists(db: &Database, paths: &StoragePaths, id: &str) -> Result<bool> {
    let known: bool = db.connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM meetings WHERE id=?1)",
        [id],
        |r| r.get(0),
    )?;
    if known {
        return Ok(true);
    }
    let directory = meeting_recording_paths_at(&paths.recordings, id)?.directory;
    // A marker means an earlier import stopped before saving the meeting.
    if directory.join(IMPORT_MARKER).is_file() {
        fs::remove_dir_all(&directory)?;
    }
    Ok(directory.exists())
}

type Row = serde_json::Map<String, Value>;
type IdMap = HashMap<i64, i64>;

fn remap(row: &mut Row, column: &str, ids: &IdMap) -> Result<()> {
    if let Some(old) = row.get(column).and_then(Value::as_i64) {
        let new = ids
            .get(&old)
            .context("Backup record has a broken reference")?;
        row.insert(column.into(), (*new).into());
    }
    Ok(())
}

/// Inserts a row under a new ID and returns it, since backup IDs belong to another library.
fn insert_new(connection: &Connection, table: &str, mut row: Row) -> Result<i64> {
    row.remove("id");
    snapshots::insert_record(connection, table, &row)?;
    Ok(connection.last_insert_rowid())
}

/// Finds or creates the project or tag with the backup row's name.
fn shared_reference(
    connection: &Connection,
    payload: &Payload,
    table: &str,
    old_id: i64,
) -> Result<i64> {
    let row = payload
        .tables
        .get(table)
        .into_iter()
        .flatten()
        .find(|row| row.get("id").and_then(Value::as_i64) == Some(old_id))
        .context("Backup record has a broken reference")?;
    let name = row
        .get("name")
        .and_then(Value::as_str)
        .context("invalid reference name")?;
    let existing = connection
        .query_row(
            &format!("SELECT id FROM {table} WHERE name=?1"),
            [name],
            |r| r.get(0),
        )
        .optional()?;
    match existing {
        Some(id) => Ok(id),
        None => insert_new(connection, table, row.clone()),
    }
}

fn insert_rows(db: &Database, payload: &Payload, directory: &Path) -> Result<()> {
    let tx = db.connection.unchecked_transaction()?;
    tx.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    let mut meeting = payload
        .tables
        .get("meetings")
        .and_then(|rows| rows.first())
        .context("Backup record has no meeting")?
        .clone();
    let active_version = meeting.remove("active_version_id").and_then(|v| v.as_i64());
    if let Some(project) = meeting.get("project_id").and_then(Value::as_i64) {
        let id = shared_reference(&tx, payload, "projects", project)?;
        meeting.insert("project_id".into(), id.into());
    }
    snapshots::insert_record(&tx, "meetings", &meeting)?;

    let rows = |table: &str| payload.tables.get(table).into_iter().flatten().cloned();
    let mut speakers = IdMap::new();
    let mut versions = IdMap::new();
    for (table, ids) in [
        ("speakers", &mut speakers),
        ("transcript_versions", &mut versions),
    ] {
        for row in rows(table) {
            let old = row
                .get("id")
                .and_then(Value::as_i64)
                .context("invalid record identity")?;
            ids.insert(old, insert_new(&tx, table, row)?);
        }
    }
    for table in snapshots::MEETING_TABLES {
        if matches!(*table, "speakers" | "transcript_versions") {
            continue;
        }
        for mut row in rows(table) {
            remap(&mut row, "speaker_id", &speakers)?;
            remap(&mut row, "version_id", &versions)?;
            remap(&mut row, "speaker_version", &versions)?;
            if let Some(tag) = row.get("tag_id").and_then(Value::as_i64) {
                let id = shared_reference(&tx, payload, "tags", tag)?;
                row.insert("tag_id".into(), id.into());
            }
            for (path_table, column) in PATH_COLUMNS {
                if *table == path_table {
                    let value = row
                        .get(column)
                        .and_then(Value::as_str)
                        .context("invalid recording path")?;
                    let path = directory.join(meeting_relative(value, &payload.meeting_id)?);
                    row.insert(column.into(), path.to_string_lossy().into_owned().into());
                }
            }
            insert_new(&tx, table, row)?;
        }
    }
    if let Some(old) = active_version {
        let id = versions
            .get(&old)
            .context("Backup record has a broken reference")?;
        tx.execute(
            "UPDATE meetings SET active_version_id=?2 WHERE id=?1",
            rusqlite::params![payload.meeting_id, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn restore_meeting(
    db: &Database,
    paths: &StoragePaths,
    source: &Path,
    payload: &Payload,
) -> Result<()> {
    let directory = meeting_recording_paths_at(&paths.recordings, &payload.meeting_id)?.directory;
    let source_dir = source.join(RECORDINGS).join(&payload.meeting_id);
    let created_directory = source_dir.is_dir();
    if created_directory {
        // Copy into a staging folder first so a failed copy never leaves a half-written meeting.
        let staged = paths
            .recordings
            .join(format!(".import-{}", uuid::Uuid::new_v4().simple()));
        if let Err(error) = copy_tree(&source_dir, &staged)
            .and_then(|()| Ok(fs::write(staged.join(IMPORT_MARKER), [])?))
        {
            let _ = fs::remove_dir_all(&staged);
            return Err(error);
        }
        fs::rename(&staged, &directory).inspect_err(|_| {
            let _ = fs::remove_dir_all(&staged);
        })?;
    }
    if let Err(error) = insert_rows(db, payload, &directory) {
        if created_directory {
            let _ = fs::remove_dir_all(&directory);
        }
        return Err(error);
    }
    if created_directory && let Err(error) = fs::remove_file(directory.join(IMPORT_MARKER)) {
        tracing::warn!(%error, "unable to remove import marker");
    }
    Ok(())
}

fn import_from(paths: &StoragePaths, source: &Path) -> Result<ImportReport> {
    ensure!(
        source.is_absolute() && source.is_dir(),
        "Choose an existing backup folder"
    );
    let source = source.canonicalize()?;
    let manifest: Manifest = serde_json::from_slice(
        &fs::read(source.join(MANIFEST)).context("This folder is not an Orca library backup")?,
    )?;
    ensure!(
        manifest.format == FORMAT && manifest.version == VERSION,
        "Unsupported library backup version"
    );
    // Validate every record before changing the library so a bad backup is rejected whole.
    let mut incoming = Vec::new();
    for entry in fs::read_dir(source.join(RECORDS))? {
        let entry = entry?;
        if entry.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let payload = snapshots::read_record(&entry)?;
        validate_payload(&paths.recordings, &manifest, &payload)?;
        incoming.push(payload);
    }
    let db = Database::open(&paths.data_root)?;
    let mut report = ImportReport::default();
    for payload in &incoming {
        if meeting_exists(&db, paths, &payload.meeting_id)? {
            report.skipped += 1;
            continue;
        }
        restore_meeting(&db, paths, &source, payload)?;
        report.imported += 1;
    }
    if report.imported > 0
        && let Err(error) = snapshots::publish_pending(&db, paths)
    {
        tracing::warn!(%error, "Imported meetings will be published on the next save");
    }
    Ok(report)
}

#[tauri::command]
pub(crate) async fn export_library_backup(
    app: tauri::AppHandle,
    destination: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<StorageManager>()
            .with_exclusive_cleanup(|paths| export_to(paths, Path::new(&destination)))
    })
    .await
    .map_err(|e| e.to_string())?
    .map(|path| path.display().to_string())
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) async fn import_library_backup(
    app: tauri::AppHandle,
    source: String,
) -> Result<ImportReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<StorageManager>()
            .with_exclusive_cleanup(|paths| import_from(paths, Path::new(&source)))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(name: &str) -> Result<(PathBuf, StoragePaths)> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "orca-backup-{name}-{}",
                uuid::Uuid::new_v4().simple()
            ));
        let manager = StorageManager::open(&root.join("config"), &root.join("data"))?;
        let paths = manager.paths()?;
        fs::create_dir_all(&paths.recordings)?;
        fs::create_dir_all(&paths.transcripts)?;
        Ok((root, paths))
    }

    fn seed_meeting(paths: &StoragePaths, title: &str) -> Result<()> {
        let db = Database::open(&paths.data_root)?;
        db.connection.execute(
            "INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms)
             VALUES ('m',?1,0,0,'','','completed',0)",
            [title],
        )?;
        db.connection.execute_batch(
            "INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','');
             UPDATE meetings SET active_version_id=1 WHERE id='m';
             INSERT INTO segments(meeting_id,version_id,source,start_ms,end_ms,text) VALUES ('m',1,'system',0,500,'hello');",
        )?;
        Ok(())
    }

    fn title(paths: &StoragePaths) -> Result<String> {
        let db = Database::open(&paths.data_root)?;
        Ok(db
            .connection
            .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r.get(0))?)
    }

    #[test]
    fn import_adds_missing_meetings_and_never_overwrites_existing_ones() -> Result<()> {
        let (source_root, source) = library("source")?;
        seed_meeting(&source, "Shared")?;
        let destination_dir = source_root.join("exports");
        fs::create_dir_all(&destination_dir)?;
        let backup = export_to(&source, &destination_dir)?;

        let (target_root, target) = library("target")?;
        assert_eq!(
            import_from(&target, &backup)?,
            ImportReport {
                imported: 1,
                skipped: 0
            }
        );
        assert_eq!(title(&target)?, "Shared");
        assert_eq!(
            import_from(&target, &backup)?,
            ImportReport {
                imported: 0,
                skipped: 1
            }
        );

        let (existing_root, existing) = library("existing")?;
        seed_meeting(&existing, "Mine")?;
        assert_eq!(
            import_from(&existing, &backup)?,
            ImportReport {
                imported: 0,
                skipped: 1
            }
        );
        assert_eq!(title(&existing)?, "Mine");

        fs::remove_dir_all(source_root)?;
        fs::remove_dir_all(target_root)?;
        fs::remove_dir_all(existing_root)?;
        Ok(())
    }

    #[test]
    fn restores_audio_and_renumbers_rows_into_a_library_that_has_data() -> Result<()> {
        let (source_root, source) = library("full")?;
        seed_meeting(&source, "Shared")?;
        let db = Database::open(&source.data_root)?;
        let audio = source.recordings.join("m").join("system-m.wav");
        fs::create_dir_all(audio.parent().context("parent")?)?;
        fs::write(&audio, b"audio")?;
        db.connection.execute(
            "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES('m','system',?1)",
            [audio.to_string_lossy().as_ref()],
        )?;
        db.connection.execute_batch(
            "INSERT INTO tags(id,name) VALUES (1,'client');
             INSERT INTO meeting_tags(meeting_id,tag_id) VALUES ('m',1);",
        )?;
        drop(db);
        let exports = source_root.join("exports");
        fs::create_dir_all(&exports)?;
        let backup = export_to(&source, &exports)?;

        let (target_root, target) = library("busy")?;
        let db = Database::open(&target.data_root)?;
        db.connection.execute_batch(
            "INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms)
             VALUES ('other','Other',0,0,'','','completed',0);
             INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'other',0,'test','');
             INSERT INTO tags(id,name) VALUES (1,'internal');",
        )?;
        drop(db);

        assert_eq!(import_from(&target, &backup)?.imported, 1);

        let db = Database::open(&target.data_root)?;
        let (text, tag, path): (String, String, String) = db.connection.query_row(
            "SELECT s.text,t.name,r.file_path FROM meetings m
             JOIN segments s ON s.version_id=m.active_version_id
             JOIN meeting_tags x ON x.meeting_id=m.id JOIN tags t ON t.id=x.tag_id
             JOIN recording_sources r ON r.meeting_id=m.id WHERE m.id='m'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!((text.as_str(), tag.as_str()), ("hello", "client"));
        assert_eq!(fs::read(path)?, b"audio");
        drop(db);
        fs::remove_dir_all(source_root)?;
        fs::remove_dir_all(target_root)?;
        Ok(())
    }

    #[test]
    fn validation_rejects_recording_paths_outside_the_meeting_folder() -> Result<()> {
        let (root, paths) = library("validate")?;
        let manifest = Manifest {
            format: FORMAT.into(),
            version: VERSION,
            created_at_ms: 0,
            meetings: vec!["m".into()],
        };
        let record = |path: &str| -> Result<Payload> {
            Ok(serde_json::from_value(serde_json::json!({
                "schema": 1,
                "meeting_id": "m",
                "generation": 1,
                "tables": {
                    "meetings": [{"id": "m"}],
                    "recording_sources": [{"meeting_id": "m", "file_path": path}]
                }
            }))?)
        };
        assert!(
            validate_payload(
                &paths.recordings,
                &manifest,
                &record("recordings:m/system-m.wav")?
            )
            .is_ok()
        );
        assert!(
            validate_payload(
                &paths.recordings,
                &manifest,
                &record("recordings:../escape.wav")?
            )
            .is_err()
        );
        assert!(
            validate_payload(
                &paths.recordings,
                &manifest,
                &record("recordings:other/system.wav")?
            )
            .is_err()
        );
        assert!(
            validate_payload(
                &paths.recordings,
                &manifest,
                &record("data:m/system-m.wav")?
            )
            .is_err()
        );
        let mut settings = record("recordings:m\\system-m.wav")?;
        assert!(validate_payload(&paths.recordings, &manifest, &settings).is_ok());
        settings.tables.insert(
            "settings".into(),
            vec![serde_json::from_value(
                serde_json::json!({"key": "audio_retention_days", "value": "1"}),
            )?],
        );
        assert!(validate_payload(&paths.recordings, &manifest, &settings).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
