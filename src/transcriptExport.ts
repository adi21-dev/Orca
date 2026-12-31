import type { MeetingSummaryDto, TranscriptDetailDto, TranscriptEvent } from "./api/recorder";
import { subtitles } from "./subtitles";

export type ExportFormat = "json" | "txt" | "md" | "srt" | "vtt";

export interface ExportFile {
  content: string;
  mimeType: string;
  extension: string;
}

export function formatTime(timeMs: number): string {
  const totalSeconds = Math.floor(timeMs / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

/** Subtitle formats need the saved segments; without them they fall back to plain text. */
export function buildExportFile(
  format: ExportFormat,
  transcripts: readonly TranscriptEvent[],
  subtitleSegments: TranscriptDetailDto["segments"] | null,
): ExportFile {
  if ((format === "srt" || format === "vtt") && subtitleSegments) {
    return {
      content: subtitles(subtitleSegments, format),
      mimeType: format === "vtt" ? "text/vtt" : "application/x-subrip",
      extension: format,
    };
  }
  if (format === "json") {
    return {
      content: JSON.stringify(transcripts, null, 2),
      mimeType: "application/json",
      extension: "json",
    };
  }
  if (format === "md") {
    return {
      content: transcripts
        .map((t) => `**[${formatTime(t.time_ms)}] ${t.speaker.replace(/[\\*_[\]]/g, "\\$&")}** (${t.source})\n\n${t.text}\n`)
        .join("\n"),
      mimeType: "text/markdown",
      extension: "md",
    };
  }
  return {
    content: transcripts
      .map((t) => `[${formatTime(t.time_ms)}] ${t.speaker} (${t.source}):\n${t.text}\n`)
      .join("\n"),
    mimeType: "text/plain",
    extension: "txt",
  };
}

export interface ExportOptions {
  original: boolean;
  timestamps: boolean;
  speakers: boolean;
  sources: boolean;
  metadata: boolean;
  notes: boolean;
  markers: boolean;
}

export const defaultExportOptions: ExportOptions = {
  original: false, timestamps: true, speakers: true, sources: true,
  metadata: false, notes: false, markers: false,
};

function decodeWordTimings(stored: string | null): unknown {
  if (!stored) return null;
  try { return JSON.parse(stored) as unknown; }
  catch { return stored; }
}

export function buildMeetingExport(
  format: ExportFormat,
  meeting: MeetingSummaryDto,
  detail: TranscriptDetailDto,
  options: ExportOptions,
  extras: { notes?: string; markers?: [number, number, string][] } = {},
): ExportFile {
  const { microphone_recording, system_recording, ...metadata } = meeting;
  const audioSources = [microphone_recording && "microphone", system_recording && "system"].filter(Boolean);
  const segments = detail.segments.map((line) => ({
    ...line, text: options.original ? line.original_text ?? line.text : line.text,
    speaker: options.speakers ? line.speaker : "",
  }));
  if (format === "json") {
    const content = {
      schema_version: 1,
      meeting_id: meeting.meeting_id,
      active_version_id: detail.active_version_id,
      version: detail.selected_version,
      versions: detail.versions,
      ...(options.speakers && { speakers: meeting.speakers }),
      ...(options.metadata && { meeting: metadata, audio_sources: audioSources }),
      ...(options.notes && { notes: extras.notes ?? "" }),
      ...(options.markers && { markers: extras.markers ?? [] }),
      segments: detail.segments.map((raw) => ({
        id: raw.id,
        text: options.original ? raw.original_text ?? raw.text : raw.text,
        original_text: raw.original_text ?? raw.text,
        edited_text: raw.text,
        is_edited: raw.is_edited,
        ...(options.timestamps && {
          start_ms: raw.start_ms, end_ms: raw.end_ms,
          words: decodeWordTimings(raw.words_json),
        }),
        ...(options.sources && { source: raw.source }),
        ...(options.speakers && { speaker: raw.speaker }),
      })),
    };
    return { content: JSON.stringify(content, null, 2), extension: "json", mimeType: "application/json" };
  }

  if (format === "srt" || format === "vtt") {
    const cues = options.sources ? segments.map((line) => ({
      ...line, text: "(" + line.source + ") " + line.text,
    })) : segments;
    return buildExportFile(format, [], cues);
  }

  const sections: string[] = [];
  if (options.metadata) sections.push([meeting.title, new Date(meeting.start_time_ms).toISOString(),
    "Duration " + formatTime(meeting.duration_ms), detail.selected_version?.model_name].filter(Boolean).join("\n"));
  if (options.notes && extras.notes) sections.push("Notes\n" + extras.notes);
  if (options.markers && extras.markers?.length) {
    sections.push("Markers\n" + extras.markers.map(([, time, note]) =>
      (options.timestamps ? "[" + formatTime(time) + "] " : "") + note).join("\n"));
  }
  sections.push(segments.map((line) => {
    const label = [options.timestamps && "[" + formatTime(line.start_ms) + "]",
      line.speaker, options.sources && "(" + line.source + ")"].filter(Boolean).join(" ");
    if (!label) return line.text;
    return (format === "md" ? "**" + label + "**\n\n" : label + "\n") + line.text;
  }).join("\n\n"));
  return { content: sections.join("\n\n"), extension: format, mimeType: format === "md" ? "text/markdown" : "text/plain" };
}

export function downloadTranscript(
  format: ExportFormat,
  transcripts: readonly TranscriptEvent[],
  subtitleSegments: TranscriptDetailDto["segments"] | null,
): void {
  if (transcripts.length === 0) return;

  downloadExport(buildExportFile(format, transcripts, subtitleSegments));
}

export function downloadExport({ content, mimeType, extension }: ExportFile, title = "transcript"): void {
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `${safeExportName(title)}_${new Date().toISOString().slice(0, 19).replace(/:/g, "-")}.${extension}`;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}

export function safeExportName(title: string): string {
  return title.replace(/[^a-zA-Z0-9_-]+/g, "_").slice(0, 80) || "transcript";
}
