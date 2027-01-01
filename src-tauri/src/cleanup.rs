use crate::{
    storage::{Database, meeting_recording_paths_at},
    storage_settings::{StorageManager, StoragePaths},
};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use tauri::Manager;

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0,
                    "Linked storage path: {}",
                    path.display()
                );
            }
            ensure!(
                !meta.file_type().is_symlink(),
                "Linked storage path: {}",
                path.display()
            );
            Ok(Some(meta))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Cannot inspect {}", path.display())),
    }
}

// Validate each resolved path before using it. Reject redirected directories and
// unfamiliar entries so a bad database or junction cannot widen the cleanup.
fn validate(path: &Path, root: &Path) -> Result<Option<fs::Metadata>> {
    let Some(meta) = metadata(path)? else {
        return Ok(None);
    };
    let canonical = path.canonicalize()?;
    ensure!(
        canonical == path && canonical != root && canonical.starts_with(root),
        "File is outside its cleanup scope: {}",
        path.display()
    );
    Ok(Some(meta))
}

#[derive(Default)]
struct Files {
    files: BTreeSet<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Files {
    fn collect(&mut self, root: &Path, path: &Path) -> Result<()> {
        let Some(meta) = validate(path, root)? else {
            return Ok(());
        };
        if meta.is_file() {
            self.files.insert(path.to_path_buf());
        } else {
            ensure!(
                meta.is_dir(),
                "Unsupported storage entry: {}",
                path.display()
            );
            for child in fs::read_dir(path)? {
                self.collect(root, &child?.path())?;
            }
            self.dirs.push(path.to_path_buf());
        }
        Ok(())
    }

    fn remove(self) -> Result<()> {
        for file in self.files {
            fs::remove_file(&file)
                .with_context(|| format!("Could not remove {}", file.display()))?;
        }
        for dir in self.dirs {
            fs::remove_dir(&dir).with_context(|| format!("Could not remove {}", dir.display()))?;
        }
        Ok(())
    }
}

fn meeting_dir(paths: &StoragePaths, id: &str) -> Result<(PathBuf, PathBuf)> {
    ensure!(
        !id.contains(':') && !id.ends_with(['.', ' ']),
        "Invalid meeting identifier"
    );
    let root = paths
        .recordings
        .canonicalize()
        .context("Recording storage must be available")?;
    let directory = meeting_recording_paths_at(&root, id)?.directory;
    ensure!(
        directory.parent() == Some(root.as_path()),
        "Invalid meeting directory"
    );
    if let Some(meta) = validate(&directory, &root)? {
        ensure!(meta.is_dir(), "Invalid meeting directory");
    }
    Ok((root, directory))
}

fn registered_audio(
    db: &Database,
    id: &str,
    root: &Path,
    directory: &Path,
    files: &mut Files,
) -> Result<()> {
    let mut statement = db.connection.prepare(
        "SELECT file_path FROM recording_sources WHERE meeting_id=?1 UNION SELECT path FROM audio_files WHERE meeting_id=?1",
    )?;
    let paths = statement
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for raw in paths {
        let path = Path::new(&raw);
        if metadata(path)?.is_none() {
            continue;
        }
        let path = path.canonicalize()?;
        // Older recordings may be stored directly under the recordings root.
        let legacy = path.parent() == Some(root)
            && ["microphone", "system"].iter().any(|source| {
                path.file_stem().and_then(|s| s.to_str()) == Some(format!("{source}-{id}").as_str())
            });
        ensure!(
            path.starts_with(directory) || legacy,
            "Unrecognized recording location: {}",
            path.display()
        );
        ensure!(
            path.extension().is_some_and(
                |ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("flac")
            ),
            "Unrecognized audio file"
        );
        if let Some(meta) = validate(&path, root)? {
            ensure!(meta.is_file(), "Invalid audio path");
            files.files.insert(path);
        }
    }
    Ok(())
}

fn ensure_unshared(db: &Database, id: &str, files: &Files) -> Result<()> {
    let mut statement = db.connection.prepare("SELECT file_path FROM recording_sources WHERE meeting_id<>?1 UNION SELECT path FROM audio_files WHERE meeting_id<>?1")?;
    let rows = statement.query_map([id], |r| r.get::<_, String>(0))?;
    for row in rows {
        if let Ok(path) = Path::new(&row?).canonicalize() {
            ensure!(
                !files.files.contains(&path),
                "An audio file is also referenced by another meeting"
            );
        }
    }
    Ok(())
}

fn ensure_idle(db: &Database, id: &str, trashed: bool) -> Result<()> {
    let allowed = db.connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM meetings m WHERE id=?1 AND status!='recording'
         AND (deleted_at_ms IS NOT NULL)=?2 AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id
            AND j.status IN ('running','queued','paused','pausing','cancelling')))",
        params![id,trashed],|r|r.get::<_,bool>(0),
    )?;
    ensure!(allowed, "Meeting is unavailable or has an active job");
    Ok(())
}

fn clear_mixed_cache(cache_root: &Path) -> Result<()> {
    let Some(meta) = metadata(cache_root)? else {
        return Ok(());
    };
    ensure!(meta.is_dir(), "Invalid app cache path");
    let root = cache_root.canonicalize()?;
    let cache = root.join("mixed-playback-v1");
    let Some(meta) = validate(&cache, &root)? else {
        return Ok(());
    };
    ensure!(meta.is_dir(), "Invalid playback cache");
    for entry in fs::read_dir(&cache)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "wav")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
            && validate(&path, &root)?.is_some_and(|m| m.is_file())
        {
            fs::remove_file(path)
                .context("Could not remove a cached mix. Close any playback and retry")?;
        }
    }
    Ok(())
}

fn purge(paths: &StoragePaths, db: &Database, id: &str) -> Result<()> {
    ensure_idle(db, id, true)?;
    let (root, directory) = meeting_dir(paths, id)?;
    let mut files = Files::default();
    files.collect(&root, &directory)?;
    registered_audio(db, id, &root, &directory, &mut files)?;
    let transcripts = paths.transcripts.canonicalize()?;
    let snapshots = transcripts.join("meeting-records");
    if let Some(meta) = validate(&snapshots, &transcripts)? {
        ensure!(meta.is_dir(), "Invalid meeting snapshot directory");
        let record = snapshots.join(format!("{:x}.json", Sha256::digest(id.as_bytes())));
        if let Some(meta) = validate(&record, &snapshots)? {
            ensure!(meta.is_file(), "Invalid meeting snapshot");
            files.files.insert(record);
        }
    }
    ensure_unshared(db, id, &files)?;
    // If deletion is interrupted the meeting stays in Trash and can be retried.
    files
        .remove()
        .context("Some files may already have been removed. Retry deletion from Trash")?;
    let transaction = db.connection.unchecked_transaction()?;
    transaction.execute(
        "DELETE FROM meetings WHERE id=?1 AND deleted_at_ms IS NOT NULL",
        [id],
    )?;
    transaction.execute("DELETE FROM snapshot_outbox WHERE meeting_id=?1", [id])?;
    transaction.commit()?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn permanently_delete_meeting(
    app: tauri::AppHandle,
    meeting_id: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cache = app.path().app_cache_dir()?;
        app.state::<StorageManager>()
            .with_exclusive_cleanup(|paths| {
                let db = Database::open(&paths.data_root)?;
                ensure_idle(&db, &meeting_id, true)?;
                clear_mixed_cache(&cache)?;
                purge(paths, &db, &meeting_id)
            })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

fn is_audio_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".wav")
        || lower.ends_with(".flac")
        || (lower.ends_with(".tmp") && (lower.contains(".wav.") || lower.contains(".flac.")))
}

fn audio_only_plan(paths: &StoragePaths, db: &Database, id: &str) -> Result<Files> {
    let (root, directory) = meeting_dir(paths, id)?;
    let mut files = Files::default();
    registered_audio(db, id, &root, &directory, &mut files)?;
    if directory.is_dir() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| {
                    is_audio_filename(name)
                        || matches!(
                            name,
                            "native_inventory.json" | "native_inventory.tmp" | "native_audio.json"
                        )
                })
            {
                if let Some(meta) = validate(&path, &root)? {
                    ensure!(meta.is_file(), "Invalid recording file");
                    files.files.insert(path);
                }
            }
        }
    }
    ensure_unshared(db, id, &files)?;
    Ok(files)
}

fn remove_audio(paths: &StoragePaths, db: &Database, id: &str) -> Result<()> {
    ensure_idle(db, id, false)?;
    audio_only_plan(paths, db, id)?.remove().context(
        "Some audio files may already have been removed. Retry cleanup for this meeting",
    )?;
    let tx = db.connection.unchecked_transaction()?;
    tx.execute("DELETE FROM recording_sources WHERE meeting_id=?1", [id])?;
    tx.execute("DELETE FROM audio_files WHERE meeting_id=?1", [id])?;
    tx.execute("UPDATE jobs SET status='cancelled',phase='cancelled',error='Recording audio was removed' WHERE meeting_id=?1 AND status='interrupted'",[id])?;
    tx.execute("INSERT INTO capture_events(meeting_id,time_ms,type,detail)
         SELECT ?1,0,'audio_removed','Audio files were deleted from storage'
         WHERE NOT EXISTS(SELECT 1 FROM capture_events WHERE meeting_id=?1 AND type='audio_removed')",[id])?;
    tx.commit()?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn delete_meeting_audio(
    app: tauri::AppHandle,
    meeting_id: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let cache = app.path().app_cache_dir()?;
        app.state::<StorageManager>()
            .with_exclusive_cleanup(|paths| {
                let db = Database::open(&paths.data_root)?;
                ensure_idle(&db, &meeting_id, false)?;
                clear_mixed_cache(&cache)?;
                remove_audio(paths, &db, &meeting_id)?;
                if let Err(error) = crate::snapshots::publish_pending(&db, paths) {
                    tracing::warn!(%error,"Audio deletion snapshot will be retried");
                }
                Ok(())
            })?;
        use tauri::Emitter;
        let _ = app.emit("recording-audio-removed", ());
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[derive(serde::Serialize, Default)]
pub(crate) struct MeetingStorageUsage {
    id: String,
    title: String,
    trashed: bool,
    native_bytes: u64,
    playback_bytes: u64,
    snapshot_bytes: u64,
    metadata_bytes: u64,
    error: Option<String>,
}

impl MeetingStorageUsage {
    fn total(&self) -> u64 {
        self.native_bytes + self.playback_bytes + self.snapshot_bytes + self.metadata_bytes
    }
}

fn measure_meeting(
    paths: &StoragePaths,
    db: &Database,
    row: &mut MeetingStorageUsage,
) -> Result<()> {
    let (root, directory) = meeting_dir(paths, &row.id)?;
    let mut collection = Files::default();
    collection.collect(&root, &directory)?;
    registered_audio(db, &row.id, &root, &directory, &mut collection)?;
    for path in collection.files {
        let bytes = fs::metadata(&path)?.len();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !is_audio_filename(name) {
            row.metadata_bytes += bytes;
        } else if name.contains("-native") {
            row.native_bytes += bytes;
        } else {
            row.playback_bytes += bytes;
        }
    }
    let transcripts = paths.transcripts.canonicalize()?;
    let record = transcripts
        .join("meeting-records")
        .join(format!("{:x}.json", Sha256::digest(row.id.as_bytes())));
    if let Some(meta) = validate(&record, &transcripts)? {
        ensure!(meta.is_file(), "Invalid meeting snapshot");
        row.snapshot_bytes = meta.len();
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_meeting_storage_usage(
    app: tauri::AppHandle,
) -> Result<Vec<MeetingStorageUsage>, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<_> {
        let storage = app.state::<StorageManager>();
        let _guard = storage.begin_recording()?;
        let paths = storage.paths()?;
        let db = Database::open(&paths.data_root)?;
        let mut statement = db.connection.prepare(
            "SELECT id,title,deleted_at_ms IS NOT NULL FROM meetings WHERE status!='recording'",
        )?;
        let mut rows = statement
            .query_map([], |r| {
                Ok(MeetingStorageUsage {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    trashed: r.get(2)?,
                    ..Default::default()
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for row in &mut rows {
            if let Err(error) = measure_meeting(&paths, &db, row) {
                row.error = Some(format!("{error:#}"));
            }
        }
        rows.sort_by(|a, b| b.total().cmp(&a.total()).then(a.title.cmp(&b.title)));
        Ok(rows)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

fn playback_issues(
    paths: &StoragePaths,
    db: &Database,
) -> Result<Vec<(String, String, String, String)>> {
    let root = paths.recordings.canonicalize().context(
        "Recording storage is unavailable; reconnect it before checking for missing files",
    )?;
    let mut statement = db.connection.prepare(
        "SELECT m.id,m.title,s.source,s.file_path FROM recording_sources s JOIN meetings m ON m.id=s.meeting_id
            WHERE m.deleted_at_ms IS NULL AND m.status!='recording' ORDER BY m.title COLLATE NOCASE,s.source",
    )?;
    let rows = statement.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut issues = Vec::new();
    for row in rows {
        let (id, title, source, file) = row?;
        let path = Path::new(&file);
        let problem = match metadata(path) {
            Ok(None) => Some("Playback file is missing"),
            Ok(Some(meta)) if meta.is_file() => match path.canonicalize() {
                Ok(path) if path.starts_with(&root) => None,
                Ok(_) => Some("Playback file is outside recording storage"),
                Err(_) => Some("Playback file cannot be accessed"),
            },
            Ok(Some(_)) => Some("Playback path is not a file"),
            Err(_) => Some("Playback file cannot be accessed safely"),
        };
        if let Some(problem) = problem {
            issues.push((id, title, source, problem.into()));
        }
    }
    Ok(issues)
}

#[tauri::command]
pub(crate) async fn check_recording_playback_files(
    app: tauri::AppHandle,
) -> Result<Vec<(String, String, String, String)>, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<_> {
        let storage = app.state::<StorageManager>();
        let _guard = storage.begin_recording()?;
        let paths = storage.paths()?;
        playback_issues(&paths, &Database::open(&paths.data_root)?)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

/// FR-L8: Trash keeps items for 30 days unless the user explicitly chooses otherwise.
/// A stored `0` means the user turned automatic deletion off; a missing key means they never chose.
const DEFAULT_TRASH_RETENTION_DAYS: u32 = 30;
const MIN_TRASH_RETENTION_DAYS: u32 = 30;
const MAX_TRASH_RETENTION_DAYS: u32 = 3650;

fn retention_days(db: &Database) -> Result<u32> {
    use rusqlite::OptionalExtension;
    let stored = db
        .connection
        .query_row(
            "SELECT value FROM settings WHERE key='trash_retention_days'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(DEFAULT_TRASH_RETENTION_DAYS);
    };
    let days = stored.parse::<u32>()?;
    ensure!(
        days <= MAX_TRASH_RETENTION_DAYS,
        "Invalid stored Trash retention period"
    );
    Ok(match days {
        0 => 0,
        // Values below the floor can only come from older builds; never purge sooner than the floor.
        _ => days.max(MIN_TRASH_RETENTION_DAYS),
    })
}

fn expired_trash(db: &Database, now: i64, days: u32) -> Result<Vec<String>> {
    if days == 0 {
        return Ok(Vec::new());
    }
    let cutoff = now.saturating_sub(i64::from(days) * 86_400_000);
    // The default was never chosen by the user, so items trashed before it existed
    // get the full period from the first time it applied.
    let chosen: bool = db.connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key='trash_retention_days')",
        [],
        |r| r.get(0),
    )?;
    if !chosen {
        db.connection.execute(
            "INSERT OR IGNORE INTO settings(key,value) VALUES ('trash_default_since_ms',?1)",
            [now.to_string()],
        )?;
        let since: String = db.connection.query_row(
            "SELECT value FROM settings WHERE key='trash_default_since_ms'",
            [],
            |r| r.get(0),
        )?;
        if since.parse::<i64>()? > cutoff {
            return Ok(Vec::new());
        }
    }
    let mut statement = db
        .connection
        .prepare("SELECT id FROM meetings WHERE deleted_at_ms<=?1 ORDER BY deleted_at_ms,id")?;
    let rows = statement.query_map([cutoff], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[tauri::command]
pub(crate) fn get_trash_retention(
    storage: tauri::State<'_, StorageManager>,
) -> Result<u32, String> {
    (|| -> Result<_> {
        let _guard = storage.begin_recording()?;
        retention_days(&Database::open(&storage.paths()?.data_root)?)
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn set_trash_retention(
    storage: tauri::State<'_, StorageManager>,
    days: u32,
) -> Result<(), String> {
    (|| -> Result<_> {
        ensure!(
            days == 0 || (MIN_TRASH_RETENTION_DAYS..=MAX_TRASH_RETENTION_DAYS).contains(&days),
            "Enter 30 to 3650 days, or turn automatic deletion off"
        );
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        db.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('trash_retention_days',?1)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [days.to_string()],
        )?;
        Ok(())
    })()
    .map_err(|e| format!("{e:#}"))
}

pub(crate) fn spawn_retention(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        loop {
            prune_expired(&app);
            prune_expired_audio(&app);
            std::thread::sleep(std::time::Duration::from_secs(300));
        }
    });
}

fn prune_expired(app: &tauri::AppHandle) {
    let result = (|| -> Result<usize> {
        let storage = app.state::<StorageManager>();
        {
            let _guard = storage.begin_recording()?;
            let db = Database::open(&storage.paths()?.data_root)?;
            if expired_trash(&db, crate::current_time_ms(), retention_days(&db)?)?.is_empty() {
                return Ok(0);
            }
        }
        let cache = app.path().app_cache_dir()?;
        storage.with_exclusive_cleanup(|paths| {
            let db = Database::open(&paths.data_root)?;
            let expired = expired_trash(&db, crate::current_time_ms(), retention_days(&db)?)?;
            if expired.is_empty() {
                return Ok(0);
            }
            clear_mixed_cache(&cache)?;
            let mut deleted = 0;
            for id in expired {
                match purge(paths, &db, &id) {
                    Ok(()) => deleted += 1,
                    Err(error) => {
                        tracing::warn!(%error, meeting_id=%id, "Trash cleanup will retry later")
                    }
                }
            }
            Ok(deleted)
        })
    })();
    if let Err(error) = result {
        tracing::debug!(%error, "Automatic Trash cleanup deferred");
    } else if let Ok(deleted) = result
        && deleted > 0
    {
        use tauri::Emitter;
        let _ = app.emit("trash-expired", deleted);
    }
}

/// Audio retention is opt-in: a stored `0` or a missing key keeps all audio.
/// Transcripts and metadata are never removed by this policy.
const MIN_AUDIO_RETENTION_DAYS: u32 = 1;
const MAX_AUDIO_RETENTION_DAYS: u32 = 3650;

fn audio_retention_days(db: &Database) -> Result<u32> {
    use rusqlite::OptionalExtension;
    let stored = db
        .connection
        .query_row(
            "SELECT value FROM settings WHERE key='audio_retention_days'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(0);
    };
    let days = stored.parse::<u32>()?;
    ensure!(
        days <= MAX_AUDIO_RETENTION_DAYS,
        "Invalid stored audio retention period"
    );
    Ok(days)
}

/// Completed meetings older than the cutoff that still have audio. Meetings with an unfinished
/// or interrupted job are skipped so queued work never loses its source audio.
fn expired_audio(db: &Database, now: i64, days: u32) -> Result<Vec<String>> {
    if days == 0 {
        return Ok(Vec::new());
    }
    let cutoff = now.saturating_sub(i64::from(days) * 86_400_000);
    let mut statement = db.connection.prepare(
        "SELECT m.id FROM meetings m
         WHERE m.status='completed' AND m.deleted_at_ms IS NULL AND m.created_at_ms<=?1
           AND EXISTS(SELECT 1 FROM segments s WHERE s.version_id=m.active_version_id AND s.meeting_id=m.id
             AND TRIM(s.text)<>'')
           AND COALESCE((SELECT status FROM jobs WHERE meeting_id=m.id ORDER BY id DESC LIMIT 1),'')<>'failed'
           AND (EXISTS(SELECT 1 FROM recording_sources r WHERE r.meeting_id=m.id)
             OR EXISTS(SELECT 1 FROM audio_files a WHERE a.meeting_id=m.id))
           AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.meeting_id=m.id
             AND j.status IN ('running','queued','paused','pausing','cancelling','interrupted'))
         ORDER BY m.created_at_ms,m.id",
    )?;
    let rows = statement.query_map([cutoff], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[tauri::command]
pub(crate) fn get_audio_retention_days(
    storage: tauri::State<'_, StorageManager>,
) -> Result<u32, String> {
    (|| -> Result<_> {
        let _guard = storage.begin_recording()?;
        audio_retention_days(&Database::open(&storage.paths()?.data_root)?)
    })()
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn set_audio_retention_days(
    storage: tauri::State<'_, StorageManager>,
    days: u32,
) -> Result<(), String> {
    (|| -> Result<_> {
        ensure!(
            days == 0 || (MIN_AUDIO_RETENTION_DAYS..=MAX_AUDIO_RETENTION_DAYS).contains(&days),
            "Enter 1 to 3650 days, or turn audio cleanup off"
        );
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        db.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('audio_retention_days',?1)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [days.to_string()],
        )?;
        Ok(())
    })()
    .map_err(|e| format!("{e:#}"))
}

/// Counts meetings whose audio would be removed right now if `days` were saved.
#[tauri::command]
pub(crate) fn preview_audio_retention(
    storage: tauri::State<'_, StorageManager>,
    days: u32,
) -> Result<usize, String> {
    (|| -> Result<_> {
        let _guard = storage.begin_recording()?;
        let db = Database::open(&storage.paths()?.data_root)?;
        Ok(expired_audio(&db, crate::current_time_ms(), days)?.len())
    })()
    .map_err(|e| format!("{e:#}"))
}

fn prune_expired_audio(app: &tauri::AppHandle) {
    let result = (|| -> Result<usize> {
        let storage = app.state::<StorageManager>();
        {
            let _guard = storage.begin_recording()?;
            let db = Database::open(&storage.paths()?.data_root)?;
            if expired_audio(&db, crate::current_time_ms(), audio_retention_days(&db)?)?.is_empty()
            {
                return Ok(0);
            }
        }
        let cache = app.path().app_cache_dir()?;
        storage.with_exclusive_cleanup(|paths| {
            let db = Database::open(&paths.data_root)?;
            let expired = expired_audio(&db, crate::current_time_ms(), audio_retention_days(&db)?)?;
            if expired.is_empty() {
                return Ok(0);
            }
            clear_mixed_cache(&cache)?;
            let mut removed = 0;
            for id in expired {
                match remove_audio(paths, &db, &id) {
                    Ok(()) => removed += 1,
                    Err(error) => {
                        tracing::warn!(%error, meeting_id=%id, "Audio cleanup will retry later")
                    }
                }
            }
            if removed > 0
                && let Err(error) = crate::snapshots::publish_pending(&db, paths)
            {
                tracing::warn!(%error, "Audio cleanup snapshot will be retried");
            }
            Ok(removed)
        })
    })();
    match result {
        Ok(removed) if removed > 0 => {
            use tauri::Emitter;
            let _ = app.emit("recording-audio-removed", ());
        }
        Ok(_) => {}
        Err(error) => tracing::debug!(%error, "Automatic audio cleanup deferred"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage_settings::StorageManager;

    fn fixture() -> Result<(PathBuf, StoragePaths, Database)> {
        let root =
            std::env::temp_dir().join(format!("orca-clean-{}", uuid::Uuid::new_v4().simple()));
        let manager = StorageManager::open(&root.join("config"), &root.join("data"))?;
        let paths = manager.paths()?;
        fs::create_dir_all(&paths.recordings)?;
        fs::create_dir_all(&paths.transcripts)?;
        let db = Database::open(&paths.data_root)?;
        db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms,deleted_at_ms) VALUES ('m','Review',0,0,'','','completed',0,1);
            INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (1,'m',0,'test','');
            INSERT INTO segments(meeting_id,version_id,source,start_ms,end_ms,text) VALUES ('m',1,'system',0,500,'hello');")?;
        Ok((root, paths, db))
    }

    #[test]
    fn file_audit_reports_missing_registered_audio_and_skips_intentionally_removed_audio()
    -> Result<()> {
        let (root, paths, db) = fixture()?;
        db.connection
            .execute("UPDATE meetings SET deleted_at_ms=NULL WHERE id='m'", [])?;
        let missing = paths.recordings.join("m").join("system-m.wav");
        db.connection.execute(
            "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES('m','system',?1)",
            [missing.to_string_lossy().as_ref()],
        )?;
        assert_eq!(
            playback_issues(&paths, &db)?[0].3,
            "Playback file is missing"
        );
        remove_audio(&paths, &db, "m")?;
        assert!(playback_issues(&paths, &db)?.is_empty());
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn usage_counts_native_playback_metadata_and_durable_snapshot_once() -> Result<()> {
        let (root, paths, db) = fixture()?;
        let directory = paths.recordings.join("m");
        fs::create_dir(&directory)?;
        fs::write(directory.join("system-m-native.wav"), [0; 12])?;
        fs::write(directory.join("system-m.flac"), [0; 5])?;
        fs::write(directory.join("capture-events.jsonl"), [0; 7])?;
        db.connection.execute(
            "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES('m','system',?1)",
            [directory.join("system-m.flac").to_string_lossy().as_ref()],
        )?;
        crate::snapshots::publish_pending(&db, &paths)?;
        let mut row = MeetingStorageUsage {
            id: "m".into(),
            ..Default::default()
        };
        measure_meeting(&paths, &db, &mut row)?;
        let metadata_bytes = fs::metadata(directory.join("recording_metadata.json"))?.len();
        assert_eq!(
            (row.native_bytes, row.playback_bytes, row.metadata_bytes),
            (12, 5, 7 + metadata_bytes)
        );
        assert!(row.snapshot_bytes > 0);
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn audio_only_cleanup_preserves_transcript_and_non_audio_metadata() -> Result<()> {
        let (root, paths, db) = fixture()?;
        db.connection.execute(
            "UPDATE meetings SET deleted_at_ms=NULL,active_version_id=1 WHERE id='m'",
            [],
        )?;
        let directory = paths.recordings.join("m");
        fs::create_dir(&directory)?;
        for name in [
            "system-m.wav",
            "system-m-native-part-0001.wav",
            "native_inventory.json",
            "capture-events.jsonl",
        ] {
            fs::write(directory.join(name), b"fixture")?;
        }
        remove_audio(&paths, &db, "m")?;
        remove_audio(&paths, &db, "m")?;
        assert!(directory.join("capture-events.jsonl").is_file());
        assert!(!directory.join("system-m-native-part-0001.wav").exists());
        assert!(!directory.join("native_inventory.json").exists());
        assert_eq!(
            db.get_meeting_transcript("m", None)?.segments[0].text,
            "hello"
        );
        assert_eq!(
            db.connection.query_row(
                "SELECT COUNT(*) FROM capture_events WHERE type='audio_removed'",
                [],
                |r| r.get::<_, u32>(0)
            )?,
            1
        );
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn default_retention_gives_existing_trash_a_full_period() -> Result<()> {
        let (root, _, db) = fixture()?;
        let day = 86_400_000;
        assert!(expired_trash(&db, 100 * day, 30)?.is_empty());
        assert!(expired_trash(&db, 130 * day - 1, 30)?.is_empty());
        assert_eq!(expired_trash(&db, 130 * day, 30)?, vec!["m"]);
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn expiration_requires_opt_in_and_uses_time_in_trash() -> Result<()> {
        let (root, _, db) = fixture()?;
        assert_eq!(
            retention_days(&db)?,
            30,
            "unchosen retention defaults to 30 days"
        );
        db.connection.execute(
            "INSERT INTO settings(key,value) VALUES ('trash_retention_days','0')",
            [],
        )?;
        assert_eq!(retention_days(&db)?, 0, "explicit off is respected");
        db.connection.execute(
            "UPDATE settings SET value='5' WHERE key='trash_retention_days'",
            [],
        )?;
        assert_eq!(
            retention_days(&db)?,
            30,
            "stored periods never purge sooner than 30 days"
        );
        assert!(expired_trash(&db, 86_400_001, 0)?.is_empty());
        assert!(expired_trash(&db, 86_400_000, 1)?.is_empty());
        assert_eq!(expired_trash(&db, 86_400_001, 1)?, vec!["m"]);
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn audio_retention_is_opt_in_and_skips_meetings_with_queued_jobs() -> Result<()> {
        let (root, paths, db) = fixture()?;
        db.connection.execute(
            "UPDATE meetings SET deleted_at_ms=NULL,active_version_id=1 WHERE id='m'",
            [],
        )?;
        let dir = paths.recordings.join("m");
        fs::create_dir(&dir)?;
        let audio = dir.join("system-m.wav");
        fs::write(&audio, b"fixture")?;
        db.connection.execute(
            "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES('m','system',?1)",
            [audio.to_string_lossy().as_ref()],
        )?;
        let day = 86_400_000_i64;
        assert!(expired_audio(&db, 10 * day, 0)?.is_empty());
        assert_eq!(expired_audio(&db, 10 * day, 1)?, vec!["m".to_string()]);
        db.connection.execute(
            "INSERT INTO jobs(meeting_id,type,status,progress,attempts,created_at_ms,request_json,has_process_lease,queue_managed)
             VALUES ('m','diarize','queued',0.0,0,0,'{}',1,1)",
            [],
        )?;
        assert!(expired_audio(&db, 10 * day, 1)?.is_empty());
        db.connection
            .execute("DELETE FROM jobs WHERE meeting_id='m'", [])?;
        remove_audio(&paths, &db, "m")?;
        assert!(!audio.exists());
        assert!(expired_audio(&db, 10 * day, 1)?.is_empty());
        assert_eq!(
            db.get_meeting_transcript("m", None)?.segments[0].text,
            "hello"
        );
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn purge_requires_trash_and_removes_files_snapshot_and_rows() -> Result<()> {
        let (root, paths, db) = fixture()?;
        let dir = paths.recordings.join("m");
        fs::create_dir(&dir)?;
        fs::write(dir.join("system-m.wav"), b"fixture")?;
        let outside = root.join("other.wav");
        fs::write(&outside, b"keep")?;
        db.connection.execute(
            "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES('m','system',?1)",
            [outside.to_string_lossy().as_ref()],
        )?;
        assert!(purge(&paths, &db, "m").is_err());
        assert!(dir.join("system-m.wav").is_file());
        db.connection
            .execute("DELETE FROM recording_sources WHERE meeting_id='m'", [])?;
        db.connection
            .execute("UPDATE meetings SET deleted_at_ms=NULL WHERE id='m'", [])?;
        assert!(purge(&paths, &db, "m").is_err());
        db.connection
            .execute("UPDATE meetings SET deleted_at_ms=1 WHERE id='m'", [])?;
        crate::snapshots::publish_pending(&db, &paths)?;
        purge(&paths, &db, "m")?;
        assert!(!dir.exists());
        assert!(outside.is_file());
        assert!(
            !paths
                .transcripts
                .join("meeting-records")
                .join(format!("{:x}.json", Sha256::digest(b"m")))
                .exists()
        );
        assert!(db.trash()?.is_empty());
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM segments", [], |r| r.get::<_, u32>(0))?,
            0
        );
        drop(db);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
