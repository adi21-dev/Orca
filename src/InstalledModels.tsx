import { useEffect, useState } from "react";
import { importModel, listModels, type ModelInfoDto } from "./api/recorder";

export default function InstalledModels() {
  const [models, setModels] = useState<ModelInfoDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [sourcePath, setSourcePath] = useState("");
  const [importing, setImporting] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    let active = true;
    listModels().then((result) => {
      if (active) { setModels(result); setError(null); }
    }).catch((cause: unknown) => {
      if (active) { setModels(null); setError(`Unable to load models: ${String(cause)}`); }
    });
    return () => { active = false; };
  }, [revision]);

  async function handleImport() {
    if (!sourcePath.trim() || importing) return;
    setImporting(true);
    setError(null);
    setMessage(null);
    try {
      await importModel(sourcePath.trim());
      setSourcePath("");
      setMessage("Model imported.");
      setRevision((value) => value + 1);
    } catch (cause) { setError(`Unable to import model: ${String(cause)}`); }
    finally { setImporting(false); }
  }

  return <section className="orca-card orca-installed-models" aria-label="Installed models">
    <h2 className="orca-card-title">Installed models</h2>
    <p>Models in the configured model folder are detected when refreshed.</p>
    <button type="button" className="orca-btn orca-btn-sm" onClick={() => { setError(null); setModels(null); setRevision((value) => value + 1); }}>Refresh models</button>
    <form onSubmit={(event) => { event.preventDefault(); void handleImport(); }}>
      <label htmlFor="model-import-path">Path to a local GGUF model</label>
      <input id="model-import-path" className="orca-input" value={sourcePath} onChange={(event) => setSourcePath(event.target.value)} disabled={importing} />
      <button type="submit" className="orca-btn orca-btn-sm" disabled={importing || !sourcePath.trim()}>{importing ? "Importing..." : "Import model"}</button>
    </form>
    {message && <p role="status">{message}</p>}
    {error ? <p role="alert">{error}</p> : models === null ? <p role="status">Loading models...</p> : models.length === 0 ? <p>No models found.</p> : (
      <ul>
        {models.map((model) => <li key={model.id}>
          <strong>{model.name}</strong> <span>({model.is_bundled ? "Bundled" : "Local"})</span>
          <div>{model.file_name} · {(model.size_bytes / (1024 * 1024)).toFixed(1)} MB</div>
          <div>Detected role: {model.roles.join(", ") || "Unknown"}{model.max_speakers ? ` · Up to ${model.max_speakers} speakers` : ""}</div>
        </li>)}
      </ul>
    )}
  </section>;
}
