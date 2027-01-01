import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openMeetingFolder } from "./api/recorder";

interface Usage {
  id: string;
  title: string;
  trashed: boolean;
  native_bytes: number;
  playback_bytes: number;
  snapshot_bytes: number;
  metadata_bytes: number;
  error: string | null;
}

function size(bytes: number): string {
  if (!bytes) return "—";
  if (bytes >= 1024 ** 3) return (bytes / 1024 ** 3).toFixed(2) + " GiB";
  if (bytes >= 1024 ** 2) return (bytes / 1024 ** 2).toFixed(1) + " MiB";
  if (bytes >= 1024) return (bytes / 1024).toFixed(1) + " KiB";
  return bytes + " B";
}

export default function MeetingStorageCleanup({ disabled }: { disabled: boolean }) {
  const [rows, setRows] = useState<Usage[] | null>(null);
  const [visible, setVisible] = useState(20);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  async function measure() {
    setBusy(true); setMessage("");
    try { setRows(await invoke<Usage[]>("get_meeting_storage_usage")); }
    catch (error) { setMessage(String(error)); }
    finally { setBusy(false); }
  }

  async function remove(meeting: Usage) {
    if (disabled || busy ||
      !window.confirm("Permanently delete local audio for “" + meeting.title + "”? Its transcripts, notes, and markers will stay.")) return;
    setBusy(true); setMessage("");
    try {
      await invoke("delete_meeting_audio", { meetingId: meeting.id });
      setRows(await invoke<Usage[]>("get_meeting_storage_usage"));
      setMessage("Audio removed. Transcript history and meeting details were kept.");
    } catch (err) { setMessage(String(err)); }
    finally { setBusy(false); }
  }

  async function open(meeting: Usage) {
    setMessage("");
    try { await openMeetingFolder(meeting.id); }
    catch (error) { setMessage(String(error)); }
  }

  return <details className="orca-organize">
    <summary>Meeting storage and audio cleanup</summary>
    <button type="button" className="orca-btn orca-btn-sm" disabled={disabled || busy}
      onClick={() => void measure()}>{rows ? "Refresh meeting sizes" : "Measure meetings"}</button>
    {busy && <p role="status">Working with meeting storage…</p>}
    {rows?.length === 0 && <p>No saved meetings.</p>}
    {!!rows?.length && <>
      <p>Largest first. Shared database storage and app caches are excluded. Transcript size is the size of the recovery snapshot.</p>
      <div className="orca-storage-table">
        <table>
          <thead><tr><th>Meeting</th><th>Total</th><th>Native audio</th><th>Playback audio</th><th>Transcript snapshot</th><th>Other files</th><th>Actions</th></tr></thead>
          <tbody>{rows.slice(0,visible).map((row) => {
            const total = row.native_bytes + row.playback_bytes + row.snapshot_bytes + row.metadata_bytes;
            return <tr key={row.id}>
              <th scope="row">{row.title}{row.trashed ? " (Trash)" : ""}</th>
              {row.error ? <td colSpan={6}>{row.error}</td> : <>
                {Object.entries({ total, native: row.native_bytes, playback: row.playback_bytes, snapshot: row.snapshot_bytes, metadata: row.metadata_bytes }).map(([column, bytes]) => <td key={column}>{size(bytes)}</td>)}
                <td>
                  <button type="button" className="orca-btn orca-btn-sm" disabled={busy}
                    onClick={() => void open(row)}>Open folder</button>{" "}
                  {row.trashed ? "Use Trash" : <button type="button" className="orca-btn orca-btn-sm"
                    disabled={disabled || busy || row.native_bytes + row.playback_bytes === 0}
                    onClick={() => void remove(row)}>Delete audio only</button>}
                </td>
              </>}
            </tr>;
          })}</tbody>
        </table>
      </div>
      {rows.length > visible && <button type="button" onClick={() => setVisible(visible + 20)}>Show more meetings</button>}
    </>}
    {message && <p role="status">{message}</p>}
  </details>;
}
