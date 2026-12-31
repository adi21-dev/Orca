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
