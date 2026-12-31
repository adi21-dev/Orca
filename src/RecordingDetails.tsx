import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { MeetingSummaryDto, TranscriptVersionDto } from "./api/recorder";
import { formatTime } from "./transcriptExport";

interface Details {
  microphone_device: string;
  system_device: string;
  ended_at_ms: number | null;
  active_duration_ms: number;
  app_version: string;
  sources: { name: string; device: string; codec: string; size_bytes: number; status: string }[];
}

export default function RecordingDetails({ meeting, version }: { meeting: MeetingSummaryDto; version?: TranscriptVersionDto | null }) {
  const [open, setOpen] = useState(false);
  const [details, setDetails] = useState<Details | null>(null);
  const [error, setError] = useState("");
  const meetingId = meeting.meeting_id;
  useEffect(() => {
    if (!open) return;
    let active = true;
    void invoke<Details>("get_recording_details", {meetingId})
      .then((value) => { if (active) { setDetails(value); setError(""); } })
      .catch((err) => { if (active) setError(String(err)); });
    return () => { active = false; };
  }, [meetingId, open]);

  const sourceNames: Record<string, string> = { microphone: "Microphone", system: "System audio" };
  const rows = [
    ["Status", meeting.status.replace(/_/g, " ")],
    ["Started", new Date(meeting.start_time_ms).toLocaleString()],
    ["Ended", details?.ended_at_ms == null ? "" : new Date(details.ended_at_ms).toLocaleString()],
    ["Recorded audio duration", formatTime(meeting.duration_ms)],
    ["Active capture duration", details && details.active_duration_ms > 0 ? formatTime(details.active_duration_ms) : ""],
    ["Project", meeting.project],
    ["Language", meeting.language],
    ["Transcript versions", String(meeting.version_count)],
    ["Model for displayed version", version?.model_name || version?.model_id],
    ["Diarization model for displayed version", version?.diarization_model_id],
    ["Microphone device", details?.microphone_device],
    ["System audio device", details?.system_device],
    ["Recorded with Orca", details?.app_version],
  ];
  return <details className="orca-card orca-organize" onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Recording details</summary>
    {open && <>
      {error && <p role="alert">{error}</p>}
      {!details && !error && <p role="status">Loading recording details…</p>}
      <dl className="orca-recording-details">{rows.map(([label,value]) =>
        value ? <div key={label}><dt>{label}</dt><dd>{value}</dd></div> : null,
      )}</dl>
      {details?.sources.length ? <ul>{details.sources.map((source) => {
        const available = source.name === "microphone" ? meeting.microphone_recording : meeting.system_recording;
        const size = source.size_bytes ? " · " + (source.size_bytes / (1024 * 1024)).toFixed(2) + " MB" : "";
        return <li key={source.name}>{sourceNames[source.name] ?? source.name} · {source.codec.toUpperCase()}{size} · {available ? source.status : "Playback file unavailable"}
          {source.device && " · " + source.device}</li>;
      })}</ul> : null}
    </>}
  </details>;
}
