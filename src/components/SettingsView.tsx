import { useState } from "react";
import AudioRetentionSettings from "./AudioRetentionSettings";
import LibraryBackupSettings from "./LibraryBackupSettings";
import DiskGuardSettings from "../DiskGuardSettings";
import InstalledModels from "../InstalledModels";
import ProcessingQueue from "../ProcessingQueue";
import RecordingHotkeySettings from "../RecordingHotkeySettings";
import StorageSettingsPanel from "../StorageSettingsPanel";
import TranscriptionSettings from "../TranscriptionSettings";
import { useRecordingState } from "../state/AppStoresContext";
import GeneralSettings from "./settings/GeneralSettings";
import {
  AboutSettings,
  AppearanceSettings,
  AudioSettings,
  ExportDefaultsSettings,
  PrivacySettings,
} from "./settings/SettingsSections";

const PAGES = ["General", "Storage", "Recording", "Audio", "Transcription", "Export", "Appearance", "Queue", "Privacy", "About"] as const;
type SettingsPage = (typeof PAGES)[number];

export default function SettingsView() {
  const disabled = useRecordingState((s) => s.isRecording || s.isBusy);
  const [page, setPage] = useState<SettingsPage>("Storage");
  return (
    <section className="preferences">
      <h1>Settings</h1>
      <nav aria-label="Settings sections">
        {PAGES.map(name =>
          <button key={name} aria-pressed={page === name} onClick={() => setPage(name)}>{name}</button>
        )}
      </nav>
      <div hidden={page !== "General"}><GeneralSettings disabled={disabled} /></div>
      <div hidden={page !== "Storage"}>
        <StorageSettingsPanel disabled={disabled} />
        <AudioRetentionSettings disabled={disabled} />
        <LibraryBackupSettings disabled={disabled} />
      </div>
      <div hidden={page !== "Recording"}>
        <RecordingHotkeySettings />
        <DiskGuardSettings disabled={disabled} />
      </div>
      <div hidden={page !== "Audio"}><AudioSettings disabled={disabled} /></div>
      <div hidden={page !== "Transcription"}>
        <TranscriptionSettings />
        <InstalledModels />
      </div>
      <div hidden={page !== "Export"}><ExportDefaultsSettings /></div>
      <div hidden={page !== "Appearance"}><AppearanceSettings /></div>
      <div hidden={page !== "Queue"}><ProcessingQueue /></div>
      <div hidden={page !== "Privacy"}><PrivacySettings /></div>
      <div hidden={page !== "About"}><AboutSettings /></div>
    </section>
  );
}
