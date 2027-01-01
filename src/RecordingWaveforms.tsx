import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listMeetingMarkers, type MeetingMarker, type SearchHitDto, type TranscriptSegmentDto } from "./api/recorder";
import { useTranscriptState } from "./state/AppStoresContext";
import { formatTime } from "./transcriptExport";

type Source = "microphone" | "system";
type Peaks = { duration_ms: number; bucket_ms: number; values: number[] };
type Waveforms = Partial<Record<Source, Peaks>>;
const sources = ["microphone", "system"] as const;

export default function RecordingWaveforms({ meetingId, position, segments, profiles, hit, seek }: {
  meetingId: string;
  position: number;
  segments: TranscriptSegmentDto[];
  profiles?: [string, string, string, string][];
  hit: SearchHitDto | null;
  seek: (source: Source, ms: number) => void;
}) {
  const [open, setOpen] = useState(false);
  const [peaks, setPeaks] = useState<Waveforms | null>(null);
  const [markers, setMarkers] = useState<MeetingMarker[]>([]);
  const [error, setError] = useState("");
  const findMatchTimes = useTranscriptState((s) => s.findMatchTimes);
  useEffect(() => {
    if (!open || peaks) return;
    let active = true;
    void invoke<Waveforms>("recording_waveforms", { meetingId }).then((data) => {
      if (active) setPeaks(data);
    }).catch((err) => { if (active) setError(String(err)); });
    return () => { active = false; };
  }, [open, peaks, meetingId]);
  useEffect(() => {
    if (!open) return;
    let active = true;
    void listMeetingMarkers(meetingId).then((data) => { if (active) setMarkers(data); }).catch(() => {});
    return () => { active = false; };
  }, [open, meetingId]);

  const duration = Math.max(1, ...sources.map((source) => peaks?.[source]?.duration_ms ?? 0));
  const x = (ms: number) => Math.max(0, Math.min(1000, 1000 * ms / duration));

  return <details className="orca-recording-waveforms" onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Waveforms</summary>
    {open && !peaks && <p role="status">{error || "Preparing waveform peaks…"}</p>}
    {open && peaks && !Object.keys(peaks).length && <p>No waveform audio available.</p>}
    {open && sources.map((source) => {
      const track = peaks?.[source];
      if (!track) return null;
      const label = source === "microphone" ? "Microphone" : "System audio";
      const bins = new Map<number, string>();
      const regionWidth = duration / 500;
      for (const line of segments) {
        if (line.source !== source) continue;
        for (let bin = Math.max(0, Math.floor(line.start_ms / regionWidth)); bin < Math.min(500, Math.ceil(line.end_ms / regionWidth)); bin++) {
          if (!bins.has(bin)) bins.set(bin, line.speaker);
        }
      }
      const peakPath = track.values.map((peak, index) =>
        "M" + x((index + 0.5) * track.bucket_ms) + "," + (24 - peak * 20) + "v" + (peak * 40)).join(" ");
      const searchTime = hit?.source === source ? hit.start_ms : null;
      return <section key={source} aria-label={label + " waveform"}>
        <strong>{label}</strong>
        <svg viewBox="0 0 1000 52" preserveAspectRatio="none" aria-hidden="true"
          onClick={(e) => {
            const bounds = e.currentTarget.getBoundingClientRect();
            if (bounds.width) seek(source, Math.min(track.duration_ms, (e.clientX - bounds.left) / bounds.width * duration));
          }}>
          <path d={peakPath} className="orca-wave-peaks" />
          {[...bins].map(([bin, speaker]) => {
            let hue = 0;
            for (const char of speaker) hue = (hue * 31 + char.charCodeAt(0)) % 360;
            return <rect key={bin} x={bin * 2} y="47" width="2" height="5" fill={profiles?.find(([key, label]) => key === source && label === speaker)?.[2] ?? "hsl(" + hue + " 70% 48%)"}><title>{speaker}</title></rect>;
          })}
          {markers.map(([id, time, note]) => <line key={id} x1={x(time)} x2={x(time)} y1="0" y2="47" className="orca-wave-marker"><title>{note || "Marker"} · {formatTime(time)}</title></line>)}
          {searchTime != null && <line x1={x(searchTime)} x2={x(searchTime)} y1="0" y2="52" className="orca-wave-hit"><title>Search match</title></line>}
          {findMatchTimes.filter((match) => match.source === source).map((match, index) =>
            <line key={"find-" + index} x1={x(match.ms)} x2={x(match.ms)} y1="0" y2="52" className="orca-wave-hit"><title>Transcript match · {formatTime(match.ms)}</title></line>)}
          <line x1={x(position)} x2={x(position)} y1="0" y2="52" className="orca-wave-playhead" />
        </svg>
        <label>Seek {label.toLowerCase()} <input type="range" min="0" max={Math.max(1, track.duration_ms)} step="100"
          value={Math.min(position, track.duration_ms)} aria-valuetext={formatTime(position)}
          onChange={(e) => seek(source, Number(e.target.value))} /></label>
      </section>;
    })}
  </details>;
}
