import { useCallback, useEffect, useState } from "react";
import { downloadModel, listDownloadableModels, type DownloadableModel } from "../api/recorder";
import { useAppContext } from "../state/AppStoresContext";
import { IconClose } from "./Icons";

export const FIRST_RUN_DISMISSED_KEY = "orca.firstRunModelsDismissed";

export function readFirstRunDismissed(): boolean {
  try {
    return window.localStorage.getItem(FIRST_RUN_DISMISSED_KEY) === "true";
  } catch {
    return false;
  }
}

function persistFirstRunDismissed() {
  try {
    window.localStorage.setItem(FIRST_RUN_DISMISSED_KEY, "true");
  } catch {
    // Storage can be unavailable; the panel then simply reappears next launch.
  }
}

function formatSizeMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(0)} MB`;
}

export default function FirstRunModels() {
  const { actions } = useAppContext();
  const [dismissed, setDismissed] = useState(readFirstRunDismissed);
  const [open, setOpen] = useState(false);
  const [models, setModels] = useState<DownloadableModel[] | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [downloadError, setDownloadError] = useState<string | null>(null);

  const loadCatalog = useCallback(() => {
    listDownloadableModels()
      .then((catalog) => setModels(catalog.filter((model) => model.role === "asr")))
      .catch(() => setLoadError(true));
  }, []);

  useEffect(() => {
    if (dismissed || !open || models !== null || loadError) return;
    loadCatalog();
  }, [dismissed, open, models, loadError, loadCatalog]);

  if (dismissed) return null;

  const dismiss = () => {
    persistFirstRunDismissed();
    setDismissed(true);
  };

  const download = (model: DownloadableModel) => {
    setDownloadingId(model.id);
    setDownloadError(null);
    downloadModel(model.id)
      .then(() => actions.refreshModelAvailability())
      .catch((cause: unknown) => setDownloadError(`Could not download ${model.name}: ${String(cause)}`))
      .finally(() => setDownloadingId(null));
  };

  return (
    <section className="orca-card orca-model-setup" aria-label="Set up transcription models">
      <div className="orca-card-header">
        <p>Recording works without a model. Transcripts need a transcription model.</p>
        <div className="orca-card-controls">
          <button type="button" className="orca-btn orca-btn-sm" aria-expanded={open} onClick={() => setOpen(!open)}>Set up transcription</button>
          <button type="button" className="orca-btn orca-btn-sm orca-btn-icon" onClick={dismiss} aria-label="Dismiss model setup">
            <IconClose size={14} />
          </button>
        </div>
      </div>
      {open && <>
        {loadError && <p role="alert">Unable to load the model catalog. <button type="button" className="orca-btn orca-btn-sm" onClick={() => setLoadError(false)}>Retry model catalog</button></p>}
        {models === null && !loadError && <p>Loading models...</p>}
        {models?.length === 0 && <p>No recommended models are available.</p>}
        {models && models.length > 0 && (
          <ul>
            {models.map((model) => (
              <li key={model.id}>
                <strong>{model.name}</strong> · {formatSizeMb(model.size)} · Licence:{" "}
                <a href={model.license_url} target="_blank" rel="noreferrer">{model.license}</a>{" "}
                <button type="button" className="orca-btn orca-btn-sm" disabled={downloadingId !== null} onClick={() => download(model)}>
                  {downloadingId === model.id ? "Downloading..." : "Download"}
                </button>
              </li>
            ))}
          </ul>
        )}
        {downloadError && <p role="alert">{downloadError}</p>}
        <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.openModelSettings()}>Open model settings</button>
      </>}
    </section>
  );
}
