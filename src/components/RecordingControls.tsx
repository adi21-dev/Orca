import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppContext, useRecordingState, useUiState } from "../state/AppStoresContext";
import { listenWhileMounted } from "../hooks/listenWhileMounted";
import { IconPause, IconPlay, IconStop } from "./Icons";

export default function RecordingControls() {
  const { stores, actions } = useAppContext();
  const paused = useRecordingState((s) => s.isPaused);
  const busy = useRecordingState((s) => s.isBusy);
  const view = useUiState((s) => s.activeView);
  const [elapsed, setElapsed] = useState(0);
  useEffect(() => listenWhileMounted(
    () => listen<number>("recording-position", ({ payload }) => setElapsed(payload)),
    (error) => actions.setError(`Could not track recording time: ${String(error)}`),
  ), [actions]);
  const seconds = Math.floor(elapsed / 1000);
  const time = `${Math.floor(seconds / 3600).toString().padStart(2, "0")}:${Math.floor(seconds / 60) % 60 < 10 ? "0" : ""}${Math.floor(seconds / 60) % 60}:${String(seconds % 60).padStart(2, "0")}`;
  return <section className="session-strip" aria-label="Recording controls">
    <div className="session-state">
      <span className={`recording-dot${paused ? " is-paused" : ""}`} />
      <span>{paused ? "Paused" : "Recording"}</span>
      <time data-testid="recording-elapsed">{time}</time>
    </div>
    <div className="session-actions">
      {view !== "studio" && <button type="button" className="orca-btn orca-btn-sm"
        onClick={() => stores.ui.setState({ activeView: "studio" })}>Return to recording</button>}
      <button type="button" className="orca-btn" disabled={busy} onClick={() => void actions.pauseOrResume()}>
        {paused ? <IconPlay /> : <IconPause />}{paused ? "Resume" : "Pause"}
      </button>
      <button type="button" className="orca-btn orca-btn-stop" disabled={busy} onClick={() => void actions.toggleRecording()}>
        <IconStop />{busy ? "Stop recording · working…" : "Stop recording"}
      </button>
    </div>
  </section>;
}
