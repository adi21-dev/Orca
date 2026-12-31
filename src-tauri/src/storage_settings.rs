use crate::storage::{Database, MIN_FREE_SPACE_BYTES, available_space, has_sufficient_space};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use ts_rs::TS;

const SETTINGS_FILE: &str = "storage-settings.json";
const MIGRATION_FILE: &str = "storage-migration.json";

pub(crate) fn config_directory_outside_data_root(
    app_config_dir: &Path,
    data_root: &Path,
) -> Result<PathBuf> {
    if !app_config_dir.starts_with(data_root) {
        return Ok(app_config_dir.to_path_buf());
    }
    let parent = data_root
        .parent()
        .context("data root has no parent directory")?;
    let name = data_root
        .file_name()
        .context("data root has no directory name")?;
    Ok(parent.join(format!("{}.config", name.to_string_lossy())))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct StorageSettings {
    pub(crate) data_root: PathBuf,
    pub(crate) recordings_root: Option<PathBuf>,
    pub(crate) models_root: Option<PathBuf>,
}

impl StorageSettings {
    pub(crate) fn resolved_paths(&self) -> StoragePaths {
        StoragePaths {
            data_root: self.data_root.clone(),
            database: self.data_root.join("database").join("meetings.db"),
            recordings: self
                .recordings_root
                .clone()
                .unwrap_or_else(|| self.data_root.join("recordings")),
            transcripts: self.data_root.join("transcripts"),
            models: self
                .models_root
                .clone()
                .unwrap_or_else(|| self.data_root.join("models")),
            trash: self.data_root.join("trash"),
            backups: self.data_root.join("backups"),
        }
    }

    fn to_dto(&self) -> StorageSettingsDto {
        StorageSettingsDto {
            data_root: self.data_root.to_string_lossy().into_owned(),
            recordings_root: self
                .recordings_root
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            models_root: self
                .models_root
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
        }
    }

    fn from_dto(dto: StorageSettingsDto) -> Self {
        Self {
            data_root: PathBuf::from(dto.data_root),
            recordings_root: dto.recordings_root.map(PathBuf::from),
            models_root: dto.models_root.map(PathBuf::from),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/StorageSettingsDto.ts")]
pub(crate) struct StorageSettingsDto {
    pub data_root: String,
    pub recordings_root: Option<String>,
    pub models_root: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(
    rename_all = "snake_case",
    export,
    export_to = "../../src/api/bindings/StorageMigrationMode.ts"
)]
pub(crate) enum StorageMigrationMode {
    Move,
    Copy,
    StartFresh,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(
    rename_all = "snake_case",
    export,
    export_to = "../../src/api/bindings/StorageMigrationPhase.ts"
)]
pub(crate) enum StorageMigrationPhase {
    Copying,
    Verifying,
    Switching,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[ts(
    export,
    export_to = "../../src/api/bindings/StorageMigrationProgressDto.ts"
)]
pub(crate) struct StorageMigrationProgressDto {
    pub completed_files: usize,
    pub total_files: usize,
    pub current_file: Option<String>,
    pub phase: StorageMigrationPhase,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[ts(
    export,
    export_to = "../../src/api/bindings/StorageMigrationStateDto.ts"
)]
pub(crate) struct StorageMigrationStateDto {
    pub source_root: String,
    pub destination_root: String,
    pub mode: StorageMigrationMode,
    pub verified: bool,
    pub switched: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[ts(
    export,
    export_to = "../../src/api/bindings/StorageLocationValidationDto.ts"
)]
pub(crate) struct StorageLocationValidationDto {
    pub path: String,
    pub available_bytes: String,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct StorageUsageDto {
    pub name: String,
    pub path: String,
    pub used_bytes: Option<String>,
    pub available_bytes: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StoragePaths {
    pub(crate) data_root: PathBuf,
    pub(crate) database: PathBuf,
    pub(crate) recordings: PathBuf,
    pub(crate) transcripts: PathBuf,
    pub(crate) models: PathBuf,
    pub(crate) trash: PathBuf,
    pub(crate) backups: PathBuf,
}

#[derive(Clone)]
pub(crate) struct StorageManager {
    settings_path: PathBuf,
    migration_path: PathBuf,
    lease_path: PathBuf,
    settings: Arc<RwLock<StorageSettings>>,
    operation_lock: Arc<RwLock<()>>,
    active_recordings: Arc<AtomicUsize>,
    recovery_ticket: Arc<Mutex<Option<RecoveryTicket>>>,
}

struct RecoveryTicket {
    paths: StoragePaths,
    candidate: PathBuf,
    checksum: String,
    original: RecoveryOriginal,
    inventories: BTreeMap<String, String>,
}

enum RecoveryOriginal {
    Existing {
        watcher: rusqlite::Connection,
        data_version: i64,
        database_checksum: String,
        wal_checksum: Option<String>,
    },
    Missing,
    Unreadable {
        files: BTreeMap<String, String>,
    },
}

mod recovery_switch;
use recovery_switch::{archive_original, database_inventory};

pub(crate) fn database_sidecars_absent(path: &Path) -> Result<bool> {
    for candidate in [
        PathBuf::from(format!("{}-wal", path.display())),
        PathBuf::from(format!("{}-shm", path.display())),
        PathBuf::from(format!("{}-journal", path.display())),
    ] {
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

#[derive(Serialize, Deserialize)]
struct DatabaseArchiveManifest {
    version: u32,
    files: BTreeMap<String, String>,
}

fn verify_database_archive(archive: &Path) -> Result<DatabaseArchiveManifest> {
    anyhow::ensure!(
        fs::symlink_metadata(archive)?.is_dir()
            && fs::symlink_metadata(archive.join("archive-manifest.json"))?.is_file(),
        "invalid archive or manifest"
    );
    let manifest: DatabaseArchiveManifest =
        serde_json::from_slice(&fs::read(archive.join("archive-manifest.json"))?)?;
    anyhow::ensure!(
        manifest.version == 1 && !manifest.files.is_empty(),
        "unsupported or empty database archive"
    );
    for (name, checksum) in &manifest.files {
        anyhow::ensure!(
            [
                "meetings.db",
                "meetings.db-wal",
                "meetings.db-shm",
                "meetings.db-journal"
            ]
            .contains(&name.as_str()),
            "invalid database archive entry"
        );
        let file = archive.join(name);
        anyhow::ensure!(
            fs::symlink_metadata(&file)?.file_type().is_file(),
            "database archive entry is not a regular file"
        );
        anyhow::ensure!(
            checksum_file(&file)? == *checksum,
            "database archive checksum mismatch for {name}"
        );
    }
    for entry in fs::read_dir(archive)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("invalid database archive filename")?;
        anyhow::ensure!(
            name == "archive-manifest.json" || manifest.files.contains_key(name),
            "unexpected file in database archive"
        );
    }
    Ok(manifest)
}

fn database_and_sidecars_absent(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            database_sidecars_absent(path)
        }
        Err(error) => Err(error.into()),
    }
}

fn original_database_unreadable(path: &Path) -> bool {
    let result =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|connection| {
                connection.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            });
    match result {
        Ok(status) => status != "ok",
        Err(rusqlite::Error::SqliteFailure(error, _)) => matches!(
            error.code,
            rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
        ),
        Err(_) => false,
    }
}

fn database_files_checksum(path: &Path) -> Result<(String, Option<String>)> {
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    Ok((
        checksum_file(path)?,
        if wal.exists() {
            Some(checksum_file(&wal)?)
        } else {
            None
        },
    ))
}

#[derive(Serialize)]
pub(crate) struct RecoveryActivation {
    pub backup_path: Option<String>,
}

pub(crate) struct RecordingStorageGuard {
    active_recordings: Arc<AtomicUsize>,
    _lease: File,
}

impl Drop for RecordingStorageGuard {
    fn drop(&mut self) {
        self.active_recordings.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct MigrationManifest {
    source_root: PathBuf,
    destination_root: PathBuf,
    mode: StorageMigrationMode,
    copied_files: BTreeMap<String, String>,
    #[serde(default)]
    relocated_records: BTreeMap<String, String>,
    #[serde(default)]
    temporary_id: String,
    verified: bool,
    switched: bool,
}

impl StorageManager {
    pub(crate) fn open(config_dir: &Path, default_data_root: &Path) -> Result<Self> {
        fs::create_dir_all(config_dir).with_context(|| {
            format!("failed to create config directory {}", config_dir.display())
        })?;
        let settings_path = config_dir.join(SETTINGS_FILE);
        let settings = if settings_path.exists() {
            let contents = fs::read(&settings_path)
                .with_context(|| format!("failed to read {}", settings_path.display()))?;
            serde_json::from_slice(&contents)
                .with_context(|| format!("failed to parse {}", settings_path.display()))?
        } else {
            anyhow::ensure!(
                default_data_root.is_dir()
                    || !config_dir.join("database-switch.json").try_exists()?,
                "data root unavailable during recovery"
            );
            fs::create_dir_all(default_data_root).with_context(|| {
                format!(
                    "failed to create default data directory {}",
                    default_data_root.display()
                )
            })?;
            StorageSettings {
                data_root: default_data_root.to_path_buf(),
                recordings_root: None,
                models_root: None,
            }
        };
        let manager = Self {
            settings_path,
            migration_path: config_dir.join(MIGRATION_FILE),
            lease_path: config_dir.join("storage-operation.lock"),
            settings: Arc::new(RwLock::new(settings)),
            operation_lock: Arc::new(RwLock::new(())),
            active_recordings: Arc::new(AtomicUsize::new(0)),
            recovery_ticket: Arc::new(Mutex::new(None)),
        };
        if manager.switch_pending()? {
            let _lease = manager.lock_storage(true)?;
            manager.ensure_settings_current()?;
            if manager.switch_pending()? {
                manager
                    .reconcile_switch(&manager.paths()?)
                    .context("could not reconcile interrupted database recovery")?;
            }
        }
        Ok(manager)
    }

    pub(crate) fn settings(&self) -> Result<StorageSettings> {
        self.settings
            .read()
            .map(|settings| settings.clone())
            .map_err(|_| anyhow::anyhow!("storage settings lock is poisoned"))
    }

    pub(crate) fn settings_dto(&self) -> Result<StorageSettingsDto> {
        Ok(self.settings()?.to_dto())
    }

    pub(crate) fn paths(&self) -> Result<StoragePaths> {
        Ok(self.settings()?.resolved_paths())
    }

    pub(crate) fn usage(&self) -> Result<Vec<StorageUsageDto>> {
        let _guard = self.begin_recording()?;
        let paths = self.paths()?;
        Ok([
            ("Data", &paths.data_root),
            ("Recordings", &paths.recordings),
            ("Models", &paths.models),
        ]
        .into_iter()
        .map(|(name, path)| {
            let result = (|| -> Result<(u64, u64)> {
                let mut used = 0u64;
                for relative in collect_files(path)? {
                    used = used.saturating_add(fs::metadata(path.join(relative))?.len());
                }
                Ok((used, available_space(path)?))
            })();
            match result {
                Ok((used, free)) => StorageUsageDto {
                    name: name.into(),
                    path: path.to_string_lossy().into_owned(),
                    used_bytes: Some(used.to_string()),
                    available_bytes: Some(free.to_string()),
                    error: None,
                },
                Err(error) => StorageUsageDto {
                    name: name.into(),
                    path: path.to_string_lossy().into_owned(),
                    used_bytes: None,
                    available_bytes: None,
                    error: Some(error.to_string()),
                },
            }
        })
        .collect())
    }

    pub(crate) fn rebuild_from_records(&self) -> Result<crate::snapshots::RebuildReport> {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        anyhow::ensure!(
            self.active_recordings.load(Ordering::SeqCst) == 0,
            "storage is in use"
        );
        let paths = self.paths()?;
        anyhow::ensure!(
            paths.data_root.is_dir(),
            "configured data root is unavailable"
        );
        let mut ticket = self
            .recovery_ticket
            .lock()
            .map_err(|_| anyhow::anyhow!("recovery state unavailable"))?;
        *ticket = None;
        let watcher = rusqlite::Connection::open_with_flags(
            &paths.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok();
        let before = watcher.as_ref().and_then(|db| {
            db.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
                .ok()
        });
        let mut report = crate::snapshots::rebuild(&paths)?;
        if report.meetings > 0
            && let Some(candidate) = report.candidate_database.as_ref()
        {
            let missing_only = report.warnings.iter().all(|warning| warning == "Queue, checkpoints, and application settings could not be copied from the original database." || warning == "Could not check for unpublished changes in the original database.");
            let original = if report.warnings.is_empty() {
                match (watcher, before) {
                    (Some(watcher), Some(before)) => {
                        let after: i64 =
                            watcher.query_row("PRAGMA data_version", [], |row| row.get(0))?;
                        if before == after {
                            let (database_checksum, wal_checksum) =
                                database_files_checksum(&paths.database)?;
                            Some(RecoveryOriginal::Existing {
                                watcher,
                                data_version: after,
                                database_checksum,
                                wal_checksum,
                            })
                        } else {
                            report.warnings.push("The original database changed during recovery; build a new recovery copy.".into());
                            None
                        }
                    }
                    _ => None,
                }
            } else if missing_only && database_and_sidecars_absent(&paths.database)? {
                Some(RecoveryOriginal::Missing)
            } else if missing_only && recovery_switch::confirmed_corruption(&paths)? {
                drop(watcher);
                let files = database_inventory(&paths)?;
                anyhow::ensure!(
                    files.contains_key("meetings.db"),
                    "original database disappeared"
                );
                if files.len() > 1 {
                    report.warnings.push("SQLite journal or WAL files may contain unpublished changes. Activation preserves all original files in a verified archive but cannot restore those changes.".into());
                }
                Some(RecoveryOriginal::Unreadable { files })
            } else {
                None
            };
            if let Some(original) = original {
                let candidate = PathBuf::from(candidate);
                *ticket = Some(RecoveryTicket {
                    paths,
                    checksum: checksum_file(&candidate)?,
                    candidate,
                    original,
                    inventories: std::mem::take(&mut report.inventories),
                });
                report.can_activate = true;
            }
        }
        Ok(report)
    }

    pub(crate) fn repair_recordings(&self) -> Result<usize> {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("storage is busy"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        let paths = self.paths()?;
        anyhow::ensure!(
            paths.database.is_file() && paths.recordings.is_dir(),
            "database or recordings folder unavailable"
        );
        anyhow::ensure!(
            Database::check_file_integrity(&paths.database)?,
            "database failed integrity check. Build a recovery copy first"
        );
        let db = Database::open(&paths.data_root)?;
        crate::meetings::recover_abandoned(&paths, &db, crate::current_time_ms())?;
        let count = crate::meetings::recover_recording_audio(&paths, &db)?;
        crate::snapshots::publish_pending(&db, &paths)?;
        Ok(count)
    }

    /// Preserve the original database and every SQLite sidecar byte-for-byte.
    /// This operation does not change the active database or remove any files.
    pub(crate) fn archive_database_files(&self) -> Result<String> {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        anyhow::ensure!(
            self.active_recordings.load(Ordering::SeqCst) == 0,
            "storage is in use"
        );
        let paths = self.paths()?;
        anyhow::ensure!(
            paths.data_root.is_dir(),
            "configured data root is unavailable"
        );
        let archive = archive_original(&paths, &database_inventory(&paths)?)?;
        Ok(archive.to_string_lossy().into_owned())
    }

    pub(crate) fn activate_recovery(&self) -> Result<RecoveryActivation> {
        use rusqlite::backup::Backup;
        use std::time::Duration;
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        anyhow::ensure!(
            self.active_recordings.load(Ordering::SeqCst) == 0,
            "storage is in use"
        );
        let mut state = self
            .recovery_ticket
            .lock()
            .map_err(|_| anyhow::anyhow!("recovery state unavailable"))?;
        let ticket = state
            .take()
            .context("build and review a recovery copy before activation")?;
        anyhow::ensure!(
            self.paths()? == ticket.paths,
            "storage locations changed; rebuild the recovery copy"
        );
        if let RecoveryOriginal::Existing {
            watcher,
            data_version,
            database_checksum,
            wal_checksum,
        } = &ticket.original
        {
            let current_version: i64 =
                watcher.query_row("PRAGMA data_version", [], |row| row.get(0))?;
            anyhow::ensure!(
                current_version == *data_version,
                "the original database changed; rebuild the recovery copy"
            );
            anyhow::ensure!(
                database_files_checksum(&ticket.paths.database)?
                    == (database_checksum.clone(), wal_checksum.clone()),
                "the original database files changed; rebuild the recovery copy"
            );
        } else if let RecoveryOriginal::Unreadable { files } = &ticket.original {
            anyhow::ensure!(
                database_inventory(&ticket.paths)? == *files,
                "unreadable database changed since recovery review"
            );
        } else {
            anyhow::ensure!(
                database_and_sidecars_absent(&ticket.paths.database)?,
                "database files appeared after recovery review"
            );
        }
        anyhow::ensure!(
            checksum_file(&ticket.candidate)? == ticket.checksum,
            "the recovery copy changed; rebuild it before activation"
        );
        let wal = PathBuf::from(format!("{}-wal", ticket.candidate.display()));
        anyhow::ensure!(
            !wal.exists() || fs::metadata(&wal)?.len() == 0,
            "the recovery copy has unverified changes"
        );
        let candidate = rusqlite::Connection::open_with_flags(
            &ticket.candidate,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let integrity: String =
            candidate.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        anyhow::ensure!(integrity == "ok", "recovery copy failed integrity check");
        let violations: i64 =
            candidate.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
        anyhow::ensure!(violations == 0, "recovery copy has invalid references");
        crate::snapshots::validate_candidate_audio(&candidate, &ticket.paths)?;
        for (id, hash) in &ticket.inventories {
            crate::snapshots::validate_inventory(&ticket.paths, id, hash)?;
        }
        if matches!(
            &ticket.original,
            RecoveryOriginal::Missing | RecoveryOriginal::Unreadable { .. }
        ) {
            let parent = ticket
                .paths
                .database
                .parent()
                .context("database has no directory")?;
            fs::create_dir_all(parent)?;
            let temporary = parent.join(format!("restore-{}.db", uuid::Uuid::new_v4().simple()));
            let result = (|| -> Result<Option<PathBuf>> {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temporary)?;
                let mut restored = rusqlite::Connection::open(&temporary)?;
                Backup::new(&candidate, &mut restored)?.run_to_completion(
                    64,
                    Duration::from_millis(20),
                    None,
                )?;
                let integrity: String =
                    restored.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
                anyhow::ensure!(integrity == "ok", "recovery copy failed integrity check");
                drop(restored);
                match &ticket.original {
                    RecoveryOriginal::Missing => {
                        anyhow::ensure!(
                            database_and_sidecars_absent(&ticket.paths.database)?,
                            "database files appeared after recovery review"
                        );
                        atomic_install_new(&temporary, &ticket.paths.database)?;
                        Ok(None)
                    }
                    RecoveryOriginal::Unreadable { files } => {
                        let archive = archive_original(&ticket.paths, files)?;
                        self.switch_unreadable(&ticket.paths, &archive, files, &temporary)?;
                        Ok(Some(if files.len() == 1 {
                            archive.join("meetings.db")
                        } else {
                            archive
                        }))
                    }
                    RecoveryOriginal::Existing { .. } => unreachable!(),
                }
            })();
            let _ = fs::remove_file(&temporary);
            return Ok(RecoveryActivation {
                backup_path: result?.map(|path| path.to_string_lossy().into_owned()),
            });
        }
        let mut original = rusqlite::Connection::open_with_flags(
            &ticket.paths.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        let backup_path = ticket
            .paths
            .backups
            .join(format!("r-{}.db", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&ticket.paths.backups)?;
        {
            let mut backup = rusqlite::Connection::open(&backup_path)?;
            Backup::new(&original, &mut backup)?.run_to_completion(
                64,
                Duration::from_millis(20),
                None,
            )?;
            let result: String =
                backup.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            anyhow::ensure!(result == "ok", "original backup failed integrity check");
        }
        if let RecoveryOriginal::Existing {
            watcher,
            data_version,
            database_checksum,
            wal_checksum,
        } = &ticket.original
        {
            let version: i64 = watcher.query_row("PRAGMA data_version", [], |row| row.get(0))?;
            anyhow::ensure!(
                version == *data_version,
                "the original database changed during backup; rebuild the recovery copy"
            );
            anyhow::ensure!(
                database_files_checksum(&ticket.paths.database)?
                    == (database_checksum.clone(), wal_checksum.clone()),
                "the original database files changed during backup; rebuild the recovery copy"
            );
        }
        Backup::new(&candidate, &mut original)?.run_to_completion(
            64,
            Duration::from_millis(20),
            None,
        )?;
        let verified = (|| -> Result<bool> {
            let result: String =
                original.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            let violations: i64 =
                original.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                    row.get(0)
                })?;
            Ok(result == "ok" && violations == 0)
        })();
        if !matches!(verified, Ok(true)) {
            let backup = rusqlite::Connection::open_with_flags(
                &backup_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            Backup::new(&backup, &mut original)?.run_to_completion(
                64,
                Duration::from_millis(20),
                None,
            )?;
            let restored: String =
                original.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            anyhow::ensure!(
                restored == "ok",
                "original backup was restored but did not pass integrity verification; backup remains at {}",
                backup_path.display()
            );
            anyhow::bail!(
                "activated database failed verification; the original backup was restored"
            );
        }
        Ok(RecoveryActivation {
            backup_path: Some(backup_path.to_string_lossy().into_owned()),
        })
    }

    pub(crate) fn has_active_recordings(&self) -> bool {
        self.active_recordings.load(Ordering::SeqCst) != 0
    }

    pub(crate) fn with_exclusive_cleanup<T>(
        &self,
        run: impl FnOnce(&StoragePaths) -> Result<T>,
    ) -> Result<T> {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        anyhow::ensure!(!self.has_active_recordings(), "storage is in use");
        let paths = self.paths()?;
        anyhow::ensure!(
            paths.data_root.is_dir(),
            "configured data root is unavailable"
        );
        run(&paths)
    }

    pub(crate) fn begin_recording(&self) -> Result<RecordingStorageGuard> {
        let _operation = self
            .operation_lock
            .try_read()
            .map_err(|_| anyhow::anyhow!("storage migration is in progress"))?;
        let lease = self.storage_lease(false)?;
        self.ensure_settings_current()?;
        anyhow::ensure!(
            self.settings()?.data_root.is_dir(),
            "configured data root is unavailable"
        );
        self.active_recordings.fetch_add(1, Ordering::SeqCst);
        Ok(RecordingStorageGuard {
            active_recordings: self.active_recordings.clone(),
            _lease: lease,
        })
    }

    fn storage_lease(&self, exclusive: bool) -> Result<File> {
        let lease = self.lock_storage(exclusive)?;
        anyhow::ensure!(
            !self.switch_pending()?,
            "database recovery was interrupted. Restart Orca to reconcile the switch"
        );
        Ok(lease)
    }

    fn lock_storage(&self, exclusive: bool) -> Result<File> {
        use fs2::FileExt;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.lease_path)
            .context("failed to open storage operation lease")?;
        if exclusive {
            file.try_lock_exclusive()
        } else {
            FileExt::try_lock_shared(&file)
        }
        .context("storage is in use by another operation")?;
        Ok(file)
    }

    fn ensure_settings_current(&self) -> Result<()> {
        if self.settings_path.exists() {
            let persisted: StorageSettings =
                serde_json::from_slice(&fs::read(&self.settings_path)?)?;
            anyhow::ensure!(
                persisted == self.settings()?,
                "storage settings changed in another process; restart Orca before continuing"
            );
        }
        Ok(())
    }

    pub(crate) fn update_overrides(&self, dto: StorageSettingsDto) -> Result<StorageSettingsDto> {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        if self.active_recordings.load(Ordering::SeqCst) != 0 {
            anyhow::bail!("storage settings cannot be changed while a recording is active");
        }
        let current = self.settings()?;
        let requested = StorageSettings::from_dto(dto);
        if requested.data_root != current.data_root {
            anyhow::bail!("data root changes require a storage migration");
        }
        if requested.recordings_root != current.recordings_root {
            let current_recordings = self.paths()?.recordings;
            anyhow::ensure!(
                !current_recordings.is_dir() || directory_is_empty(&current_recordings)?,
                "Recordings already exist in {}. Changing the recordings folder would make them unreachable, so it was not changed. Use a storage migration to move the data instead.",
                current_recordings.display()
            );
        }
        self.set_settings_unlocked(requested)?;
        self.settings_dto()
    }

    fn set_settings_unlocked(&self, settings: StorageSettings) -> Result<()> {
        validate_settings(&settings)?;
        persist_json(&self.settings_path, &settings)?;
        let mut current = self
            .settings
            .write()
            .map_err(|_| anyhow::anyhow!("storage settings lock is poisoned"))?;
        *current = settings;
        Ok(())
    }

    pub(crate) fn migration_state(&self) -> Result<Option<StorageMigrationStateDto>> {
        if !self.migration_path.exists() {
            return Ok(None);
        }
        let _lease = self.storage_lease(false)?;
        self.ensure_settings_current()?;
        let mut manifest = self.read_manifest()?;
        if manifest.verified
            && !manifest.switched
            && self.settings()?.data_root.canonicalize()? == manifest.destination_root
        {
            manifest.switched = true;
            persist_json(&self.migration_path, &manifest)?;
        }
        Ok(Some(StorageMigrationStateDto {
            source_root: manifest.source_root.to_string_lossy().into_owned(),
            destination_root: manifest.destination_root.to_string_lossy().into_owned(),
            mode: manifest.mode,
            verified: manifest.verified,
            switched: manifest.switched,
        }))
    }

    pub(crate) fn migrate_data_root<F>(
        &self,
        destination: &Path,
        mode: StorageMigrationMode,
        mut report_progress: F,
    ) -> Result<StorageSettingsDto>
    where
        F: FnMut(StorageMigrationProgressDto) -> Result<()>,
    {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;

        let current = self.settings()?;
        if self.active_recordings.load(Ordering::SeqCst) != 0 {
            anyhow::bail!("storage cannot be changed while a recording is active");
        }
        validate_storage_directory(destination)?;
        let destination_root = destination
            .canonicalize()
            .context("destination data root is unavailable")?;
        let current_root = current
            .data_root
            .canonicalize()
            .context("current data root is unavailable")?;
        if mode == StorageMigrationMode::StartFresh {
            let overlaps_current = current_root == destination_root
                || current_root.starts_with(&destination_root)
                || destination_root.starts_with(&current_root);
            if overlaps_current || !directory_is_empty(&destination_root)? {
                anyhow::bail!("start-fresh destination must be a different empty directory");
            }
            if self.migration_path.exists() {
                let manifest = self.read_manifest()?;
                if !manifest.verified {
                    anyhow::bail!("finish or resume the incomplete storage migration first");
                }
                fs::remove_file(&self.migration_path)
                    .context("failed to clear completed migration state before starting fresh")?;
            }
            let mut settings = current;
            settings.data_root = destination.to_path_buf();
            self.activate_data_root(settings)?;
            return self.settings_dto();
        }
        let existing_manifest = if self.migration_path.exists() {
            Some(self.read_manifest()?)
        } else {
            None
        };
        if let Some(mut manifest) = existing_manifest.clone()
            && manifest.verified
            && !manifest.switched
            && current_root == manifest.destination_root
            && destination_root == manifest.destination_root
            && mode == manifest.mode
        {
            manifest.switched = true;
            persist_json(&self.migration_path, &manifest)?;
            return self.settings_dto();
        }
        if let Some(manifest) = existing_manifest.as_ref()
            && manifest.verified
            && manifest.switched
            && current_root == manifest.destination_root
            && destination_root == manifest.destination_root
            && mode == manifest.mode
        {
            return self.settings_dto();
        }
        let source_root = current_root.clone();
        if source_root == destination_root
            || source_root.starts_with(&destination_root)
            || destination_root.starts_with(&source_root)
        {
            anyhow::bail!("source and destination storage roots must be separate directories");
        }

        let mut manifest = if let Some(existing) = existing_manifest {
            if existing.verified && existing.switched && current_root == existing.destination_root {
                if existing.mode == StorageMigrationMode::Move && existing.source_root.exists() {
                    anyhow::bail!("confirm cleanup of the previous Move before another migration");
                }
                self.new_manifest(source_root.clone(), destination_root.clone(), mode)?
            } else if existing.source_root != source_root
                || existing.destination_root != destination_root
                || existing.mode != mode
            {
                anyhow::bail!("a different storage migration is incomplete");
            } else {
                existing
            }
        } else {
            self.new_manifest(source_root.clone(), destination_root.clone(), mode)?
        };

        self.recovery_ticket
            .lock()
            .map_err(|_| anyhow::anyhow!("recovery state unavailable"))?
            .take();
        let source_database = Database::open(&source_root)?;
        crate::snapshots::publish_pending(&source_database, &current.resolved_paths())?;
        source_database.checkpoint()?;
        let meeting_ids = source_database.meeting_ids()?;
        drop(source_database);
        // A previous attempt may have stopped after verification but before the
        // settings switch. Recheck the source and recopy changed files: both the
        // source library and the already-relocated destination database may have
        // changed since that verification.
        if manifest.verified {
            manifest.verified = false;
            persist_json(&self.migration_path, &manifest)?;
        }
        let files = collect_files(&source_root)?;
        let source_files = files
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<BTreeSet<_>>();
        if manifest.temporary_id.is_empty() {
            manifest.temporary_id = uuid::Uuid::new_v4().simple().to_string();
            persist_json(&self.migration_path, &manifest)?;
        }
        anyhow::ensure!(
            manifest.temporary_id.len() == 32
                && manifest.temporary_id.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid temporary migration identifier"
        );
        let temporary =
            destination_root.join(format!(".orca-migrate-{}.tmp", manifest.temporary_id));
        let entries = collect_files(&destination_root)?;
        if temporary.try_exists()? {
            anyhow::ensure!(
                fs::symlink_metadata(&temporary)?.is_file(),
                "invalid migration temporary file"
            );
            fs::remove_file(&temporary)?;
        }
        for destination_file in entries {
            if destination_root.join(&destination_file) == temporary {
                continue;
            }
            let relative = destination_file.to_string_lossy().into_owned();
            if source_files.contains(&relative) {
                continue;
            }
            // A file copied by an earlier attempt may have been removed from the
            // source since. Remove the copy only when its meeting was permanently
            // deleted; otherwise keep it, as it may be the last copy. Either way,
            // stop tracking it so cleanup verification can complete.
            let destination_path = destination_root.join(&destination_file);
            let current = checksum_file(&destination_path).ok();
            let copied_by_migration = current.is_some()
                && (manifest.copied_files.get(&relative) == current.as_ref()
                    || manifest.relocated_records.get(&relative) == current.as_ref());
            anyhow::ensure!(
                copied_by_migration,
                "destination contains files not present in the source: {relative}"
            );
            if belongs_to_deleted_meeting(&destination_file, &meeting_ids) {
                fs::remove_file(&destination_path)?;
                tracing::info!(file = %relative, "removed copy of a permanently deleted meeting");
            } else {
                tracing::warn!(file = %relative, "source file was removed after being copied; keeping destination copy");
            }
            manifest.copied_files.remove(&relative);
            manifest.relocated_records.remove(&relative);
            persist_json(&self.migration_path, &manifest)?;
        }

        let total_files = files.len();
        let mut required_bytes = 0u64;
        for relative in &files {
            let source = source_root.join(relative);
            let destination = destination_root.join(relative);
            let source_checksum = checksum_file(&source)?;
            let destination_is_current = destination.is_file()
                && checksum_file(&destination)
                    .map(|checksum| checksum == source_checksum)
                    .unwrap_or(false);
            if !destination_is_current {
                required_bytes = required_bytes.saturating_add(fs::metadata(source)?.len());
            }
        }
        check_migration_space(available_space(&destination_root)?, required_bytes)?;

        if !manifest.verified {
            for (index, relative) in files.iter().enumerate() {
                let source = source_root.join(relative);
                let destination = destination_root.join(relative);
                let checksum = checksum_file(&source)?;
                let already_copied = manifest
                    .copied_files
                    .get(&relative.to_string_lossy().to_string())
                    == Some(&checksum)
                    && destination.is_file()
                    && checksum_file(&destination).ok().as_ref() == Some(&checksum);
                if !already_copied {
                    copy_file_verified(&source, &destination, &checksum, &temporary)?;
                    manifest
                        .copied_files
                        .insert(relative.to_string_lossy().into_owned(), checksum);
                    persist_json(&self.migration_path, &manifest)?;
                }
                report_progress(StorageMigrationProgressDto {
                    completed_files: index + 1,
                    total_files,
                    current_file: Some(relative.to_string_lossy().into_owned()),
                    phase: StorageMigrationPhase::Copying,
                })?;
            }
        }

        report_progress(StorageMigrationProgressDto {
            completed_files: total_files,
            total_files,
            current_file: None,
            phase: StorageMigrationPhase::Verifying,
        })?;
        if !manifest.verified {
            verify_manifest_files(&source_root, &destination_root, &manifest)?;
            manifest.verified = true;
            persist_json(&self.migration_path, &manifest)?;
        }
        let mut destination_database = Database::open(&destination_root)?;
        // Windows canonical paths can have a verbatim prefix absent from saved paths.
        destination_database.relocate_paths_under(&current.data_root, destination)?;
        if current.data_root != source_root {
            destination_database.relocate_paths_under(&source_root, destination)?;
        }
        let recordings_root =
            rebase_storage_root(current.recordings_root.as_ref(), &source_root, destination)?;
        let models_root =
            rebase_storage_root(current.models_root.as_ref(), &source_root, destination)?;
        let mut settings = current;
        settings.data_root = destination.to_path_buf();
        settings.recordings_root = recordings_root;
        settings.models_root = models_root;
        // Relocation fires recording update triggers. Publish before switching
        // and pin the new checksums separately from the original source hashes.
        crate::snapshots::publish_pending(&destination_database, &settings.resolved_paths())?;
        manifest.relocated_records.clear();
        for (relative, original) in &manifest.copied_files {
            let path = Path::new(relative);
            if path.parent() == Some(Path::new("transcripts/meeting-records"))
                && path.extension().is_some_and(|ext| ext == "json")
            {
                let digest = checksum_file(&destination_root.join(path))?;
                if digest != *original {
                    manifest.relocated_records.insert(relative.clone(), digest);
                }
            }
        }
        persist_json(&self.migration_path, &manifest)?;
        destination_database.checkpoint()?;
        anyhow::ensure!(
            destination_database.integrity_check()?,
            "destination database failed integrity check"
        );
        drop(destination_database);

        report_progress(StorageMigrationProgressDto {
            completed_files: total_files,
            total_files,
            current_file: None,
            phase: StorageMigrationPhase::Switching,
        })?;
        self.activate_data_root(settings)?;
        manifest.switched = true;
        persist_json(&self.migration_path, &manifest)?;
        self.settings_dto()
    }

    pub(crate) fn confirm_move_cleanup(&self) -> Result<()> {
        let _operation = self
            .operation_lock
            .try_write()
            .map_err(|_| anyhow::anyhow!("another storage operation is in progress"))?;
        let _lease = self.storage_lease(true)?;
        self.ensure_settings_current()?;
        let manifest = self.read_manifest()?;
        if self.active_recordings.load(Ordering::SeqCst) != 0 {
            anyhow::bail!("storage cleanup is unavailable while a recording is active");
        }
        if manifest.mode != StorageMigrationMode::Move || !manifest.verified || !manifest.switched {
            anyhow::bail!("no verified Move migration is ready for source cleanup");
        }
        let current_root = self.settings()?.data_root.canonicalize()?;
        if current_root != manifest.destination_root {
            anyhow::bail!("active storage root no longer matches the verified destination");
        }
        if manifest.source_root.exists() {
            anyhow::ensure!(
                Database::check_file_integrity(&current_root.join("database/meetings.db"))?,
                "destination database failed integrity check. Original files were kept"
            );
            let config_dir = self
                .settings_path
                .parent()
                .context("storage settings path has no parent")?
                .canonicalize()?;
            if config_dir.starts_with(&manifest.source_root) {
                anyhow::bail!("refusing to delete the directory containing storage settings");
            }
            let source_files = collect_files(&manifest.source_root)?
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<BTreeSet<_>>();
            let migrated_files = manifest
                .copied_files
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>();
            if source_files != migrated_files {
                anyhow::bail!("source contents changed after migration; cleanup was not performed");
            }
            let database_file = Path::new("database").join("meetings.db");
            for (relative, checksum) in &manifest.copied_files {
                let source = manifest.source_root.join(relative);
                if !source.is_file() || checksum_file(&source)? != *checksum {
                    anyhow::bail!("source changed after migration; cleanup was not performed");
                }
                let destination = manifest.destination_root.join(relative);
                if !destination.is_file()
                    || (Path::new(relative) != database_file
                        && checksum_file(&destination)?
                            != *manifest.relocated_records.get(relative).unwrap_or(checksum))
                {
                    anyhow::bail!("destination verification failed; cleanup was not performed");
                }
            }
            fs::remove_dir_all(&manifest.source_root)
                .context("failed to remove the verified source storage directory")?;
        }
        fs::remove_file(&self.migration_path)
            .context("failed to clear completed storage migration state")?;
        Ok(())
    }

    fn activate_data_root(&self, settings: StorageSettings) -> Result<()> {
        validate_settings(&settings)?;
        create_storage_layout(&settings.resolved_paths())?;
        let database = Database::open(&settings.data_root)?;
        database.checkpoint()?;
        self.set_settings_unlocked(settings)
    }

    fn new_manifest(
        &self,
        source_root: PathBuf,
        destination_root: PathBuf,
        mode: StorageMigrationMode,
    ) -> Result<MigrationManifest> {
        if !directory_is_empty(&destination_root)? {
            anyhow::bail!("migration destination must be empty to prevent overwriting data");
        }
        let manifest = MigrationManifest {
            source_root,
            destination_root,
            mode,
            copied_files: BTreeMap::new(),
            relocated_records: BTreeMap::new(),
            temporary_id: uuid::Uuid::new_v4().simple().to_string(),
            verified: false,
            switched: false,
        };
        persist_json(&self.migration_path, &manifest)?;
        Ok(manifest)
    }

    fn read_manifest(&self) -> Result<MigrationManifest> {
        let contents = fs::read(&self.migration_path)
            .with_context(|| format!("failed to read {}", self.migration_path.display()))?;
        serde_json::from_slice(&contents)
            .with_context(|| format!("failed to parse {}", self.migration_path.display()))
    }
}

fn validate_settings(settings: &StorageSettings) -> Result<()> {
    validate_storage_directory(&settings.data_root)?;
    if let Some(recordings_root) = &settings.recordings_root {
        validate_storage_directory(recordings_root)?;
    }
    if let Some(models_root) = &settings.models_root {
        validate_storage_directory(models_root)?;
    }
    Ok(())
}

fn rebase_storage_root(
    root: Option<&PathBuf>,
    source_root: &Path,
    destination_root: &Path,
) -> Result<Option<PathBuf>> {
    root.map(|root| {
        let canonical_root = root.canonicalize().with_context(|| {
            format!("configured storage root is unavailable: {}", root.display())
        })?;
        Ok(canonical_root
            .strip_prefix(source_root)
            .map(|relative| destination_root.join(relative))
            .unwrap_or_else(|_| root.clone()))
    })
    .transpose()
}

fn validate_storage_directory(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        anyhow::bail!("storage directory must be an absolute path");
    }
    if !path.is_dir() {
        anyhow::bail!("storage directory does not exist: {}", path.display());
    }
    let available = available_space(path)?;
    if !has_sufficient_space(available) {
        anyhow::bail!(
            "storage directory has {available} bytes free; at least {MIN_FREE_SPACE_BYTES} are required"
        );
    }
    let probe_path = path.join(format!(".orca-write-test-{}", uuid::Uuid::new_v4()));
    let probe = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
        .with_context(|| format!("storage directory is not writable: {}", path.display()))?;
    probe.sync_all()?;
    drop(probe);
    fs::remove_file(probe_path)?;
    Ok(())
}

pub(crate) fn validate_storage_location(path: &Path) -> Result<StorageLocationValidationDto> {
    validate_storage_directory(path)?;
    let warnings = storage_location_warnings(path);
    Ok(StorageLocationValidationDto {
        path: path.to_string_lossy().into_owned(),
        available_bytes: available_space(path)?.to_string(),
        warnings,
    })
}

#[cfg(windows)]
fn storage_location_warnings(path: &Path) -> Vec<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_REMOTE: u32 = 4;

    let input: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut volume = [0u16; 32_768];
    // Windows requires GetVolumePathNameW to resolve the volume for a directory path.
    let resolved =
        unsafe { GetVolumePathNameW(input.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) };
    if resolved == 0 {
        return vec!["Could not determine the drive type for this location.".to_string()];
    }

    // The drive type is needed to warn before placing data on removable or remote storage.
    match unsafe { GetDriveTypeW(volume.as_ptr()) } {
        DRIVE_REMOVABLE => {
            vec!["This location is on removable storage and may become unavailable.".to_string()]
        }
        DRIVE_REMOTE => vec![
            "This location is on a network drive and may be slower or unavailable offline."
                .to_string(),
        ],
        _ => Vec::new(),
    }
}

#[cfg(not(windows))]
fn storage_location_warnings(_path: &Path) -> Vec<String> {
    Vec::new()
}

fn create_storage_layout(paths: &StoragePaths) -> Result<()> {
    for path in [
        &paths.data_root,
        &paths.recordings,
        &paths.transcripts,
        &paths.models,
        &paths.trash,
        &paths.backups,
        paths
            .database
            .parent()
            .context("database path has no parent")?,
    ] {
        fs::create_dir_all(path)
            .with_context(|| format!("failed to create storage directory {}", path.display()))?;
    }
    Ok(())
}

fn directory_is_empty(path: &Path) -> Result<bool> {
    Ok(fs::read_dir(path)?.next().is_none())
}

fn collect_files(root: &Path) -> Result<Vec<PathBuf>> {
    fn visit(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                anyhow::bail!("symbolic links are not supported in storage migration");
            }
            if metadata.is_dir() {
                visit(root, &path, files)?;
            } else if metadata.is_file() {
                files.push(path.strip_prefix(root)?.to_path_buf());
            } else {
                anyhow::bail!("unsupported filesystem entry in storage migration");
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    visit(root, root, &mut files)?;
    files.sort();
    Ok(files)
}

fn checksum_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn copy_file_verified(
    source: &Path,
    destination: &Path,
    checksum: &str,
    temporary: &Path,
) -> Result<()> {
    fs::create_dir_all(destination.parent().context("destination has no parent")?)?;
    recovery_switch::copy_verified(source, temporary, checksum)?;
    atomic_replace(temporary, destination)
}

fn verify_manifest_files(
    source_root: &Path,
    destination_root: &Path,
    manifest: &MigrationManifest,
) -> Result<()> {
    for (relative, checksum) in &manifest.copied_files {
        let source = source_root.join(relative);
        let destination = destination_root.join(relative);
        if checksum_file(&source)? != *checksum || checksum_file(&destination)? != *checksum {
            anyhow::bail!("storage migration checksum verification failed");
        }
    }
    Ok(())
}

/// True for a recording or meeting record whose meeting is no longer in the library.
fn belongs_to_deleted_meeting(relative: &Path, meeting_ids: &[String]) -> bool {
    let parts: Vec<_> = relative.iter().filter_map(|part| part.to_str()).collect();
    match parts.as_slice() {
        ["recordings", id, _, ..] => !meeting_ids.iter().any(|known| known == id),
        ["transcripts", "meeting-records", name] => !meeting_ids
            .iter()
            .any(|known| *name == format!("{:x}.json", Sha256::digest(known.as_bytes()))),
        _ => false,
    }
}

fn check_migration_space(available: u64, required: u64) -> Result<()> {
    anyhow::ensure!(
        available >= required,
        "destination does not have enough free space for this migration"
    );
    Ok(())
}

fn persist_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary_path = path.with_file_name(format!(
        "{}.{}.tmp",
        path.file_name()
            .context("settings path has no file name")?
            .to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    let bytes = serde_json::to_vec_pretty(value)?;
    let write_result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        atomic_replace(&temporary_path, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    write_result
}

#[cfg(windows)]
pub(crate) fn atomic_install_new(source: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let source = source.canonicalize()?;
    let destination = destination
        .parent()
        .context("destination has no parent")?
        .canonicalize()?
        .join(destination.file_name().context("destination has no name")?);
    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let destination: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both arguments are NUL-terminated paths; omitting REPLACE_EXISTING
    // ensures that a database created after review is never overwritten.
    if unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error())
            .context("could not safely install the recovery database");
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn atomic_install_new(source: &Path, destination: &Path) -> Result<()> {
    fs::hard_link(source, destination).context("could not safely install the recovery database")?;
    fs::remove_file(source)?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn atomic_replace(source: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source = source
        .canonicalize()
        .context("failed to resolve temporary file")?;
    let destination = destination
        .parent()
        .context("destination has no parent")?
        .canonicalize()
        .context("failed to resolve destination directory")?
        .join(
            destination
                .file_name()
                .context("destination has no file name")?,
        );
    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let destination: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    // Windows rename does not replace an existing file atomically through std::fs::rename.
    let replaced = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        return Err(std::io::Error::last_os_error())
            .context("failed to atomically replace storage settings");
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn atomic_replace(source: &Path, destination: &Path) -> Result<()> {
    fs::rename(source, destination).context("failed to atomically replace storage settings")
}

#[cfg(test)]
mod tests {
    use super::{
        StorageManager, StorageMigrationMode, StorageSettingsDto,
        config_directory_outside_data_root,
    };
    use crate::storage::Database;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    fn test_directory(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("orca-{label}-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn insufficient_migration_space_is_rejected_before_copying() {
        assert!(super::check_migration_space(99, 100).is_err());
        assert!(super::check_migration_space(100, 100).is_ok());
    }

    #[test]
    fn archive_preserves_database_and_sidecars_without_removing_originals() {
        let config = test_directory("config");
        let data = test_directory("data");
        fs::create_dir_all(data.join("database")).expect("database directory");
        let manager = StorageManager::open(&config, &data).expect("manager");
        for (name, contents) in [
            ("meetings.db", b"database".as_slice()),
            ("meetings.db-wal", b"wal".as_slice()),
            ("meetings.db-shm", b"shm".as_slice()),
        ] {
            fs::write(data.join("database").join(name), contents).expect("fixture");
        }
        let archive = PathBuf::from(manager.archive_database_files().expect("archive"));
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(archive.join("archive-manifest.json")).expect("manifest"),
        )
        .expect("manifest JSON");
        assert_eq!(manifest["version"], 1);
        for name in ["meetings.db", "meetings.db-wal", "meetings.db-shm"] {
            assert_eq!(
                fs::read(archive.join(name)).expect("archived"),
                fs::read(data.join("database").join(name)).expect("original")
            );
            assert_eq!(
                manifest["files"][name],
                super::checksum_file(&archive.join(name)).expect("checksum")
            );
        }
        fs::write(archive.join("unexpected"), b"extra").expect("unexpected file");
        assert!(super::verify_database_archive(&archive).is_err());
        fs::remove_file(archive.join("unexpected")).expect("remove unexpected file");
        fs::write(archive.join("meetings.db-wal"), b"tampered").expect("damage archive");
        assert!(super::verify_database_archive(&archive).is_err());
        fs::remove_dir_all(config).expect("cleanup");
        fs::remove_dir_all(data).expect("cleanup");
    }

    #[test]
    fn recovery_activation_preserves_a_verified_original_and_operational_state() {
        let config = test_directory("config");
        let data = test_directory("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Recovered',0,0,'','','completed',0)", []).expect("meeting");
        let job = db.enqueue_job("m", "{}").expect("job");
        db.set_idle_plugged_scheduling(true).expect("setting");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        db.connection.execute_batch("UPDATE meetings SET title='Damaged' WHERE id='m'; UPDATE snapshot_outbox SET published_generation=generation WHERE meeting_id='m';").expect("simulate damaged meeting data");
        drop(db);
        let report = manager.rebuild_from_records().expect("rebuild");
        assert!(report.can_activate, "{:?}", report.warnings);
        let activated = manager.activate_recovery().expect("activate");
        let original =
            rusqlite::Connection::open(activated.backup_path.as_ref().expect("backup path"))
                .expect("backup");
        assert_eq!(
            original
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r
                    .get::<_, String>(0))
                .expect("original title"),
            "Damaged"
        );
        let restored = Database::open(&data).expect("restored");
        assert_eq!(
            restored
                .connection
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r
                    .get::<_, String>(0))
                .expect("restored title"),
            "Recovered"
        );
        assert_eq!(
            restored.claim_queued_job().expect("queue").expect("job").0,
            job
        );
        assert!(restored.idle_plugged_scheduling().expect("setting"));
        drop(restored);
        drop(original);
        std::fs::remove_dir_all(config).expect("cleanup config");
        std::fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn recovery_activation_rejects_changes_after_review() {
        let config = test_directory("config");
        let data = test_directory("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Original',0,0,'','','completed',0)", []).expect("meeting");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        drop(db);
        assert!(
            manager
                .rebuild_from_records()
                .expect("rebuild")
                .can_activate
        );
        let db = Database::open(&data).expect("database");
        db.connection
            .execute("UPDATE meetings SET title='New edit' WHERE id='m'", [])
            .expect("edit");
        drop(db);
        assert!(manager.activate_recovery().is_err());
        let db = Database::open(&data).expect("database");
        assert_eq!(
            db.connection
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r
                    .get::<_, String>(0))
                .expect("title"),
            "New edit"
        );
        drop(db);
        std::fs::remove_dir_all(config).expect("cleanup config");
        std::fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn recovery_activation_rejects_tampered_candidate_and_active_storage_lease() {
        let config = test_directory("config");
        let data = test_directory("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Original',0,0,'','','completed',0)", []).expect("meeting");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        drop(db);
        let report = manager.rebuild_from_records().expect("rebuild");
        assert!(report.can_activate);
        let guard = manager.begin_recording().expect("storage lease");
        assert!(manager.activate_recovery().is_err());
        drop(guard);
        std::fs::write(report.candidate_database.expect("candidate"), b"tampered")
            .expect("tamper candidate");
        assert!(manager.activate_recovery().is_err());
        let db = Database::open(&data).expect("database");
        assert_eq!(
            db.connection
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r
                    .get::<_, String>(0))
                .expect("title"),
            "Original"
        );
        drop(db);
        std::fs::remove_dir_all(config).expect("cleanup config");
        std::fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn recovery_activation_rechecks_audio_after_review() {
        let config = test_directory("config");
        let data = test_directory("data");
        std::fs::create_dir_all(data.join("recordings")).expect("recordings");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let audio = paths.recordings.join("audio.wav");
        std::fs::write(&audio, b"original").expect("audio");
        let checksum = crate::audio::codec::sha256_file(&audio).expect("checksum");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Original',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO recording_sources(meeting_id,source,file_path,checksum) VALUES ('m','system',?1,?2)", rusqlite::params![audio.to_string_lossy(), checksum]).expect("source");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        drop(db);
        assert!(
            manager
                .rebuild_from_records()
                .expect("rebuild")
                .can_activate
        );
        std::fs::write(&audio, b"changed").expect("change audio");
        assert!(manager.activate_recovery().is_err());
        let db = Database::open(&data).expect("original database");
        assert_eq!(
            db.connection
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r
                    .get::<_, String>(0))
                .expect("title"),
            "Original"
        );
        drop(db);
        std::fs::remove_dir_all(config).expect("cleanup config");
        std::fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn missing_database_recovery_installs_verified_copy_without_overwriting_legacy() {
        let config = test_directory("config");
        let data = test_directory("data");
        std::fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Recovered',0,0,'','','completed',0)", []).expect("meeting");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        drop(db);
        fs::remove_file(&paths.database).expect("remove test database");
        fs::write(data.join("orca.sqlite"), b"preserve legacy").expect("legacy file");
        let report = manager.rebuild_from_records().expect("rebuild");
        assert!(report.can_activate, "{:?}", report.warnings);
        assert!(!report.warnings.is_empty());
        assert!(
            manager
                .activate_recovery()
                .expect("activate")
                .backup_path
                .is_none()
        );
        let restored = Database::open(&data).expect("restored");
        assert_eq!(
            restored
                .connection
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |r| r
                    .get::<_, String>(0))
                .expect("title"),
            "Recovered"
        );
        assert_eq!(
            fs::read(data.join("orca.sqlite")).expect("legacy"),
            b"preserve legacy"
        );
        drop(restored);
        fs::remove_dir_all(config).expect("cleanup config");
        fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn missing_database_recovery_refuses_new_database_or_sidecar() {
        let config = test_directory("config");
        let data = test_directory("data");
        fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        drop(db);
        fs::remove_file(&paths.database).expect("remove test database");
        assert!(
            manager
                .rebuild_from_records()
                .expect("rebuild")
                .can_activate
        );
        let wal = PathBuf::from(format!("{}-wal", paths.database.display()));
        fs::write(&wal, b"preserve sidecar").expect("sidecar");
        assert!(manager.activate_recovery().is_err());
        assert_eq!(fs::read(&wal).expect("sidecar"), b"preserve sidecar");
        assert!(!paths.database.exists());
        fs::remove_file(wal).expect("remove sidecar");
        assert!(
            manager
                .rebuild_from_records()
                .expect("rebuild again")
                .can_activate
        );
        fs::write(&paths.database, b"new file").expect("new database");
        assert!(manager.activate_recovery().is_err());
        assert_eq!(fs::read(&paths.database).expect("database"), b"new file");
        fs::remove_dir_all(config).expect("cleanup config");
        fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn corrupt_original_is_backed_up_before_recovery() {
        let config = test_directory("config");
        let data = test_directory("data");
        fs::create_dir_all(&data).expect("data");
        let manager = StorageManager::open(&config, &data).expect("manager");
        let paths = manager.paths().expect("paths");
        let db = Database::open(&data).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        crate::snapshots::publish_pending(&db, &paths).expect("publish");
        drop(db);
        fs::write(&paths.database, b"corrupt original").expect("damage test database");
        let wal = PathBuf::from(format!("{}-wal", paths.database.display()));
        fs::write(&wal, b"unverified journal").expect("sidecar");
        let with_sidecar = manager.rebuild_from_records().expect("sidecar report");
        assert!(with_sidecar.can_activate, "{:?}", with_sidecar.warnings);
        assert!(
            with_sidecar
                .warnings
                .iter()
                .any(|warning| warning.contains("journal or WAL"))
        );
        assert_eq!(fs::read(&wal).expect("sidecar"), b"unverified journal");
        fs::write(&wal, b"changed after review").expect("change");
        assert!(manager.activate_recovery().is_err());
        fs::remove_file(wal).expect("remove test sidecar");
        let shm = PathBuf::from(format!("{}-shm", paths.database.display()));
        if shm.exists() {
            fs::remove_file(shm).expect("remove generated test shared-memory file");
        }
        assert!(super::database_sidecars_absent(&paths.database).expect("sidecar state"));
        assert!(
            super::original_database_unreadable(&paths.database),
            "corruption was not recognized"
        );
        let report = manager.rebuild_from_records().expect("report");
        assert!(report.candidate_database.is_some());
        assert!(report.can_activate, "{:?}", report.warnings);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("could not be copied"))
        );
        fs::write(&paths.database, b"changed original").expect("change after review");
        assert!(manager.activate_recovery().is_err());
        assert_eq!(
            fs::read(&paths.database).expect("unchanged file"),
            b"changed original"
        );
        fs::write(&paths.database, b"corrupt original").expect("restore fixture");
        assert!(
            manager
                .rebuild_from_records()
                .expect("review again")
                .can_activate
        );
        let activation = manager.activate_recovery().expect("activate");
        assert_eq!(
            fs::read(activation.backup_path.expect("backup path")).expect("backup"),
            b"corrupt original"
        );
        let restored = Database::open(&data).expect("restored database");
        assert_eq!(
            restored
                .connection
                .query_row("SELECT title FROM meetings WHERE id='m'", [], |row| row
                    .get::<_, String>(
                    0
                ))
                .expect("meeting"),
            "Meeting"
        );
        drop(restored);
        fs::remove_dir_all(config).expect("cleanup config");
        fs::remove_dir_all(data).expect("cleanup data");
    }

    #[test]
    fn defaults_use_the_legacy_root_and_resolve_the_prd_layout() {
        let config_dir = test_directory("config");
        let legacy_root = test_directory("legacy");
        std::fs::create_dir_all(&legacy_root).expect("legacy root");

        let manager = StorageManager::open(&config_dir, &legacy_root).expect("storage manager");
        let settings = manager.settings().expect("settings");
        let paths = settings.resolved_paths();

        assert_eq!(paths.data_root, legacy_root);
        assert_eq!(
            paths.database,
            paths.data_root.join("database").join("meetings.db")
        );
        assert_eq!(paths.recordings, paths.data_root.join("recordings"));
        assert_eq!(paths.models, paths.data_root.join("models"));

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(paths.data_root).expect("remove legacy root");
    }

    #[test]
    fn storage_settings_directory_stays_outside_a_shared_data_root() {
        let parent = test_directory("config-parent");
        let data_root = parent.join("orca");

        let config_dir = config_directory_outside_data_root(&data_root, &data_root)
            .expect("separate config directory");

        assert_eq!(config_dir, parent.join("orca.config"));
        assert!(!config_dir.starts_with(&data_root));
    }

    #[test]
    fn separate_recording_and_model_roots_persist_across_restart() {
        let config_dir = test_directory("config");
        let data_root = test_directory("data");
        let recordings_root = test_directory("recordings");
        let models_root = test_directory("models");
        for path in [&data_root, &recordings_root, &models_root] {
            std::fs::create_dir_all(path).expect("create storage root");
        }

        let manager = StorageManager::open(&config_dir, &data_root).expect("storage manager");
        manager
            .update_overrides(StorageSettingsDto {
                data_root: data_root.to_string_lossy().into_owned(),
                recordings_root: Some(recordings_root.to_string_lossy().into_owned()),
                models_root: Some(models_root.to_string_lossy().into_owned()),
            })
            .expect("save settings");

        let reopened = StorageManager::open(&config_dir, &data_root).expect("reopen settings");
        let settings = reopened.settings().expect("settings");
        let paths = settings.resolved_paths();

        assert_eq!(paths.recordings, recordings_root);
        assert_eq!(paths.models, models_root);

        std::fs::remove_dir_all(config_dir).expect("remove config");
        for path in [&data_root, &recordings_root, &models_root] {
            std::fs::remove_dir_all(path).expect("remove storage root");
        }
    }

    #[test]
    fn replacing_existing_storage_settings_updates_the_active_root() {
        let config_dir = test_directory("config");
        let data_root = test_directory("data");
        let first_models_root = test_directory("first-models");
        let second_models_root = test_directory("second-models");
        for path in [&data_root, &first_models_root, &second_models_root] {
            std::fs::create_dir_all(path).expect("create storage root");
        }

        let manager = StorageManager::open(&config_dir, &data_root).expect("storage manager");
        manager
            .update_overrides(StorageSettingsDto {
                data_root: data_root.to_string_lossy().into_owned(),
                recordings_root: None,
                models_root: Some(first_models_root.to_string_lossy().into_owned()),
            })
            .expect("write initial settings");
        manager
            .update_overrides(StorageSettingsDto {
                data_root: data_root.to_string_lossy().into_owned(),
                recordings_root: None,
                models_root: Some(second_models_root.to_string_lossy().into_owned()),
            })
            .expect("replace settings");

        let reopened = StorageManager::open(&config_dir, &data_root).expect("reopen settings");
        assert_eq!(
            reopened.settings().expect("settings").models_root,
            Some(second_models_root.clone())
        );

        std::fs::remove_dir_all(config_dir).expect("remove config");
        for path in [&data_root, &first_models_root, &second_models_root] {
            std::fs::remove_dir_all(path).expect("remove storage root");
        }
    }

    #[test]
    fn unavailable_destination_does_not_replace_active_settings() {
        let config_dir = test_directory("config");
        let data_root = test_directory("data");
        std::fs::create_dir_all(&data_root).expect("data root");

        let manager = StorageManager::open(&config_dir, &data_root).expect("storage manager");
        let unavailable = test_directory("missing");
        assert!(
            manager
                .update_overrides(StorageSettingsDto {
                    data_root: data_root.to_string_lossy().into_owned(),
                    recordings_root: None,
                    models_root: Some(unavailable.to_string_lossy().into_owned()),
                })
                .is_err()
        );
        assert_eq!(
            manager.settings().expect("current settings").data_root,
            data_root
        );

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(data_root).expect("remove data root");
    }

    #[test]
    fn storage_overrides_cannot_change_while_a_recording_is_active() {
        let config_dir = test_directory("config");
        let data_root = test_directory("data");
        let models_root = test_directory("models");
        for path in [&data_root, &models_root] {
            std::fs::create_dir_all(path).expect("create storage root");
        }

        let manager = StorageManager::open(&config_dir, &data_root).expect("storage manager");
        let recording = manager.begin_recording().expect("recording storage lease");

        assert!(
            manager
                .update_overrides(StorageSettingsDto {
                    data_root: data_root.to_string_lossy().into_owned(),
                    recordings_root: None,
                    models_root: Some(models_root.to_string_lossy().into_owned()),
                })
                .is_err()
        );
        assert_eq!(manager.settings().expect("settings").models_root, None);

        drop(recording);
        std::fs::remove_dir_all(config_dir).expect("remove config");
        for path in [&data_root, &models_root] {
            std::fs::remove_dir_all(path).expect("remove storage root");
        }
    }

    #[test]
    fn migration_resumes_after_interruption_and_switches_only_after_verification() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        std::fs::write(source_root.join("one.txt"), "first file").expect("first source file");
        std::fs::write(source_root.join("two.txt"), "second file").expect("second source file");
        let manager = StorageManager::open(&config_dir, &source_root).expect("storage manager");

        let mut reports = 0;
        let interrupted =
            manager.migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| {
                reports += 1;
                if reports == 1 {
                    anyhow::bail!("simulated interruption");
                }
                Ok(())
            });
        assert!(interrupted.is_err());
        assert_eq!(manager.settings().expect("settings").data_root, source_root);
        std::fs::write(destination_root.join("one.txt"), "corrupted copy")
            .expect("corrupt partial copy");

        let restarted = StorageManager::open(&config_dir, &source_root).expect("reopen manager");
        restarted
            .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("resume migration");

        assert_eq!(
            restarted
                .settings()
                .expect("settings")
                .data_root
                .canonicalize()
                .expect("canonical destination"),
            destination_root
                .canonicalize()
                .expect("canonical destination")
        );
        assert_eq!(
            std::fs::read_to_string(destination_root.join("one.txt")).expect("first copy"),
            "first file"
        );
        assert_eq!(
            std::fs::read_to_string(source_root.join("two.txt")).expect("source preserved"),
            "second file"
        );

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(source_root).expect("remove source");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn migration_recovers_manifest_if_interrupted_after_settings_switch() {
        let config = test_directory("config");
        let source = test_directory("source");
        let destination = test_directory("destination");
        fs::create_dir_all(&source).expect("source");
        fs::create_dir_all(&destination).expect("destination");
        fs::write(source.join("recording.wav"), b"preserved audio").expect("recording");
        let manager = StorageManager::open(&config, &source).expect("manager");
        manager
            .migrate_data_root(&destination, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("migration");
        let mut manifest = manager.read_manifest().expect("manifest");
        manifest.switched = false;
        super::persist_json(&manager.migration_path, &manifest)
            .expect("simulate crash before manifest update");
        drop(manager);
        let restarted = StorageManager::open(&config, &source).expect("restart");
        assert!(
            restarted
                .migration_state()
                .expect("migration state")
                .expect("manifest")
                .switched
        );
        assert_eq!(
            restarted.settings().expect("settings").data_root,
            destination
        );
        assert_eq!(
            fs::read(destination.join("recording.wav")).expect("destination recording"),
            b"preserved audio"
        );
        assert_eq!(
            fs::read(source.join("recording.wav")).expect("source recording"),
            b"preserved audio"
        );
        drop(restarted);
        for path in [&config, &source, &destination] {
            fs::remove_dir_all(path).expect("cleanup");
        }
    }

    #[test]
    fn migration_resume_drops_copies_of_deleted_meetings_only() {
        let config = test_directory("config");
        let source = test_directory("source");
        let destination = test_directory("destination");
        fs::create_dir_all(source.join("recordings").join("purged")).expect("source");
        fs::create_dir_all(&destination).expect("destination");
        let audio = Path::new("recordings").join("purged").join("system.wav");
        fs::write(source.join(&audio), b"audio").expect("audio");
        fs::write(source.join("notes.txt"), b"notes").expect("notes");
        let manager = StorageManager::open(&config, &source).expect("manager");
        manager
            .migrate_data_root(&destination, StorageMigrationMode::Copy, |progress| {
                if progress.phase == super::StorageMigrationPhase::Switching {
                    anyhow::bail!("simulated interruption before switch");
                }
                Ok(())
            })
            .expect_err("interrupted");
        fs::remove_file(source.join(&audio)).expect("purge");
        fs::remove_file(source.join("notes.txt")).expect("remove");

        manager
            .migrate_data_root(&destination, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("resume");

        assert!(!destination.join(&audio).exists());
        assert!(destination.join("notes.txt").is_file());
        drop(manager);
        for path in [&config, &source, &destination] {
            fs::remove_dir_all(path).expect("cleanup");
        }
    }

    #[test]
    fn migration_revalidates_files_after_interruption_before_switch() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        std::fs::write(source_root.join("recording.wav"), b"original").expect("source file");
        let manager = StorageManager::open(&config_dir, &source_root).expect("manager");

        assert!(
            manager
                .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |progress| {
                    if progress.phase == super::StorageMigrationPhase::Switching {
                        anyhow::bail!("simulated interruption before switch");
                    }
                    Ok(())
                })
                .is_err()
        );
        std::fs::write(source_root.join("recording.wav"), b"updated").expect("updated source");
        manager
            .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("resume");
        assert_eq!(
            std::fs::read(destination_root.join("recording.wav")).expect("copy"),
            b"updated"
        );

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(source_root).expect("remove source");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn start_fresh_does_not_switch_away_from_an_unavailable_root() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        let manager = StorageManager::open(&config_dir, &source_root).expect("manager");
        std::fs::remove_dir_all(&source_root).expect("simulate unavailable drive");
        assert!(
            manager
                .migrate_data_root(&destination_root, StorageMigrationMode::StartFresh, |_| Ok(
                    ()
                ))
                .is_err()
        );
        assert_eq!(manager.settings().expect("settings").data_root, source_root);
        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn usage_reports_bytes_and_unavailable_custom_roots() {
        let config_dir = test_directory("config");
        let data_root = test_directory("data");
        std::fs::create_dir_all(&data_root).expect("data");
        std::fs::write(data_root.join("sample"), b"abc").expect("file");
        let manager = StorageManager::open(&config_dir, &data_root).expect("manager");
        let result = manager.usage().expect("usage");
        assert_eq!(result[0].used_bytes.as_deref(), Some("3"));
        assert!(result[0].available_bytes.is_some());
        assert!(result[1].error.is_some());
        std::fs::remove_dir_all(config_dir).expect("cleanup config");
        std::fs::remove_dir_all(data_root).expect("cleanup data");
    }

    #[test]
    fn move_keeps_the_source_until_explicit_verified_cleanup() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        std::fs::write(source_root.join("keep.txt"), "preserve until confirmed")
            .expect("source file");
        let legacy_recording = source_root.join("recordings").join("legacy-1");
        std::fs::create_dir_all(&legacy_recording).expect("legacy recording directory");
        std::fs::write(
            legacy_recording.join("recording_metadata.json"),
            r#"{"meeting_id":"legacy-1","status":"completed"}"#,
        )
        .expect("legacy recording metadata");
        std::fs::write(
            legacy_recording.join("microphone-legacy-1.wav"),
            [1u8, 2, 3, 4],
        )
        .expect("legacy WAV");
        let manager = StorageManager::open(&config_dir, &source_root).expect("storage manager");

        manager
            .migrate_data_root(&destination_root, StorageMigrationMode::Move, |_| Ok(()))
            .expect("copy and switch");
        assert!(source_root.join("keep.txt").is_file());
        assert_eq!(
            std::fs::read_to_string(destination_root.join("keep.txt")).expect("destination file"),
            "preserve until confirmed"
        );
        assert_eq!(
            std::fs::read(
                destination_root
                    .join("recordings")
                    .join("legacy-1")
                    .join("microphone-legacy-1.wav"),
            )
            .expect("copied legacy WAV"),
            [1u8, 2, 3, 4]
        );

        std::fs::write(source_root.join("added-after-migration.txt"), "keep me")
            .expect("post-migration source file");
        assert!(manager.confirm_move_cleanup().is_err());
        assert!(source_root.join("added-after-migration.txt").is_file());
        std::fs::remove_file(source_root.join("added-after-migration.txt"))
            .expect("remove post-migration source file");

        manager.confirm_move_cleanup().expect("confirmed cleanup");
        assert!(!source_root.exists());
        assert!(destination_root.join("keep.txt").is_file());

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn move_rebases_custom_roots_nested_under_the_data_root() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        let recordings_root = source_root.join("custom-recordings");
        std::fs::create_dir_all(&recordings_root).expect("recordings root");
        std::fs::create_dir_all(&destination_root).expect("destination");
        std::fs::write(recordings_root.join("meeting.wav"), [1u8, 2, 3]).expect("recording file");
        crate::storage::Database::open(&source_root).expect("source database");

        let manager = StorageManager::open(&config_dir, &source_root).expect("storage manager");
        manager
            .update_overrides(StorageSettingsDto {
                data_root: source_root.to_string_lossy().into_owned(),
                recordings_root: Some(recordings_root.to_string_lossy().into_owned()),
                models_root: None,
            })
            .expect("set custom recordings root");

        manager
            .migrate_data_root(&destination_root, StorageMigrationMode::Move, |_| Ok(()))
            .expect("move data root");
        assert_eq!(
            manager.settings().expect("settings").recordings_root,
            Some(destination_root.join("custom-recordings"))
        );
        assert_eq!(
            std::fs::read(
                destination_root
                    .join("custom-recordings")
                    .join("meeting.wav")
            )
            .expect("migrated recording"),
            [1u8, 2, 3]
        );

        manager.confirm_move_cleanup().expect("clean old data root");
        assert!(!source_root.exists());
        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn copy_preserves_external_recording_root_and_queued_jobs() {
        let config = test_directory("config");
        let source = test_directory("source");
        let destination = test_directory("destination");
        let recordings = test_directory("recordings");
        for path in [&source, &destination, &recordings] {
            std::fs::create_dir_all(path).expect("directory");
        }
        let audio = recordings.join("audio.wav");
        std::fs::write(&audio, b"native audio").expect("audio");
        let db = Database::open(&source).expect("database");
        db.connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        db.connection.execute("INSERT INTO recording_sources(meeting_id,source,file_path) VALUES ('m','system',?1)", [audio.to_string_lossy().as_ref()]).expect("source");
        let job = db.enqueue_job("m", "{}").expect("job");
        drop(db);
        let manager = StorageManager::open(&config, &source).expect("manager");
        manager
            .update_overrides(StorageSettingsDto {
                data_root: source.to_string_lossy().into_owned(),
                recordings_root: Some(recordings.to_string_lossy().into_owned()),
                models_root: None,
            })
            .expect("override");
        manager
            .migrate_data_root(&destination, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("copy");
        assert_eq!(manager.paths().expect("paths").recordings, recordings);
        let moved = Database::open(&destination).expect("destination database");
        assert_eq!(
            moved.get_recording_source_paths("m").expect("sources")["system"],
            audio
        );
        assert_eq!(
            moved.claim_queued_job().expect("claim").expect("queued").0,
            job
        );
        assert_eq!(std::fs::read(&audio).expect("original"), b"native audio");
        drop(moved);
        for path in [&config, &source, &destination, &recordings] {
            std::fs::remove_dir_all(path).expect("cleanup");
        }
    }

    #[test]
    fn migration_is_rejected_while_a_recording_holds_the_storage_root() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        let manager = StorageManager::open(&config_dir, &source_root).expect("storage manager");
        let recording = manager.begin_recording().expect("recording storage lease");

        assert!(
            manager
                .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| Ok(()))
                .is_err()
        );
        drop(recording);
        manager
            .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("migration after recording");

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(source_root).expect("remove source");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn migration_coordinates_with_other_managers_and_rejects_stale_settings() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        let first = StorageManager::open(&config_dir, &source_root).expect("first manager");
        let second = StorageManager::open(&config_dir, &source_root).expect("second manager");
        let active = second.begin_recording().expect("recording");
        assert!(
            first
                .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| Ok(()))
                .is_err()
        );
        drop(active);
        first
            .migrate_data_root(&destination_root, StorageMigrationMode::Copy, |_| Ok(()))
            .expect("migration");
        assert!(second.begin_recording().is_err());
        assert!(first.begin_recording().is_ok());
        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(source_root).expect("remove source");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn start_fresh_refuses_to_switch_to_a_nonempty_destination() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        std::fs::write(destination_root.join("keep.txt"), "keep").expect("destination file");
        let manager = StorageManager::open(&config_dir, &source_root).expect("storage manager");

        assert!(
            manager
                .migrate_data_root(&destination_root, StorageMigrationMode::StartFresh, |_| {
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(manager.settings().expect("settings").data_root, source_root);
        assert_eq!(
            std::fs::read_to_string(destination_root.join("keep.txt")).expect("preserved file"),
            "keep"
        );

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(source_root).expect("remove source");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }

    #[test]
    fn update_overrides_rejects_direct_data_root_switches() {
        let config_dir = test_directory("config");
        let source_root = test_directory("source");
        let destination_root = test_directory("destination");
        std::fs::create_dir_all(&source_root).expect("source");
        std::fs::create_dir_all(&destination_root).expect("destination");
        let manager = StorageManager::open(&config_dir, &source_root).expect("storage manager");

        assert!(
            manager
                .update_overrides(StorageSettingsDto {
                    data_root: destination_root.to_string_lossy().into_owned(),
                    recordings_root: None,
                    models_root: None,
                })
                .is_err()
        );
        assert_eq!(manager.settings().expect("settings").data_root, source_root);

        std::fs::remove_dir_all(config_dir).expect("remove config");
        std::fs::remove_dir_all(source_root).expect("remove source");
        std::fs::remove_dir_all(destination_root).expect("remove destination");
    }
}
