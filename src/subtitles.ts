import type { TranscriptSegmentDto } from "./api/recorder";

function timestamp(milliseconds: number, separator: string): string {
  const value = Math.max(0, Math.floor(milliseconds));
  const hours = Math.floor(value / 3_600_000);
  const minutes = Math.floor(value / 60_000) % 60;
  const seconds = Math.floor(value / 1_000) % 60;
  const fraction = value % 1_000;
  return `${String(hours).padStart(2, "0")}:${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}${separator}${String(fraction).padStart(3, "0")}`;
}

export function subtitles(segments: TranscriptSegmentDto[], format: "srt" | "vtt"): string {
  const separator = format === "srt" ? "," : ".";
  const cues = [...segments].sort((a, b) => a.start_ms - b.start_ms).map((segment, index) => {
    const start = Math.max(0, segment.start_ms);
    const end = segment.end_ms > start ? segment.end_ms : start + 1_000;
    const speaker = segment.speaker.replace(/[\r\n]+/g, " ").trim();
    const text = segment.text.replace(/\r\n?/g, "\n").replace(/\n\s*\n/g, "\n").trim();
    const cue = `${timestamp(start, separator)} --> ${timestamp(end, separator)}\n${speaker ? `${speaker}: ` : ""}${text}`;
    return format === "srt" ? `${index + 1}\n${cue}` : cue;
  });
  return `${format === "vtt" ? "WEBVTT\n\n" : ""}${cues.join("\n\n")}\n`;
}
