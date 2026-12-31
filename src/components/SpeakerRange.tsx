import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { TranscriptSegmentDto } from "../api/recorder";
import { useAppContext, useMeetingsState, useTranscriptState } from "../state/AppStoresContext";

export default function SpeakerRange({ segment, sourceSpeakers }: {
  segment: TranscriptSegmentDto; sourceSpeakers: string[];
}) {
  const { stores, actions } = useAppContext();
  const meetingId = useMeetingsState((s) => s.selectedMeetingId);
  const version = useTranscriptState((s) => s.transcriptDetail?.selected_version?.id);
  const [start, setStart] = useState(String(segment.start_ms / 1000));
  const [end, setEnd] = useState(String(segment.end_ms / 1000));
  const [speaker, setSpeaker] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const startMs = Math.round(Number(start) * 1000);
  const endMs = Math.round(Number(end) * 1000);
  return <details className="orca-organize">
    <summary>Assign a time range</summary>
    <p>Applies to every {segment.source} segment touching the range. Split a boundary segment first for exact edges.</p>
    <form onSubmit={(e) => {
      e.preventDefault();
      if (!meetingId || version == null || !start || !end || endMs <= startMs || !speaker.trim()) return;
      setBusy(true); setMessage("");
      void invoke<number>("reassign_speaker_range", { meetingId, versionId: version, range: [segment.source, startMs, endMs, speaker] })
        .then(async (count) => {
          if (stores.meetings.getState().selectedMeetingId === meetingId && stores.transcript.getState().transcriptDetail?.selected_version?.id === version) {
            await actions.loadTranscript(meetingId, version);
          }
          actions.refreshMeetings();
          setMessage(count + " segment(s) reassigned.");
        }).catch((err) => setMessage(String(err))).finally(() => setBusy(false));
    }}>
      <label>Start (seconds) <input type="number" min="0" step="0.001" value={start} onChange={(e) => setStart(e.target.value)} required /></label>
      <label>End (seconds) <input type="number" min="0" step="0.001" value={end} onChange={(e) => setEnd(e.target.value)} required /></label>
      <label>Assign to <input className="orca-input" list={"range-speakers-" + segment.id}
        maxLength={100} value={speaker} onChange={(e) => setSpeaker(e.target.value)} required /></label>
      <datalist id={"range-speakers-" + segment.id}>{sourceSpeakers.map((name) => <option key={name}>{name}</option>)}</datalist>
      <button type="submit" disabled={busy || !start || !end || endMs <= startMs || !speaker.trim()}>Reassign range</button>
      {message && <span role="status">{message}</span>}
    </form>
  </details>;
}
