import { useEffect, useState } from "react";
import {
  checkStorageLocation,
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
      if (locationWarnings.length > 0
        && !window.confirm(`These storage locations have risks:\n\n${locationWarnings.join("\n")}\n\nSave anyway?`)) {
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

  const handleMigrate = async (mode: StorageMigrationMode) => {
    if (!destination.trim() || isBusy || disabled) return;
    setIsBusy(true);
    setError(null);
    setMessage(null);
    setWarnings([]);
    setProgress(null);
    try {
      const validation = await checkStorageLocation(destination.trim());
      const locationWarnings = validation.warnings.map((warning) => `${validation.path}: ${warning}`);
      setWarnings(locationWarnings);
      if (locationWarnings.length > 0
        && !window.confirm(`This location has storage risks:\n\n${locationWarnings.join("\n")}\n\nContinue?`)) {
        return;
      }
      const updatedSettings = await migrateStorage(destination.trim(), mode);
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

  return (
    <section aria-labelledby="storage-heading" style={{ marginBottom: "24px", padding: "16px", border: "1px solid #e2e8f0", borderRadius: "8px" }}>
      <h2 id="storage-heading" style={{ marginTop: 0 }}>Storage locations</h2>
      {settings ? (
        <>
          <label style={{ display: "block", marginBottom: "12px" }}>
            Active data folder
            <input aria-label="Active data folder" readOnly value={settings.data_root} style={{ display: "block", width: "100%", marginTop: "4px", padding: "8px", boxSizing: "border-box" }} />
          </label>
          <label style={{ display: "block", marginBottom: "12px" }}>
            Recordings folder (blank uses the default under the data folder)
            <input aria-label="Recordings folder" value={recordingsRoot} onChange={(event) => setRecordingsRoot(event.target.value)} disabled={disabled || isBusy} style={{ display: "block", width: "100%", marginTop: "4px", padding: "8px", boxSizing: "border-box" }} />
          </label>
          <label style={{ display: "block", marginBottom: "12px" }}>
            Models folder (blank uses the default under the data folder)
            <input aria-label="Models folder" value={modelsRoot} onChange={(event) => setModelsRoot(event.target.value)} disabled={disabled || isBusy} style={{ display: "block", width: "100%", marginTop: "4px", padding: "8px", boxSizing: "border-box" }} />
          </label>
          <button onClick={handleSave} disabled={disabled || isBusy}>Save locations</button>

          <h3>Move or copy data</h3>
          <label style={{ display: "block", marginBottom: "8px" }}>
            Destination folder
            <input aria-label="Destination folder" value={destination} onChange={(event) => setDestination(event.target.value)} disabled={disabled || isBusy} style={{ display: "block", width: "100%", marginTop: "4px", padding: "8px", boxSizing: "border-box" }} />
          </label>
          <div style={{ display: "flex", flexWrap: "wrap", gap: "8px" }}>
            <button onClick={() => handleMigrate("move")} disabled={disabled || isBusy || !destination.trim()}>Move data</button>
            <button onClick={() => handleMigrate("copy")} disabled={disabled || isBusy || !destination.trim()}>Copy data</button>
            <button onClick={() => handleMigrate("start_fresh")} disabled={disabled || isBusy || !destination.trim()}>Start fresh</button>
          </div>
          {progress && (
            <p role="status">
              {progress.phase}: {progress.completed_files} / {progress.total_files}
              {progress.current_file ? ` — ${progress.current_file}` : ""}
            </p>
          )}
          {migration?.mode === "move" && migration.verified && migration.switched && (
            <button onClick={handleCleanup} disabled={disabled || isBusy} style={{ marginTop: "12px" }}>
              Permanently remove verified old folder
            </button>
          )}
        </>
      ) : (
        <p>Loading storage locations...</p>
      )}
      {message && <p role="status">{message}</p>}
      {warnings.length > 0 && (
        <ul aria-label="Storage location warnings">
          {warnings.map((warning) => <li key={warning}>{warning}</li>)}
        </ul>
      )}
      {error && <p role="alert" style={{ color: "#9b2c2c" }}>{error}</p>}
      {isBusy && <p role="status">Storage operation in progress...</p>}
    </section>
  );
}
