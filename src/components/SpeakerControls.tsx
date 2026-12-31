import SpeakerRange from "./SpeakerRange";
import { useAppContext, useTranscriptState } from "../state/AppStoresContext";
import { formatTime } from "../transcriptExport";
import type { TranscriptSegmentDto } from "../api/recorder";

interface SpeakerControlsProps {
  segment: TranscriptSegmentDto;
  sourceSpeakers: string[];
  /** Speaker-level controls render only on the first segment of each speaker. */
  isFirst: boolean;
}

export default function SpeakerControls({ segment, sourceSpeakers, isFirst }: SpeakerControlsProps) {
  const { stores, actions } = useAppContext();
  const speakerSaving = useTranscriptState((s) => s.speakerSaving);
  const isRenaming = useTranscriptState(
    (s) =>
      isFirst &&
      s.speakerEdit !== null &&
      s.speakerEdit.source === segment.source &&
      s.speakerEdit.name === segment.speaker,
  );
  const speakerDraft = useTranscriptState((s) => (isRenaming ? s.speakerDraft : ""));
  const hasMultipleSpeakers = sourceSpeakers.length > 1;
  const mergeTargets = sourceSpeakers.filter((speaker) => speaker !== segment.speaker);

  return (
    <>
      {isFirst && <SpeakerRange segment={segment} sourceSpeakers={sourceSpeakers} />}
      {hasMultipleSpeakers && (
        <label>Assign speaker
          <select aria-label={`Assign speaker for segment at ${formatTime(segment.start_ms)}`} value={segment.speaker} disabled={speakerSaving} onChange={(event) => void actions.reassignSpeaker(segment.id, event.target.value)}>
            {sourceSpeakers.map((speaker) => <option key={speaker} value={speaker}>{speaker}</option>)}
          </select>
        </label>
      )}
      {isFirst && hasMultipleSpeakers && (
        <label>Merge speaker into
          <select aria-label={`Merge ${segment.speaker} into`} value="" disabled={speakerSaving} onChange={(event) => void actions.mergeSpeaker(segment.source, segment.speaker, event.target.value)}>
            <option value="">Choose speaker</option>
            {mergeTargets.map((speaker) => <option key={speaker} value={speaker}>{speaker}</option>)}
          </select>
        </label>
      )}
      <div>
        {isRenaming ? (
          <form onSubmit={(event) => { event.preventDefault(); void actions.saveSpeaker(); }}>
            <label>Speaker name <input className="orca-input" maxLength={100} value={speakerDraft} onChange={(event) => stores.transcript.setState({ speakerDraft: event.target.value })} disabled={speakerSaving} /></label>
            <button type="submit" disabled={speakerSaving || !speakerDraft.trim()}>Save name</button>
            <button type="button" disabled={speakerSaving} onClick={() => stores.transcript.setState({ speakerEdit: null })}>Cancel</button>
          </form>
        ) : <button type="button" className="orca-btn orca-btn-sm" disabled={speakerSaving} onClick={() => stores.transcript.setState({ speakerEdit: { source: segment.source, name: segment.speaker }, speakerDraft: segment.speaker })}>Rename speaker</button>}
      </div>
    </>
  );
}
