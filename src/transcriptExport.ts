import type { TranscriptDetailDto, TranscriptEvent } from "./api/recorder";
import { subtitles } from "./subtitles";

export type ExportFormat = "json" | "txt" | "md" | "srt" | "vtt";

interface ExportFile {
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

export function downloadTranscript(
  format: ExportFormat,
  transcripts: readonly TranscriptEvent[],
  subtitleSegments: TranscriptDetailDto["segments"] | null,
): void {
  if (transcripts.length === 0) return;

  const { content, mimeType, extension } = buildExportFile(format, transcripts, subtitleSegments);
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `transcript_${new Date().toISOString().slice(0, 19).replace(/:/g, "-")}.${extension}`;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}
