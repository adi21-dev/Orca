import type { MeetingSummaryDto, TranscriptDetailDto } from "../api/recorder";
import type { MeetingsState, TranscriptTab } from "./stores";

export interface TranscriptView {
  savedVersions: TranscriptDetailDto["versions"];
  activeVersion: TranscriptDetailDto["selected_version"];
  displayedTab: TranscriptTab;
  displayedVersions: TranscriptDetailDto["versions"];
  showTranscript: boolean;
}

/** Which saved versions and tab are shown for the selected meeting. */
export function deriveTranscriptView(
  detail: TranscriptDetailDto | null,
  selectedMeetingId: string | null,
  transcriptTab: TranscriptTab | null,
  isRecording: boolean,
): TranscriptView {
  const savedVersions = detail !== null && detail.meeting_id === selectedMeetingId ? detail.versions : [];
  const activeVersion =
    detail !== null && detail.meeting_id === selectedMeetingId ? detail.selected_version : null;
  const displayedTab: TranscriptTab =
    transcriptTab ?? (activeVersion?.kind === "live" ? "live" : "final");
  const displayedVersions = savedVersions.filter(
    (version) => (version.kind === "live") === (displayedTab === "live"),
  );
  const showTranscript =
    isRecording ||
    (activeVersion
      ? (activeVersion.kind === "live") === (displayedTab === "live")
      : transcriptTab === null);
  return { savedVersions, activeVersion, displayedTab, displayedVersions, showTranscript };
}

export function findSelectedMeeting(state: MeetingsState): MeetingSummaryDto | null {
  return state.meetings.find((m) => m.meeting_id === state.selectedMeetingId) ?? null;
}
