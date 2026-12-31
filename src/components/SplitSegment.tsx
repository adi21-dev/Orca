import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { TranscriptSegmentDto } from "../api/recorder";
import { useAppContext, useMeetingsState, useTranscriptState } from "../state/AppStoresContext";

export default function SplitSegment({ segment }: { segment: TranscriptSegmentDto }) {
  const { stores, actions } = useAppContext();
  const meetingId = useMeetingsState((s) => s.selectedMeetingId);
  const version = useTranscriptState((s) => s.transcriptDetail?.selected_version?.id);
  const saving = useTranscriptState((s) => s.segmentSaving);
  const [open, setOpen] = useState(false);
  const [time, setTime] = useState(String(Math.floor((segment.start_ms + segment.end_ms) / 2) / 1000));
  const [textOffset, setTextOffset] = useState(0);
  const [originalOffset, setOriginalOffset] = useState(0);
  const [error, setError] = useState("");
  const original = segment.original_text !== segment.text ? segment.original_text : null;
  const atMs = Math.round(Number(time) * 1000);
  const validCut = (text: string, offset: number) => Boolean(text.slice(0, offset).trim() && text.slice(offset).trim());
  if (segment.end_ms - segment.start_ms < 2) return null;

  function submit() {
    if (!meetingId || version == null || saving) return;
    stores.transcript.setState({ segmentSaving: true });
    setError("");
    void invoke("split_transcript_segment", {
      meetingId, versionId: version, segmentId: segment.id,
      split: {
        at_ms: atMs, expected_text: segment.text,
        text_offset: [...segment.text.slice(0, textOffset)].length,
        original_offset: original ? [...original.slice(0, originalOffset)].length : null,
      },
    }).then(async () => {
      const key = JSON.stringify([meetingId, version]);
      stores.transcript.setState(({ editHistory }) => {
        const next = { ...editHistory };
        delete next[key];
        return { editHistory: next };
      });
      if (stores.meetings.getState().selectedMeetingId === meetingId && stores.transcript.getState().transcriptDetail?.selected_version?.id === version) {
        await actions.loadTranscript(meetingId, version);
      }
      actions.refreshMeetings();
      setOpen(false);
    }).catch((e) => setError(String(e))).finally(() => stores.transcript.setState({ segmentSaving: false }));
  }

  return <details className="orca-organize" open={open} onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Split segment</summary>
    {open && <form onSubmit={(e) => { e.preventDefault(); submit(); }}>
      <p>Set the audio boundary and place the cursor where each wording should split. Splitting clears this version’s text undo history.</p>
      <label>Split at (seconds) <input type="number" step="0.001" min={(segment.start_ms + 1) / 1000}
        max={(segment.end_ms - 1) / 1000} value={time} onChange={(e) => setTime(e.target.value)} required /></label>
      <label>Transcript wording <textarea className="orca-input" readOnly rows={3} value={segment.text}
        onSelect={(e) => setTextOffset(e.currentTarget.selectionStart)} onClick={(e) => setTextOffset(e.currentTarget.selectionStart)} /></label>
      {original && <label>Original wording <textarea className="orca-input" readOnly rows={3} value={original}
        onSelect={(e) => setOriginalOffset(e.currentTarget.selectionStart)} onClick={(e) => setOriginalOffset(e.currentTarget.selectionStart)} /></label>}
      <button type="submit" disabled={saving || !time || atMs <= segment.start_ms || atMs >= segment.end_ms ||
        !validCut(segment.text, textOffset) || Boolean(original && !validCut(original, originalOffset))}>Split into two segments</button>
      {error && <span role="alert">{error}</span>}
    </form>}
  </details>;
}
