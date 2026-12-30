import { memo } from "react";
import type { TranscriptEvent, TranscriptSegmentDto } from "../api/recorder";
import { useAppContext, useTranscriptState } from "../state/AppStoresContext";
import { formatTime } from "../transcriptExport";
import { speakerInitials } from "../speakerInitials";
import SpeakerControls from "./SpeakerControls";

interface TranscriptSegmentProps {
  active: boolean;
  transcript: TranscriptEvent;
  segment: TranscriptSegmentDto | undefined;
  sourceSpeakers: string[];
  isFirst: boolean;
  canSeek: boolean;
  onSeek: (source: "microphone" | "system", timeMs: number) => void;
}

function TranscriptSegmentRow({
  active,
  transcript,
  segment,
  sourceSpeakers,
  isFirst,
  canSeek,
  onSeek,
}: TranscriptSegmentProps) {
  const { stores, actions } = useAppContext();
  const isEditing = useTranscriptState((s) => s.editingSegment !== null && s.editingSegment === segment?.id);
  const segmentDraft = useTranscriptState((s) => (isEditing ? s.segmentDraft : ""));
  const segmentSaving = useTranscriptState((s) => s.segmentSaving);

  const isMic = transcript.source === "microphone";
  const seekSource = transcript.source === "microphone" || transcript.source === "system" ? transcript.source : null;

  return (
    <article
      aria-current={active ? "time" : undefined}
      id={segment ? `transcript-segment-${segment.id}` : undefined}
      className={`orca-segment ${isMic ? "is-mic" : "is-sys"}`}
    >
      <div className="orca-avatar" aria-hidden="true">
        {speakerInitials(transcript.speaker)}
      </div>
      <div className="orca-segment-content">
        <div className="orca-segment-meta">
          <span>
            {canSeek && seekSource ? (
              <button type="button" className="orca-segment-seek" onClick={() => onSeek(seekSource, transcript.time_ms)} aria-label={`Seek to ${formatTime(transcript.time_ms)} in ${transcript.source} audio`}>[{formatTime(transcript.time_ms)}]</button>
            ) : `[${formatTime(transcript.time_ms)}]`} {transcript.speaker} ({isMic ? "Microphone" : "System Audio"})
          </span>
        </div>
        {segment && isEditing ? (
          <form onSubmit={(event) => { event.preventDefault(); void actions.saveSegment(segment.id, segmentDraft); }}>
            <label htmlFor={`edit-segment-${segment.id}`}>Edit transcript segment</label>
            <textarea id={`edit-segment-${segment.id}`} className="orca-input" value={segmentDraft} onChange={(event) => stores.transcript.setState({ segmentDraft: event.target.value })} disabled={segmentSaving} />
            <button type="submit" disabled={segmentSaving || !segmentDraft.trim()}>Save</button>
            <button type="button" disabled={segmentSaving} onClick={() => stores.transcript.setState({ editingSegment: null })}>Cancel</button>
          </form>
        ) : <p className="orca-segment-text">{transcript.text}</p>}
        {segment && (
          <SpeakerControls segment={segment} sourceSpeakers={sourceSpeakers} isFirst={isFirst} />
        )}
        {segment && !isEditing && <div>
          <button type="button" className="orca-btn orca-btn-sm" disabled={segmentSaving} onClick={() => stores.transcript.setState({ editingSegment: segment.id, segmentDraft: segment.text })}>Edit</button>
          {segment.is_edited && <button type="button" className="orca-btn orca-btn-sm" disabled={segmentSaving} onClick={() => void actions.saveSegment(segment.id, null)}>Restore original</button>}
        </div>}
      </div>
    </article>
  );
}

const TranscriptSegment = memo(TranscriptSegmentRow);
export default TranscriptSegment;
