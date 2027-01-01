import { useAppContext, useMeetingsState, useRecordingState, useUiState } from "../state/AppStoresContext";
import { IconFolder, IconMic, IconSearch, IconWaveform } from "./Icons";

export default function Sidebar() {
  const { stores, actions } = useAppContext();
  const recording = useRecordingState(s => s.isRecording);
  const paused = useRecordingState(s => s.isPaused);
  const busy = useRecordingState(s => s.isBusy);
  const view = useUiState(s => s.activeView);
  const meetings = useMeetingsState(s => s.meetings);
  const selected = useMeetingsState(s => s.selectedMeetingId);

  return <aside className="rail">
    <div className="rail-intro"><IconWaveform /> Your workspace</div>
    <button type="button" className="rail-new" disabled={busy} onClick={actions.openNewRecording}>
      <IconMic />{recording ? "Current recording" : "New recording"}
    </button>
    <nav aria-label="Primary navigation">
      <button aria-current={view === "studio" ? "page" : undefined}
        onClick={() => stores.ui.setState({ activeView: "studio" })}>
        <IconMic /> Studio {recording && <small className="rail-capture-state">{paused ? "PAUSED" : "RECORDING"}</small>}
      </button>
      <button aria-current={view === "library" ? "page" : undefined}
        onClick={() => stores.ui.setState({ activeView: "library" })}>
        <IconFolder /> Library <small>{meetings.length}</small>
      </button>
      <button aria-current={view === "search" ? "page" : undefined}
        onClick={() => stores.ui.setState({ activeView: "search" })}>
        <IconSearch /> Search
      </button>
    </nav>
    <section aria-label="Recent meetings">
      <h2>Recent meetings</h2>
      {meetings.length === 0 && <p>Your latest recordings will appear here.</p>}
      {meetings.slice(0, 6).map(m => <button key={m.meeting_id} className="rail-recent"
        disabled={busy || recording} title={m.title}
        aria-pressed={selected === m.meeting_id && view === "studio"}
        onClick={() => actions.selectMeeting(m.meeting_id)}>
        <span>{m.title}</span>
        <time>{new Date(m.start_time_ms).toLocaleString(undefined, {month:"short", day:"numeric", hour:"numeric", minute:"2-digit"})}</time>
      </button>)}
    </section>
    <button aria-current={view === "settings" ? "page" : undefined}
      onClick={() => stores.ui.setState({ activeView: "settings", settingsPage: "General" })}>
      <svg aria-hidden="true" width="17" height="17" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6">
        <path d="M2 6h5m4 0h7M2 14h9m4 0h3"/><circle cx="9" cy="6" r="2"/><circle cx="13" cy="14" r="2"/>
      </svg> Settings
    </button>
  </aside>;
}
