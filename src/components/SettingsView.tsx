import DiskGuardSettings from "../DiskGuardSettings";
import InstalledModels from "../InstalledModels";
import ProcessingQueue from "../ProcessingQueue";
import RecordingHotkeySettings from "../RecordingHotkeySettings";
import StorageSettingsPanel from "../StorageSettingsPanel";
import TranscriptionSettings from "../TranscriptionSettings";
import { useRecordingState } from "../state/AppStoresContext";

export default function SettingsView() {
  const disabled = useRecordingState((s) => s.isRecording || s.isBusy);
  return (
    <>
      <StorageSettingsPanel disabled={disabled} />
      <DiskGuardSettings disabled={disabled} />
      <RecordingHotkeySettings />
      <InstalledModels />
      <TranscriptionSettings />
      <ProcessingQueue />
    </>
  );
}
