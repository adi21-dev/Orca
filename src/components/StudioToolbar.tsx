import ActiveRecordingMetadata from "../ActiveRecordingMetadata";
import { useAppContext, useRecordingState, useUiState } from "../state/AppStoresContext";
import { IconMic, IconSpeaker } from "./Icons";

export default function StudioToolbar() {
  const { stores, actions } = useAppContext();
  const recording = useRecordingState((s) => s.isRecording);
  const busy = useRecordingState((s) => s.isBusy);
  const loading = useRecordingState((s) => s.isLoadingDevices);
  const error = useRecordingState((s) => s.deviceError);
  const microphones = useRecordingState((s) => s.micDevices);
  const systems = useRecordingState((s) => s.sysDevices);
  const mic = useRecordingState((s) => s.selectedMic);
  const system = useRecordingState((s) => s.selectedSys);
  const levels = useRecordingState((s) => s.levels);
  const markerNote = useRecordingState((s) => s.markerNote);
  const markerBusy = useRecordingState((s) => s.markerBusy);
  const hasModel = useUiState((s) => s.hasTranscriptionModel);

  if (recording) return <section className="capture-support" aria-label="Recording information">
    <div className="source-levels" aria-label="Audio levels">
      <label><IconMic /> Microphone <meter aria-label="Microphone level" min={0} max={1} value={levels[0]} /></label>
      <label><IconSpeaker /> System audio <meter aria-label="System audio level" min={0} max={1} value={levels[1]} /></label>
    </div>
    <div className="capture-tools">
      <ActiveRecordingMetadata />
      <form className="marker-form" onSubmit={(event) => { event.preventDefault(); void actions.addMarker(); }}>
        <button type="submit" className="orca-btn" disabled={markerBusy || busy}>{markerBusy ? "Adding marker…" : "Add marker"}</button>
        <details className="marker-detail">
          <summary>Marker note</summary>
          <label htmlFor="marker-note">Marker note (optional)</label>
          <input id="marker-note" className="orca-input" maxLength={500} value={markerNote}
            onChange={(event) => stores.recording.setState({ markerNote: event.target.value })} disabled={markerBusy || busy} />
        </details>
      </form>
    </div>
    <details className="capture-detail"><summary>How your audio is saved</summary>
      <p>Native WAV originals are retained. Playback audio is compressed after you stop. Closing the window keeps an active recording running in the tray.</p>
    </details>
  </section>;

  return <section className="recording-setup" aria-label="Recording setup">
    <div className="setup-header"><h2>Audio inputs</h2><span className="muted">Captured together, saved locally</span></div>
    {loading && <p className="orca-hint" role="status">Loading audio devices...</p>}
    {error && <div className="orca-banner orca-banner-error" role="alert">
      <span>{error}</span><button type="button" className="orca-btn" onClick={actions.loadDevices}>Retry device loading</button>
    </div>}
    {!loading && !error && microphones.length === 0 && systems.length === 0 && <p className="orca-hint">No audio devices available.</p>}
    {!loading && !error && (microphones.length > 0 || systems.length > 0) && <div className="orca-devices">
      <div className="orca-field">
        <label htmlFor="orca-mic-select" className="orca-label"><IconMic />Microphone Input</label>
        <select id="orca-mic-select" value={mic} disabled={busy} onChange={(event) => stores.recording.setState({ selectedMic: event.target.value })}>
          <option value="@default">Follow Windows default</option>
          {microphones.map((device) => <option key={device.id} value={device.id}>{device.name}{device.is_default ? " (Default)" : ""}</option>)}
        </select>
        <p className="field-hint">Your voice</p>
      </div>
      <div className="orca-field">
        <label htmlFor="orca-sys-select" className="orca-label"><IconSpeaker />System audio</label>
        <select id="orca-sys-select" value={system} disabled={busy} onChange={(event) => stores.recording.setState({ selectedSys: event.target.value })}>
          <option value="@default">Follow Windows default</option>
          {systems.map((device) => <option key={device.id} value={device.id}>{device.name}{device.is_default ? " (Default)" : ""}</option>)}
        </select>
        <p className="field-hint">Sound from calls and apps</p>
      </div>
    </div>}
    <div className="setup-footer">
      <p className="model-readiness" role="status">{hasModel === null ? "Checking transcription models…" : hasModel
        ? "Transcription model installed · live preview follows Transcription settings" : "Audio recording only — no transcription model installed"}</p>
      <button type="button" className="orca-btn orca-btn-record" disabled={busy || loading || Boolean(error) || !mic || !system}
        onClick={() => void actions.toggleRecording()}><IconMic />{busy ? "Start recording · working…" : "Start recording"}</button>
    </div>
    <details className="advanced-recording">
      <summary>Advanced recording options</summary>
      <p>Configure default devices, disk safeguards, shortcuts, and transcription before your next recording</p>
      <button type="button" className="orca-btn" onClick={() => stores.ui.setState({ activeView: "settings", settingsPage: "Recording" })}>Recording settings</button>
      <button type="button" className="orca-btn" onClick={actions.openModelSettings}>Transcription settings</button>
    </details>
  </section>;
}
