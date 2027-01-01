import {
  addRecordingMarker,
  editTranscriptSegment,
  editTranscriptBatch,
  revertTranscript,
  getAudioDevices,
  getDefaultDiarizationModel,
  getMeetingTranscript,
  listMeetings,
  listModels,
  mergeTranscriptSpeakers,
  pauseRecording,
  reassignSegmentSpeaker,
  renameMeeting,
  renameTranscriptSpeaker,
  resumeRecording,
  setActiveTranscriptVersion,
  startDiarization,
  startRecording,
  stopRecording,
  type RetranscriptionProgressDto,
  type SearchHitDto,
  type SignalWarningKind,
} from "../api/recorder";
import { buildMeetingExport, defaultExportOptions, downloadExport, downloadTranscript, type ExportFormat } from "../transcriptExport";
import type { AppStores, TranscriptTab } from "./stores";
import { deriveTranscriptView, findSelectedMeeting } from "./transcriptView";
import { readDefaultDevice, resolveDeviceSelection } from "../preferences";

type SignalWarning = SignalWarningKind;

export const RECOVERY_NOTICE =
  "Interrupted recordings were recovered. Open the meeting to review the saved audio.";

export const NO_MODEL_JOB_MESSAGE =
  "No transcription model is installed. Download a model, then re-transcribe this recording.";

export const NO_DIARIZATION_MODEL_MESSAGE =
  "No speaker identification model is selected. Choose one in Settings, then try again.";

const SIGNAL_WARNING_MESSAGES: Record<SignalWarning, string> = {
  microphone_quiet:
    "Microphone has been silent for 30 seconds. Check the selected input if you expected to be recorded.",
  system_quiet:
    "System audio has been quiet for 30 seconds. Check the selected output if you expected sound.",
  microphone_high: "Microphone audio is near full scale and may be clipping.",
  system_high: "System audio is near full scale and may be clipping.",
};

export function isSeekableHit(hit: SearchHitDto | undefined): hit is SearchHitDto {
  return (
    hit !== undefined &&
    hit.start_ms !== null &&
    (hit.source === "microphone" || hit.source === "system")
  );
}

export function signalWarningMessage(warning: SignalWarning): string {
  return SIGNAL_WARNING_MESSAGES[warning];
}

/** Non-React actions over the app stores. Handlers read the latest state via getState(). */
export function createActions({ recording, meetings, transcript, ui }: AppStores) {
  const setError = (error: string | null) => ui.setState({ error });
  const setNotice = (notice: string | null) => ui.setState({ notice, recoveredMeetingId: null });
  const reportRecoveredMeetings = (meetingIds: string[]) => {
    if (meetingIds.length === 0) return;
    ui.setState({ notice: RECOVERY_NOTICE, recoveredMeetingId: meetingIds[0] });
  };
  const selectedMeetingId = () => meetings.getState().selectedMeetingId;
  const selectedVersionId = () => transcript.getState().transcriptDetail?.selected_version?.id;

  const loadDevices = () => {
    recording.setState({ isLoadingDevices: true, deviceError: null });
    getAudioDevices()
      .then(({ microphones: mics, systems }) => {
        const current = recording.getState();
        recording.setState({
          micDevices: mics,
          sysDevices: systems,
          selectedMic: resolveDeviceSelection(mics, readDefaultDevice("mic")) ?? current.selectedMic,
          selectedSys: resolveDeviceSelection(systems, readDefaultDevice("system")) ?? current.selectedSys,
        });
      })
      .catch((err) => recording.setState({ deviceError: `Failed to load devices: ${String(err)}` }))
      .finally(() => recording.setState({ isLoadingDevices: false }));
  };

  const refreshMeetings = () => {
    listMeetings()
      .then((result) => meetings.setState({ meetings: result }))
      .catch(() => {
        // Non-fatal on initial load if storage is unavailable or empty in unit tests.
      });
  };

  const loadTranscript = (meetingId: string, versionId?: number | null) => {
    setError(null);
    return getMeetingTranscript(meetingId, versionId)
      .then((detail) => {
        if (selectedMeetingId() !== meetingId || recording.getState().isRecording) return;
        transcript.setState({
          transcriptDetail: detail,
          transcripts: detail.segments.map((seg) => ({
            time_ms: seg.start_ms,
            end_ms: seg.end_ms,
            source: seg.source,
            speaker: seg.speaker,
            text: seg.text,
          })),
        });
      })
      .catch((err) => setError(`Failed to load transcript: ${String(err)}`));
  };

  const selectMeeting = (meetingId: string, searchHit?: SearchHitDto) => {
    const pending = isSeekableHit(searchHit) ? searchHit : null;
    ui.setState({ activeView: "studio", notice: null });
    meetings.setState({
      pendingSearchHit: pending,
      waveformSearchHit: pending,
      editingTitle: false,
      selectedMeetingId: meetingId,
    });
    transcript.setState({
      editingSegment: null,
      speakerEdit: null,
      transcriptDetail: null,
      transcripts: [],
      transcriptTab: pending ? "final" : null,
    });
    loadTranscript(meetingId);
  };

  const openNewRecording = () => {
    if (recording.getState().isBusy) return;
    if (recording.getState().isRecording) {
      ui.setState({ activeView: "studio" });
      return;
    }
    if ((transcript.getState().editingSegment !== null || transcript.getState().speakerEdit !== null ||
        meetings.getState().editingTitle) && !window.confirm("Leave this meeting and discard unsaved edits?")) return;
    meetings.setState({ selectedMeetingId: null, pendingSearchHit: null, waveformSearchHit: null, editingTitle: false, isRetranscribeOpen: false });
    transcript.setState({ transcripts: [], transcriptDetail: null, transcriptTab: null, editingSegment: null, speakerEdit: null });
    ui.setState({ activeView: "studio" });
  };

  const saveTitle = async () => {
    const { titleDraft, selectedMeetingId: meetingId } = meetings.getState();
    const title = titleDraft.trim();
    if (!meetingId || !title || title.length > 200) {
      setError("Enter a meeting title of 1 to 200 characters.");
      return;
    }
    meetings.setState({ savingTitle: true });
    try {
      await renameMeeting(meetingId, title);
      meetings.setState((s) => ({
        meetings: s.meetings.map((item) =>
          item.meeting_id === meetingId ? { ...item, title } : item,
        ),
        editingTitle: false,
      }));
      setError(null);
    } catch (err) {
      setError(`Failed to rename meeting: ${String(err)}`);
    } finally {
      meetings.setState({ savingTitle: false });
    }
  };

  async function changeSegment(changes: [number, string | null][], direction?: "undo" | "redo") {
    const meetingId = selectedMeetingId();
    const { transcriptDetail, segmentSaving, editHistory } = transcript.getState();
    const versionId = transcriptDetail?.selected_version?.id;
    if (!meetingId || transcriptDetail?.meeting_id !== meetingId || versionId == null || segmentSaving) return;
    const key = JSON.stringify([meetingId, versionId]);
    const history = editHistory[key] ?? { undo: [], redo: [] };
    const command = direction ? history[direction][history[direction].length - 1] : undefined;
    const entry = command ?? changes.flatMap(([segmentId, text]) => {
      const segment = transcriptDetail.segments.find((line) => line.id === segmentId);
      return segment && text !== segment.text ? [{ segmentId, before: segment.text, after: text }] : [];
    });
    if (!entry.length) return;
    const updates: [number, string | null][] = entry.map((line) =>
      [line.segmentId, direction === "undo" ? line.before : line.after]);
    transcript.setState({ segmentSaving: true });
    try {
      if (updates.length === 1) await editTranscriptSegment(meetingId, versionId, ...updates[0]);
      else await editTranscriptBatch(meetingId, versionId, updates);
      const next = direction === "undo"
        ? { undo: history.undo.slice(0, -1), redo: [...history.redo, entry] }
        : { undo: [...history.undo, entry], redo: direction === "redo" ? history.redo.slice(0, -1) : [] };
      transcript.setState((state) => ({ editHistory: { ...state.editHistory, [key]: next } }));
      if (selectedMeetingId() === meetingId && selectedVersionId() === versionId) {
        transcript.setState({ editingSegment: null });
        await loadTranscript(meetingId, versionId);
      }
      refreshMeetings();
    } catch (err) {
      setError(`Failed to update transcript: ${String(err)}`);
    } finally {
      transcript.setState({ segmentSaving: false });
    }
  }

  const saveSegment = (id: number, text: string | null) => changeSegment([[id, text]]);
  const undoSegment = () => changeSegment([], "undo");
  const redoSegment = () => changeSegment([], "redo");

  const revertAllSegments = async () => {
    const meetingId = selectedMeetingId();
    const versionId = selectedVersionId();
    const state = transcript.getState();
    if (!meetingId || versionId == null || state.transcriptDetail?.meeting_id !== meetingId ||
        state.segmentSaving || !state.transcriptDetail.segments.some((line) => line.is_edited)) return;
    if (!window.confirm("Restore the original wording of every edited segment in this version? This clears its undo history.")) return;
    transcript.setState({ segmentSaving: true });
    try {
      await revertTranscript(meetingId, versionId);
      transcript.setState(({ editHistory }) => {
        const next = { ...editHistory };
        delete next[JSON.stringify([meetingId, versionId])];
        return { editHistory: next };
      });
      if (selectedMeetingId() === meetingId && selectedVersionId() === versionId) {
        transcript.setState({ editingSegment: null });
        await loadTranscript(meetingId, versionId);
      }
      refreshMeetings();
    } catch (err) {
      setError(`Failed to restore transcript: ${String(err)}`);
    } finally {
      transcript.setState({ segmentSaving: false });
    }
  };

  const reassignSpeaker = async (segmentId: number, speaker: string) => {
    const meetingId = selectedMeetingId();
    const versionId = selectedVersionId();
    if (!meetingId || versionId == null) return;
    transcript.setState({ speakerSaving: true });
    try {
      await reassignSegmentSpeaker(meetingId, versionId, segmentId, speaker);
      loadTranscript(meetingId, versionId);
      refreshMeetings();
    } catch (err) {
      setError(`Failed to reassign speaker: ${String(err)}`);
    } finally {
      transcript.setState({ speakerSaving: false });
    }
  };

  const mergeSpeaker = async (source: string, from: string, into: string) => {
    const meetingId = selectedMeetingId();
    const versionId = selectedVersionId();
    if (!meetingId || versionId == null || !into) return;
    transcript.setState({ speakerSaving: true });
    try {
      await mergeTranscriptSpeakers(meetingId, versionId, source, from, into);
      loadTranscript(meetingId, versionId);
      refreshMeetings();
    } catch (err) {
      setError(`Failed to merge speakers: ${String(err)}`);
    } finally {
      transcript.setState({ speakerSaving: false });
    }
  };

  const saveSpeaker = async () => {
    const meetingId = selectedMeetingId();
    const { transcriptDetail, speakerEdit, speakerDraft } = transcript.getState();
    const versionId = transcriptDetail?.selected_version?.id;
    if (!meetingId || !transcriptDetail || versionId == null || !speakerEdit || !speakerDraft.trim()) return;
    const name = speakerDraft.trim();
    const nameTaken = transcriptDetail.segments.some(
      (segment) =>
        segment.speaker === name &&
        (segment.speaker !== speakerEdit.name || segment.source !== speakerEdit.source),
    );
    if (nameTaken) {
      setError("That speaker name is already in use in this transcript.");
      return;
    }
    transcript.setState({ speakerSaving: true });
    try {
      await renameTranscriptSpeaker(meetingId, versionId, speakerEdit.source, speakerEdit.name, name);
      transcript.setState({ speakerEdit: null });
      setError(null);
      loadTranscript(meetingId, versionId);
      refreshMeetings();
    } catch (err) {
      setError(`Failed to rename speaker: ${String(err)}`);
    } finally {
      transcript.setState({ speakerSaving: false });
    }
  };

  const selectVersion = async (versionId: number) => {
    const meetingId = selectedMeetingId();
    if (!meetingId) return;
    transcript.setState({ editingSegment: null, speakerEdit: null });
    try {
      await setActiveTranscriptVersion(meetingId, versionId);
      loadTranscript(meetingId, versionId);
    } catch (err) {
      setError(`Failed to switch transcript version: ${String(err)}`);
    }
  };

  const openTranscriptTab = (tab: TranscriptTab) => {
    const meetingId = selectedMeetingId();
    const { transcriptDetail } = transcript.getState();
    const { savedVersions, activeVersion } = deriveTranscriptView(transcriptDetail, meetingId, tab, false);
    transcript.setState({ transcriptTab: tab, editingSegment: null, speakerEdit: null });
    if (!meetingId || (activeVersion && (activeVersion.kind === "live") === (tab === "live"))) return;
    const version = savedVersions.find((candidate) => (candidate.kind === "live") === (tab === "live"));
    if (version) loadTranscript(meetingId, version.id);
  };

  /** Shared by the failure, sleep, and low-disk stop events. */
  const reportRecordingStopped = (message: string) => {
    recording.setState((s) => ({
      failureCount: s.failureCount + 1,
      isRecording: false,
      isPaused: false,
    }));
    setError(message);
    refreshMeetings();
  };

  const toggleRecording = async () => {
    const current = recording.getState();
    if (current.isBusy) return;
    recording.setState({ isBusy: true });
    setError(null);
    setNotice(null);

    try {
      if (current.isRecording) {
        await stopRecording();
        recording.setState({ isRecording: false, isPaused: false });
        setTimeout(refreshMeetings, 600);
      } else {
        recording.setState({ previewWarning: false, levels: [0, 0] });
        ui.setState({ activeView: "studio" });
        meetings.setState({ selectedMeetingId: null });
        transcript.setState({ transcriptDetail: null, transcripts: [] });
        const failureCount = current.failureCount;
        await startRecording(current.selectedMic, current.selectedSys);
        if (recording.getState().failureCount === failureCount) {
          recording.setState({ isRecording: true });
        }
      }
    } catch (err) {
      setError(String(err));
    } finally {
      recording.setState({ isBusy: false });
    }
  };

  const pauseOrResume = async () => {
    const current = recording.getState();
    if (current.isBusy || !current.isRecording) return;
    recording.setState({ isBusy: true });
    setError(null);
    try {
      if (current.isPaused) {
        await resumeRecording();
        recording.setState({ isPaused: false });
      } else {
        await pauseRecording();
        recording.setState({ isPaused: true });
      }
    } catch (err) {
      setError(String(err));
    } finally {
      recording.setState({ isBusy: false });
    }
  };

  const addMarker = async () => {
    if (recording.getState().markerBusy) return;
    recording.setState({ markerBusy: true });
    try {
      await addRecordingMarker(recording.getState().markerNote);
      recording.setState({ markerNote: "" });
      setNotice("Marker added.");
    } catch (err) {
      setError(`Unable to add marker: ${String(err)}`);
    } finally {
      recording.setState({ markerBusy: false });
    }
  };

  const handleRecordingControl = (action: string) => {
    const { isRecording, selectedMic, selectedSys, isLoadingDevices } = recording.getState();
    if (action === "pause" && isRecording) void pauseOrResume();
    if (action === "marker" && isRecording) void addMarker();
    if (action === "stop" && isRecording) void toggleRecording();
    if (action === "start" && !isRecording && selectedMic && selectedSys && !isLoadingDevices) {
      void toggleRecording();
    }
  };

  const refreshModelAvailability = () =>
    listModels()
      .then((models) => ui.setState({ hasTranscriptionModel: models.some((model) => model.roles.includes("asr")) }))
      .catch(() => ui.setState({ hasTranscriptionModel: null }));

  const openModelSettings = () => {
    ui.setState({ activeView: "settings", settingsPage: "Transcription", error: null });
  };

  const handleRetranscriptionProgress = (progress: RetranscriptionProgressDto) => {
    meetings.setState({ retranscribeProgress: progress });
    if (progress.phase === "completed") {
      setNotice(
        progress.warning
          ? `Re-transcription completed. Note: ${progress.warning}`
          : "Re-transcription completed.",
      );
      refreshMeetings();
      if (selectedMeetingId() === progress.meeting_id) {
        meetings.setState({ isRetranscribeOpen: false });
        transcript.setState({ transcriptTab: "final" });
        loadTranscript(progress.meeting_id, progress.version_id);
      }
    } else if (progress.phase === "failed") {
      if (ui.getState().hasTranscriptionModel === false) {
        setError(NO_MODEL_JOB_MESSAGE);
      } else {
        setError(progress.error ? `Re-transcription failed: ${progress.error}` : "Re-transcription failed.");
      }
    } else if (progress.phase === "cancelled") {
      setNotice("Re-transcription cancelled.");
    }
  };

  const handleRetranscribeStarted = () => {
    setError(null);
    setNotice("Re-transcription queued...");
  };

  const identifySpeakers = async () => {
    const meetingId = selectedMeetingId();
    if (!meetingId) return;
    try {
      const modelId = await getDefaultDiarizationModel();
      if (!modelId) {
        setError(NO_DIARIZATION_MODEL_MESSAGE);
        return;
      }
      await startDiarization({ meeting_id: meetingId, diarization_model_id: modelId, num_speakers: null });
      setError(null);
      setNotice("Speaker identification queued...");
    } catch (err) {
      setError(`Failed to identify speakers: ${String(err)}`);
    }
  };

  const exportTranscript = (format: ExportFormat) => {
    const { transcripts, transcriptDetail } = transcript.getState();
    const subtitleSegments =
      transcriptDetail && transcriptDetail.meeting_id === selectedMeetingId()
        ? transcriptDetail.segments
        : null;
    const meeting = findSelectedMeeting(meetings.getState());
    if (format === "json" && meeting && transcriptDetail?.meeting_id === meeting.meeting_id) {
      downloadExport(buildMeetingExport(format, meeting, transcriptDetail, { ...defaultExportOptions, metadata: true }), meeting.title);
    } else {
      downloadTranscript(format, transcripts, subtitleSegments);
    }
  };

  const startTitleEdit = () => {
    const meeting = findSelectedMeeting(meetings.getState());
    if (!meeting) return;
    meetings.setState({ titleDraft: meeting.title, editingTitle: true });
  };

  return {
    loadDevices,
    refreshMeetings,
    loadTranscript,
    selectMeeting,
    openNewRecording,
    saveTitle,
    startTitleEdit,
    saveSegment,
    replaceSegments: changeSegment,
    undoSegment,
    redoSegment,
    revertAllSegments,
    reassignSpeaker,
    mergeSpeaker,
    saveSpeaker,
    selectVersion,
    openTranscriptTab,
    reportRecordingStopped,
    toggleRecording,
    pauseOrResume,
    addMarker,
    handleRecordingControl,
    handleRetranscriptionProgress,
    handleRetranscribeStarted,
    identifySpeakers,
    refreshModelAvailability,
    openModelSettings,
    exportTranscript,
    setError,
    setNotice,
    reportRecoveredMeetings,
  };
}

export type AppActions = ReturnType<typeof createActions>;
