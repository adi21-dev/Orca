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
import OnboardingCard from "./OnboardingCard";
import StudioToolbar from "./StudioToolbar";
import TranscriptHeader from "./TranscriptHeader";
import TranscriptList from "./TranscriptList";
import { formatTime } from "../transcriptExport";

interface StudioViewProps {
  playerRef: RefObject<RecordingPlayerHandle | null>;
}

export default function StudioView({ playerRef }: StudioViewProps) {
  const { actions, stores } = useAppContext();
  const isRecording = useRecordingState((s) => s.isRecording);
  const editingTitle = useMeetingsState((s) => s.editingTitle);
  const titleDraft = useMeetingsState((s) => s.titleDraft);
  const savingTitle = useMeetingsState((s) => s.savingTitle);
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
        <div>
          {isSavedMeeting && <button type="button" className="back-link" onClick={() => stores.ui.setState({ activeView: "library" })}>Back to library</button>}
          <h1>{isRecording ? "Recording" : selectedMeeting?.title ?? "New recording"}</h1>
          <p className="page-description">{isSavedMeeting
            ? `${new Date(selectedMeeting.start_time_ms).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })} · ${formatTime(selectedMeeting.duration_ms)} · ${selectedMeeting.status}`
            : isRecording ? "Capture the conversation. Review it when you’re done." : "Record your microphone and call audio in one place"}</p>
        </div>
        {isSavedMeeting && !editingTitle && <button type="button" className="orca-btn" onClick={() => actions.startTitleEdit()}>Rename meeting</button>}
      </div>
      {isSavedMeeting && editingTitle && (
        <form className="orca-meeting-rename" onSubmit={(event) => {
          event.preventDefault();
          void actions.saveTitle();
        }}>
          <label htmlFor="meeting-title">Meeting title</label>
          <input id="meeting-title" value={titleDraft} maxLength={200} autoFocus disabled={savingTitle}
            onChange={(event) => stores.meetings.setState({ titleDraft: event.target.value })} />
          <button type="submit" className="orca-btn orca-btn-primary" disabled={savingTitle || !titleDraft.trim()}>Save</button>
          <button type="button" className="orca-btn" disabled={savingTitle} onClick={() => stores.meetings.setState({ editingTitle: false })}>Cancel</button>
        </form>
      )}
      {!isSavedMeeting && <StudioToolbar />}
      {idle && hasModel === false && <FirstRunModels />}
      {!isRecording && !isSavedMeeting && <OnboardingCard />}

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
      {idle && <p className="idle-tip">Recordings stay on this computer. No account or API key needed.</p>}
      {!isSavedMeeting && !idle && transcriptWorkspace}
    </>
  );
}
