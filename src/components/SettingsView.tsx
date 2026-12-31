import { useState } from "react";
import DiskGuardSettings from "../DiskGuardSettings";
import InstalledModels from "../InstalledModels";
import ProcessingQueue from "../ProcessingQueue";
import RecordingHotkeySettings from "../RecordingHotkeySettings";
import StorageSettingsPanel from "../StorageSettingsPanel";
import TranscriptionSettings from "../TranscriptionSettings";
import { useRecordingState } from "../state/AppStoresContext";
import {
  applyThemePreference,
  readThemePreference,
  writeThemePreference,
  type ThemePreference,
} from "../theme";

export default function SettingsView() {
  const disabled = useRecordingState((s) => s.isRecording || s.isBusy);
  const [page, setPage] = useState("Storage");
  const [theme, setTheme] = useState<ThemePreference>(readThemePreference);
  const changeTheme = (next: ThemePreference) => {
    setTheme(next);
    writeThemePreference(next);
    applyThemePreference(next);
  };
  return (
    <section className="preferences">
      <h1>Settings</h1>
      <label>
        Appearance{" "}
        <select value={theme} onChange={(event) => changeTheme(event.target.value as ThemePreference)}>
          <option value="system">System</option>
          <option value="light">Light</option>
          <option value="dark">Dark</option>
        </select>
      </label>
      <nav aria-label="Settings sections">
        {["Storage", "Recording", "Transcription", "Queue"].map(name =>
          <button key={name} aria-pressed={page === name} onClick={() => setPage(name)}>{name}</button>
        )}
      </nav>
      <div hidden={page !== "Storage"}><StorageSettingsPanel disabled={disabled} /></div>
      <div hidden={page !== "Recording"}>
        <RecordingHotkeySettings />
        <DiskGuardSettings disabled={disabled} />
      </div>
      <div hidden={page !== "Transcription"}>
        <TranscriptionSettings />
        <InstalledModels />
      </div>
      <div hidden={page !== "Queue"}><ProcessingQueue /></div>
    </section>
  );
}
