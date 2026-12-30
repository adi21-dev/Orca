import type { TranscriptSegmentDto } from "../api/recorder";

export interface SpeakerIndex {
  /** Unique speakers per source, in first-appearance order. */
  speakersBySource: Map<string, string[]>;
  /** Index of the first segment for each source+speaker pair. */
  firstIndexBySpeaker: Map<string, number>;
}

const speakerKey = (source: string, speaker: string) => JSON.stringify([source, speaker]);

export function buildSpeakerIndex(segments: TranscriptSegmentDto[]): SpeakerIndex {
  const speakersBySource = new Map<string, string[]>();
  const firstIndexBySpeaker = new Map<string, number>();
  segments.forEach((segment, index) => {
    const speakers = speakersBySource.get(segment.source) ?? [];
    if (!speakers.includes(segment.speaker)) speakers.push(segment.speaker);
    speakersBySource.set(segment.source, speakers);
    const key = speakerKey(segment.source, segment.speaker);
    if (!firstIndexBySpeaker.has(key)) firstIndexBySpeaker.set(key, index);
  });
  return { speakersBySource, firstIndexBySpeaker };
}

export function firstIndexOfSpeaker(index: SpeakerIndex, source: string, speaker: string): number | undefined {
  return index.firstIndexBySpeaker.get(speakerKey(source, speaker));
}
