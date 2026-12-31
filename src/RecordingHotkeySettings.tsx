import { useEffect, useState } from "react";
import {
  getRecordingHotkeys,
  setRecordingHotkeys,
  type RecordingHotkeyFailures,
  type RecordingHotkeys,
} from "./api/recorder";

const actions = ["Start recording", "Stop recording", "Pause or resume", "Add marker"];
const keys = Array.from({ length: 11 }, (_, index) => index + 1);
const noFailures: RecordingHotkeyFailures = [null, null, null, null];

export default function RecordingHotkeySettings() {
  const [bindings, setBindings] = useState<RecordingHotkeys | null>(null);
  const [failures, setFailures] = useState<RecordingHotkeyFailures>(noFailures);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let active = true;
    getRecordingHotkeys()
      .then((saved) => { if (active) setBindings(saved); })
      .catch((cause) => { if (active) setError(String(cause)); });
    return () => { active = false; };
  }, []);

  async function save() {
    if (!bindings || saving) return;
    setSaving(true);
    setError("");
    setNotice("");
    try {
      const result = await setRecordingHotkeys(bindings);
      setFailures(result);
      const unavailable = result.filter((message) => message !== null).length;
      setNotice(unavailable === 0
        ? "Recording shortcuts saved."
        : `Recording shortcuts saved. ${unavailable} ${unavailable === 1 ? "shortcut is" : "shortcuts are"} unavailable.`);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setSaving(false);
    }
  }

  return <section className="orca-card" aria-label="Recording shortcuts">
    <h2 className="orca-card-title">Recording shortcuts</h2>
    {bindings && <form onSubmit={(event) => { event.preventDefault(); void save(); }}>
      {actions.map((action, index) => <div key={action}>
        <label>{action} <select className="orca-select" value={bindings[index]} disabled={saving}
          onChange={(event) => {
            const next: RecordingHotkeys = [...bindings];
            next[index] = Number(event.target.value);
            setBindings(next);
            setFailures(noFailures);
            setNotice("");
          }}>
          <option value={0}>Off</option>
          {keys.map((key) => <option key={key} value={key}>Ctrl+Alt+F{key}</option>)}
        </select></label>
        {failures[index] && <p role="alert">{failures[index]}</p>}
      </div>)}
      <button type="submit" className="orca-btn orca-btn-sm" disabled={saving}>Save shortcuts</button>
    </form>}
    {notice && <p role="status">{notice}</p>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
