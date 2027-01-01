import SpeakerProfile from "./components/SpeakerProfile";
import { useAppContext, useTranscriptState } from "./state/AppStoresContext";
import type { TranscriptDetailDto, TranscriptSegmentDto, TranscriptVersionDto } from "./api/recorder";

type Source = "microphone" | "system";
type Props = { detail?: TranscriptDetailDto; onProfileSaved?: () => void; segments: TranscriptSegmentDto[]; onSeek: (source: Source, timeMs: number) => void };

export function speakerSummaries(segments: TranscriptSegmentDto[]) {
  const groups = new Map<string, { source: Source; speaker: string; intervals: [number, number][] }>();
  for (const segment of segments) {
    if (segment.source !== "microphone" && segment.source !== "system") continue;
    const key = JSON.stringify([segment.source, segment.speaker]);
    const group = groups.get(key) ?? { source: segment.source, speaker: segment.speaker, intervals: [] };
    if (segment.end_ms > segment.start_ms) group.intervals.push([segment.start_ms, segment.end_ms]);
    groups.set(key, group);
  }
  return [...groups.values()].map((group) => {
    const intervals = group.intervals.sort((a, b) => a[0] - b[0]);
    let total = 0, start = -1, end = -1;
    for (const [nextStart, nextEnd] of intervals) {
      if (nextStart > end) { if (start >= 0) total += end - start; start = nextStart; end = nextEnd; }
      else end = Math.max(end, nextEnd);
    }
    if (start >= 0) total += end - start;
    return { ...group, totalMs: total, sampleMs: intervals[0]?.[0] ?? null };
  });
}

export const SORTFORMER_MAX_SPEAKERS = 4;

/** Remote speaker count to warn about: the larger of what was found and what was requested or detected. */
export function remoteSpeakerCount(
  speakers: ReturnType<typeof speakerSummaries>,
  version: Pick<TranscriptVersionDto, "requested_speakers" | "detected_speakers"> | null | undefined,
) {
  const found = speakers.filter((speaker) => speaker.source === "system").length;
  return Math.max(found, version?.requested_speakers ?? 0, version?.detected_speakers ?? 0);
}

export default function SpeakerOverview({ segments, onSeek, detail, onProfileSaved }: Props) {
  const { actions } = useAppContext();
  const speakerSaving = useTranscriptState((s) => s.speakerSaving);
  const speakers = speakerSummaries(segments);
  if (!speakers.length) return null;
  const remoteCount = remoteSpeakerCount(speakers, detail?.selected_version);
  return <section className="orca-card" aria-label="Speakers">
    <h2 className="orca-card-title">Speakers</h2>
    <p>Talk time is estimated from transcript segment durations.</p>
    {remoteCount > 0 && <p className={remoteCount > SORTFORMER_MAX_SPEAKERS ? "orca-hint orca-hint-warn" : "orca-hint"}>
      {remoteCount > SORTFORMER_MAX_SPEAKERS
        ? `${remoteCount} remote speakers were found or expected, but the diarization model supports up to ${SORTFORMER_MAX_SPEAKERS} at once. Some voices may be grouped together; rename or reassign segments to correct them.`
        : `${remoteCount} of up to ${SORTFORMER_MAX_SPEAKERS} remote speakers (diarization model limit).`}
    </p>}
    <ul>{speakers.map(({ source, speaker, intervals, totalMs, sampleMs }) => {
      const mergeTargets = speakers.filter((other) => other.source === source && other.speaker !== speaker);
      return <li key={JSON.stringify([source, speaker])}>
        {speaker} ({source}) — {Math.floor(totalMs / 60000)}m {String(Math.floor(totalMs / 1000) % 60).padStart(2, "0")}s · {intervals.length} segments{" "}
        {detail?.selected_version && onProfileSaved && <SpeakerProfile
          key={detail.selected_version.id} meetingId={detail.meeting_id} version={detail.selected_version.id}
          source={source} name={speaker} initial={detail.speaker_profiles?.find(([key, label]) => key === source && label === speaker)}
          onSaved={onProfileSaved} />}
        {sampleMs !== null && <button type="button" onClick={() => onSeek(source, sampleMs)}>Seek to sample</button>}
        {mergeTargets.length > 0 && <label>{" "}Merge into{" "}
          <select aria-label={`Merge ${speaker} into`} value="" disabled={speakerSaving} onChange={(event) => void actions.mergeSpeaker(source, speaker, event.target.value)}>
            <option value="">Choose speaker</option>
            {mergeTargets.map((target) => <option key={target.speaker} value={target.speaker}>{target.speaker}</option>)}
          </select>
        </label>}
      </li>;
    })}</ul>
  </section>;
}
