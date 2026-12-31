import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import {
  subscribeToDeviceNotice,
  subscribeToDiskWarning,
  subscribeToLiveTranscriptionIncomplete,
  subscribeToLowDiskStop,
  subscribeToRecordingFailure,
  subscribeToRecordingLevels,
  subscribeToRecoveredRecordings,
  takeRecoveryNotice,
  subscribeToRetranscriptionProgress,
  subscribeToSignalWarning,
  subscribeToSleepStop,
  subscribeToTranscripts,
} from "../api/recorder";
import { signalWarningMessage } from "../state/actions";
import { useAppContext } from "../state/AppStoresContext";
import { listenWhileMounted } from "./listenWhileMounted";

const MONITOR_STATUS_ERROR = "Unable to monitor recording status.";
const FAILURE_MESSAGE =
  "Recording stopped unexpectedly. Check your audio devices and available storage; any captured audio may be incomplete.";
const SLEEP_MESSAGE =
  "Recording stopped after sleep or a prolonged interruption. Captured audio may be incomplete; start a new recording to continue.";
const LOW_DISK_MESSAGE =
  "Recording stopped because disk space is low. Free space and check the saved WAV files for missing audio before recording again.";
const RECOVERY_NOTICE =
  "Interrupted recordings were detected or repaired. Check the saved meetings list for details.";
const DISK_WARNING_NOTICE =
  "Disk space is running low. Recording will stop automatically at the configured limit.";

/** Subscribes to backend recorder events for the lifetime of the app shell. */
export function useRecorderEvents() {
  const { stores, actions } = useAppContext();

  useEffect(() => {
    const listeners = [
      listenWhileMounted(() => listen("recording-audio-removed", actions.refreshMeetings)),
      listenWhileMounted(
        () => subscribeToRecordingFailure(() => actions.reportRecordingStopped(FAILURE_MESSAGE)),
        () => actions.setError(MONITOR_STATUS_ERROR),
      ),
      listenWhileMounted(
        () =>
          subscribeToLiveTranscriptionIncomplete(() =>
            stores.recording.setState({ previewWarning: true }),
          ),
        () => actions.setError("Unable to monitor live transcription status."),
      ),
      listenWhileMounted(() =>
        subscribeToRecoveredRecordings(() => {
          actions.setNotice(RECOVERY_NOTICE);
          actions.refreshMeetings();
        }).then((stop) => {
          actions.refreshMeetings();
          return stop;
        }),
      ),
      listenWhileMounted(() =>
        takeRecoveryNotice().then((pending) => {
          if (pending) actions.setNotice(RECOVERY_NOTICE);
          return () => {};
        }),
      ),
      listenWhileMounted(
        () => subscribeToSleepStop(() => actions.reportRecordingStopped(SLEEP_MESSAGE)),
        () => actions.setError(MONITOR_STATUS_ERROR),
      ),
      listenWhileMounted(
        () => subscribeToLowDiskStop(() => actions.reportRecordingStopped(LOW_DISK_MESSAGE)),
        () => actions.setError(MONITOR_STATUS_ERROR),
      ),
      listenWhileMounted(
        () => subscribeToDeviceNotice((message) => actions.setNotice(message)),
        () => actions.setError("Unable to monitor audio device changes."),
      ),
      listenWhileMounted(
        () => subscribeToDiskWarning(() => actions.setNotice(DISK_WARNING_NOTICE)),
        () => actions.setError("Unable to monitor disk space warnings."),
      ),
      listenWhileMounted(
        () => subscribeToRecordingLevels((levels) => stores.recording.setState({ levels })),
        () => actions.setError("Unable to monitor audio levels."),
      ),
      listenWhileMounted(
        () =>
          subscribeToSignalWarning((warning) =>
            actions.setNotice(signalWarningMessage(warning)),
          ),
        () => actions.setError("Unable to monitor audio warnings."),
      ),
      listenWhileMounted(
        () =>
          subscribeToTranscripts((event) =>
            stores.transcript.setState((s) => ({ transcripts: [...s.transcripts, event] })),
          ),
        (err) => actions.setError(`Failed to listen for transcripts: ${String(err)}`),
      ),
      listenWhileMounted(() =>
        subscribeToRetranscriptionProgress((progress) =>
          actions.handleRetranscriptionProgress(progress),
        ),
      ),
    ];
    return () => listeners.forEach((stop) => stop());
  }, [actions, stores]);
}
