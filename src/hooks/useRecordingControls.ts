import { useEffect } from "react";
import { subscribeToRecordingControl } from "../api/recorder";
import { useAppContext } from "../state/AppStoresContext";
import { listenWhileMounted } from "./listenWhileMounted";

/** Routes global recording hotkeys/controls to the recording actions. */
export function useRecordingControls() {
  const { actions } = useAppContext();

  useEffect(
    () =>
      listenWhileMounted(
        () => subscribeToRecordingControl((action) => actions.handleRecordingControl(action)),
        () => actions.setError("Unable to connect recording controls."),
      ),
    [actions],
  );
}
