import { useEffect, useState } from "react";
import { getDefaultLiveModel, setDefaultLiveModel, importModel, listModels, deleteModel, getDefaultFinalModel, setDefaultFinalModel, getDefaultVadModel, setDefaultVadModel, getDefaultDiarizationModel, setDefaultDiarizationModel, type ModelInfoDto } from "./api/recorder";
import { downloadModel, listDownloadableModels, pauseModelDownload, subscribeToModelDownloads, type DownloadableModel } from "./api/recorder";

export default function InstalledModels() {
  const [live, setLive] = useState<string | null>(null);
  const [savingLive, setSavingLive] = useState(false);
  const [defaultModel, setDefaultModel] = useState<string | null>(null);
  const [defaultVad, setDefaultVad] = useState<string | null>(null);
  const [defaultDiarizer, setDefaultDiarizer] = useState<string | null>(null);
  const [models, setModels] = useState<ModelInfoDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [catalog, setCatalog] = useState<DownloadableModel[]>([]);
  const [download, setDownload] = useState<{ id: string; downloaded: number } | null>(null);

  useEffect(() => {
    let active = true;
    let unsubscribe: (() => void) | undefined;
    void listDownloadableModels().then((result) => {
      if (active) setCatalog(result);
    }).catch(() => {
      if (active) setError("Unable to load the model download catalog.");
    });
    void subscribeToModelDownloads((progress) => {
      if (active) setDownload(current => current?.id === progress.id ? progress : current);
    }).then((cleanup) => {
      if (active) unsubscribe = cleanup;
      else cleanup();
    }).catch(() => {
      if (active) setError("Unable to display model download progress.");
    });
    return () => { active = false; unsubscribe?.(); };
  }, []);

  useEffect(() => {
    let active = true;
    Promise.all([listModels(), getDefaultFinalModel(), getDefaultVadModel(), getDefaultDiarizationModel(), getDefaultLiveModel()]).then(([result, preferred, vad, diarizer, preview]) => {
      if (active) { setLive(preview); setModels(result); setDefaultModel(preferred); setDefaultVad(vad); setDefaultDiarizer(diarizer); setError(null); }
    }).catch((cause: unknown) => {
      if (active) { setModels(null); setError(`Unable to load models: ${String(cause)}`); }
    });
    return () => { active = false; };
  }, [revision]);

  async function handleImport() {
    if (importing) return;
    setImporting(true);
    setError(null);
    setMessage(null);
    try {
      const imported = await importModel();
      if (!imported) return;
      setMessage("Model imported.");
      setRevision((value) => value + 1);
    } catch (cause) { setError(`Unable to import model: ${String(cause)}`); }
    finally { setImporting(false); }
  }

  async function handleDelete(model: ModelInfoDto) {
    if (!window.confirm(`Delete ${model.name}? This removes the model file from the models folder.`)) return;
    setError(null);
    setMessage(null);
    try {
      await deleteModel(model.id);
      setMessage(`${model.name} was deleted.`);
      setRevision((value) => value + 1);
    } catch (cause) {
      setError(`Unable to delete ${model.name}. ${String(cause)}`);
    }
  }

  async function handleDownload(model: DownloadableModel) {
    if (download) return;
    setDownload({ id: model.id, downloaded: 0 });
    setError(null);
    setMessage(null);
    try {
      const installed = await downloadModel(model.id);
      setMessage(installed
        ? `${model.name} is verified and ready to use offline.`
        : `${model.name} download paused. Use Download or resume to continue.`);
      if (installed) setRevision(value => value + 1);
    } catch (cause) {
      setError(`Unable to download ${model.name}. ${String(cause)}`);
    } finally {
      setDownload(null);
    }
  }

  return <section className="orca-card orca-installed-models" id="installed-models" aria-label="Installed models">
    <h2 className="orca-card-title">Installed models</h2>
    <p>Models in the configured model folder are detected when refreshed.</p>
    <label>Live preview model
      <select aria-label="Live preview model" value={live ?? ""} disabled={!models || savingLive} onChange={(event) => {
        const selected = event.target.value || null;
        setSavingLive(true);
        void setDefaultLiveModel(selected).then(() => { setLive(selected); setError(null); })
          .catch((cause) => setError(`Unable to save live model: ${String(cause)}`))
          .finally(() => setSavingLive(false));
      }}>
        <option value="">Use final model</option>
        {live && models && !models.some((model) => model.id === live) && <option value={live}>Unavailable: {live}</option>}
        {models?.filter((model) => model.roles.includes("asr")).map((model) =>
          <option key={model.id} value={model.id}>{model.name} · {model.supports_streaming ? "Streaming" : "Batch"}</option>)}
      </select>
    </label>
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
    <label>Default speaker identification model
      <select value={defaultDiarizer ?? ""} onChange={(event) => {
        const selected = event.target.value || null;
        void setDefaultDiarizationModel(selected).then(() => { setDefaultDiarizer(selected); setError(null); })
          .catch((cause) => setError(`Unable to save speaker identification model: ${String(cause)}`));
      }}>
        <option value="">None</option>
        {defaultDiarizer && models && !models.some(model => model.id === defaultDiarizer) &&
          <option value={defaultDiarizer}>Unavailable: {defaultDiarizer}</option>}
        {models?.filter(model => model.roles.includes("diarize")).map(model =>
          <option key={model.id} value={model.id}>{model.name}</option>)}
      </select>
    </label>

    {catalog.length > 0 && <div>
      <h3>Available downloads</h3>
      <ul>
        {catalog.map(model => <li key={model.id}>
          <strong>{model.name}</strong> · {model.role === "vad" ? "Speech detection" : model.role === "diarization" ? "Speaker diarization" : "Transcription"} · {(model.size / (1024 * 1024)).toFixed(1)} MB · {model.license}
          <div>{model.description} Family: {model.family}. Languages: {model.languages.join(", ") || "Not applicable"}{model.max_speakers ? ` · Up to ${model.max_speakers} speakers` : ""}{model.streaming ? " · Streaming" : ""}.</div>
          <div>License: <a href={model.license_url} target="_blank" rel="noreferrer">{model.license}</a></div>
          {models?.some(installed => installed.file_name === model.file_name) ? <span> · Installed</span>
            : download?.id === model.id ? <>
              <progress aria-label={`Downloading ${model.name}`} value={download.downloaded} max={model.size} />
              <button type="button" className="orca-btn orca-btn-sm"
                onClick={() => void pauseModelDownload(model.id).catch(cause => setError(String(cause)))}>Pause download</button>
            </> : <button type="button" className="orca-btn orca-btn-sm" disabled={download !== null}
              onClick={() => void handleDownload(model)}>Download or resume</button>}
        </li>)}
      </ul>
    </div>}
    <button type="button" className="orca-btn orca-btn-sm" disabled={importing} onClick={() => void handleImport()}>{importing ? "Importing..." : "Import GGUF model"}</button>
    {message && <p role="status">{message}</p>}
    {error ? <p role="alert">{error}</p> : models === null ? <p role="status">Loading models...</p> : models.length === 0 ? <p>No models found.</p> : (
      <ul>
        {models.map((model) => <li key={model.id}>
          <strong>{model.name}</strong> <span>(Local)</span>
          <div>{model.file_name} · {(model.size_bytes / (1024 * 1024)).toFixed(1)} MB</div>
          <div>Detected role: {model.roles.join(", ") || "Unknown"}{model.max_speakers ? ` · Up to ${model.max_speakers} speakers` : ""}</div>
          <button type="button" className="orca-btn orca-btn-sm" onClick={() => void handleDelete(model)}>Delete {model.name}</button>
        </li>)}
      </ul>
    )}
  </section>;
}
