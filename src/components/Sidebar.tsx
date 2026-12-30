import MeetingNotes from "../MeetingNotes";
import MeetingsList from "../MeetingsList";
import { useAppContext, useMeetingsState, useRecordingState, useUiState } from "../state/AppStoresContext";
import { findSelectedMeeting } from "../state/transcriptView";
import { IconFolder, IconTranscript, IconWaveform } from "./Icons";

export default function Sidebar() {
  const { stores, actions } = useAppContext();
  const isRecording = useRecordingState((s) => s.isRecording);
  const isPaused = useRecordingState((s) => s.isPaused);
  const isBusy = useRecordingState((s) => s.isBusy);
  const activeView = useUiState((s) => s.activeView);
  const meetings = useMeetingsState((s) => s.meetings);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const selectedMeeting = useMeetingsState(findSelectedMeeting);
  const editingTitle = useMeetingsState((s) => s.editingTitle);
  const titleDraft = useMeetingsState((s) => s.titleDraft);
  const savingTitle = useMeetingsState((s) => s.savingTitle);

  return (
    <aside className="orca-sidebar">
      <div className="orca-brand">
        <div className="orca-brand-left">
          <div className="orca-brand-mark">
            <IconWaveform size={18} />
          </div>
          <div>
            <h1 className="orca-brand-title">Orca</h1>
            <div className="orca-brand-sub">Local Meeting Studio</div>
          </div>
        </div>
        {isRecording && (
          <div className={`orca-live-pill${isPaused ? " is-paused" : ""}`}>
            <span className="orca-live-dot" />
            <span>{isPaused ? "PAUSED" : "RECORDING"}</span>
          </div>
        )}
      </div>

      <nav className="orca-nav" aria-label="Primary navigation">
        <button
          type="button"
          className={`orca-nav-btn${activeView === "studio" ? " is-active" : ""}`}
          onClick={() => stores.ui.setState({ activeView: "studio" })}
        >
          <IconTranscript size={16} />
          <span>Studio &amp; Transcripts</span>
        </button>
        <button
          type="button"
          className={`orca-nav-btn${activeView === "settings" ? " is-active" : ""}`}
          onClick={() => stores.ui.setState({ activeView: "settings" })}
        >
          <IconFolder size={16} />
          <span>Storage Settings</span>
        </button>
      </nav>

      {selectedMeeting && !isRecording && (
        <div className="orca-meeting-rename">
          {editingTitle ? (
            <form
              onSubmit={(event) => {
                event.preventDefault();
                void actions.saveTitle();
              }}
            >
              <label htmlFor="meeting-title">Meeting title</label>
              <input
                id="meeting-title"
                value={titleDraft}
                maxLength={200}
                onChange={(event) => stores.meetings.setState({ titleDraft: event.target.value })}
                autoFocus
                disabled={savingTitle}
              />
              <button type="submit" disabled={savingTitle || !titleDraft.trim()}>
                Save
              </button>
              <button
                type="button"
                disabled={savingTitle}
                onClick={() => stores.meetings.setState({ editingTitle: false })}
              >
                Cancel
              </button>
            </form>
          ) : (
            <button
              type="button"
              className="orca-btn orca-btn-sm"
              onClick={() => actions.startTitleEdit()}
            >
              Rename meeting
            </button>
          )}
        </div>
      )}
      {selectedMeeting && !isRecording && (
        <MeetingNotes key={selectedMeeting.meeting_id} meetingId={selectedMeeting.meeting_id} />
      )}
      <MeetingsList
        meetings={meetings}
        selectedMeetingId={selectedMeetingId}
        onSelect={(meetingId) => actions.selectMeeting(meetingId)}
        onOpenHit={(hit) => actions.selectMeeting(hit.meeting_id, hit)}
        onRefresh={() => actions.refreshMeetings()}
        onTrashed={() => {
          stores.meetings.setState({ selectedMeetingId: null, pendingSearchHit: null, isRetranscribeOpen: false });
          stores.transcript.setState({ transcripts: [], transcriptDetail: null, editingSegment: null });
        }}
        disabled={isBusy || isRecording}
      />
    </aside>
  );
}
