import LibraryView from "./components/LibraryView";
import KeyboardShortcuts from "./components/KeyboardShortcuts";
import OnboardingCard from "./components/OnboardingCard";
import { useEffect, useRef } from "react";
import RetranscribeModal from "./RetranscribeModal";
import type { RecordingPlayerHandle } from "./RecordingPlayer";
import SettingsView from "./components/SettingsView";
import SearchView from "./components/SearchView";
import Sidebar from "./components/Sidebar";
import StatusBanners from "./components/StatusBanners";
import StudioView from "./components/StudioView";
import { useRecorderEvents } from "./hooks/useRecorderEvents";
import { useRecordingControls } from "./hooks/useRecordingControls";
import { useSearchHitNavigation } from "./hooks/useSearchHitNavigation";
import { AppStoresProvider, useAppContext, useMeetingsState, useUiState } from "./state/AppStoresContext";
import { applyThemePreference, readThemePreference } from "./theme";
import { applyAppearance, readDensity, readFontSize } from "./preferences";

function AppShell() {
  const { stores, actions } = useAppContext();
  const mainRef = useRef<HTMLElement>(null);
  const playerRef = useRef<RecordingPlayerHandle | null>(null);
  const activeView = useUiState((s) => s.activeView);
  const isRetranscribeOpen = useMeetingsState((s) => s.isRetranscribeOpen);
  const retranscribeProgress = useMeetingsState((s) => s.retranscribeProgress);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);

  useEffect(() => {
    if (mainRef.current) mainRef.current.scrollTop = 0;
  }, [activeView, selectedMeetingId]);

  useEffect(() => {
    applyThemePreference(readThemePreference());
    applyAppearance(readDensity(), readFontSize());
  }, []);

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

      <main ref={mainRef} className="orca-main">
        <StatusBanners />
        <div hidden={activeView !== "library"}><LibraryView /></div>
        <div hidden={activeView !== "search"}><SearchView /></div>
        {activeView === "settings" && <SettingsView />}
        <div hidden={activeView !== "studio"}><StudioView playerRef={playerRef} /></div>
      </main>

      <OnboardingCard />
      <KeyboardShortcuts />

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
