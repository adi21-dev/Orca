import { useState } from "react";
import DiskGuardSettings from "../DiskGuardSettings";
import InstalledModels from "../InstalledModels";
import ProcessingQueue from "../ProcessingQueue";
import RecordingHotkeySettings from "../RecordingHotkeySettings";
import StorageSettingsPanel from "../StorageSettingsPanel";
import TranscriptionSettings from "../TranscriptionSettings";
import { useRecordingState } from "../state/AppStoresContext";

export default function SettingsView() {
  const disabled = useRecordingState((s) => s.isRecording || s.isBusy);
  const [page, setPage] = useState("Storage");
  return (
    <section className="preferences">
      <h1>Settings</h1>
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
