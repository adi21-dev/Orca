import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function TrashRetention({ disabled }: { disabled: boolean }) {
  const [enabled, setEnabled] = useState(false);
  const [days, setDays] = useState("30");
  const [saved, setSaved] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    let active = true;
    void invoke<number>("get_trash_retention").then((value) => {
      if (active) { setSaved(value); setEnabled(value > 0); if (value > 0) setDays(String(value)); }
    }).catch((error) => { if (active) setMessage(String(error)); });
    return () => { active = false; };
  }, []);
  const next = enabled ? Number(days) : 0;
  return <form onSubmit={(e) => {
    e.preventDefault();
    if (next > 0 && !window.confirm("Enable permanent deletion for meetings that have spent " + next + " days in Trash? This includes meetings already in Trash.")) return;
    setBusy(true); setMessage("");
    void invoke("set_trash_retention", {days: next})
      .then(() => { setSaved(next); setMessage("Trash retention saved."); })
      .catch((err) => setMessage(String(err))).finally(() => setBusy(false));
  }}>
    <label><input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)}
      disabled={disabled || busy || saved === null} /> Automatically delete expired Trash</label>
    <p className="orca-meta">Default is 30 days. Items are counted from when they entered Trash, and automatic deletion never runs sooner than 30 days.</p>
    {enabled && <label>Days to keep in Trash <input type="number" min="30" max="3650" step="1" value={days}
      disabled={disabled || busy} onChange={(e) => setDays(e.target.value)} /></label>}
    <button type="submit" disabled={disabled || busy || saved === null || saved === next ||
      (enabled && (!Number.isInteger(next) || next < 30 || next > 3650))}>Save Trash retention</button>
    {message && <p role="status">{message}</p>}
  </form>;
}
