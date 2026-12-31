import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getDefaultFinalModel, listModels, type ModelInfoDto } from "./api/recorder";

export default function BulkRetranscribe({ ids, disabled }: { ids: string[]; disabled: boolean }) {
  const [open, setOpen] = useState(false);
  const [models, setModels] = useState<ModelInfoDto[]>([]);
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (!open) return;
    let active = true;
    void Promise.all([listModels(), getDefaultFinalModel()]).then(([items, preferred]) => {
      if (!active) return;
      const speech = items.filter((item) => item.roles.includes("asr"));
      setModels(speech);
      setModel(speech.find((item) => item.id === preferred)?.id ?? speech[0]?.id ?? "");
      if (!speech.length) setMessage("Install a speech model first.");
    }).catch((err) => { if (active) setMessage(String(err)); });
    return () => { active = false; };
  }, [open]);

  return <details className="orca-organize" onToggle={(event) => setOpen(event.currentTarget.open)}>
    <summary>Re-transcribe selection ({ids.length})</summary>
    {open && <form onSubmit={(e) => {
      e.preventDefault();
      if (!ids.length || !model || disabled || busy) return;
      setBusy(true); setMessage("");
      void invoke<[number, number]>("start_library_retranscription", { ids, model })
        .then(([queued, skipped]) => setMessage(queued + " queued. " + skipped + " skipped because audio was unavailable or processing was already queued."))
        .catch((error) => setMessage(String(error))).finally(() => setBusy(false));
    }}>
      <label>Speech model <select className="orca-input" value={model} onChange={(e) => setModel(e.target.value)}>
        {models.map((choice) => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
      </select></label>
      <button type="submit" disabled={disabled || busy || !model || !ids.length}>Queue new transcripts</button>
      {message && <p role="status">{message}</p>}
    </form>}
  </details>;
}
