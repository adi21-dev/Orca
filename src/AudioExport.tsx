import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function AudioExport({ meetingId }: { meetingId: string }) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  async function save(mixed: boolean, flac: boolean) {
    setBusy(true);
    setMessage("");
    try {
      const path = await invoke<string | null>("export_meeting_audio", { meetingId, mixed, flac });
      if (path) setMessage("Audio exported to " + path);
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  }

  return <details className="orca-organize">
    <summary>Export recording audio</summary>
    <p>Export native audio parts when available, with saved audio for sources that lack verified originals.</p>
    <button className="orca-btn orca-btn-sm" type="button" disabled={busy}
      onClick={() => void save(false, false)}>Export audio sources</button>
    <button className="orca-btn orca-btn-sm" type="button" disabled={busy}
      onClick={() => void save(false, true)}>Export audio sources as FLAC</button>
    <button className="orca-btn orca-btn-sm" type="button" disabled={busy}
      onClick={() => void save(true, false)}>Export mixed WAV</button>
    <button className="orca-btn orca-btn-sm" type="button" disabled={busy}
      onClick={() => void save(true, true)}>Export mixed FLAC</button>
    {busy && <p role="status">Exporting audio…</p>}
    {message && <p role="status">{message}</p>}
  </details>;
}
