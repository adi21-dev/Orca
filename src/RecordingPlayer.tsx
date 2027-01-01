import RecordingWaveforms from "./RecordingWaveforms";
import type { SearchHitDto, TranscriptSegmentDto } from "./api/recorder";
import AudioExport from "./AudioExport";
import { useEffect, useImperativeHandle, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { recordingPlaybackPath, type MeetingSummaryDto } from "./api/recorder";

export interface RecordingPlayerHandle { seek: (source: "microphone" | "system", timeMs: number, play?: boolean) => void; }

export default function RecordingPlayer({ meeting, playerRef, onPosition, segments = [], profiles, searchHit = null }: { meeting: MeetingSummaryDto; segments?: TranscriptSegmentDto[]; profiles?: [string, string, string, string][]; searchHit?: SearchHitDto | null; onPosition?: (source: string, ms: number) => void; playerRef: React.Ref<RecordingPlayerHandle> }) {
  const [position, setPosition] = useState(0);
  const audioRef = useRef<HTMLAudioElement>(null);
  const [speed, setSpeed] = useState(1);
  const pendingPlayRef = useRef(false);
  function start(audio: HTMLAudioElement) {
    void audio.play()?.catch(() => setError("Press Play to start the recording."));
  }
  const pendingSeekRef = useRef<number | null>(null);
  const [source, setSource] = useState<"microphone" | "system" | "mixed">(meeting.microphone_recording ? "microphone" : "system");
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [toolsOpen, setToolsOpen] = useState(false);
  const showTools = toolsOpen || searchHit !== null;
  const available = source === "mixed" ? Boolean(meeting.microphone_recording && meeting.system_recording)
    : Boolean(source === "microphone" ? meeting.microphone_recording : meeting.system_recording);

  function seek(target: "microphone" | "system", timeMs: number, play = false) {
      const path = target === "microphone" ? meeting.microphone_recording : meeting.system_recording;
      if (!path) { setError("Audio for this transcript source is unavailable."); return; }
      setError(null);
      setToolsOpen(true);
      const seconds = Math.max(0, timeMs / 1000);
      setPosition(seconds * 1000);
      if ((target === source || source === "mixed") && audioRef.current && audioRef.current.readyState >= 1) {
        audioRef.current.currentTime = seconds;
        if (play) start(audioRef.current);
      } else {
        pendingSeekRef.current = seconds;
        pendingPlayRef.current = play;
        if (target !== source && source !== "mixed") { setUrl(null); setLoading(true); setSource(target); }
      }
  }

  useImperativeHandle(playerRef, () => ({ seek }));

  useEffect(() => {
    if (!available) return;
    let active = true;
    const pathRequest = source === "mixed"
      ? invoke<string>("mixed_playback_path", { meetingId: meeting.meeting_id })
      : recordingPlaybackPath(meeting.meeting_id, source);
    pathRequest.then((path) => {
      if (active) { setUrl(convertFileSrc(path)); setLoading(false); }
    }).catch(() => { if (active) { setError("Unable to open this recording."); setLoading(false); } });
    return () => { active = false; };
  }, [meeting.meeting_id, source, available]);

  return <section className="orca-card orca-recording-player" aria-label="Saved recording playback">
    <h2 className="orca-card-title">Recording playback</h2>
    {!meeting.microphone_recording && !meeting.system_recording ? <p className="orca-player-missing">No recording audio is available.</p> : <>
      <label htmlFor="playback-source">Audio source</label>{" "}
      <select id="playback-source" className="orca-input" value={source} onChange={(event) => {
        pendingPlayRef.current = false; onPosition?.(source, -1);
        pendingSeekRef.current = audioRef.current?.currentTime ?? null;
        setUrl(null); setError(null); setLoading(true);
        setSource(event.target.value as "microphone" | "system" | "mixed");
      }}>
        {meeting.microphone_recording && <option value="microphone">Microphone</option>}
        {meeting.system_recording && <option value="system">System audio</option>}
        {meeting.microphone_recording && meeting.system_recording && <option value="mixed">Mixed audio</option>}
      </select>
      <label>Playback speed
        <select className="orca-input" value={speed} onChange={(event) => {
          const next = Number(event.target.value);
          setSpeed(next);
          if (audioRef.current) audioRef.current.playbackRate = next;
        }}>
          {[0.5,0.75,1,1.25,1.5,1.75,2].map((rate) => <option key={rate} value={rate}>{rate}×</option>)}
        </select>
      </label>
      {loading && <p role="status">Loading recording...</p>}
      {url && <audio ref={audioRef} controls preload="metadata" src={url} aria-label="Recording audio" onTimeUpdate={(e) => { const ms = e.currentTarget.currentTime * 1000; setPosition(ms); onPosition?.(source, ms); }}
        onSeeked={(e) => onPosition?.(source, e.currentTarget.currentTime * 1000)}
        onEnded={() => onPosition?.(source, -1)}
        onLoadedMetadata={(event) => {
          const audio = event.currentTarget;
          audio.playbackRate = speed;
          if (pendingSeekRef.current !== null) {
            audio.currentTime = pendingSeekRef.current;
            pendingSeekRef.current = null;
            if (pendingPlayRef.current) start(audio);
            pendingPlayRef.current = false;
          }
        }} onError={() => setError("Unable to play this audio file.")} />}
      {error && <p role="alert">{error}</p>}
      <details className="orca-player-tools" open={showTools} onToggle={(event) => setToolsOpen(event.currentTarget.open)}>
        <summary>Waveforms and export</summary>
        <RecordingWaveforms meetingId={meeting.meeting_id} position={position} segments={segments} profiles={profiles} hit={searchHit} seek={seek} />
        <AudioExport meetingId={meeting.meeting_id} />
      </details>
    </>}
  </section>;
}
