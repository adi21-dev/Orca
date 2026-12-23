import { useEffect, useState } from "react";
import { importModel, listModels, getDefaultFinalModel, setDefaultFinalModel, getDefaultVadModel, setDefaultVadModel, type ModelInfoDto } from "./api/recorder";

export default function InstalledModels() {
  const [defaultModel, setDefaultModel] = useState<string | null>(null);
  const [defaultVad, setDefaultVad] = useState<string | null>(null);
  const [models, setModels] = useState<ModelInfoDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [sourcePath, setSourcePath] = useState("");
  const [importing, setImporting] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    let active = true;
    Promise.all([listModels(), getDefaultFinalModel(), getDefaultVadModel()]).then(([result, preferred, vad]) => {
      if (active) { setModels(result); setDefaultModel(preferred); setDefaultVad(vad); setError(null); }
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
    <label>Default final transcription model
      <select aria-label="Default final transcription model" value={defaultModel ?? ""} onChange={(event) => {
        const selected = event.target.value || null;
        void setDefaultFinalModel(selected).then(() => { setDefaultModel(selected); setError(null); }).catch((cause) => setError(`Unable to save default model: ${String(cause)}`));
      }}>
        <option value="">First available speech model</option>
        {defaultModel && models && !models.some((model) => model.id === defaultModel) && <option value={defaultModel}>Unavailable: {defaultModel}</option>}
        {models?.filter((model) => model.roles.includes("asr")).map((model) => <option key={model.id} value={model.id}>{model.name}</option>)}
      </select>
    </label>
    <label>Default speech detection model
      <select value={defaultVad ?? ""} onChange={(event) => {
        const selected = event.target.value || null;
        void setDefaultVadModel(selected).then(() => { setDefaultVad(selected); setError(null); })
          .catch((cause) => setError(`Unable to save speech detection model: ${String(cause)}`));
      }}>
        <option value="">Basic silence detection</option>
        {defaultVad && models && !models.some(model => model.id === defaultVad) &&
          <option value={defaultVad}>Unavailable: {defaultVad}</option>}
        {models?.filter(model => model.roles.includes("vad")).map(model =>
          <option key={model.id} value={model.id}>{model.name}</option>)}
      </select>
    </label>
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
