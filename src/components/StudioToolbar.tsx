import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import ActiveRecordingMetadata from "../ActiveRecordingMetadata";
import { useAppContext, useRecordingState } from "../state/AppStoresContext";
import { IconMic, IconPause, IconPlay, IconSpeaker, IconStop } from "./Icons";

function formatElapsed(ms: number): string {
  const totalSeconds = Math.floor(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = String(totalSeconds % 60).padStart(2, "0");
  return hours > 0
    ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}`
    : `${minutes}:${seconds}`;
}

// Mounted only while recording, so each session starts from zero.
// The backend reports active (unpaused) capture time, so the timer holds during pauses.
function ElapsedTimer() {
  const [elapsedMs, setElapsedMs] = useState(0);
  useEffect(() => {
    const subscription = listen<number>("recording-position", ({ payload }) => {
      setElapsedMs(payload);
    });
    return () => {
      void subscription.then((stop) => stop(), () => {});
    };
  }, []);
  return (
    <span className="orca-hint" aria-live="off" data-testid="recording-elapsed">
      {formatElapsed(elapsedMs)}
    </span>
  );
}

export default function StudioToolbar() {
  const { stores, actions } = useAppContext();
  const isRecording = useRecordingState((s) => s.isRecording);
  const isPaused = useRecordingState((s) => s.isPaused);
  const isBusy = useRecordingState((s) => s.isBusy);
  const isLoadingDevices = useRecordingState((s) => s.isLoadingDevices);
  const deviceError = useRecordingState((s) => s.deviceError);
  const micDevices = useRecordingState((s) => s.micDevices);
  const sysDevices = useRecordingState((s) => s.sysDevices);
  const selectedMic = useRecordingState((s) => s.selectedMic);
  const selectedSys = useRecordingState((s) => s.selectedSys);
  const levels = useRecordingState((s) => s.levels);
  const markerNote = useRecordingState((s) => s.markerNote);
  const markerBusy = useRecordingState((s) => s.markerBusy);

  return (
    <header className="orca-topbar">
      {!isRecording && isLoadingDevices && (
        <p className="orca-hint">Loading audio devices...</p>
      )}

      {!isRecording && deviceError && (
        <div className="orca-banner orca-banner-error" style={{ flex: 1 }}>
          <span>{deviceError}</span>
          <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.loadDevices()}>
            Retry device loading
          </button>
        </div>
      )}

      {!isRecording &&
        !isLoadingDevices &&
        !deviceError &&
        micDevices.length === 0 &&
        sysDevices.length === 0 && (
          <p className="orca-hint">No audio devices available.</p>
        )}

      {!isRecording &&
        !isLoadingDevices &&
        !deviceError &&
        (micDevices.length > 0 || sysDevices.length > 0) && (
          <div className="orca-devices">
            <div className="orca-field">
              <label htmlFor="orca-mic-select" className="orca-label">
                <IconMic size={13} />
                Microphone Input
              </label>
              <select
                id="orca-mic-select"
                className="orca-select"
                value={selectedMic}
                onChange={(e) => stores.recording.setState({ selectedMic: e.target.value })}
              >
                <option value="@default">Follow Windows default</option>
                {micDevices.map((d) => (
                  <option key={d.id} value={d.id}>
                    {d.name} {d.is_default ? "(Default)" : ""}
                  </option>
                ))}
              </select>
            </div>

            <div className="orca-field">
              <label htmlFor="orca-sys-select" className="orca-label">
                <IconSpeaker size={13} />
                System Audio (Loopback)
              </label>
              <select
                id="orca-sys-select"
                className="orca-select"
                value={selectedSys}
                onChange={(e) => stores.recording.setState({ selectedSys: e.target.value })}
              >
                <option value="@default">Follow Windows default</option>
                {sysDevices.map((d) => (
                  <option key={d.id} value={d.id}>
                    {d.name} {d.is_default ? "(Default)" : ""}
                  </option>
                ))}
              </select>
            </div>
          </div>
        )}

      {isRecording && (
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <div className={`orca-live-pill${isPaused ? " is-paused" : ""}`}>
            <span className="orca-live-dot" />
            <span>{isPaused ? "Session Paused" : "Capturing Dual Streams"}</span>
          </div>
          <ElapsedTimer />
          <span className="orca-hint">Native WAV originals are retained; playback audio is compressed on stop</span>
        </div>
      )}

      {isRecording && <div className="orca-devices" aria-label="Audio levels">
        <label>Microphone <meter aria-label="Microphone level" min={0} max={1} value={levels[0]} /></label>
        <label>System audio <meter aria-label="System audio level" min={0} max={1} value={levels[1]} /></label>
      </div>}

      <div className="orca-actions">
        <button
          type="button"
          onClick={() => void actions.toggleRecording()}
          disabled={isBusy || isLoadingDevices || !selectedMic || !selectedSys}
          className={`orca-btn ${isRecording ? "orca-btn-stop" : "orca-btn-record"}`}
        >
          {isRecording ? <IconStop size={14} /> : <IconMic size={15} />}
          {isRecording ? "Stop Recording" : "Start Recording"}
        </button>

        {isRecording && (
          <button
            type="button"
            onClick={() => void actions.pauseOrResume()}
            disabled={isBusy}
            className="orca-btn orca-btn-pause"
          >
            {isPaused ? <IconPlay size={14} /> : <IconPause size={14} />}
            {isPaused ? "Resume" : "Pause"}
          </button>
        )}
      </div>
      {isRecording && <ActiveRecordingMetadata />}
      {isRecording && <form onSubmit={(event) => { event.preventDefault(); void actions.addMarker(); }}>
        <label htmlFor="marker-note">Marker note (optional)</label>{" "}
        <input id="marker-note" className="orca-input" maxLength={500} value={markerNote} onChange={(event) => stores.recording.setState({ markerNote: event.target.value })} disabled={markerBusy} />{" "}
        <button type="submit" className="orca-btn orca-btn-sm" disabled={markerBusy || isBusy}>Add marker</button>
      </form>}
    </header>
  );
}
