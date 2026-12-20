import { useEffect, useState } from "react";
import { getDiskGuard, setDiskGuard } from "./api/recorder";

export default function DiskGuardSettings({ disabled }: { disabled: boolean }) {
  const [warning, setWarning] = useState("500");
  const [stop, setStop] = useState("100");
  const [loading, setLoading] = useState(true);
  const [loadFailed, setLoadFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  useEffect(() => {
    let active = true;
    getDiskGuard().then(([warn, limit]) => { if (active) { setWarning(String(warn)); setStop(String(limit)); setLoading(false); } })
      .catch(() => { if (active) { setError("Unable to load disk thresholds."); setLoadFailed(true); setLoading(false); } });
    return () => { active = false; };
  }, []);
  const warningValue = Number(warning), stopValue = Number(stop);
  const valid = Number.isSafeInteger(warningValue) && Number.isSafeInteger(stopValue) && stopValue >= 100 && warningValue > stopValue && warningValue <= 1000000;
  async function save() {
    if (!valid || loading || loadFailed || busy || disabled) return;
    setBusy(true); setError(null); setSaved(false);
    try { await setDiskGuard(warningValue, stopValue); setSaved(true); }
    catch { setError("Unable to save disk thresholds."); }
    finally { setBusy(false); }
  }
  return <section className="orca-card" aria-label="Disk space protection">
    <h2 className="orca-card-title">Disk space protection</h2>
    <p>Warn before free space reaches the stop threshold. The minimum stop threshold is 100 MiB.</p>
    <label>Warn below (MiB) <input className="orca-input" type="number" min={101} max={1000000} value={warning} onChange={(e) => { setWarning(e.target.value); setSaved(false); }} disabled={disabled || loading || loadFailed || busy} /></label>{" "}
    <label>Stop below (MiB) <input className="orca-input" type="number" min={100} max={999999} value={stop} onChange={(e) => { setStop(e.target.value); setSaved(false); }} disabled={disabled || loading || loadFailed || busy} /></label>{" "}
    <button type="button" className="orca-btn orca-btn-sm" onClick={() => void save()} disabled={disabled || loading || loadFailed || busy || !valid}>Save thresholds</button>
    {!valid && <p>Enter whole numbers; warning must be higher than stop.</p>}
    {saved && <p role="status">Disk thresholds saved.</p>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
