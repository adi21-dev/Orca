import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { TranscriptDetailDto } from "./api/recorder";

type Link = [version: number, source: string, speaker: string];
type Participant = [name: string, link: Link | null];

export default function MeetingParticipants({ meetingId, detail }: { meetingId: string; detail: TranscriptDetailDto | null }) {
  const [open, setOpen] = useState(false);
  const [participants, setParticipants] = useState<Participant[]>([]);
  const [ready, setReady] = useState(false);
  const [previous, setPrevious] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [link, setLink] = useState<Link | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (!open) return;
    let active = true;
    void invoke<Participant[]>("list_meeting_participants", { meetingId })
      .then((rows) => { if (active) { setReady(true); setParticipants(rows); } })
      .catch((error) => { if (active) setMessage(String(error)); });
    return () => { active = false; };
  }, [open, meetingId, detail]);

  const choices = new Map<string, Link>();
  const version = detail?.selected_version?.id;
  if (detail && version != null) {
    for (const segment of detail.segments) {
      const choice: Link = [version,segment.source,segment.speaker];
      choices.set(JSON.stringify(choice),choice);
    }
  }
  const linkKey = link ? JSON.stringify(link) : "";
  async function save(participant: Participant | null) {
    if (!ready || busy) return;
    setBusy(true); setMessage("");
    try {
      await invoke("update_meeting_participant", {meetingId, previous, participant});
      setParticipants(await invoke<Participant[]>("list_meeting_participants", {meetingId}));
      setPrevious(null); setName(""); setLink(null);
    } catch (error) { setMessage(String(error)); }
    finally { setBusy(false); }
  }

  return <details className="orca-card orca-organize" onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Participants</summary>
    {open && <>
      <ul>{participants.map(([person, speaker]) => <li key={person}>
        {person}{speaker && " · " + speaker[2] + " (" + speaker[1] + ")"}
        {" "}<button type="button" disabled={busy} onClick={() => { setPrevious(person); setName(person); setLink(speaker); }}>Edit participant</button>
      </li>)}</ul>
      <form onSubmit={(e) => { e.preventDefault(); if (name.trim()) void save([name,link]); }}>
        <label>Participant name <input className="orca-input" value={name} maxLength={100} onChange={(e) => setName(e.target.value)} /></label>
        <label>Linked transcript speaker <select className="orca-input" value={linkKey}
          onChange={(e) => setLink(choices.get(e.target.value) ?? null)}>
          <option value="">No link</option>
          {link && !choices.has(linkKey) && <option value={linkKey}>{link[2]} · linked in an earlier transcript</option>}
          {[...choices].map(([key, [, source, speaker]]) => <option key={key} value={key}>{speaker} ({source})</option>)}
        </select></label>
        <button type="submit" disabled={!ready || busy || !name.trim()}>{previous ? "Save participant" : "Add participant"}</button>
        {previous && <>
          <button type="button" disabled={busy} onClick={() => { setPrevious(null); setName(""); setLink(null); }}>Cancel edit</button>
          <button type="button" disabled={busy} onClick={() => {
            if (window.confirm("Remove this participant from the meeting?")) void save(null);
          }}>Remove participant</button>
        </>}
      </form>
      {message && <p role="alert">{message}</p>}
    </>}
  </details>;
}
