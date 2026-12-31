import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { MeetingSummaryDto, TranscriptVersionDto } from "./api/recorder";
import { formatTime } from "./transcriptExport";
import { formatFileSize } from "./MeetingFiles";

interface Details {
  microphone_device: string;
  system_device: string;
  ended_at_ms: number | null;
  active_duration_ms: number;
  app_version: string;
  sources: {
    name: string;
    device: string;
    codec: string;
    size_bytes: number;
    status: string;
    sample_rate: number;
    channels: number;
    original_size_bytes: number | null;
  }[];
  capture_events: { time_ms: number; kind: string; detail: string }[];
}

const captureEventLabels: Record<string, string> = {
  paused: "Recording paused",
  resumed: "Recording resumed",
  device_lost: "Audio device lost",
  device_reconnected: "Audio device reconnected",
  default_changed: "Default audio device changed",
  audio_gap: "Audio gap",
  sleep_or_stall: "Capture stalled; devices reopened",
  low_disk_warning: "Low disk space warning",
  low_disk_stop: "Stopped for low disk space",
};

// Device details are raw endpoint IDs, so only gap and disk events show their detail.
const detailedCaptureEvents = new Set(["audio_gap", "low_disk_warning", "low_disk_stop"]);

export default function RecordingDetails({ meeting, version }: { meeting: MeetingSummaryDto; version?: TranscriptVersionDto | null }) {
  const [details, setDetails] = useState<Details | null>(null);
  const [error, setError] = useState("");
  const meetingId = meeting.meeting_id;
  useEffect(() => {
    let active = true;
    void invoke<Details>("get_recording_details", {meetingId})
      .then((value) => { if (active) { setDetails(value); setError(""); } })
      .catch((err) => { if (active) setError(String(err)); });
    return () => { active = false; };
  }, [meetingId]);

  const sourceNames: Record<string, string> = { microphone: "Microphone", system: "System audio" };
  const rows = [
    ["Status", meeting.status.replace(/_/g, " ")],
    ["Started", new Date(meeting.start_time_ms).toLocaleString()],
    ["Ended", details?.ended_at_ms == null ? "" : new Date(details.ended_at_ms).toLocaleString()],
    ["Recorded audio duration", formatTime(meeting.duration_ms)],
    ["Active capture duration", details && details.active_duration_ms > 0 ? formatTime(details.active_duration_ms) : ""],
    ["Audio format", meeting.audio_codec?.toUpperCase()],
    ["Total audio file size", meeting.total_size_bytes > 0 ? formatFileSize(meeting.total_size_bytes) : ""],
    ["Word count", String(meeting.word_count)],
    ["Speakers", String(meeting.speakers?.length ?? 0)],
    ["Project", meeting.project],
    ["Language", meeting.language],
    ["Transcript versions", String(meeting.version_count)],
    ["Model for displayed version", version?.model_name || version?.model_id],
    ["Diarization model for displayed version", version?.diarization_model_id],
    ["Microphone device", details?.microphone_device],
    ["System audio device", details?.system_device],
    ["Recorded with Orca", details?.app_version],
  ];
  return <div className="orca-card orca-organize">
    {error && <p role="alert">{error}</p>}
    {!details && !error && <p role="status">Loading recording details…</p>}
    <dl className="orca-recording-details">{rows.map(([label,value]) =>
      value ? <div key={label}><dt>{label}</dt><dd>{value}</dd></div> : null,
    )}</dl>
    {details?.sources?.length ? <ul>{details.sources.map((source) => {
      const available = source.name === "microphone" ? meeting.microphone_recording : meeting.system_recording;
      const original = source.original_size_bytes != null && source.original_size_bytes !== source.size_bytes
        ? ` (original ${formatFileSize(source.original_size_bytes)})` : "";
      const size = source.size_bytes ? ` · ${formatFileSize(source.size_bytes)}${original}` : "";
      const format = `${source.codec.toUpperCase()} · ${source.sample_rate} Hz · ${source.channels === 1 ? "mono" : `${source.channels} channels`}`;
      return <li key={source.name}>{sourceNames[source.name] ?? source.name} · {format}{size} · {available ? source.status : "Playback file unavailable"}
        {source.device && " · " + source.device}</li>;
    })}</ul> : null}
    {details?.capture_events?.some((event) => event.kind in captureEventLabels) ? <section aria-label="Capture events">
      <h4>Capture events</h4>
      <ul>{details.capture_events.filter((event) => event.kind in captureEventLabels).map((event) => (
        <li key={`${event.time_ms}-${event.kind}`}>
          {formatTime(event.time_ms)} · {captureEventLabels[event.kind]}
          {detailedCaptureEvents.has(event.kind) && event.detail ? ` · ${event.detail}` : ""}
        </li>
      ))}</ul>
    </section> : null}
  </div>;
}
