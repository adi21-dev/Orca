import { useCallback, type RefObject } from "react";
import LivePreview from "./LivePreview";
import LiveCopy from "../LiveCopy";
import MeetingMarkers from "../MeetingMarkers";
import type { RecordingPlayerHandle } from "../RecordingPlayer";
import RecordingPlayer from "../RecordingPlayer";
import SpeakerOverview from "../SpeakerOverview";
import { useTranscriptView } from "../hooks/useTranscriptView";
import { useMeetingsState, useRecordingState, useTranscriptState, useUiState } from "../state/AppStoresContext";
import { findSelectedMeeting } from "../state/transcriptView";
import FirstRunModels from "./FirstRunModels";
import StatusBanners from "./StatusBanners";
import StudioToolbar from "./StudioToolbar";
import TranscriptHeader from "./TranscriptHeader";
import TranscriptList from "./TranscriptList";

interface StudioViewProps {
  playerRef: RefObject<RecordingPlayerHandle | null>;
}

export default function StudioView({ playerRef }: StudioViewProps) {
  const isRecording = useRecordingState((s) => s.isRecording);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const selectedMeeting = useMeetingsState(findSelectedMeeting);
  const lines = useTranscriptState((s) => s.transcripts);
  const detail = useTranscriptState((s) => s.transcriptDetail);
  const { showTranscript } = useTranscriptView();
  const hasModel = useUiState((s) => s.hasTranscriptionModel);

  const seek = useCallback(
    (source: "microphone" | "system", timeMs: number) => playerRef.current?.seek(source, timeMs),
    [playerRef],
  );

  const isSavedMeeting = selectedMeeting !== null && !isRecording;

  return (
    <>
      <StudioToolbar />
      <StatusBanners />
      {hasModel === false && <FirstRunModels />}

      {isSavedMeeting && (selectedMeeting.status === "interrupted" || selectedMeeting.status === "failed") && (
        <div className="orca-recovery-notice" role="status">
          <strong>{selectedMeeting.status === "interrupted" ? "Recording interrupted" : "Recording failed"}</strong>
          <p>Audio and transcript data may be incomplete. Check the recording and transcript below; available audio can be re-transcribed.</p>
        </div>
      )}
      {isSavedMeeting && <RecordingPlayer key={`player-${selectedMeeting.meeting_id}`} meeting={selectedMeeting} playerRef={playerRef} />}
      {isSavedMeeting && <MeetingMarkers key={`markers-${selectedMeeting.meeting_id}`} meetingId={selectedMeeting.meeting_id} onSeek={(timeMs) => seek(selectedMeeting.microphone_recording ? "microphone" : "system", timeMs)} />}
      {isSavedMeeting && detail !== null && detail.meeting_id === selectedMeetingId && showTranscript && <SpeakerOverview segments={detail.segments} onSeek={seek} />}

      <section className="orca-card" aria-label="Transcript workspace">
        <TranscriptHeader />
        {isRecording && <LiveCopy lines={lines} />}
        <TranscriptList onSeek={seek} />
        {isRecording && <LivePreview />}
      </section>
    </>
  );
}
