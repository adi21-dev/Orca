import { useEffect, useRef } from "react";
import RetranscribeModal from "./RetranscribeModal";
import type { RecordingPlayerHandle } from "./RecordingPlayer";
import SettingsView from "./components/SettingsView";
import Sidebar from "./components/Sidebar";
import StudioView from "./components/StudioView";
import { useRecorderEvents } from "./hooks/useRecorderEvents";
import { useRecordingControls } from "./hooks/useRecordingControls";
import { useSearchHitNavigation } from "./hooks/useSearchHitNavigation";
import { AppStoresProvider, useAppContext, useMeetingsState, useUiState } from "./state/AppStoresContext";

function AppShell() {
  const { stores, actions } = useAppContext();
  const playerRef = useRef<RecordingPlayerHandle | null>(null);
  const activeView = useUiState((s) => s.activeView);
  const isRetranscribeOpen = useMeetingsState((s) => s.isRetranscribeOpen);
  const retranscribeProgress = useMeetingsState((s) => s.retranscribeProgress);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);

  useRecorderEvents();
  useRecordingControls();
  useSearchHitNavigation(playerRef);

  useEffect(() => {
    actions.loadDevices();
  }, [actions]);

  useEffect(() => {
    void actions.refreshModelAvailability();
  }, [actions, activeView]);

  return (
    <div className="orca-shell">
      <Sidebar />

      <main className="orca-main">
        {activeView === "settings" ? <SettingsView /> : <StudioView playerRef={playerRef} />}
      </main>

      {selectedMeetingId && (
        <RetranscribeModal
          meetingId={selectedMeetingId}
          isOpen={isRetranscribeOpen}
          progress={retranscribeProgress}
          onClose={() => stores.meetings.setState({ isRetranscribeOpen: false })}
          onStarted={actions.handleRetranscribeStarted}
        />
      )}
    </div>
  );
}

function App() {
  return (
    <AppStoresProvider>
      <AppShell />
    </AppStoresProvider>
  );
}

export default App;
