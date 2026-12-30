import { useMemo } from "react";
import { useTranscriptView } from "../hooks/useTranscriptView";
import { useMeetingsState, useRecordingState, useTranscriptState, useUiState } from "../state/AppStoresContext";
import { buildSpeakerIndex, firstIndexOfSpeaker } from "../state/speakerIndex";
import { findSelectedMeeting } from "../state/transcriptView";
import { IconWaveform } from "./Icons";
import TranscriptSegment from "./TranscriptSegment";

interface TranscriptListProps {
  activeId: number | null;
  onSeek: (source: "microphone" | "system", timeMs: number) => void;
}

export default function TranscriptList({ onSeek, activeId }: TranscriptListProps) {
  const transcripts = useTranscriptState((s) => s.transcripts);
  const detail = useTranscriptState((s) => s.transcriptDetail);
  const isRecording = useRecordingState((s) => s.isRecording);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const hasSelectedMeeting = useMeetingsState(findSelectedMeeting) !== null;
  const { showTranscript, displayedTab, displayedVersions } = useTranscriptView();
  const noModel = useUiState((s) => s.hasTranscriptionModel) === false;
  // Saved segments line up with live events by index; only use them for the stored meeting.
  const segments =
    !isRecording && detail !== null && detail.meeting_id === selectedMeetingId
      ? detail.segments
      : undefined;
  const speakerIndex = useMemo(() => (segments ? buildSpeakerIndex(segments) : null), [segments]);

  if (!showTranscript || transcripts.length === 0) {
    return (
      <div className="orca-transcript-body">
        <div className="orca-empty-state">
          <div className="orca-empty-icon">
            <IconWaveform size={24} />
          </div>
          <p className="orca-empty-title">{!showTranscript
            ? displayedVersions.length > 0 ? "Loading transcript..." : displayedTab === "live" ? (isRecording && noModel ? "No live model installed" : "No live draft was saved.") : "No final transcript yet."
            : "No transcript yet."}</p>
          <p className="orca-empty-desc">
            {isRecording
              ? "Listening for speech on your microphone and system audio..."
              : "Start a recording to see live transcription, or pick a saved meeting from the sidebar."}
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="orca-transcript-body">
      {transcripts.map((event, index) => {
        const segment = segments?.[index];
        const sourceSpeakers = segment && speakerIndex ? speakerIndex.speakersBySource.get(segment.source) ?? [] : [];
        const isFirst =
          segment !== undefined &&
          speakerIndex !== null &&
          firstIndexOfSpeaker(speakerIndex, segment.source, segment.speaker) === index;
        return (
          <TranscriptSegment
            key={`${event.time_ms}-${event.source}-${event.speaker}-${event.text.slice(0, 24)}`}
            active={segment?.id === activeId}
            transcript={event}
            segment={segment}
            sourceSpeakers={sourceSpeakers}
            isFirst={isFirst}
            canSeek={hasSelectedMeeting && !isRecording}
            onSeek={onSeek}
          />
        );
      })}
    </div>
  );
}
