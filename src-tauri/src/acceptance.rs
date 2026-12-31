//! Exercise process loss without unwinding SQLite transactions or storage leases.
use crate::storage::{Database, JobChunkCheckpoint};
use crate::storage_settings::{StorageManager, StorageMigrationMode};
use anyhow::{Context, Result};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

thread_local! { static STOP: RefCell<String> = const { RefCell::new(String::new()) }; }

pub(crate) fn interrupt(step: &str) {
    if STOP.with(|stop| *stop.borrow() == step) {
        std::process::exit(73);
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("orca-p2-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn manager(&self) -> Result<StorageManager> {
        StorageManager::open(&self.0.join("config"), &self.0.join("data"))
    }

    fn crash(&self, step: &str) -> Result<()> {
        let status = Command::new(std::env::current_exe()?)
            .args(["--exact", "acceptance::child"])
            .env("ORCA_P2_FIXTURE", &self.0)
            .env("ORCA_P2_STEP", step)
            .status()?;
        assert_eq!(status.code(), Some(73), "did not reach {step}");
        Ok(())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn seed(root: &Path) -> Result<Database> {
    let db = Database::open(root)?;
    db.connection.execute_batch("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms,notes) VALUES ('m','Meeting',0,0,'','','completed',0,'notes');
        INSERT INTO transcript_versions(id,meeting_id,created_at_ms,reason,snapshot) VALUES (7,'m',0,'test','original');
        UPDATE meetings SET active_version_id=7 WHERE id='m';
        INSERT INTO segments(meeting_id,version_id,source,speaker_label,start_ms,end_ms,text,original_text,is_edited) VALUES ('m',7,'system','Alice',0,100,'edited','original',1);")?;
    Ok(db)
}

fn publish(db: &mut Database, id: i64) -> Result<i64> {
    db.save_retranscription_result("m", id, "model", "model", None, None, None, "{}", None, &[])
}

#[test]
fn child() -> Result<()> {
    let Some(root) = std::env::var_os("ORCA_P2_FIXTURE") else {
        return Ok(());
    };
    let root = PathBuf::from(root);
    let step = std::env::var("ORCA_P2_STEP")?;
    STOP.with(|stop| stop.replace(step.clone()));
    let manager = StorageManager::open(&root.join("config"), &root.join("data"))?;
    if step == "copying" {
        manager.migrate_data_root(
            &root.join("destination"),
            StorageMigrationMode::Move,
            |progress| {
                if progress.completed_files == 1 {
                    interrupt("copying");
                }
                Ok(())
            },
        )?;
    } else if matches!(step.as_str(), "checkpoint" | "publishing") {
        let _lease = manager.begin_recording()?;
        let mut db = Database::open(&manager.paths()?.data_root)?;
        let (job, _, _) = db.claim_queued_job()?.context("missing queued job")?;
        db.save_checkpoint_metadata(job, "identity", "{}")?;
        db.save_job_checkpoint(
            job,
            &JobChunkCheckpoint {
                source: "microphone".into(),
                chunk_index: 0,
                start_ms: 0,
                end_ms: 100,
                speaker_label: "You".into(),
                text: Some("saved".into()),
                words_json: None,
            },
        )?;
        interrupt("checkpoint");
        publish(&mut db, job)?;
    } else {
        let report = manager.rebuild_from_records()?;
        assert!(report.can_activate, "{:?}", report.warnings);
        manager.activate_recovery()?;
    }
    anyhow::bail!("crash point was not reached")
}

#[test]
fn worker_restart_preserves_checkpoint_and_publishes_once() -> Result<()> {
    for step in ["checkpoint", "publishing"] {
        let fixture = Fixture::new()?;
        let data = fixture.manager()?.paths()?.data_root;
        let id = seed(&data)?.enqueue_job("m", "{}")?;
        fixture.crash(step)?;
        let mut db = Database::open(&data)?;
        assert_eq!(db.recover_queue()?, 1);
        assert_eq!(db.job_checkpoints(id)?[0].text.as_deref(), Some("saved"));
        assert_eq!(
            db.checkpoint_metadata(id)?.context("identity")?.0,
            "identity"
        );
        check_edit(&db.connection)?;
        assert_eq!(db.claim_queued_job()?.context("resumed")?.0, id);
        publish(&mut db, id)?;
        assert!(publish(&mut db, id).is_err());
        assert!(db.job_checkpoints(id)?.is_empty());
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM transcript_versions", [], |r| r
                    .get::<_, i64>(0))?,
            2
        );
    }
    Ok(())
}

fn check_edit(db: &rusqlite::Connection) -> Result<()> {
    assert_eq!(db.query_row("SELECT COUNT(*) FROM meetings m JOIN segments s ON m.active_version_id=s.version_id WHERE m.id='m' AND s.text='edited' AND s.original_text='original' AND s.speaker_label='Alice' AND m.notes='notes'",[],|row| row.get::<_,i64>(0))?,1);
    Ok(())
}

fn damaged(fixture: &Fixture) -> Result<StorageManager> {
    let manager = fixture.manager()?;
    let paths = manager.paths()?;
    crate::snapshots::publish_pending(&seed(&paths.data_root)?, &paths)?;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        fs::write(
            paths
                .database
                .with_file_name(format!("meetings.db{suffix}")),
            format!("original{suffix}"),
        )?;
    }
    Ok(manager)
}

#[test]
fn restart_reconciles_each_switch_boundary_and_repeated_rollback() -> Result<()> {
    for step in [
        "journal",
        "meetings.db-journal",
        "meetings.db-shm",
        "meetings.db-wal",
        "installed",
    ] {
        let fixture = Fixture::new()?;
        let manager = damaged(&fixture)?;
        let paths = manager.paths()?;
        fixture.crash(step)?;
        assert!(manager.begin_recording().is_err());
        assert!(manager.archive_database_files().is_err());
        if step == "meetings.db-wal" {
            fixture.crash("rollback")?;
        }
        let restarted = fixture.manager()?;
        let _lease = restarted.begin_recording()?;
        if step == "installed" {
            assert!(crate::storage_settings::database_sidecars_absent(
                &paths.database
            )?);
            check_edit(&Database::open(&paths.data_root)?.connection)?;
        } else {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                assert_eq!(
                    fs::read_to_string(
                        paths
                            .database
                            .with_file_name(format!("meetings.db{suffix}"))
                    )?,
                    format!("original{suffix}")
                );
            }
        }
    }
    Ok(())
}

#[test]
fn interrupted_switch_rejects_unknown_files_and_damaged_archive() -> Result<()> {
    let fixture = Fixture::new()?;
    let manager = damaged(&fixture)?;
    let paths = manager.paths()?;
    fixture.crash("meetings.db-wal")?;
    let wal = paths.database.with_file_name("meetings.db-wal");
    fs::write(&wal, b"unrelated")?;
    assert!(fixture.manager().is_err());
    assert_eq!(fs::read(&wal)?, b"unrelated");
    fs::remove_file(&wal)?;
    let archive = fs::read_dir(paths.backups)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("archive-manifest.json").is_file())
        .context("archive")?;
    fs::write(archive.join("meetings.db-wal"), b"changed")?;
    assert!(fixture.manager().is_err());
    assert!(manager.begin_recording().is_err());
    assert!(!wal.exists());
    Ok(())
}

fn wav(path: &Path) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    writer.write_sample(42i16)?;
    writer.finalize()?;
    Ok(())
}

#[test]
fn p1_upgrade_backup_migration_repair_and_queue_smoke() -> Result<()> {
    use std::io::Write;
    let fixture = Fixture::new()?;
    let manager = fixture.manager()?;
    let paths = manager.paths()?;
    let recording = crate::storage::meeting_recording_paths_at(&paths.recordings, "m")?;
    fs::create_dir_all(&recording.directory)?;
    wav(&recording.microphone)?;
    wav(&recording.microphone_native)?;
    let part = recording
        .directory
        .join("microphone-m-native-part-0001.wav");
    wav(&part)?;
    let mut parts = Vec::new();
    for file in [&recording.microphone_native, &part] {
        parts.push(serde_json::json!({"source":"microphone","file":file.file_name().and_then(|s|s.to_str()),"size_bytes":file.metadata()?.len(),"sha256":crate::audio::codec::sha256_file(file)?}));
    }
    fs::write(
        recording.directory.join("native_inventory.json"),
        serde_json::to_vec(&serde_json::json!({"parts":parts}))?,
    )?;
    let db = seed(&paths.data_root)?;
    db.connection.execute(
        "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES ('m','microphone',?1)",
        [recording.microphone.to_string_lossy().as_ref()],
    )?;
    let id = db.enqueue_job("m", "{}")?;
    // Remove schema 9 through 11 objects to exercise upgrades from P1.
    let triggers = db
        .connection
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND (name LIKE 'snapshot_%' OR name LIKE 'fts_%')")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for name in triggers {
        db.connection
            .execute_batch(&format!("DROP TRIGGER {name}"))?;
    }
    crate::storage::downgrade_to_schema_10(&db.connection);
    db.connection.execute_batch(
        "DROP TABLE snapshot_outbox;
         DROP TABLE segments_fts;
         DROP TABLE meta_fts;
         DROP TABLE IF EXISTS speaker_profiles;
         DELETE FROM schema_migrations WHERE version IN (9, 10, 12);",
    )?;
    drop(db);
    let upgraded = Database::open(&paths.data_root)?;
    check_edit(&upgraded.connection)?;
    assert_eq!(crate::snapshots::publish_pending(&upgraded, &paths)?, 1);
    drop(upgraded);
    let backup = fs::read_dir(&paths.backups)?
        .next()
        .context("missing upgrade backup")??
        .path();
    let restore = fixture.0.join("restored");
    fs::create_dir_all(restore.join("database"))?;
    fs::copy(backup, restore.join("database/meetings.db"))?;
    check_edit(&Database::open(&restore)?.connection)?;
    let destination = fixture.0.join("copy");
    fs::create_dir(&destination)?;
    manager.migrate_data_root(&destination, StorageMigrationMode::Copy, |_| Ok(()))?;
    let manager = fixture.manager()?;
    let moved = manager.paths()?;
    let db = Database::open(&moved.data_root)?;
    check_edit(&db.connection)?;
    let playback = db.get_recording_source_paths("m")?["microphone"].clone();
    assert!(playback.starts_with(&destination));
    assert_eq!(hound::WavReader::open(&playback)?.duration(), 1);
    assert!(db.pause_job("m", id)?);
    assert!(db.resume_job("m", id)?);
    assert!(db.request_job_cancel(id)?.is_some());
    assert!(db.requeue_job("m", id)?);
    db.connection
        .execute("UPDATE meetings SET status='interrupted' WHERE id='m'", [])?;
    drop(db);
    fs::OpenOptions::new()
        .append(true)
        .open(&playback)?
        .write_all(&43i16.to_le_bytes())?;
    assert_eq!(manager.repair_recordings()?, 1);
    let report = manager.rebuild_from_records()?;
    assert!(report.can_activate, "{:?}", report.warnings);
    let moved_part = moved
        .recordings
        .join("m")
        .join(part.file_name().context("part")?);
    fs::write(&moved_part, b"damaged")?;
    assert!(manager.activate_recovery().is_err());
    let damaged = manager.rebuild_from_records()?;
    assert!(!damaged.can_activate && damaged.warnings.iter().any(|w| w.contains("native WAV")));
    fs::copy(part, moved_part)?;
    assert!(manager.rebuild_from_records()?.can_activate);
    manager.activate_recovery()?;
    let db = Database::open(&destination)?;
    check_edit(&db.connection)?;
    assert_eq!(db.claim_queued_job()?.context("restored job")?.0, id);
    assert_eq!(
        hound::WavReader::open(&db.get_recording_source_paths("m")?["microphone"])?.duration(),
        2
    );
    assert_eq!(hound::WavReader::open(&recording.microphone)?.duration(), 1);
    Ok(())
}

/// Run with the production frontend embedded, in a separate WebView2 profile.
#[cfg(windows)]
#[test]
#[ignore = "requires WebView2, pnpm build and --features tauri/custom-protocol"]
fn windows_storage_webview() -> Result<()> {
    use crate::commands;
    use tauri::Manager;
    anyhow::ensure!(
        !tauri::is_dev(),
        "embed the production frontend before starting the smoke test"
    );
    let fixture = Fixture::new()?;
    let manager = fixture.manager()?;
    let paths = manager.paths()?;
    fs::create_dir_all(&paths.recordings)?;
    let db = seed(&paths.data_root)?;
    let id = db.enqueue_job("m", "{}")?;
    drop(db);
    let dest = fixture.0.join("destination");
    fs::create_dir(&dest)?;
    let profile = fixture.0.join("webview");
    let script = include_str!("../tests/storage_smoke.js")
        .replace("DESTINATION_JSON", &serde_json::to_string(&dest)?);
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .any_thread()
        .manage(manager)
        .invoke_handler(tauri::generate_handler![
            commands::get_storage_settings,
            commands::get_storage_migration_state,
            commands::check_storage_location,
            commands::migrate_storage,
            commands::repair_recordings,
            commands::check_database_integrity,
            commands::processing_queue,
            commands::automatic_model_blocked_count,
            commands::pause_processing_job,
            commands::resume_processing_job,
            commands::rebuild_meeting_records,
            commands::activate_recovery
        ])
        .setup(move |app| {
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::default())
                .visible(false)
                .data_directory(profile)
                .initialization_script(script)
                .on_document_title_changed(|window, title| {
                    if title.starts_with("P2:") {
                        eprintln!("{title}");
                        window
                            .app_handle()
                            .exit(if title == "P2:passed" { 0 } else { 1 });
                    }
                })
                .build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(60));
                handle.exit(2);
            });
            Ok(())
        })
        .build(context)?;
    assert_eq!(app.run_return(|_, _| {}), 0);
    assert_eq!(fixture.manager()?.paths()?.data_root, dest);
    let db = Database::open(&dest)?;
    check_edit(&db.connection)?;
    assert_eq!(db.claim_queued_job()?.context("resumed job")?.0, id);
    Ok(())
}

#[test]
fn move_republishes_recordings_before_verified_cleanup() -> Result<()> {
    let fixture = Fixture::new()?;
    let manager = fixture.manager()?;
    let paths = manager.paths()?;
    fs::create_dir_all(&paths.recordings)?;
    let file = paths.recordings.join("playback.wav");
    wav(&file)?;
    seed(&paths.data_root)?.connection.execute(
        "INSERT INTO recording_sources(meeting_id,source,file_path) VALUES ('m','microphone',?1)",
        [file.to_string_lossy().as_ref()],
    )?;
    let dest = fixture.0.join("destination");
    fs::create_dir(&dest)?;
    manager.migrate_data_root(&dest, StorageMigrationMode::Move, |_| Ok(()))?;
    let moved = manager.paths()?;
    let db = Database::open(&dest)?;
    assert_eq!(crate::snapshots::publish_pending(&db, &moved)?, 0);
    drop(db);
    let record = fs::read_dir(moved.transcripts.join("meeting-records"))?
        .flatten()
        .map(|entry| entry.path())
        .find(|file| file.extension().is_some_and(|ext| ext == "json"))
        .context("missing relocated record")?;
    let bytes = fs::read(&record)?;
    fs::write(&record, b"damaged")?;
    assert!(manager.confirm_move_cleanup().is_err());
    assert!(file.exists());
    fs::write(record, bytes)?;
    manager.confirm_move_cleanup()?;
    assert!(!paths.data_root.exists());
    assert!(manager.rebuild_from_records()?.can_activate);
    Ok(())
}

#[test]
fn interrupted_move_keeps_unrelated_files_and_rechecks_partial_copy() -> Result<()> {
    let fixture = Fixture::new()?;
    let source = fixture.manager()?.paths()?.data_root;
    let dest = fixture.0.join("destination");
    fs::create_dir(&dest)?;
    fs::write(source.join("a.wav"), b"original")?;
    let job = seed(&source)?.enqueue_job("m", "{}")?;
    fixture.crash("copying")?;
    let restarted = fixture.manager()?;
    assert_eq!(restarted.paths()?.data_root, source);
    assert_eq!(fs::read(dest.join("a.wav"))?, b"original");
    fs::write(dest.join("a.wav"), b"truncated")?;
    let unrelated = dest.join("mine.orca-migrate-tmp");
    fs::write(&unrelated, b"user data")?;
    assert!(
        restarted
            .migrate_data_root(&dest, StorageMigrationMode::Move, |_| Ok(()))
            .is_err()
    );
    assert_eq!(fs::read(&unrelated)?, b"user data");
    fs::remove_file(unrelated)?;
    restarted.migrate_data_root(&dest, StorageMigrationMode::Move, |_| Ok(()))?;
    assert_eq!(fs::read(dest.join("a.wav"))?, b"original");
    check_edit(&Database::open(&dest)?.connection)?;
    assert_eq!(
        Database::open(&dest)?.claim_queued_job()?.context("job")?.0,
        job
    );
    assert!(source.join("a.wav").is_file());
    Ok(())
}

#[test]
fn recovery_waits_for_disconnected_root_and_refuses_stray_sidecars() -> Result<()> {
    let fixture = Fixture::new()?;
    let paths = damaged(&fixture)?.paths()?;
    fixture.crash("installed")?;
    let offline = fixture.0.join("offline");
    fs::rename(&paths.data_root, &offline)?;
    assert!(fixture.manager().is_err());
    assert!(!paths.data_root.exists());
    fs::rename(offline, &paths.data_root)?;
    let wal = paths.database.with_file_name("meetings.db-wal");
    fs::write(&wal, b"unrelated")?;
    assert!(fixture.manager().is_err());
    assert_eq!(fs::read(&wal)?, b"unrelated");
    fs::remove_file(wal)?;
    let manager = fixture.manager()?;
    let _guard = manager.begin_recording()?;
    check_edit(&Database::open(&paths.data_root)?.connection)?;
    Ok(())
}

#[test]
fn missing_database_does_not_reuse_orphan_wal() -> Result<()> {
    let fixture = Fixture::new()?;
    let paths = fixture.manager()?.paths()?;
    fs::create_dir_all(paths.data_root.join("database"))?;
    let wal = paths.database.with_file_name("meetings.db-wal");
    fs::write(&wal, b"preserve")?;
    assert!(Database::open(&paths.data_root).is_err());
    assert!(!paths.database.exists());
    assert_eq!(fs::read(wal)?, b"preserve");
    Ok(())
}
