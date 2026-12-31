import { expect, it } from "vitest";
import { buildMeetingExport, defaultExportOptions } from "./transcriptExport";
import type { MeetingSummaryDto, TranscriptDetailDto } from "./api/recorder";

const meeting = {
  meeting_id: "m", title: "Review", start_time_ms: 0, duration_ms: 2000,
  microphone_recording: "C:/private/mic.wav",
} as MeetingSummaryDto;
const detail: TranscriptDetailDto = {
  meeting_id: "m", active_version_id: 1, selected_version: null, versions: [],
  segments: [{
    id: 1, source: "microphone", speaker: "Alex", start_ms: 1000, end_ms: 2000,
    text: "Edited", original_text: "Original", is_edited: true, words_json: '[{"text":"Original"}]',
  }],
};

it("exports either wording and keeps subtitle cue times", () => {
  const options = { ...defaultExportOptions, original: true, speakers: false, sources: false };
  const txt = buildMeetingExport("txt", meeting, detail, { ...options, timestamps: false });
  expect(txt.content).toBe("Original");
  const srt = buildMeetingExport("srt", meeting, detail, options);
  expect(srt.content).toContain("00:00:01,000 --> 00:00:02,000");
  expect(srt.content).not.toContain("Alex");
});

it("preserves original, edited text and word timings in JSON without local audio paths", () => {
  const result = buildMeetingExport("json", meeting, detail, { ...defaultExportOptions, metadata: true, notes: true }, { notes: "Follow up" });
  const document = JSON.parse(result.content);
  expect(document.segments[0]).toMatchObject({
    text: "Edited", original_text: "Original", edited_text: "Edited", words: [{ text: "Original" }],
  });
  expect(document.notes).toBe("Follow up");
  expect(result.content).not.toContain("C:/private");
});

it("includes the speaker list and honours original wording in JSON", () => {
  const speakerMeeting = { ...meeting, speakers: ["Alex", "Sam"] } as MeetingSummaryDto;
  const document = JSON.parse(buildMeetingExport("json", speakerMeeting, detail,
    { ...defaultExportOptions, original: true }).content);
  expect(document.speakers).toEqual(["Alex", "Sam"]);
  expect(document.segments[0]).toMatchObject({ text: "Original", edited_text: "Edited", speaker: "Alex" });
  const hidden = JSON.parse(buildMeetingExport("json", speakerMeeting, detail,
    { ...defaultExportOptions, speakers: false }).content);
  expect(hidden.speakers).toBeUndefined();
  expect(hidden.segments[0].speaker).toBeUndefined();
});
