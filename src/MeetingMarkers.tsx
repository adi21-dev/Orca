import { useEffect, useState } from "react";
import { listMeetingMarkers, type MeetingMarker } from "./api/recorder";

export default function MeetingMarkers({ meetingId, onSeek }: { meetingId: string; onSeek: (timeMs: number) => void }) {
  const [markers, setMarkers] = useState<MeetingMarker[]>([]);
  const [error, setError] = useState(false);
  useEffect(() => {
    let active = true;
    listMeetingMarkers(meetingId).then((items) => { if (active) setMarkers(items); })
      .catch(() => { if (active) setError(true); });
    return () => { active = false; };
  }, [meetingId]);
  if (error) return <p role="alert">Unable to load recording markers.</p>;
  if (!markers.length) return null;
  return <section className="orca-card" aria-label="Recording markers">
    <h2 className="orca-card-title">Markers</h2>
    <ul>{markers.map(([id, ms, note]) => <li key={id}>
      <button type="button" onClick={() => onSeek(ms)}>{Math.floor(ms / 60000)}:{String(Math.floor(ms / 1000) % 60).padStart(2, "0")}</button>{note ? ` — ${note}` : ""}
    </li>)}</ul>
  </section>;
}
