import MeetingDiarization from "./MeetingDiarization";
import { useState } from "react";
import VersionHistory, { versionLabel } from "./VersionHistory";
import ExportOptions from "../ExportOptions";
import { useTranscriptView } from "../hooks/useTranscriptView";
import { useAppContext, useMeetingsState, useRecordingState, useTranscriptState } from "../state/AppStoresContext";
import { findSelectedMeeting } from "../state/transcriptView";
import { IconDownload } from "./Icons";

export default function TranscriptHeader() {
  const { stores, actions } = useAppContext();
  const isRecording = useRecordingState((s) => s.isRecording);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const selectedMeeting = useMeetingsState(findSelectedMeeting);
  const transcriptCount = useTranscriptState((s) => s.transcripts.length);
  const detail = useTranscriptState((s) => s.transcriptDetail);
  const { activeVersion, displayedTab, displayedVersions, showTranscript } = useTranscriptView();
  const [exportOpen, setExportOpen] = useState(false);

  const history = useTranscriptState((s) => activeVersion && selectedMeetingId
    ? s.editHistory[JSON.stringify([selectedMeetingId, activeVersion.id])] : undefined);
  const hasEditHistory = Boolean(history && (history.undo.length > 0 || history.redo.length > 0));
  const hasEdits = useTranscriptState((s) => s.transcriptDetail?.segments.some((line) => line.is_edited));
  const segmentSaving = useTranscriptState((s) => s.segmentSaving);
  const activeTitle = !isRecording && selectedMeeting ? "Transcript" : "Live Transcript";
  const canExportSubtitles =
    detail !== null && detail.meeting_id === selectedMeetingId && Boolean(detail.selected_version);

  return (
    <div className="orca-card-header">
      <div className="orca-card-title-group">
        <h2 className="orca-card-title">{activeTitle}</h2>
        {selectedMeeting?.audio_codec && !isRecording && (
          <span className="orca-badge is-codec">
            {selectedMeeting.audio_codec.toUpperCase()}
          </span>
        )}
      </div>

      <div className="orca-card-controls">
        {!isRecording && selectedMeetingId && (
          <div role="group" aria-label="Transcript view">
            <button type="button" className="orca-btn orca-btn-sm" aria-pressed={displayedTab === "live"} onClick={() => actions.openTranscriptTab("live")}>Live Draft</button>
            <button type="button" className="orca-btn orca-btn-sm" aria-pressed={displayedTab === "final"} onClick={() => actions.openTranscriptTab("final")}>Final</button>
          </div>
        )}
        {!isRecording && activeVersion && showTranscript && displayedVersions.length > 0 && (
          <label htmlFor="transcript-version-select" className="orca-version-control">
            <span>Version</span>
            <select
              id="transcript-version-select"
              className="orca-select"
              value={activeVersion.id}
              onChange={(e) => void actions.selectVersion(Number(e.target.value))}
            >
              {displayedVersions.map((v) => (
                <option key={v.id} value={v.id}>
                  {versionLabel(v)}
                  {v.detected_speakers ? ` · ${v.detected_speakers} spk` : ""}
                  {` · ${v.segment_count} segs`}
                </option>
              ))}
            </select>
          </label>
        )}

        {!isRecording && selectedMeetingId && (
          <details className="orca-transcript-tools">
            <summary>Transcript tools</summary>
            <div className="orca-transcript-tools-body">
          <button
            type="button"
            className="orca-btn orca-btn-sm"
            onClick={() => void actions.identifySpeakers()}
          >
            Identify speakers
          </button>
        {!isRecording && selectedMeetingId && <MeetingDiarization key={selectedMeetingId} meetingId={selectedMeetingId} />}
        {!isRecording && activeVersion?.detected_speakers != null && (
          <span className="orca-badge">Speakers auto-detected: {activeVersion.detected_speakers}</span>
        )}

        {!isRecording && selectedMeetingId && (
          <button
            type="button"
            className="orca-btn orca-btn-sm orca-btn-primary"
            onClick={() => stores.meetings.setState({ isRetranscribeOpen: true })}
          >
            Re-transcribe
          </button>
        )}

        {!isRecording && detail && detail.meeting_id === selectedMeetingId && activeVersion &&
          <VersionHistory key={activeVersion.id} detail={detail} />}
          {!isRecording && showTranscript && activeVersion && (
            <button className="orca-btn orca-btn-sm" type="button" disabled={segmentSaving || !hasEdits}
              onClick={() => void actions.revertAllSegments()}>Revert all text edits</button>
          )}
            </div>
          </details>
        )}
        {!isRecording && showTranscript && activeVersion && hasEditHistory && <>
          <button className="orca-btn orca-btn-sm" type="button" disabled={segmentSaving || !history?.undo.length}
            onClick={() => void actions.undoSegment()}>Undo edit</button>
          <button className="orca-btn orca-btn-sm" type="button" disabled={segmentSaving || !history?.redo.length}
            onClick={() => void actions.redoSegment()}>Redo edit</button>
        </>}

        {showTranscript && transcriptCount > 0 && !isRecording && (
          <div className="orca-export">
            <button type="button" className="orca-btn orca-btn-sm" aria-expanded={exportOpen} onClick={() => setExportOpen(!exportOpen)}>Export</button>
            {exportOpen && (
              <div className="orca-export-menu">
                {selectedMeeting && detail?.meeting_id === selectedMeeting.meeting_id &&
                  <ExportOptions meetings={[selectedMeeting]} detail={detail} />}
                <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.exportTranscript("txt")}>
                  <IconDownload size={13} /> Export TXT
                </button>
                {canExportSubtitles && <>
                  <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.exportTranscript("srt")}>Export SRT</button>
                  <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.exportTranscript("vtt")}>Export VTT</button>
                </>}
                <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.exportTranscript("md")}>
                  <IconDownload size={13} /> Export Markdown
                </button>
                <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.exportTranscript("json")}>
                  <IconDownload size={13} /> Export JSON
                </button>
              </div>
            )}
          </div>
        )}

      </div>
    </div>
  );
}
