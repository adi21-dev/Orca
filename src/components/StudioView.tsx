import MeetingTools from "./MeetingTools";
import { useCallback, useState, type RefObject } from "react";
import LivePreview from "./LivePreview";
import LiveCopy from "../LiveCopy";
import RecordingDetails from "../RecordingDetails";
import RecordingTabs from "../RecordingTabs";
import MeetingFiles from "../MeetingFiles";
import MeetingParticipants from "../MeetingParticipants";
import MeetingMarkers from "../MeetingMarkers";
import type { RecordingPlayerHandle } from "../RecordingPlayer";
import RecordingPlayer from "../RecordingPlayer";
import SpeakerOverview from "../SpeakerOverview";
import { useTranscriptView } from "../hooks/useTranscriptView";
import { useLiveDrafts } from "../hooks/useLiveDrafts";
import { useAppContext, useMeetingsState, useRecordingState, useTranscriptState, useUiState } from "../state/AppStoresContext";
import { findSelectedMeeting } from "../state/transcriptView";
import FirstRunModels from "./FirstRunModels";
import StudioToolbar from "./StudioToolbar";
import TranscriptHeader from "./TranscriptHeader";
import TranscriptList from "./TranscriptList";

interface StudioViewProps {
  playerRef: RefObject<RecordingPlayerHandle | null>;
}

export default function StudioView({ playerRef }: StudioViewProps) {
  const { actions } = useAppContext();
  const isRecording = useRecordingState((s) => s.isRecording);
  const waveformSearchHit = useMeetingsState((s) => s.waveformSearchHit);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const selectedMeeting = useMeetingsState(findSelectedMeeting);
  const lines = useTranscriptState((s) => s.transcripts);
  const detail = useTranscriptState((s) => s.transcriptDetail);
  const { showTranscript } = useTranscriptView();
  const visible = useUiState(s => s.activeView === "studio");
  const hasModel = useUiState((s) => s.hasTranscriptionModel);
  const liveDrafts = useLiveDrafts();

  const [active, setActive] = useState<number | null>(null);
  const [follow, setFollow] = useState(true);
  const onPosition = (source: string, ms: number) => {
    const current = detail?.segments.find((line) => (source === "mixed" || line.source === source) && line.start_ms <= ms && ms < line.end_ms);
    setActive(current?.id ?? null);
    if (current && current.id !== active && follow) {
      document.getElementById("transcript-segment-" + current.id)?.scrollIntoView?.({ block: "nearest" });
    }
  };
  const seek = useCallback(
    (source: "microphone" | "system", timeMs: number) => playerRef.current?.seek(source, timeMs, true),
    [playerRef],
  );

  const idle = !selectedMeeting && !isRecording && !lines.length;
  const isSavedMeeting = selectedMeeting !== null && !isRecording;
  const transcriptWorkspace = (
    <section className="orca-card" aria-label="Transcript workspace">
      <TranscriptHeader />
      {isRecording && <LiveCopy lines={lines} drafts={liveDrafts.drafts} />}
      {isSavedMeeting && showTranscript && <label className="orca-follow"><input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} /> Follow playback</label>}
      <TranscriptList key={selectedMeetingId ?? "live"} onSeek={seek} activeId={active} />
      {isRecording && <LivePreview />}
    </section>
  );

  return (
    <>
      <div className="studio-heading">
        <h1>{isRecording ? "Recording" : selectedMeeting?.title ?? "Recording studio"}</h1>
        <span>Local workspace</span>
      </div>
      {idle && <div className="sound-print" aria-hidden="true">
        <svg viewBox="0 0 960 180" preserveAspectRatio="none">
          {Array.from({length: 160}, (_, i) => {
            const envelope = 12 + 63 * Math.sin(i / 14) ** 2;
            const amplitude = 2 + envelope * (.25 + .75 * Math.sin(i * 2.8 + Math.sin(i / 4)) ** 2);
            return <path key={i} d={`M${3+i*6} ${90-amplitude}v${amplitude*2}`} />;
          })}
        </svg>
      </div>}
      <StudioToolbar />
      {hasModel === false && <FirstRunModels />}

      {isSavedMeeting && (selectedMeeting.status === "interrupted" || selectedMeeting.status === "failed") && (
        <div className="orca-recovery-notice" role="status">
          <strong>{selectedMeeting.status === "interrupted" ? "Recording interrupted" : "Recording failed"}</strong>
          <p>Audio and transcript data may be incomplete. Check the recording and transcript below; available audio can be re-transcribed.</p>
        </div>
      )}
      {visible && isSavedMeeting && <RecordingPlayer key={`player-${selectedMeeting.meeting_id}`} meeting={selectedMeeting} playerRef={playerRef} onPosition={onPosition} segments={detail?.meeting_id === selectedMeetingId ? detail?.segments : undefined}
        profiles={detail?.meeting_id === selectedMeetingId ? detail?.speaker_profiles : undefined}
        searchHit={waveformSearchHit?.meeting_id === selectedMeetingId ? waveformSearchHit : null} />}
      {isSavedMeeting && <RecordingTabs key={selectedMeeting.meeting_id} panels={{
        transcript: transcriptWorkspace,
        notes: <>
          <MeetingTools />
          <MeetingMarkers meetingId={selectedMeeting.meeting_id}
            onSeek={(timeMs) => seek(selectedMeeting.microphone_recording ? "microphone" : "system", timeMs)} />
        </>,
        details: <RecordingDetails meeting={selectedMeeting}
          version={detail?.meeting_id === selectedMeeting.meeting_id ? detail.selected_version : null} />,
        speakers: <>
          <MeetingParticipants meetingId={selectedMeeting.meeting_id}
            detail={detail?.meeting_id === selectedMeeting.meeting_id ? detail : null} />
          {detail && detail.meeting_id === selectedMeetingId && showTranscript && (
            <SpeakerOverview detail={detail} segments={detail.segments} onSeek={seek}
              onProfileSaved={() => void actions.loadTranscript(detail.meeting_id, detail.selected_version?.id)} />
          )}
        </>,
        files: <MeetingFiles meetingId={selectedMeeting.meeting_id} />,
      }} />}
      {idle && <p className="idle-tip">Choose your inputs above to record a meeting. Open Library to search saved transcripts.</p>}
      {!isSavedMeeting && !idle && transcriptWorkspace}
    </>
  );
}
