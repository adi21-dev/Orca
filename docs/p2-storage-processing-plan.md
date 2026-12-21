# P2 storage and background processing plan

P2 is the next implementation phase after P1 capture hardening. It covers the storage foundations in roadmap M1, the durable queue in M3, and the storage repair tools in M9. Roadmap M2 is tracked in the [P1 capture plan](./p1-capture-plan.md). P1 hardware acceptance can run alongside P2 development.

Orca already has SQLite schema migrations and backups, storage location settings, resumable folder migration, and a persistent retranscription queue with checkpointing, cancellation, and retry. P2 builds on those paths. The main gaps are reconstructing a library from its files, making publication and recovery safe across crashes, and giving users control over the whole queue. See [the V2 roadmap](./todo.md) and the [P0 verification audit](./p0-verification-audit.md).

Current progress: pre-migration backups are checked before upgrade, newer database versions are rejected, paused jobs retain their checkpoints, and Storage Settings provides a database integrity check and a library-wide processing queue. Retries discard checkpoints when their input identity changes. Interrupted migrations revalidate copied files before switching, verify the destination database, and do not switch away from an unavailable source root. Storage leases coordinate capture and processing with migration across processes. The remaining work and completion gates below are still open.

Meeting changes are now tracked in a transactional publication outbox and written as checksummed records. Storage Settings can build a separate recovery candidate and report missing or mismatched audio. It copies queue checkpoints and application settings when the original database passes integrity checks, and can activate a warning-free reviewed copy after preserving a verified backup. If the original database is absent or confirmed corrupt and has no sidecars, activation warns that queue and settings cannot be recovered; a corrupt original is copied and checksum-verified before replacement. An unreadable original with unverified sidecars is left untouched. The idle-and-plugged-in start policy and root usage reporting are available. Migration coverage and acceptance testing remain open.

Recovery reports unreadable records and shared-metadata conflicts without switching databases. The queue also reports automatic work awaiting an installed model, and most interactive database access now takes the storage lease. Activation checks for changes after review and preserves a verified original backup. A process-kill test verifies that interrupting a partial SQLite backup leaves the original test database intact; broader crash-injection and end-to-end Windows smoke tests remain open.

Automated migration coverage also simulates an interruption after the settings switch but before the manifest is updated, and verifies that restart reconciles the manifest while preserving both copies.

If published meeting records exist but the database is missing, database opening now fails instead of creating an empty library or silently importing an older legacy database. The recovery builder can create and activate a separate candidate after displaying the missing operational-state warning; existing legacy files are preserved.

Storage Settings can create a verified, non-destructive archive of the database and its SQLite sidecars. Automatic recovery activation with unverified sidecars remains blocked; archiving does not yet provide a crash-resumable switch for that case.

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
