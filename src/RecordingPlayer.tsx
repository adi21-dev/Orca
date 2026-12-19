import { useEffect, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { recordingPlaybackPath, type MeetingSummaryDto } from "./api/recorder";

export default function RecordingPlayer({ meeting }: { meeting: MeetingSummaryDto }) {
  const [source, setSource] = useState<"microphone" | "system">(meeting.microphone_recording ? "microphone" : "system");
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const available = source === "microphone" ? meeting.microphone_recording : meeting.system_recording;

  useEffect(() => {
    if (!available) return;
    let active = true;
    recordingPlaybackPath(meeting.meeting_id, source).then((path) => {
      if (active) { setUrl(convertFileSrc(path)); setLoading(false); }
    }).catch(() => { if (active) { setError("Unable to open this recording."); setLoading(false); } });
    return () => { active = false; };
  }, [meeting.meeting_id, source, available]);

  return <section className="orca-card orca-recording-player" aria-label="Saved recording playback">
    <h2 className="orca-card-title">Recording playback</h2>
    {!meeting.microphone_recording && !meeting.system_recording ? <p>No recording audio is available.</p> : <>
      <label htmlFor="playback-source">Audio source</label>{" "}
      <select id="playback-source" className="orca-input" value={source} onChange={(event) => {
        setUrl(null); setError(null); setLoading(true); setSource(event.target.value as "microphone" | "system");
      }}>
        {meeting.microphone_recording && <option value="microphone">Microphone</option>}
        {meeting.system_recording && <option value="system">System audio</option>}
      </select>
      {loading && <p role="status">Loading recording...</p>}
      {url && <audio controls preload="metadata" src={url} aria-label="Recording audio" onError={() => setError("Unable to play this audio file.")} />}
      {error && <p role="alert">{error}</p>}
    </>}
  </section>;
}
