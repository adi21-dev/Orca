import MeetingNotes from "../MeetingNotes";
import { useAppContext, useMeetingsState } from "../state/AppStoresContext";
import { findSelectedMeeting } from "../state/transcriptView";

export default function MeetingTools() {
  const { stores, actions } = useAppContext();
  const selectedMeeting = useMeetingsState(findSelectedMeeting);
  const editingTitle = useMeetingsState((s) => s.editingTitle);
  const titleDraft = useMeetingsState((s) => s.titleDraft);
  const savingTitle = useMeetingsState((s) => s.savingTitle);

  if (!selectedMeeting) return null;
  return <>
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
        <MeetingNotes key={selectedMeeting.meeting_id} meetingId={selectedMeeting.meeting_id} />
  </>;
}
