import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function SpeakerProfile({ meetingId, version, source, name, initial, onSaved }: {
  meetingId: string; version: number; source: string; name: string;
  initial?: [string, string, string, string]; onSaved: () => void;
}) {
  const [color, setColor] = useState(initial?.[2] ?? "#64748b");
  const [notes, setNotes] = useState(initial?.[3] ?? "");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  return <details className="orca-organize">
    <summary>Color and notes for {name}</summary>
    <form onSubmit={(event) => {
      event.preventDefault();
      setBusy(true); setMessage("");
      void invoke("save_speaker_profile", {meetingId, versionId: version, profile: [source, name, color, notes]})
        .then(() => { setMessage("Saved."); onSaved(); })
        .catch((e) => setMessage(String(e))).finally(() => setBusy(false));
    }}>
      <label>Speaker color <input type="color" value={color} onChange={(e) => setColor(e.target.value)} disabled={busy} /></label>
      <label>Speaker notes <textarea className="orca-input" maxLength={4000} rows={3}
        value={notes} onChange={(e) => setNotes(e.target.value)} disabled={busy} /></label>
      <button type="submit" disabled={busy}>Save speaker profile</button>
      {message && <span role="status">{message}</span>}
    </form>
  </details>;
}
