import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useAppContext, useRecordingState } from "../state/AppStoresContext";
import { listenWhileMounted } from "../hooks/listenWhileMounted";
import { IconClose, IconWaveform } from "./Icons";

export default function TitleBar() {
  const { actions } = useAppContext();
  const recording = useRecordingState((s) => s.isRecording);
  const [maximized, setMaximized] = useState(false);
  const [focused, setFocused] = useState(true);
  const native = isTauri();
  useEffect(() => {
    if (!native) return;
    let active = true;
    const window = getCurrentWindow();
    const report = (error: unknown) => actions.setError(`Could not read window state: ${String(error)}`);
    const update = () => {
      void window.isMaximized().then((value) => { if (active) setMaximized(value); }).catch(report);
    };
    update();
    void window.isFocused().then((value) => { if (active) setFocused(value); }).catch(report);
    const stopResize = listenWhileMounted(() => window.onResized(update), report);
    const stopFocus = listenWhileMounted(() => window.onFocusChanged(({ payload }) => setFocused(payload)), report);
    return () => { active = false; stopResize(); stopFocus(); };
  }, [native, actions]);
  async function control(action: "minimize" | "toggleMaximize" | "close") {
    try {
      await getCurrentWindow()[action]();
    } catch (error) {
      actions.setError(`Could not ${action === "toggleMaximize" ? "resize" : action} window: ${String(error)}`);
    }
  }
  return <header className={`title-bar${focused ? "" : " is-inactive"}`}>
    <div className="title-drag" data-tauri-drag-region>
      <span className="title-brand" data-tauri-drag-region><IconWaveform /> Orca</span>
      <span className="title-context" data-tauri-drag-region>Local meeting recorder</span>
    </div>
    <div className="window-controls">
      <button type="button" disabled={!native} aria-label="Minimize window" onClick={() => void control("minimize")}>
        <svg aria-hidden="true" width="12" height="12" viewBox="0 0 12 12"><path d="M1 6h10" stroke="currentColor" /></svg>
      </button>
      <button type="button" disabled={!native} aria-label={maximized ? "Restore window" : "Maximize window"} onClick={() => void control("toggleMaximize")}>
        <svg aria-hidden="true" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor">
          {maximized ? <path d="M3 3V1h8v8H9M1 3h8v8H1z" /> : <rect x="1.5" y="1.5" width="9" height="9" />}
        </svg>
      </button>
      <button type="button" disabled={!native} className="window-close" aria-label="Close window"
        title={recording ? "Hide to tray; recording continues" : "Close window"} onClick={() => void control("close")}><IconClose size={16} /></button>
    </div>
  </header>;
}
