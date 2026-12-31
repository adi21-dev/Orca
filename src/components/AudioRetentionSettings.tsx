import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function AudioRetentionSettings({ disabled }: { disabled: boolean }) {
  const [enabled, setEnabled] = useState(false);
  const [days, setDays] = useState("30");
  const [saved, setSaved] = useState<number | null>(null);
  const [expiredCount, setExpiredCount] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  const next = enabled ? Number(days) : 0;
  const validDays = Number.isInteger(next) && next >= 1 && next <= 3650;

  useEffect(() => {
    if (!validDays) return;
    let active = true;
    void invoke<number>("preview_audio_retention", { days: next })
      .then((count) => { if (active) setExpiredCount(count); })
      .catch(() => { if (active) setExpiredCount(null); });
    return () => { active = false; };
  }, [next, validDays]);

  useEffect(() => {
    let active = true;
    void invoke<number>("get_audio_retention_days").then((value) => {
      if (!active) return;
      setSaved(value);
      setEnabled(value > 0);
      if (value > 0) setDays(String(value));
    }).catch((error) => { if (active) setMessage(String(error)); });
    return () => { active = false; };
  }, []);

  const save = async () => {
    setBusy(true); setMessage("");
    try {
      if (next > 0) {
        const count = await invoke<number>("preview_audio_retention", { days: next });
        if (!window.confirm(
          `Permanently delete the audio of completed meetings older than ${next} days? `
          + `${count} meeting${count === 1 ? "" : "s"} will lose audio now. Transcripts are kept.`,
        )) return;
      }
      await invoke("set_audio_retention_days", { days: next });
      setSaved(next);
      setMessage("Audio cleanup saved.");
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  };

  return <form onSubmit={(e) => { e.preventDefault(); void save(); }}>
    <label><input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)}
      disabled={disabled || busy || saved === null} /> Delete old meeting audio automatically</label>
    <p className="orca-meta">Off by default. Only audio of completed meetings is removed; transcripts are never deleted, and meetings with queued or running jobs are skipped.</p>
    {enabled && <label>Days to keep audio <input type="number" min="1" max="3650" step="1" value={days}
      disabled={disabled || busy} onChange={(e) => setDays(e.target.value)} /></label>}
    {enabled && validDays && expiredCount !== null && <p className="orca-meta">{expiredCount} meeting{expiredCount === 1 ? "" : "s"} would lose audio now with this setting.</p>}
    <button type="submit" disabled={disabled || busy || saved === null || saved === next || (enabled && !validDays)}>Save audio cleanup</button>
    {message && <p role="status">{message}</p>}
  </form>;
}
