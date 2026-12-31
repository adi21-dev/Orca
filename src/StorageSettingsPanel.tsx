import { invoke } from "@tauri-apps/api/core";
import MeetingStorageCleanup from "./MeetingStorageCleanup";
import { useEffect, useState } from "react";
import {
  checkStorageLocation,
  checkDatabaseIntegrity,
  rebuildMeetingRecords,
  activateRecovery,
  archiveDatabaseFiles,
  repairRecordings,
  getStorageUsage,
  confirmStorageMoveCleanup,
  getStorageMigrationState,
  getStorageSettings,
  migrateStorage,
  saveStorageSettings,
  subscribeToStorageMigrationProgress,
} from "./api/recorder";
import type {
  StorageMigrationMode,
  StorageMigrationProgressDto,
  StorageMigrationStateDto,
  StorageSettingsDto,
} from "./api/bindings";

type Props = {
  disabled: boolean;
};

export default function StorageSettingsPanel({ disabled }: Props) {
  const [settings, setSettings] = useState<StorageSettingsDto | null>(null);
  const [recordingsRoot, setRecordingsRoot] = useState("");
  const [modelsRoot, setModelsRoot] = useState("");
  const [destination, setDestination] = useState("");
  const [migration, setMigration] = useState<StorageMigrationStateDto | null>(null);
  const [progress, setProgress] = useState<StorageMigrationProgressDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [isBusy, setIsBusy] = useState(false);
  const [rebuildReport, setRebuildReport] = useState<Awaited<ReturnType<typeof rebuildMeetingRecords>> | null>(null);
  const [fileIssues, setFileIssues] = useState<[string, string, string, string][] | null>(null);
  const [fileScanBusy, setFileScanBusy] = useState(false);
  const [fileScanError, setFileScanError] = useState("");
  const [usage, setUsage] = useState<Awaited<ReturnType<typeof getStorageUsage>> | null>(null);

  useEffect(() => {
    let isUnmounted = false;
    let unlisten: (() => void) | undefined;

    Promise.all([getStorageSettings(), getStorageMigrationState()])
      .then(([loadedSettings, loadedMigration]) => {
        if (isUnmounted) return;
        setSettings(loadedSettings);
        setRecordingsRoot(loadedSettings.recordings_root ?? "");
        setModelsRoot(loadedSettings.models_root ?? "");
        setMigration(loadedMigration);
      })
      .catch((cause: unknown) => {
        if (!isUnmounted) setError(`Unable to load storage settings: ${String(cause)}`);
      });

    subscribeToStorageMigrationProgress(setProgress)
      .then((stopListening) => {
        if (isUnmounted) stopListening();
        else unlisten = stopListening;
      })
      .catch((cause: unknown) => {
        if (!isUnmounted) setError(`Unable to listen for migration progress: ${String(cause)}`);
      });

    return () => {
      isUnmounted = true;
      unlisten?.();
    };
  }, []);

  const handleSave = async () => {
    if (!settings || isBusy) return;
    setIsBusy(true);
    setError(null);
    setMessage(null);
    try {
      const locations = [settings.data_root, recordingsRoot.trim(), modelsRoot.trim()].filter(Boolean);
      const validations = await Promise.all(locations.map(checkStorageLocation));
      const locationWarnings = validations.flatMap((validation) =>
        validation.warnings.map((warning) => `${validation.path}: ${warning}`),
      );
      setWarnings(locationWarnings);
      if (
        locationWarnings.length > 0 &&
        !window.confirm(
          `These storage locations have risks:\n\n${locationWarnings.join("\n")}\n\nSave anyway?`,
        )
      ) {
        return;
      }
      const saved = await saveStorageSettings({
        data_root: settings.data_root,
        recordings_root: recordingsRoot.trim() || null,
        models_root: modelsRoot.trim() || null,
      });
      setSettings(saved);
      setMessage("Storage locations saved.");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setIsBusy(false);
    }
  };

  const handleIntegrityCheck = async () => {
    if (isBusy) return;
    setIsBusy(true);
    setError(null);
    setMessage(null);
    try {
      const healthy = await checkDatabaseIntegrity();
      if (healthy) setMessage("Database integrity check passed.");
      else setError("Database integrity check found a problem. Preserve your data folder and backup before recovery.");
    } catch (cause) { setError(`Unable to check the database: ${String(cause)}`); }
    finally { setIsBusy(false); }
  };

  const handleRepair = async () => {
    if (isBusy || disabled) return;
    setIsBusy(true);
    setError(null);
    setMessage(null);
    setRebuildReport(null);
    try {
      const count = await repairRecordings();
      setMessage(count === 0
        ? "No interrupted WAV files were recovered."
        : `Recovered ${count} WAV file${count === 1 ? "" : "s"}. Original files were kept.`);
    } catch (cause) {
      setError(`Unable to repair recordings. ${String(cause)}`);
    } finally {
      setIsBusy(false);
    }
  };

  const handleRebuild = async () => {
    setIsBusy(true); setError(null); setRebuildReport(null);
    try { setRebuildReport(await rebuildMeetingRecords()); }
    catch (cause) { setError(`Unable to rebuild meeting records: ${String(cause)}`); }
    finally { setIsBusy(false); }
  };

  const handleUsage = async () => {
    setIsBusy(true); setError(null);
    try { setUsage(await getStorageUsage()); }
    catch (cause) { setError(`Unable to measure storage: ${String(cause)}`); }
    finally { setIsBusy(false); }
  };

  const handleArchive = async () => {
    setIsBusy(true); setError(null); setMessage(null);
    try { setMessage(`Database files archived: ${await archiveDatabaseFiles()}`); }
    catch (cause) { setError(`Unable to archive database files: ${String(cause)}`); }
    finally { setIsBusy(false); }
  };

  const handleActivateRecovery = async () => {
    if (isBusy || !rebuildReport?.can_activate) return;
    const confirmation = rebuildReport.warnings.length > 0
      ? "Activate the reviewed recovery copy? The original database is missing or unreadable, so its queue, checkpoints, and settings cannot be recovered. Orca will archive the unreadable database and any SQLite sidecars. Unpublished changes may be missing. Recordings and legacy files will be kept."
      : "Activate the reviewed recovery copy? Orca will first create a verified backup of the current database.";
    if (!window.confirm(confirmation)) return;
    setIsBusy(true); setError(null); setMessage(null);
    try {
      const result = await activateRecovery();
      const lostOperationalState = rebuildReport.warnings.length > 0;
      setRebuildReport(null);
      setMessage(result.backup_path ? `Recovery copy activated. Original database backup: ${result.backup_path}${lostOperationalState ? ". Queue and settings could not be recovered." : ""}` : "Recovery copy activated. The original database was missing, so its queue and settings could not be recovered.");
    } catch (cause) {
      setRebuildReport(null);
      setError(`Unable to activate recovery. Build and review a new recovery copy before retrying: ${String(cause)}`);
    } finally { setIsBusy(false); }
  };

  const handleMigrate = async (
    mode: StorageMigrationMode,
    target: string = destination.trim(),
  ) => {
    if (!target || isBusy || disabled) return;
    setIsBusy(true);
    setError(null);
    setMessage(null);
    setWarnings([]);
    setProgress(null);
    try {
      const validation = await checkStorageLocation(target);
      const locationWarnings = validation.warnings.map(
        (warning) => `${validation.path}: ${warning}`,
      );
      setWarnings(locationWarnings);
      if (
        locationWarnings.length > 0 &&
        !window.confirm(
          `This location has storage risks:\n\n${locationWarnings.join("\n")}\n\nContinue?`,
        )
      ) {
        return;
      }
      const updatedSettings = await migrateStorage(target, mode);
      setSettings(updatedSettings);
      setDestination("");
      setMigration(await getStorageMigrationState());
      setMessage(
        mode === "start_fresh"
          ? "Switched to an empty data folder. The previous folder was left untouched."
          : mode === "move"
            ? "Data copied and verified; the new folder is active. The old folder remains until you confirm its removal."
            : "Data copied and verified; the new folder is active. The previous folder was left untouched.",
      );
    } catch (cause) {
      setError(String(cause));
      void getStorageMigrationState()
        .then(setMigration)
        .catch(() => undefined);
    } finally {
      setIsBusy(false);
    }
  };

  const handleCleanup = async () => {
    if (isBusy || disabled || !window.confirm("Permanently delete the verified old data folder?")) {
      return;
    }
    setIsBusy(true);
    setError(null);
    setMessage(null);
    try {
      await confirmStorageMoveCleanup();
      setMigration(null);
      setMessage("The old data folder was removed.");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setIsBusy(false);
    }
  };

  const progressPct =
    progress && progress.total_files > 0
      ? Math.min(100, Math.round((progress.completed_files / progress.total_files) * 100))
      : 0;

  return (
    <section aria-labelledby="storage-heading" className="orca-settings">
      <div>
        <h2 id="storage-heading" className="orca-settings-title">
          Storage locations
        </h2>
        <p className="orca-settings-subtitle">
          Choose where Orca stores compressed FLAC recordings, SQLite metadata, and local Whisper
          or diarization GGUF models.
        </p>
      </div>

      {settings ? (
        <>
          <div className="orca-settings-group">
            <label className="orca-settings-field">
              Active data folder
              <input
                className="orca-input"
                aria-label="Active data folder"
                readOnly
                value={settings.data_root}
              />
            </label>
            <label className="orca-settings-field">
              Recordings folder (blank uses the default under the data folder)
              <input
                className="orca-input"
                aria-label="Recordings folder"
                value={recordingsRoot}
                onChange={(event) => setRecordingsRoot(event.target.value)}
                disabled={disabled || isBusy}
                placeholder="Default: <data folder>/recordings"
              />
            </label>
            <label className="orca-settings-field">
              Models folder (blank uses the default under the data folder)
              <input
                className="orca-input"
                aria-label="Models folder"
                value={modelsRoot}
                onChange={(event) => setModelsRoot(event.target.value)}
                disabled={disabled || isBusy}
                placeholder="Default: <data folder>/models"
              />
            </label>
            <div className="orca-settings-row">
              <button
                type="button"
                className="orca-btn orca-btn-primary"
                onClick={handleSave}
                disabled={disabled || isBusy}
              >
                Save locations
              </button>
            </div>
          </div>

          <div className="orca-settings-group">
            <h3>Storage usage</h3>
            <MeetingStorageCleanup disabled={disabled || isBusy} />
            <button type="button" className="orca-btn" onClick={() => void handleUsage()} disabled={disabled || isBusy}>Measure storage</button>
            {usage && <><p>Data usage includes recordings and models when those folders are inside the data folder.</p><ul>{usage.map((item) => <li key={item.name}>{item.name} ({item.path}): {item.error ? `Unavailable: ${item.error}` : `${(Number(item.used_bytes) / 1073741824).toFixed(2)} GiB used, ${(Number(item.available_bytes) / 1073741824).toFixed(2)} GiB free`}</li>)}</ul></>}
          </div>

          <div className="orca-settings-group">
            <h3>Recording repair</h3>
            <p>Look for interrupted recordings and save recoverable WAV audio in separate files.</p>
            <button type="button" className="orca-btn" onClick={() => void handleRepair()} disabled={disabled || isBusy}>Repair recordings</button>
            <button type="button" className="orca-btn" disabled={disabled || isBusy || fileScanBusy} onClick={() => {
              setFileScanBusy(true); setFileScanError(""); setFileIssues(null);
              void invoke<[string,string,string,string][]>("check_recording_playback_files")
                .then(setFileIssues).catch((error) => setFileScanError(String(error)))
                .finally(() => setFileScanBusy(false));
            }}>Check playback files</button>
            {fileScanBusy && <p role="status">Checking playback files…</p>}
            {fileScanError && <p role="alert">{fileScanError}</p>}
            {fileIssues && (fileIssues.length ? <ul>{fileIssues.map(([id,title,source,problem]) =>
              <li key={JSON.stringify([id,source])}>{title} · {source} · {problem}</li>)}</ul>
              : <p role="status">All listed playback files are available.</p>)}
            <h3>Database integrity</h3>
            <button type="button" className="orca-btn" onClick={() => void handleIntegrityCheck()} disabled={disabled || isBusy}>Check database</button>
            <button type="button" className="orca-btn" onClick={() => void handleArchive()} disabled={disabled || isBusy}>Archive database files</button>
            <button type="button" className="orca-btn" onClick={() => void handleRebuild()} disabled={disabled || isBusy}>Build recovery copy</button>
            {rebuildReport && <div role="status">
              {rebuildReport.candidate_database ? <><p>Recovery copy contains {rebuildReport.meetings} meetings: {rebuildReport.candidate_database}</p>
              <p>The current database remains active. Review the recovery copy before using it.</p></> : <p>No recovery copy was created.</p>}
              {rebuildReport.warnings.length > 0 && <ul>{[...new Set(rebuildReport.warnings)].map((warning) => <li key={warning}>{warning}</li>)}</ul>}
              {rebuildReport.can_activate && <button type="button" className="orca-btn" disabled={disabled || isBusy} onClick={() => void handleActivateRecovery()}>Activate recovery copy</button>}
            </div>}
          </div>

          <div className="orca-settings-group">
            <h3>Move or copy data</h3>
            <label className="orca-settings-field">
              Destination folder
              <input
                className="orca-input"
                aria-label="Destination folder"
                value={destination}
                onChange={(event) => setDestination(event.target.value)}
                disabled={disabled || isBusy}
                placeholder="Enter an absolute directory path..."
              />
            </label>
            <div className="orca-settings-row">
              <button
                type="button"
                className="orca-btn"
                onClick={() => handleMigrate("move")}
                disabled={disabled || isBusy || !destination.trim()}
              >
                Move data
              </button>
              <button
                type="button"
                className="orca-btn"
                onClick={() => handleMigrate("copy")}
                disabled={disabled || isBusy || !destination.trim()}
              >
                Copy data
              </button>
              <button
                type="button"
                className="orca-btn"
                onClick={() => handleMigrate("start_fresh")}
                disabled={disabled || isBusy || !destination.trim()}
              >
                Start fresh
              </button>
            </div>

            {migration && !migration.switched && (
              <div className="orca-banner orca-banner-info" role="status">
                <span>
                  An earlier {migration.mode.replace("_", " ")} to {migration.destination_root} did not finish.
                  Resume it to copy the remaining files and verify them before switching.
                </span>
                <button
                  type="button"
                  className="orca-btn orca-btn-sm"
                  onClick={() => void handleMigrate(migration.mode, migration.destination_root)}
                  disabled={disabled || isBusy}
                >
                  Resume migration
                </button>
              </div>
            )}

            {progress && (
              <div>
                <p role="status" className="orca-hint" style={{ marginBottom: 6 }}>
                  {progress.phase}: {progress.completed_files} / {progress.total_files}
                  {progress.current_file ? ` — ${progress.current_file}` : ""}
                </p>
                <div className="orca-progress-track">
                  <div className="orca-progress-fill" style={{ width: `${progressPct}%` }} />
                </div>
              </div>
            )}

            {migration?.mode === "move" && migration.verified && migration.switched && (
              <div className="orca-settings-row">
                <button
                  type="button"
                  className="orca-btn orca-btn-danger-outline"
                  onClick={handleCleanup}
                  disabled={disabled || isBusy}
                >
                  Permanently remove verified old folder
                </button>
              </div>
            )}
          </div>
        </>
      ) : (
        <p className="orca-hint">Loading storage locations...</p>
      )}

      {message && (
        <p role="status" className="orca-banner orca-banner-info" style={{ margin: 0 }}>
          {message}
        </p>
      )}
      {warnings.length > 0 && (
        <ul
          aria-label="Storage location warnings"
          className="orca-banner orca-banner-warn"
          style={{ margin: 0, paddingLeft: 28, display: "block" }}
        >
          {warnings.map((warning) => (
            <li key={warning}>{warning}</li>
          ))}
        </ul>
      )}
      {error && (
        <p role="alert" className="orca-banner orca-banner-error" style={{ margin: 0 }}>
          {error}
        </p>
      )}
      {isBusy && (
        <p role="status" className="orca-hint">
          Storage operation in progress...
        </p>
      )}
    </section>
  );
}
