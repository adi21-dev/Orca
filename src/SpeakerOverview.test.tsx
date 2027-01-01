import { describe, expect, it } from "vitest";
import { remoteSpeakerCount, speakerSummaries } from "./SpeakerOverview";

describe("speakerSummaries", () => {
  it("counts overlapping intervals once and keeps audio sources separate", () => {
    const base = { id: 1, text: "x", original_text: null, words_json: null, is_edited: false };
    const result = speakerSummaries([
      { ...base, source: "system", speaker: "A", start_ms: 0, end_ms: 2000 },
      { ...base, source: "system", speaker: "A", start_ms: 1000, end_ms: 3000 },
      { ...base, source: "microphone", speaker: "A", start_ms: 0, end_ms: 500 },
    ]);
    expect(result.map((item) => item.totalMs)).toEqual([3000, 500]);
    expect(result[0].sampleMs).toBe(0);
  });

  it("uses the expected or detected speaker count when it exceeds the speakers found", () => {
    const summaries = speakerSummaries([
      { id: 1, text: "x", original_text: null, words_json: null, is_edited: false, source: "system", speaker: "A", start_ms: 0, end_ms: 1000 },
    ]);
    expect(remoteSpeakerCount(summaries, null)).toBe(1);
    expect(remoteSpeakerCount(summaries, { requested_speakers: 6, detected_speakers: null })).toBe(6);
    expect(remoteSpeakerCount(summaries, { requested_speakers: null, detected_speakers: 5 })).toBe(5);
  });
});
