import { useState } from "react";
import { deletePreviousTranscriptVersion, getMeetingTranscript, saveEditVersion, type TranscriptDetailDto } from "../api/recorder";
import { useAppContext, useTranscriptState } from "../state/AppStoresContext";
import { formatTime } from "../transcriptExport";

type Version = TranscriptDetailDto["versions"][number];
export function versionLabel(version: Version) {
  const name = version.kind === "edit" ? version.reason : version.model_name ?? version.reason;
  return name + " · " + new Date(version.created_at_ms).toLocaleString();
}

export default function VersionHistory({ detail }: { detail: TranscriptDetailDto }) {
  const { stores, actions } = useAppContext();
  const [label, setLabel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [comparison, setComparison] = useState<TranscriptDetailDto | null>(null);
  const segmentSaving = useTranscriptState((s) => s.segmentSaving);
  const { meeting_id: meetingId, selected_version: current } = detail;
  if (!current) return null;
  const currentId = current.id;
  const matchesMeeting = () => stores.meetings.getState().selectedMeetingId === meetingId;
  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    try { await action(); }
    catch (err) { setError(String(err)); }
    finally { setBusy(false); }
  }

  return <details className="orca-organize">
    <summary>Version history</summary>
    <form onSubmit={(e) => {
      e.preventDefault();
      if (!label.trim()) return;
      void run(async () => {
        const id = await saveEditVersion(meetingId, currentId, label);
        if (matchesMeeting()) {
          stores.transcript.setState({ transcriptTab: "final", editingSegment: null, speakerEdit: null });
          await actions.loadTranscript(meetingId, id);
        }
        actions.refreshMeetings();
        setLabel("");
      });
    }}>
      <label>Editing version name <input className="orca-input" value={label} maxLength={100}
        onChange={(e) => setLabel(e.target.value)} /></label>
      <button type="submit" disabled={busy || segmentSaving || !label.trim()}>Save as editing version</button>
    </form>
    {detail.versions.map((version) => <div key={version.id}>
      <span>{versionLabel(version)}{version.id === detail.active_version_id ? " · Active" : ""}</span>{" "}
      <button type="button" disabled={busy || segmentSaving || version.id === currentId}
        onClick={() => void run(async () => {
          const other = await getMeetingTranscript(meetingId, version.id);
          if (other.selected_version?.id !== version.id) throw new Error("Version unavailable");
          setComparison(other);
        })}>Compare</button>{" "}
      <button type="button" disabled={busy || segmentSaving || version.id === detail.active_version_id}
        onClick={() => void run(async () => {
          if (!matchesMeeting()) return;
          stores.transcript.setState({ transcriptTab: version.kind === "live" ? "live" : "final" });
          await actions.selectVersion(version.id);
        })}>Restore as active</button>{" "}
      <button type="button" disabled={busy || segmentSaving || version.id === detail.active_version_id || version.id === currentId}
        onClick={() => {
          if (!window.confirm("Delete this transcript version permanently?")) return;
          void run(async () => {
            await deletePreviousTranscriptVersion(meetingId, version.id);
            const key = JSON.stringify([meetingId, version.id]);
            stores.transcript.setState(({ editHistory }) => {
              const next = { ...editHistory };
              delete next[key];
              return { editHistory: next };
            });
            if (comparison?.selected_version?.id === version.id) setComparison(null);
            if (matchesMeeting()) await actions.loadTranscript(meetingId, currentId);
            actions.refreshMeetings();
          });
        }}>Delete version</button>
    </div>)}
    {comparison?.selected_version && <>
      <button type="button" onClick={() => setComparison(null)}>Close comparison</button>
      <div className="orca-version-comparison">
        {[detail, comparison].map((item) => <section key={item.selected_version?.id}>
          <h3>{item.selected_version && versionLabel(item.selected_version)}</h3>
          {item.segments.map((line) => <p key={line.id}>{formatTime(line.start_ms)} · {line.speaker} · {line.source}<br />{line.text}</p>)}
        </section>)}
      </div>
    </>}
    {error && <p role="alert">{error}</p>}
  </details>;
}
