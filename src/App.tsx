import LibraryView from "./components/LibraryView";
import KeyboardShortcuts from "./components/KeyboardShortcuts";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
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
import { AppStoresProvider, useAppContext, useMeetingsState, useRecordingState, useUiState } from "./state/AppStoresContext";
import { applyThemePreference, readThemePreference } from "./theme";
import { applyAppearance, readDensity, readFontSize } from "./preferences";
import TitleBar from "./components/TitleBar";
import RecordingControls from "./components/RecordingControls";

function AppShell() {
  const { stores, actions } = useAppContext();
  const mainRef = useRef<HTMLElement>(null);
  const playerRef = useRef<RecordingPlayerHandle | null>(null);
  const activeView = useUiState((s) => s.activeView);
  const isRetranscribeOpen = useMeetingsState((s) => s.isRetranscribeOpen);
  const retranscribeProgress = useMeetingsState((s) => s.retranscribeProgress);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const recording = useRecordingState((s) => s.isRecording);
  const scrollScope = activeView === "studio" ? `studio:${selectedMeetingId ?? ""}` : activeView;
  const scrollPositionsRef = useRef<Record<string, number>>({});
  const scrollScopeRef = useRef(scrollScope);

  useLayoutEffect(() => {
    scrollScopeRef.current = scrollScope;
    if (mainRef.current) mainRef.current.scrollTop = scrollPositionsRef.current[scrollScope] ?? 0;
  }, [scrollScope]);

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

  const [settingsOpened, setSettingsOpened] = useState(activeView === "settings");
  // Adjusts state during render so the settings tree mounts on first visit and then stays mounted.
  if (activeView === "settings" && !settingsOpened) setSettingsOpened(true);

  return (
    <div className="orca-shell">
      <a className="skip-link" href="#workspace">Skip to workspace</a>
      <TitleBar />
      <Sidebar />

      <div className="workspace">
        {recording && <RecordingControls />}
        <div className="workspace-feedback"><StatusBanners /></div>
      <main id="workspace" tabIndex={-1} ref={mainRef} className="orca-main"
        onScroll={() => { if (mainRef.current) scrollPositionsRef.current[scrollScopeRef.current] = mainRef.current.scrollTop; }}>
        <div hidden={activeView !== "library"}><LibraryView /></div>
        <div hidden={activeView !== "search"}><SearchView /></div>
        <div hidden={activeView !== "settings"}>{settingsOpened && <SettingsView />}</div>
        <div hidden={activeView !== "studio"}><StudioView playerRef={playerRef} /></div>
      </main>
      </div>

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
