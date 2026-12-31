import { useEffect, useState, type FormEvent } from "react";
import {
  addMeetingMarker,
  deleteMeetingMarker,
  listMeetingMarkers,
  renameMeetingMarker,
  type MeetingMarker,
} from "./api/recorder";

const MAX_NOTE_LENGTH = 500;

const formatMarkerTime = (ms: number) => `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;

export default function MeetingMarkers({ meetingId, onSeek }: { meetingId: string; onSeek: (timeMs: number) => void }) {
  const [markers, setMarkers] = useState<MeetingMarker[]>([]);
  const [error, setError] = useState("");
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editNote, setEditNote] = useState("");
  const [newSeconds, setNewSeconds] = useState("0");
  const [newNote, setNewNote] = useState("");

  const load = async () => {
    try {
      setMarkers(await listMeetingMarkers(meetingId));
      setError("");
    } catch {
      setError("Unable to load recording markers.");
    }
  };
  useEffect(() => {
    let active = true;
    listMeetingMarkers(meetingId)
      .then((items) => { if (active) { setMarkers(items); setError(""); } })
      .catch(() => { if (active) setError("Unable to load recording markers."); });
    return () => { active = false; };
  }, [meetingId]);

  const update = async (action: () => Promise<void>) => {
    try {
      await action();
      await load();
    } catch {
      setError("Unable to update recording markers.");
    }
  };

  const addMarker = async (event: FormEvent) => {
    event.preventDefault();
    const seconds = Number(newSeconds);
    if (!Number.isFinite(seconds) || seconds < 0) {
      setError("Enter a marker time of 0 seconds or more.");
      return;
    }
    await update(() => addMeetingMarker(meetingId, Math.round(seconds * 1000), newNote));
    setNewNote("");
  };

  const saveEdit = async (event: FormEvent, markerId: number) => {
    event.preventDefault();
    await update(() => renameMeetingMarker(meetingId, markerId, editNote));
    setEditingId(null);
  };

  const removeMarker = async (markerId: number) => {
    if (editingId === markerId) setEditingId(null);
    await update(() => deleteMeetingMarker(meetingId, markerId));
  };

  return <section className="orca-card" aria-label="Recording markers">
    <h2 className="orca-card-title">Markers</h2>
    {error && <p role="alert">{error}</p>}
    {markers.length > 0 && <ul>{markers.map(([id, ms, note]) => editingId === id ? <li key={id}>
      <form onSubmit={(event) => void saveEdit(event, id)} aria-label={`Edit marker at ${formatMarkerTime(ms)}`}>
        <label>Marker note <input value={editNote} maxLength={MAX_NOTE_LENGTH} onChange={(e) => setEditNote(e.target.value)} /></label>
        <button type="submit">Save</button>
        <button type="button" onClick={() => setEditingId(null)}>Cancel</button>
      </form>
    </li> : <li key={id}>
      <button type="button" onClick={() => onSeek(ms)}>{formatMarkerTime(ms)}</button>{note ? ` — ${note}` : ""}
      {" "}<button type="button" aria-label={`Rename marker at ${formatMarkerTime(ms)}`} onClick={() => { setEditingId(id); setEditNote(note); }}>Rename</button>
      {" "}<button type="button" aria-label={`Delete marker at ${formatMarkerTime(ms)}`} onClick={() => void removeMarker(id)}>Delete</button>
    </li>)}</ul>}
    <form onSubmit={(event) => void addMarker(event)} aria-label="Add marker">
      <label>Time (seconds) <input type="number" min={0} step={1} value={newSeconds} onChange={(e) => setNewSeconds(e.target.value)} /></label>
      <label>Note <input value={newNote} maxLength={MAX_NOTE_LENGTH} onChange={(e) => setNewNote(e.target.value)} /></label>
      <button type="submit">Add marker</button>
    </form>
  </section>;
}
