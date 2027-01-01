import MeetingNotes from "../MeetingNotes";
import { useMeetingsState } from "../state/AppStoresContext";
import { findSelectedMeeting } from "../state/transcriptView";

export default function MeetingTools() {
  const selectedMeeting = useMeetingsState(findSelectedMeeting);

  if (!selectedMeeting) return null;
  return <MeetingNotes key={selectedMeeting.meeting_id} meetingId={selectedMeeting.meeting_id} />;
}
