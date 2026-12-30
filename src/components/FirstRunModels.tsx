import { useEffect, useState } from "react";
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
  const [models, setModels] = useState<DownloadableModel[] | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [downloadError, setDownloadError] = useState<string | null>(null);

  useEffect(() => {
    if (dismissed) return;
    let active = true;
    listDownloadableModels()
      .then((catalog) => {
        if (active) setModels(catalog.filter((model) => model.role === "asr"));
      })
      .catch(() => {
        if (active) setLoadError(true);
      });
    return () => {
      active = false;
    };
  }, [dismissed]);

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
    <section className="orca-card" aria-label="Set up transcription models">
      <div className="orca-card-header">
        <h2>Set up a transcription model</h2>
        <button type="button" className="orca-btn orca-btn-sm orca-btn-icon" onClick={dismiss} aria-label="Dismiss model setup">
          <IconClose size={14} />
        </button>
      </div>
      <p>Recording works without a model, but transcripts need one. Choose a recommended model to download:</p>
      {loadError && <p role="alert">Unable to load the model catalog.</p>}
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
    </section>
  );
}
