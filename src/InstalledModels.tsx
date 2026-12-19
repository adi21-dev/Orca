import { useEffect, useState } from "react";
import { listModels, type ModelInfoDto } from "./api/recorder";

export default function InstalledModels() {
  const [models, setModels] = useState<ModelInfoDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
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

  return <section className="orca-card orca-installed-models" aria-label="Installed models">
    <h2 className="orca-card-title">Installed models</h2>
    <p>Models in the configured model folder are detected when refreshed.</p>
    <button type="button" className="orca-btn orca-btn-sm" onClick={() => { setError(null); setModels(null); setRevision((value) => value + 1); }}>Refresh models</button>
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
