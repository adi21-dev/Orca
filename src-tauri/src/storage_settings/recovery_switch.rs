use super::*;

const MAIN: &str = "meetings.db";
const MEMBERS: [&str; 4] = [
    MAIN,
    "meetings.db-wal",
    "meetings.db-shm",
    "meetings.db-journal",
];
type Inventory = BTreeMap<String, String>;

#[derive(Serialize, Deserialize)]
struct Switch {
    version: u32,
    root: PathBuf,
    archive_name: String,
    original: Inventory,
    replacement: String,
    staged_name: String,
}

pub(super) fn database_inventory(paths: &StoragePaths) -> Result<Inventory> {
    let parent = paths
        .database
        .parent()
        .context("missing database directory")?;
    let mut files = Inventory::new();
    for name in MEMBERS {
        let path = parent.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                anyhow::ensure!(meta.is_file(), "non-regular database file: {name}");
                files.insert(name.into(), checksum_file(&path)?);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(files)
}

pub(super) fn copy_verified(source: &Path, target: &Path, digest: &str) -> Result<()> {
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    std::io::copy(&mut File::open(source)?, &mut output)?;
    output.sync_all()?;
    drop(output);
    anyhow::ensure!(
        checksum_file(target)? == digest,
        "database copy checksum mismatch"
    );
    Ok(())
}

pub(super) fn archive_original(paths: &StoragePaths, files: &Inventory) -> Result<PathBuf> {
    anyhow::ensure!(!files.is_empty(), "no database or sidecar files were found");
    let parent = paths
        .database
        .parent()
        .context("missing database directory")?;
    fs::create_dir_all(&paths.backups)?;
    let archive = paths
        .backups
        .join(format!("raw-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&archive)?;
    for (name, hash) in files {
        copy_verified(&parent.join(name), &archive.join(name), hash)?;
    }
    let manifest = archive.join("archive-manifest.json");
    persist_json(
        &manifest,
        &DatabaseArchiveManifest {
            version: 1,
            files: files.clone(),
        },
    )?;
    if verify_database_archive(&archive)?.files != *files || database_inventory(paths)? != *files {
        fs::remove_file(manifest)?;
        anyhow::bail!("database files changed while archiving");
    }
    Ok(archive)
}

// SQLite can require writes to roll back a hot journal before it can even
// read the schema. Only allow those writes on a disposable, verified copy.
pub(super) fn confirmed_corruption(paths: &StoragePaths) -> Result<bool> {
    if database_sidecars_absent(&paths.database)? {
        return Ok(original_database_unreadable(&paths.database));
    }
    let files = database_inventory(paths)?;
    if !files.contains_key(MAIN) {
        return Ok(false);
    }
    let probe = paths
        .backups
        .join(format!("probe-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&probe)?;
    let result = (|| -> Result<bool> {
        for (name, hash) in &files {
            copy_verified(
                &paths.database.with_file_name(name),
                &probe.join(name),
                hash,
            )?;
        }
        let db = probe.join(MAIN);
        let check =
            rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .and_then(|conn| {
                    conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                });
        let corrupt = match check {
            Ok(status) => status != "ok",
            Err(rusqlite::Error::SqliteFailure(error, _)) => matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            ),
            Err(_) => false,
        };
        anyhow::ensure!(
            files == database_inventory(paths)?,
            "database changed during review"
        );
        Ok(corrupt)
    })();
    fs::remove_dir_all(probe)?;
    result
}

impl StorageManager {
    fn journal(&self) -> PathBuf {
        self.settings_path.with_file_name("database-switch.json")
    }

    pub(super) fn switch_pending(&self) -> Result<bool> {
        match fs::symlink_metadata(self.journal()) {
            Ok(meta) => {
                anyhow::ensure!(meta.is_file(), "invalid database switch journal");
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    // The atomic rename of the main file is the commit point. Before it, a
    // restart restores missing sidecars. After it, no old WAL may be replayed.
    pub(super) fn switch_unreadable(
        &self,
        paths: &StoragePaths,
        archive: &Path,
        files: &Inventory,
        staged: &Path,
    ) -> Result<()> {
        anyhow::ensure!(
            database_sidecars_absent(staged)?,
            "recovery copy has sidecars"
        );
        OpenOptions::new().write(true).open(staged)?.sync_all()?;
        let journal = Switch {
            version: 1,
            root: paths.data_root.canonicalize()?,
            archive_name: archive
                .file_name()
                .and_then(|s| s.to_str())
                .context("invalid archive name")?
                .into(),
            original: files.clone(),
            replacement: checksum_file(staged)?,
            staged_name: staged
                .file_name()
                .and_then(|n| n.to_str())
                .context("invalid staged name")?
                .into(),
        };
        anyhow::ensure!(
            verify_database_archive(archive)?.files == *files
                && database_inventory(paths)? == *files,
            "database changed before installation"
        );
        persist_json(&self.journal(), &journal)?;
        #[cfg(test)]
        crate::acceptance::interrupt("journal");
        let result = (|| -> Result<()> {
            for (name, hash) in files {
                if name == MAIN {
                    continue;
                }
                let file = paths.database.with_file_name(name);
                anyhow::ensure!(
                    fs::symlink_metadata(&file)?.is_file() && checksum_file(&file)? == *hash,
                    "sidecar changed during installation"
                );
                fs::remove_file(file)?;
                #[cfg(test)]
                crate::acceptance::interrupt(name);
            }
            let live = database_inventory(paths)?;
            anyhow::ensure!(
                live.len() == 1
                    && live.get(MAIN) == files.get(MAIN)
                    && checksum_file(staged)? == journal.replacement,
                "database changed during installation"
            );
            atomic_replace(staged, &paths.database)?;
            #[cfg(test)]
            crate::acceptance::interrupt("installed");
            Ok(())
        })();
        self.reconcile_switch(paths)
            .context("database recovery pending. Restart Orca before using storage")?;
        result
    }

    pub(super) fn reconcile_switch(&self, paths: &StoragePaths) -> Result<()> {
        let switch: Switch = serde_json::from_slice(&fs::read(self.journal())?)?;
        anyhow::ensure!(
            switch.version == 1
                && switch.root == paths.data_root.canonicalize()?
                && switch
                    .archive_name
                    .strip_prefix("raw-")
                    .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())),
            "invalid switch journal or changed storage root"
        );
        let archive = paths.backups.join(&switch.archive_name);
        let original = verify_database_archive(&archive)?.files;
        anyhow::ensure!(
            original == switch.original && original.contains_key(MAIN),
            "recovery archive changed"
        );
        let live = database_inventory(paths)?;
        let main = live.get(MAIN).context("database missing during switch")?;
        if *main == switch.replacement {
            anyhow::ensure!(
                live.len() == 1,
                "unexpected sidecar after database installation"
            );
        } else {
            anyhow::ensure!(
                live.iter()
                    .all(|(name, hash)| original.get(name) == Some(hash)),
                "database files changed during recovery"
            );
            for (name, hash) in &original {
                if live.contains_key(name) {
                    continue;
                }
                let temp = paths
                    .database
                    .with_file_name(format!("rollback-{}.tmp", uuid::Uuid::new_v4().simple()));
                let restored = copy_verified(&archive.join(name), &temp, hash)
                    .and_then(|_| atomic_install_new(&temp, &paths.database.with_file_name(name)));
                let _ = fs::remove_file(temp);
                restored?;
                #[cfg(test)]
                crate::acceptance::interrupt("rollback");
            }
            anyhow::ensure!(
                database_inventory(paths)? == original,
                "could not restore original database files"
            );
        }
        // A crash before the commit point can leave the verified staging file.
        let staged_id = switch
            .staged_name
            .strip_prefix("restore-")
            .and_then(|name| name.strip_suffix(".db"));
        anyhow::ensure!(
            staged_id.is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())),
            "invalid staged database name"
        );
        let staged = paths.database.with_file_name(switch.staged_name);
        if staged.try_exists()?
            && fs::symlink_metadata(&staged)?.is_file()
            && checksum_file(&staged)? == switch.replacement
        {
            fs::remove_file(staged)?;
        }
        fs::remove_file(self.journal())?;
        Ok(())
    }
}
