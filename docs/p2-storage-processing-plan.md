# P2 storage and background processing plan

P2 covers the storage foundations in M1, the durable queue in M3 and storage recovery in M9 of the [V2 roadmap](./todo.md). P1 hardware validation and the rest of the V2 roadmap are tracked separately.

**P2 complete.** Windows verification for `3ea4811` and `a567568` passed 132 Rust library tests, two integration tests, the separately invoked WebView2 smoke test and 51 frontend tests. Formatting, lint, type checking, the frontend build and the Tauri release build passed. Clippy completed with warnings. The release check produced the executable only. Installer testing and physical power-loss testing were outside this verification run.

## Storage and recovery contract

SQLite holds the live library, job requests and checkpoints, model registry and application settings. Schema 9 adds a transactional publication outbox and queues existing meetings for backfill. Each JSON file under `transcripts/meeting-records` contains a checksummed generation of one meeting, including transcript history and active selection. Publication replaces the previous file atomically. A pending generation can be published again after restart. Recordings remain in their configured roots. Native part names, sizes and digests live in the meeting's `native_inventory.json`. New records include its digest when available. Older records remain readable and use the inventory on disk when present.

In Storage Settings, **Repair recordings** looks for abandoned capture sessions and recovers interrupted WAV audio into separate files. **Build recovery copy** creates an independent database and reports missing audio, damaged records, conflicting metadata and unpublished changes. Check the warnings before activation. A healthy source supplies operational state and receives a verified SQLite backup. If the source is missing or confirmed corrupt, a rebuild can recover only published meeting data. Queue state, settings and unpublished edits may be lost. An orphaned WAL without its main database blocks creation of an empty library.

For a corrupt source, Orca preserves the database, WAL, shared memory and rollback journal when present in a new `backups/raw-*` folder. A versioned manifest lists the SHA-256 of each file. Orca checks a hot journal on a disposable copy and validates the original files again before switching.

The exclusive storage lease protects a switch. The configuration directory holds `database-switch.json` until reconciliation finishes. A restart before atomic replacement restores missing sidecars from the verified archive. A restart after replacement verifies the installed database digest and requires the old sidecars to be absent. A changed root, unexpected file or damaged archive blocks access. Preserve the journal and archive, reconnect the original drive if needed, and restart. The archive remains after a successful switch.

Move and Copy publish pending snapshots before copying. The migration manifest tracks the source checksums, its own temporary file and the checksums of records republished after path relocation. Move retains the source until explicit cleanup and checks both copies again. A changed file can prevent cleanup.

## Acceptance evidence

- Rust tests cover legacy schema upgrades, a schema 8 fixture with native parts and edited text, reopening a pre-upgrade backup, storage overrides, invalid paths, unavailable roots, free-space thresholds and migration restart on either side of the settings switch.
- Child processes exit at the switch journal, each sidecar removal, replacement, rollback, queue checkpoint and open publication transaction. Restart checks include matching the original bytes, restoring edited text, retaining checkpoint identity and preventing duplicate publication.
- The Windows WebView2 smoke test uses the production frontend, a temporary profile, real storage commands and a seeded queue without a live inference model. It pauses and resumes a job, copies the library, checks integrity, runs repair, rebuilds and activates the reviewed copy. The separate storage test appends unfinalized WAV samples and checks the recovered playback and untouched original.
- The queue and per-meeting history estimate time only after two advances, 15 seconds of observation and at least two percentage points of progress. Stalled estimates expire after 90 seconds.

Run `pnpm lint`, `pnpm typecheck`, `pnpm test --run` and `pnpm build` from the repository root. In `src-tauri`, run `cargo fmt --check`, `cargo clippy --offline --all-targets` and `cargo test --offline`. The Windows test runs separately with `cargo test --offline --lib --features tauri/custom-protocol windows_storage_webview -- --ignored --nocapture`. Rebuild the production executable from the repository root with `pnpm tauri build --no-bundle`.

## 1. Establish the storage contract and upgrade tests

- Inventory which data lives in SQLite versus meeting files. Define versioned meeting and transcript records with stable IDs and paths relative to their configured roots. Cover recording sources and native parts, capture events, transcript versions and edits, speaker assignments, titles, tags, projects, notes, and markers. Preserve existing fields during upgrades.
- Reuse the current migration and backup paths. Add upgrade fixtures for both the legacy database and a current P1 library with native recordings, derived playback, and edited transcripts. Validate backups before changing the schema and report incompatible schema versions clearly.
- Define typed Rust-to-frontend contracts for storage health, recovery results, queue status, and commands. Keep validation and storage operations in Rust.

Done when an upgraded library still opens its recordings, preserves edits and active-version selection, and can be restored from its pre-migration backup.

## 2. Make meeting records rebuildable

- Publish versioned meeting metadata and transcript snapshots through temporary files and atomic replacement. Record pending publications alongside database changes so updates can be replayed after a crash. Define how recovery selects a complete generation and reports incomplete or unreadable files.
- Backfill records for existing meetings with a resumable operation. Keep native WAV originals and their inventories intact. Preserve transcript history and selected versions, including user corrections and independent diarization data where available.
- Rebuild into a separate database from the meeting records. Validate paths, IDs, checksums, and database integrity. Produce a report for missing files, damaged records, and conflicts before offering to switch databases. Preserve the existing database and its backup until the rebuilt library has been verified.

Done when deleting a **test copy** of the database and rebuilding it restores the recordings, transcript versions, edits, speakers, and meeting metadata available on disk. In-flight jobs and app-wide settings remain operational database state and are preserved through database backup and restore.

## 3. Complete the durable queue and its controls

- Extend the existing scheduler to support distinct pause, resume, cancel, retry, and interrupted states. Use a single heavy worker initially. Store each job's input identity, checkpoint state, and last safe progress so a retry can reuse compatible work and discard stale checkpoints after input changes.
- Make job claims and result publication idempotent. Publish a completed attempt only once, and preserve prior transcript versions when jobs fail, pause, or are cancelled. Validate ownership during restart so another process cannot reclaim an active job.
- Support manual, automatic-after-stop, and idle/plugged-in policies. Give recording and its finalization priority. Make a job blocked by a missing model, unavailable audio, or its scheduling policy visible and actionable.
- Add a queue view and per-meeting status using the same typed job data. Show progress, queue position, and an ETA only when enough progress is known to estimate it. Expose pause, resume, cancel, and retry where the current state permits them.

Done when a stopped recording can queue work under the selected policy, a running job can survive a restart from a compatible checkpoint, and repeated retries produce only one result for each successful job.

## 4. Harden migration and add storage repair tools

- Extend existing Move, Copy, and Start fresh coverage to include P1 native parts, custom recording roots, transcript snapshots, and queued jobs. Verify the destination before switching the active root. Resume interrupted copies and keep the source available until verified Move cleanup is explicitly confirmed.
- Coordinate migration, rebuild, capture, and queue activity with the existing storage guards. Resume work only after it can resolve the active paths. Report an unavailable drive without switching the active root to an empty library.
- Add storage usage and free-space reporting for configured roots, plus integrity check, repair, and rebuild in Storage Settings. Show what recovery found and how much data can be restored. Keep cleanup scoped to verified redundant copies and recoverable temporary files.

Done when verified migration resumes after interruption and the migrated library still opens its audio and transcripts, including recordings on override paths. This covers V2-05.

## 5. Run acceptance and hand off to P3

- Test legacy upgrade, move interruption before and after the location switch, unavailable drives, insufficient space, invalid paths, and database rebuild from a fixture with recordings and edited transcripts.
- Test a worker crash mid-job, an app restart after a checkpoint, a crash during result publication, changed inputs, and cancel/retry. Verify that originals stay intact, earlier versions remain readable, and no job publishes twice.
- Run a Windows smoke test covering migration, repair, and queue controls. Record outcomes and any unresolved recovery cases in the phase notes.

P2 is complete when upgrades preserve existing data, a verified migration can resume without data loss, the library can be rebuilt from its published records, and interrupted jobs can resume without overwriting prior work. P3 starts from these interfaces and owns model distribution, engine selection, and final transcription quality.
