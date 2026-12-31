import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getDefaultDiarizationModel, listModels } from "../api/recorder";

export default function MeetingDiarization({ meetingId }: { meetingId: string }) {
  const [open, setOpen] = useState(false);
  const [automatic, setAutomatic] = useState<boolean | null>(null);
  const [expected, setExpected] = useState("");
  const [limit, setLimit] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (!open) return;
    let alive = true;
    void invoke<[boolean, number | null]>("get_meeting_diarization", {meetingId}).then(([enabled, count]) => {
      if (alive) { setAutomatic(enabled); setExpected(count?.toString() ?? ""); }
    }).catch((err) => { if (alive) setMessage(String(err)); });
    void Promise.all([getDefaultDiarizationModel(), listModels()]).then(([modelId, models]) => {
      if (alive) setLimit(models.find((model) => model.id === modelId)?.max_speakers ?? null);
    }).catch(() => { if (alive) setLimit(null); });
    return () => { alive = false; };
  }, [meetingId, open]);
  const maximum = limit ?? 32;
  const count = expected ? Number(expected) : null;
  return <details className="orca-organize" onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Meeting diarization settings</summary>
    {open && <form onSubmit={(e) => {
      e.preventDefault();
      if (automatic === null) return;
      setBusy(true); setMessage("");
      void invoke("set_meeting_diarization", { meetingId, automatic, expected: count })
        .then(() => setMessage("Settings saved. Use Identify speakers to run again."))
        .catch((err) => setMessage(String(err))).finally(() => setBusy(false));
    }}>
      <label><input type="checkbox" checked={automatic ?? false} disabled={automatic === null || busy}
        onChange={(e) => setAutomatic(e.target.checked)} /> Allow automatic speaker identification for this meeting</label>
      <label>Expected remote speakers <input type="number" min="1" max={maximum} step="1"
        value={expected} placeholder="Auto" disabled={automatic === null || busy}
        onChange={(e) => setExpected(e.target.value)} /></label>
      <p>{limit ? "The default model supports up to " + limit + " speakers. " : ""}Leave blank to detect the count automatically. This setting affects future runs.</p>
      <button type="submit" disabled={automatic === null || busy || (count !== null && (!Number.isInteger(count) || count < 1 || count > maximum))}>Save diarization settings</button>
      {message && <p role="status">{message}</p>}
    </form>}
  </details>;
}
