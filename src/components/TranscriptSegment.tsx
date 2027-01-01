import { Fragment, memo } from "react";
import type { TranscriptEvent, TranscriptSegmentDto } from "../api/recorder";
import { useAppContext, useTranscriptState } from "../state/AppStoresContext";
import { formatTime } from "../transcriptExport";
import { speakerInitials } from "../speakerInitials";
import SplitSegment from "./SplitSegment";
import SpeakerControls from "./SpeakerControls";

interface TranscriptSegmentProps {
  onCopy?: () => void;
  hits?: { start: number; end: number; index: number }[];
  current: number;
  flow: boolean;
  continuation: boolean;
  active: boolean;
  transcript: TranscriptEvent;
  segment: TranscriptSegmentDto | undefined;
  sourceSpeakers: string[];
  isFirst: boolean;
  canSeek: boolean;
  onSeek: (source: "microphone" | "system", timeMs: number) => void;
}

function TranscriptSegmentRow({
  onCopy, hits, current, flow, continuation,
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

  const color = useTranscriptState((s) => segment && s.transcriptDetail?.speaker_profiles?.find(([source, speaker]) =>
    source === segment.source && speaker === segment.speaker)?.[2]);
  const isMic = transcript.source === "microphone";
  const seekSource = transcript.source === "microphone" || transcript.source === "system" ? transcript.source : null;

  // Clicks that end a text selection are part of copying text, not seeking.
  function seekFromText() {
    if (!canSeek || !seekSource || window.getSelection()?.toString()) return;
    onSeek(seekSource, transcript.time_ms);
  }

  return (
    <article
      style={color ? { borderInlineStartColor: color } : undefined}
      data-continuation={flow && continuation ? "yes" : undefined}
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
        ) : <p className="orca-segment-text" style={canSeek && seekSource ? { cursor: "pointer" } : undefined} onClick={seekFromText}>{hits?.length ? <>
          {hits.map((hit, i) => <Fragment key={hit.start}>
            {transcript.text.slice(i ? hits[i - 1].end : 0, hit.start)}
            <mark aria-current={current === hit.index ? "true" : undefined}>{transcript.text.slice(hit.start, hit.end)}</mark>
          </Fragment>)}
          {transcript.text.slice(hits[hits.length - 1].end)}
        </> : transcript.text}</p>}
        {segment && !flow && (
          <SpeakerControls segment={segment} sourceSpeakers={sourceSpeakers} isFirst={isFirst} />
        )}
        {segment && !flow && !isEditing && <div className="orca-segment-actions">
          <button type="button" className="orca-btn orca-btn-sm" disabled={segmentSaving} onClick={() => stores.transcript.setState({ editingSegment: segment.id, segmentDraft: segment.text })}>Edit</button>
          {onCopy && <button type="button" className="orca-btn orca-btn-sm" onClick={onCopy}>Copy segment</button>}
          {segment.is_edited && <button type="button" className="orca-btn orca-btn-sm" disabled={segmentSaving} onClick={() => void actions.saveSegment(segment.id, null)}>Restore original</button>}
          <details className="orca-segment-tools">
            <summary>Segment tools</summary>
            <div className="orca-segment-tools-body">
              <SplitSegment key={segment.id} segment={segment} />
            </div>
          </details>
        </div>}
      </div>
    </article>
  );
}

const TranscriptSegment = memo(TranscriptSegmentRow);
export default TranscriptSegment;
