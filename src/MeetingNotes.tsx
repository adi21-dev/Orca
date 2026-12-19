import { useEffect, useState } from "react";
import { getMeetingNotes, saveMeetingNotes } from "./api/recorder";

export default function MeetingNotes({ meetingId }: { meetingId: string }) {
  const [notes, setNotes] = useState("");
  const [saved, setSaved] = useState("");
  const [loading, setLoading] = useState(true);
  const [loadFailed, setLoadFailed] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    getMeetingNotes(meetingId).then((value) => {
      if (active) { setNotes(value); setSaved(value); setLoading(false); }
    }).catch((err) => { if (active) { setError(`Unable to load notes: ${String(err)}`); setLoadFailed(true); setLoading(false); } });
    return () => { active = false; };
  }, [meetingId]);

  async function save() {
    setSaving(true);
    setError(null);
    try { await saveMeetingNotes(meetingId, notes); setSaved(notes); }
    catch (err) { setError(`Unable to save notes: ${String(err)}`); }
    finally { setSaving(false); }
  }

  return <section className="orca-meeting-notes" aria-label="Meeting notes">
    <label className="orca-label" htmlFor="meeting-notes">Meeting notes</label>
    <textarea id="meeting-notes" className="orca-input" rows={4} value={notes}
      onChange={(event) => setNotes(event.target.value)} disabled={loading || saving || loadFailed} />
    <button className="orca-btn orca-btn-sm" type="button" onClick={() => void save()}
      disabled={loading || saving || loadFailed || notes === saved}>Save notes</button>
    {notes !== saved && <span> Unsaved changes</span>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
