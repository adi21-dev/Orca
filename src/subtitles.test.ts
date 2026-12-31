import { expect, it } from "vitest";
import { subtitles } from "./subtitles";
import type { TranscriptSegmentDto } from "./api/recorder";

it("exports ordered cues with speaker labels and subtitle-specific timestamps", () => {
  const segment = (start_ms: number, end_ms: number, text: string): TranscriptSegmentDto => ({ id: start_ms, start_ms, end_ms, text, source: "system", speaker: "Alex", original_text: null, words_json: null, is_edited: true });
  const segments = [segment(3_600_100, 3_600_600, "Later"), segment(5_000, 5_000, "Hello")];
  expect(subtitles(segments, "srt")).toBe("1\n00:00:05,000 --> 00:00:06,000\nAlex: Hello\n\n2\n01:00:00,100 --> 01:00:00,600\nAlex: Later\n");
  expect(subtitles(segments, "vtt")).toContain("WEBVTT\n\n00:00:05.000 --> 00:00:06.000\nAlex: Hello");
});
