import { useMemo } from "react";
import { useMeetingsState, useRecordingState, useTranscriptState } from "../state/AppStoresContext";
import { deriveTranscriptView } from "../state/transcriptView";

/** Tab and version state for the selected meeting, derived from the stores. */
export function useTranscriptView() {
  const isRecording = useRecordingState((s) => s.isRecording);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const transcriptTab = useTranscriptState((s) => s.transcriptTab);
  const detail = useTranscriptState((s) => s.transcriptDetail);
  return useMemo(
    () => deriveTranscriptView(detail, selectedMeetingId, transcriptTab, isRecording),
    [detail, selectedMeetingId, transcriptTab, isRecording],
  );
}
