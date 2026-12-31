import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listMeetings, type MeetingSummaryDto } from "./api/recorder";

export default function MeetingStorageCleanup({ disabled }: { disabled: boolean }) {
  const [open, setOpen] = useState(false);
  const [meetings, setMeetings] = useState<MeetingSummaryDto[]>([]);
  const [id, setId] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (!open) return;
    let active = true;
    void listMeetings().then((rows) => { if (active) setMeetings(rows); })
      .catch((error) => { if (active) setMessage(String(error)); });
    return () => { active = false; };
  }, [open]);

  async function remove() {
    const meeting = meetings.find((row) => row.meeting_id === id);
    if (!meeting || disabled || busy ||
      !window.confirm("Permanently delete local audio for “" + meeting.title + "”? Its transcripts, notes, and markers will stay.")) return;
    setBusy(true); setMessage("");
    try {
      await invoke("delete_meeting_audio", { meetingId: id });
      setMessage("Audio removed. Transcript history and meeting details were kept.");
      setId("");
    } catch (err) { setMessage(String(err)); }
    finally { setBusy(false); }
  }

  return <details className="orca-organize" onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Meeting audio cleanup</summary>
    {open && <>
      <label>Meeting <select className="orca-input" value={id} onChange={(e) => setId(e.target.value)} disabled={busy}>
        <option value="">Choose a meeting</option>
        {meetings.map((meeting) => <option key={meeting.meeting_id} value={meeting.meeting_id}>{meeting.title}</option>)}
      </select></label>
      <button type="button" className="orca-btn orca-btn-sm" disabled={busy || disabled || !id}
        onClick={() => void remove()}>Delete audio only</button>
      {message && <p role="status">{message}</p>}
    </>}
  </details>;
}
