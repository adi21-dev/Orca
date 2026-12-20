import { useEffect, useState } from "react";
import { getAutomaticTranscription, setAutomaticTranscription, getIdlePluggedScheduling, setIdlePluggedScheduling } from "./api/recorder";

export default function TranscriptionSettings() {
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [idleOnly, setIdleOnly] = useState<boolean | null>(null);

  useEffect(() => {
    let active = true;
    getAutomaticTranscription().then((value) => { if (active) setEnabled(value); })
      .catch((cause) => { if (active) setError(String(cause)); });
    getIdlePluggedScheduling().then((value) => { if (active) setIdleOnly(value); })
      .catch((cause) => { if (active) setError(String(cause)); });
    return () => { active = false; };
  }, []);

  const update = async (value: boolean) => {
    setSaving(true);
    setError(null);
    try { await setAutomaticTranscription(value); setEnabled(value); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  };

  const updateIdle = async (value: boolean) => {
    setSaving(true); setError(null);
    try { await setIdlePluggedScheduling(value); setIdleOnly(value); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  };

  return <section className="orca-card" aria-label="Transcription scheduling">
    <h2>Transcription scheduling</h2>
    <label><input type="checkbox" checked={enabled === true} disabled={enabled === null || saving}
      onChange={(event) => void update(event.target.checked)} /> Automatically transcribe new recordings</label>
    <label><input type="checkbox" checked={idleOnly === true} disabled={idleOnly === null || saving}
      onChange={(event) => void updateIdle(event.target.checked)} /> Start queued jobs only when plugged in and idle for five minutes</label>
    <p>Uses the first available speech model once one is installed. Jobs wait until recording finishes and battery is above 20% or plugged in.</p>
    {error && <p role="alert">Unable to update transcription settings: {error}</p>}
  </section>;
}
