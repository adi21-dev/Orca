import { useState, type ReactNode } from "react";
import AudioRetentionSettings from "./AudioRetentionSettings";
import LibraryBackupSettings from "./LibraryBackupSettings";
import DiskGuardSettings from "../DiskGuardSettings";
import InstalledModels from "../InstalledModels";
import ProcessingQueue from "../ProcessingQueue";
import RecordingHotkeySettings from "../RecordingHotkeySettings";
import StorageSettingsPanel from "../StorageSettingsPanel";
import TranscriptionSettings from "../TranscriptionSettings";
import { useAppContext, useRecordingState, useUiState } from "../state/AppStoresContext";
import type { SettingsPage } from "../state/stores";
import GeneralSettings from "./settings/GeneralSettings";
import SearchIndexSettings from "./settings/SearchIndexSettings";
import {
  AboutSettings,
  AppearanceSettings,
  AudioSettings,
  ExportDefaultsSettings,
  PrivacySettings,
} from "./settings/SettingsSections";

const PAGES: SettingsPage[] = ["General", "Recording", "Transcription", "Storage and privacy", "Export", "Appearance", "Advanced"];

export default function SettingsView() {
  const { stores } = useAppContext();
  const disabled = useRecordingState((s) => s.isRecording || s.isBusy);
  const page = useUiState((s) => s.settingsPage);
  // Pages mount on their first visit and then stay mounted, so idle startup never loads heavy settings.
  const [visited, setVisited] = useState<ReadonlySet<SettingsPage>>(() => new Set([page]));
  // Adjusts state during render (React's documented pattern) rather than syncing with an effect.
  if (!visited.has(page)) setVisited(new Set([...visited, page]));

  const sections: Record<SettingsPage, ReactNode> = {
    General: <GeneralSettings disabled={disabled} />,
    Recording: <>
      <AudioSettings disabled={disabled} />
      <DiskGuardSettings disabled={disabled} />
      <RecordingHotkeySettings />
    </>,
    Transcription: <>
      <TranscriptionSettings />
      <InstalledModels />
    </>,
    "Storage and privacy": <>
      <StorageSettingsPanel disabled={disabled} />
      <AudioRetentionSettings disabled={disabled} />
      <LibraryBackupSettings disabled={disabled} />
      <PrivacySettings />
    </>,
    Export: <ExportDefaultsSettings />,
    Appearance: <AppearanceSettings />,
    Advanced: <>
      <ProcessingQueue />
      <SearchIndexSettings disabled={disabled} />
      <AboutSettings />
    </>,
  };

  return (
    <section className="preferences">
      <h1>Settings</h1>
      <nav aria-label="Settings sections" className="settings-nav">
        {PAGES.map((name) =>
          <button key={name} type="button" aria-current={page === name ? "page" : undefined}
            onClick={() => stores.ui.setState({ settingsPage: name })}>{name}</button>
        )}
      </nav>
      {PAGES.filter((name) => visited.has(name) || name === page).map((name) => (
        <div key={name} hidden={page !== name} className="settings-page">{sections[name]}</div>
      ))}
    </section>
  );
}
