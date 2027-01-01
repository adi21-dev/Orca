import MeetingsList from "../MeetingsList";
import { useAppContext, useMeetingsState, useRecordingState } from "../state/AppStoresContext";

export default function LibraryView() {
  const { stores, actions } = useAppContext();
  const isRecording = useRecordingState(s => s.isRecording);
  const isBusy = useRecordingState(s => s.isBusy);
  const meetings = useMeetingsState(s => s.meetings);
  const selectedMeetingId = useMeetingsState(s => s.selectedMeetingId);

  return (
    <>
      <div className="library-actions">
        <button type="button" className="orca-btn orca-btn-primary" onClick={actions.openNewRecording} disabled={isBusy || isRecording}>
          New recording
        </button>
      </div>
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
    </>
  );
}
