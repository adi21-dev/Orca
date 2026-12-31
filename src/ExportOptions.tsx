import { useState } from "react";
import { getMeetingNotes, getMeetingTranscript, listMeetingMarkers, saveTranscriptExports, type MeetingSummaryDto, type TranscriptDetailDto } from "./api/recorder";
import { readExportDefaults } from "./preferences";
import { buildMeetingExport, downloadExport, safeExportName, type ExportFormat } from "./transcriptExport";

export default function ExportOptions({ meetings, detail }: {
  meetings: MeetingSummaryDto[];
  detail?: TranscriptDetailDto;
}) {
  const [initialDefaults] = useState(readExportDefaults);
  const [format, setFormat] = useState<ExportFormat>(initialDefaults.format);
  const [options, setOptions] = useState(initialDefaults.options);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const subtitles = format === "srt" || format === "vtt";

  async function run(folder: boolean) {
    setBusy(true);
    setMessage("");
    try {
      const files = [];
      for (const meeting of meetings) {
        const transcript = detail?.meeting_id === meeting.meeting_id
          ? detail : await getMeetingTranscript(meeting.meeting_id);
        if (!transcript.segments.length) continue;
        const notes = options.notes && !subtitles ? await getMeetingNotes(meeting.meeting_id) : undefined;
        const markers = options.markers && !subtitles ? await listMeetingMarkers(meeting.meeting_id) : undefined;
        const file = buildMeetingExport(format, meeting, transcript, options, { notes, markers });
        files.push({ file, title: meeting.title });
      }
      if (!files.length) {
        setMessage("No transcripts available for export.");
        return;
      }
      if (folder) {
        const path = await saveTranscriptExports(files.map(({ file, title }, index) => ({
          name: (index + 1) + "-" + safeExportName(title) + "." + file.extension,
          content: file.content,
        })));
        if (!path) return;
        setMessage("Exported " + files.length + " transcript(s) to " + path +
          (files.length < meetings.length ? ". Meetings without transcripts were skipped." : "."));
      } else {
        downloadExport(files[0].file, files[0].title);
        setMessage("Transcript downloaded.");
      }
    } catch (error) {
      setMessage("Export failed: " + String(error));
    } finally {
      setBusy(false);
    }
  }

  if (!meetings.length) return null;

  return <details className="orca-organize">
    <summary>{detail ? "Export options" : "Batch transcript export (" + meetings.length + ")"}</summary>
    <label>Export format
      <select className="orca-input" value={format} disabled={busy}
        onChange={(e) => setFormat(e.target.value as ExportFormat)}>
        {(["txt", "md", "json", "srt", "vtt"] as const).map((value) =>
          <option key={value} value={value}>{value.toUpperCase()}</option>)}
      </select>
    </label>
    {Object.entries({
      original: "Use original wording", timestamps: "Include timestamps",
      speakers: "Include speakers", sources: "Include audio source", metadata: "Include meeting details",
      notes: "Include notes", markers: "Include markers",
    } as const).map(([key, label]) => {
      const field = key as keyof typeof options;
      if (subtitles && ["timestamps", "metadata", "notes", "markers"].includes(field)) return null;
      return <label key={key}><input type="checkbox" checked={options[field]} disabled={busy}
        onChange={(e) => setOptions({ ...options, [field]: e.target.checked })} /> {label}</label>;
    })}
    {detail && <button className="orca-btn orca-btn-sm" type="button" disabled={busy}
      onClick={() => void run(false)}>Download transcript</button>}
    <button className="orca-btn orca-btn-sm" type="button" disabled={busy || !meetings.length}
      onClick={() => void run(true)}>Export to folder</button>
    {message && <p role="status">{message}</p>}
  </details>;
}
