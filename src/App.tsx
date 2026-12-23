import ActiveRecordingMetadata from "./ActiveRecordingMetadata";
import { useState, useEffect, useCallback, useEffectEvent, useRef } from "react";
import StorageSettingsPanel from "./StorageSettingsPanel";
import RecordingHotkeySettings from "./RecordingHotkeySettings";
import DiskGuardSettings from "./DiskGuardSettings";
import InstalledModels from "./InstalledModels";
import SpeakerOverview from "./SpeakerOverview";
import TranscriptionSettings from "./TranscriptionSettings";
import ProcessingQueue from "./ProcessingQueue";
import MeetingsList from "./MeetingsList";
import { subtitles } from "./subtitles";
import RecordingPlayer, { type RecordingPlayerHandle } from "./RecordingPlayer";
import MeetingNotes from "./MeetingNotes";
import MeetingMarkers from "./MeetingMarkers";
import RetranscribeModal from "./RetranscribeModal";
import {
  IconClose,
  IconDownload,
  IconFolder,
  IconMic,
  IconPause,
  IconPlay,
  IconSparkles,
  IconSpeaker,
  IconStop,
  IconTranscript,
  IconWaveform,
} from "./components/Icons";
import {
  getAudioDevices,
  addRecordingMarker,
  editTranscriptSegment,
  renameTranscriptSpeaker,
  reassignSegmentSpeaker,
  mergeTranscriptSpeakers,
  getMeetingTranscript,
  listMeetings,
  pauseRecording,
  resumeRecording,
  renameMeeting,
  setActiveTranscriptVersion,
  startRecording,
  stopRecording,
  subscribeToRetranscriptionProgress,
  subscribeToTranscripts,
  subscribeToLowDiskStop,
  subscribeToDiskWarning,
  subscribeToDeviceNotice,
  subscribeToRecordingControl,
  subscribeToRecordingLevels,
  subscribeToSignalWarning,
  subscribeToSleepStop,
  subscribeToRecoveredRecordings,
  subscribeToRecordingFailure,
  subscribeToLiveTranscriptionIncomplete,
  type AudioDevice,
  type MeetingSummaryDto,
  type RetranscriptionProgressDto,
  type TranscriptDetailDto,
  type TranscriptEvent,
} from "./api/recorder";

type ActiveView = "studio" | "settings";

function speakerInitials(speaker: string): string {
  const cleaned = speaker.trim();
  if (!cleaned) return "?";
  const parts = cleaned.split(/\s+/);
  if (parts.length >= 2) {
    return `${parts[0][0]}${parts[1][0]}`.toUpperCase();
  }
  return cleaned.slice(0, 2).toUpperCase();
}

function App() {
  const recordingFailureCountRef = useRef(0);
  const playerRef = useRef<RecordingPlayerHandle>(null);
  const [speakerEdit, setSpeakerEdit] = useState<{ source: string; name: string } | null>(null);
  const [speakerDraft, setSpeakerDraft] = useState("");
  const [speakerSaving, setSpeakerSaving] = useState(false);
  const [editingSegment, setEditingSegment] = useState<number | null>(null);
  const [segmentDraft, setSegmentDraft] = useState("");
  const [segmentSaving, setSegmentSaving] = useState(false);
  const [activeView, setActiveView] = useState<ActiveView>("studio");
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const [savingTitle, setSavingTitle] = useState(false);
  const [isRecording, setIsRecording] = useState(false);
  const [isPaused, setIsPaused] = useState(false);
  const [isBusy, setIsBusy] = useState(false);
  const [transcripts, setTranscripts] = useState<TranscriptEvent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [previewWarning, setPreviewWarning] = useState(false);
  const [markerNote, setMarkerNote] = useState("");
  const [markerBusy, setMarkerBusy] = useState(false);
  const [levels, setLevels] = useState<[number, number]>([0, 0]);
  const [isLoadingDevices, setIsLoadingDevices] = useState(true);
  const [deviceError, setDeviceError] = useState<string | null>(null);

  // Device Selection
  const [micDevices, setMicDevices] = useState<AudioDevice[]>([]);
  const [sysDevices, setSysDevices] = useState<AudioDevice[]>([]);
  const [selectedMic, setSelectedMic] = useState<string>("");
  const [selectedSys, setSelectedSys] = useState<string>("");

  // Saved Meetings & Re-transcription
  const [meetings, setMeetings] = useState<MeetingSummaryDto[]>([]);
  const [selectedMeetingId, setSelectedMeetingId] = useState<string | null>(null);
  const selectedMeetingIdRef = useRef<string | null>(null);
  selectedMeetingIdRef.current = selectedMeetingId;
  const [transcriptTab, setTranscriptTab] = useState<"live" | "final" | null>(null);
  const [transcriptDetail, setTranscriptDetail] = useState<TranscriptDetailDto | null>(null);
  const [isRetranscribeOpen, setIsRetranscribeOpen] = useState(false);
  const [retranscribeProgress, setRetranscribeProgress] =
    useState<RetranscriptionProgressDto | null>(null);

  const selectedMeeting = meetings.find((m) => m.meeting_id === selectedMeetingId) ?? null;

  const loadDevices = useCallback(() => {
    setIsLoadingDevices(true);
    setDeviceError(null);
    getAudioDevices()
      .then(({ microphones: mics, systems }) => {
        setMicDevices(mics);
        setSysDevices(systems);
        if (mics.length > 0) setSelectedMic(mics.find((d) => d.is_default)?.id || mics[0].id);
        if (systems.length > 0)
          setSelectedSys(systems.find((d) => d.is_default)?.id || systems[0].id);
      })
      .catch((err) => setDeviceError(`Failed to load devices: ${String(err)}`))
      .finally(() => setIsLoadingDevices(false));
  }, []);

  const refreshMeetings = useCallback(() => {
    listMeetings()
      .then((result) => setMeetings(result))
      .catch(() => {
        // Non-fatal on initial load if storage is unavailable or empty in unit tests.
      });
  }, []);

  const loadTranscript = useCallback((meetingId: string, versionId?: number | null) => {
    setError(null);
    getMeetingTranscript(meetingId, versionId)
      .then((detail) => {
        setTranscriptDetail(detail);
        setTranscripts(
          detail.segments.map((seg) => ({
            time_ms: seg.start_ms,
            source: seg.source,
            speaker: seg.speaker,
            text: seg.text,
          })),
        );
      })
      .catch((err) => setError(`Failed to load transcript: ${String(err)}`));
  }, []);

  useEffect(() => {
    let unlistenFailure: (() => void) | undefined;
    let unlistenPreviewWarning: (() => void) | undefined;
    let unlistenLowDisk: (() => void) | undefined;
    let unlistenDeviceNotice: (() => void) | undefined;
    let unlistenDiskWarning: (() => void) | undefined;
    let unlistenLevels: (() => void) | undefined;
    let unlistenSignalWarning: (() => void) | undefined;
    let unlistenSleep: (() => void) | undefined;
    let unlistenRecovery: (() => void) | undefined;
    let unlistenTranscript: (() => void) | undefined;
    let unlistenRetranscribe: (() => void) | undefined;
    let isUnmounted = false;

    getAudioDevices()
      .then(({ microphones: mics, systems }) => {
        if (isUnmounted) return;
        setMicDevices(mics);
        setSysDevices(systems);
        if (mics.length > 0) setSelectedMic(mics.find((d) => d.is_default)?.id || mics[0].id);
        if (systems.length > 0)
          setSelectedSys(systems.find((d) => d.is_default)?.id || systems[0].id);
      })
      .catch((err) => {
        if (!isUnmounted) setDeviceError(`Failed to load devices: ${String(err)}`);
      })
      .finally(() => {
        if (!isUnmounted) setIsLoadingDevices(false);
      });

    listMeetings()
      .then((result) => {
        if (!isUnmounted) setMeetings(result);
      })
      .catch(() => {
        // Non-fatal on initial load if storage is unavailable or empty in unit tests.
      });

    subscribeToRecordingFailure(() => {
      if (isUnmounted) return;
      recordingFailureCountRef.current += 1;
      setIsRecording(false);
      setIsPaused(false);
      setError("Recording stopped unexpectedly. Check your audio devices and available storage; any captured audio may be incomplete.");
      refreshMeetings();
    }).then((stopListening) => { if (isUnmounted) stopListening(); else unlistenFailure = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor recording status."); });

    subscribeToLiveTranscriptionIncomplete(() => {
      if (!isUnmounted) setPreviewWarning(true);
    }).then((stopListening) => { if (isUnmounted) stopListening(); else unlistenPreviewWarning = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor live transcription status."); });

    subscribeToRecoveredRecordings(() => {
      if (!isUnmounted) {
        setNotice("Interrupted recordings were detected or repaired. Check the saved meetings list for details.");
        refreshMeetings();
      }
    }).then((stopListening) => {
      if (isUnmounted) stopListening();
      else { unlistenRecovery = stopListening; refreshMeetings(); }
    })
      .catch(() => {});

    subscribeToSleepStop(() => {
      if (isUnmounted) return;
      recordingFailureCountRef.current += 1;
      setIsRecording(false);
      setIsPaused(false);
      setError("Recording stopped after sleep or a prolonged interruption. Captured audio may be incomplete; start a new recording to continue.");
      refreshMeetings();
    }).then((stopListening) => { if (isUnmounted) stopListening(); else unlistenSleep = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor recording status."); });

    subscribeToLowDiskStop(() => {
      if (isUnmounted) return;
      recordingFailureCountRef.current += 1;
      setIsRecording(false);
      setIsPaused(false);
      setError("Recording stopped because disk space is low. Captured audio was saved as WAV; free space before recording again.");
      refreshMeetings();
    }).then((stopListening) => { if (isUnmounted) stopListening(); else unlistenLowDisk = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor recording status."); });

    subscribeToDeviceNotice((message) => { if (!isUnmounted) setNotice(message); })
      .then((stopListening) => { if (isUnmounted) stopListening(); else unlistenDeviceNotice = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor audio device changes."); });

    subscribeToDiskWarning(() => {
      if (!isUnmounted) setNotice("Disk space is running low. Recording will stop automatically at the configured limit.");
    }).then((stopListening) => { if (isUnmounted) stopListening(); else unlistenDiskWarning = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor disk space warnings."); });

    subscribeToRecordingLevels((value) => { if (!isUnmounted) setLevels(value); })
      .then((stopListening) => { if (isUnmounted) stopListening(); else unlistenLevels = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor audio levels."); });

    subscribeToSignalWarning((warning) => {
      if (isUnmounted) return;
      const message = warning === "system_quiet" ? "System audio has been quiet for 30 seconds. Check the selected output if you expected sound." : warning === "microphone_high" ? "Microphone audio is near full scale and may be clipping." : "System audio is near full scale and may be clipping.";
      setNotice(message);
    }).then((stopListening) => { if (isUnmounted) stopListening(); else unlistenSignalWarning = stopListening; })
      .catch(() => { if (!isUnmounted) setError("Unable to monitor audio warnings."); });

    subscribeToTranscripts((event) => {
      setTranscripts((prev) => [...prev, event]);
    })
      .then((stopListening) => {
        if (isUnmounted) stopListening();
        else unlistenTranscript = stopListening;
      })
      .catch((err) => {
        if (!isUnmounted) setError(`Failed to listen for transcripts: ${String(err)}`);
      });

    subscribeToRetranscriptionProgress((progress) => {
      if (isUnmounted) return;
      setRetranscribeProgress(progress);
      if (progress.phase === "completed") {
        setNotice(
          progress.warning
            ? `Re-transcription completed. Note: ${progress.warning}`
            : "Re-transcription completed.",
        );
        refreshMeetings();
        if (selectedMeetingIdRef.current === progress.meeting_id) {
          setIsRetranscribeOpen(false);
          setTranscriptTab("final");
          loadTranscript(progress.meeting_id, progress.version_id);
        }
      } else if (progress.phase === "failed") {
        setError(
          progress.error ? `Re-transcription failed: ${progress.error}` : "Re-transcription failed.",
        );
      } else if (progress.phase === "cancelled") {
        setNotice("Re-transcription cancelled.");
      }
    })
      .then((stopListening) => {
        if (isUnmounted) stopListening();
        else unlistenRetranscribe = stopListening;
      })
      .catch(() => {
        // Ignore if event listener cannot attach in non-Tauri test environments.
      });

    return () => {
      isUnmounted = true;
      unlistenFailure?.();
      unlistenPreviewWarning?.();
      unlistenLowDisk?.();
      unlistenDiskWarning?.();
      unlistenDeviceNotice?.();
      unlistenLevels?.();
      unlistenSignalWarning?.();
      unlistenSleep?.();
      unlistenRecovery?.();
      unlistenTranscript?.();
      unlistenRetranscribe?.();
    };
  }, [loadTranscript, refreshMeetings]);

  const handleSelectMeeting = (meetingId: string) => {
    setActiveView("studio");
    setEditingTitle(false);
    setEditingSegment(null);
    setSpeakerEdit(null);
    setSelectedMeetingId(meetingId);
    setTranscriptDetail(null);
    setTranscripts([]);
    setTranscriptTab(null);
    setNotice(null);
    loadTranscript(meetingId);
  };

  const handleRename = async () => {
    const title = titleDraft.trim();
    if (!selectedMeetingId || !title || title.length > 200) {
      setError("Enter a meeting title of 1 to 200 characters.");
      return;
    }
    setSavingTitle(true);
    try {
      await renameMeeting(selectedMeetingId, title);
      setMeetings((items) => items.map((item) => item.meeting_id === selectedMeetingId ? { ...item, title } : item));
      setEditingTitle(false);
      setError(null);
    } catch (err) { setError(`Failed to rename meeting: ${String(err)}`); }
    finally { setSavingTitle(false); }
  };

  const saveSegment = async (segmentId: number, text: string | null) => {
    const versionId = transcriptDetail?.selected_version?.id;
    if (!selectedMeetingId || versionId == null) return;
    setSegmentSaving(true);
    try {
      await editTranscriptSegment(selectedMeetingId, versionId, segmentId, text);
      setEditingSegment(null);
      loadTranscript(selectedMeetingId, versionId);
      refreshMeetings();
    } catch (err) { setError(`Failed to update transcript: ${String(err)}`); }
    finally { setSegmentSaving(false); }
  };

  const reassignSpeaker = async (segmentId: number, speaker: string) => {
    const versionId = transcriptDetail?.selected_version?.id;
    if (!selectedMeetingId || versionId == null) return;
    setSpeakerSaving(true);
    try {
      await reassignSegmentSpeaker(selectedMeetingId, versionId, segmentId, speaker);
      loadTranscript(selectedMeetingId, versionId);
      refreshMeetings();
    } catch (err) { setError(`Failed to reassign speaker: ${String(err)}`); }
    finally { setSpeakerSaving(false); }
  };

  const mergeSpeaker = async (source: string, from: string, into: string) => {
    const versionId = transcriptDetail?.selected_version?.id;
    if (!selectedMeetingId || versionId == null || !into) return;
    setSpeakerSaving(true);
    try {
      await mergeTranscriptSpeakers(selectedMeetingId, versionId, source, from, into);
      loadTranscript(selectedMeetingId, versionId);
      refreshMeetings();
    } catch (err) { setError(`Failed to merge speakers: ${String(err)}`); }
    finally { setSpeakerSaving(false); }
  };

  const saveSpeaker = async () => {
    const versionId = transcriptDetail?.selected_version?.id;
    if (!selectedMeetingId || !transcriptDetail || versionId == null || !speakerEdit || !speakerDraft.trim()) return;
    const name = speakerDraft.trim();
    if (transcriptDetail.segments.some((segment) => segment.speaker === name && (segment.speaker !== speakerEdit.name || segment.source !== speakerEdit.source))) {
      setError("That speaker name is already in use in this transcript.");
      return;
    }
    setSpeakerSaving(true);
    try {
      await renameTranscriptSpeaker(selectedMeetingId, versionId, speakerEdit.source, speakerEdit.name, name);
      setSpeakerEdit(null);
      setError(null);
      loadTranscript(selectedMeetingId, versionId);
      refreshMeetings();
    } catch (err) { setError(`Failed to rename speaker: ${String(err)}`); }
    finally { setSpeakerSaving(false); }
  };

  const handleSelectVersion = async (versionId: number) => {
    if (!selectedMeetingId) return;
    setEditingSegment(null);
    setSpeakerEdit(null);
    try {
      await setActiveTranscriptVersion(selectedMeetingId, versionId);
      loadTranscript(selectedMeetingId, versionId);
    } catch (err) {
      setError(`Failed to switch transcript version: ${String(err)}`);
    }
  };

  const handleToggleRecording = async () => {
    if (isBusy) return;
    setIsBusy(true);
    setError(null);
    setNotice(null);

    try {
      if (isRecording) {
        await stopRecording();
        setIsRecording(false);
        setIsPaused(false);
        setTimeout(refreshMeetings, 600);
      } else {
        setPreviewWarning(false);
        setLevels([0, 0]);
        setActiveView("studio");
        setSelectedMeetingId(null);
        setTranscriptDetail(null);
        setTranscripts([]);
        const failureCount = recordingFailureCountRef.current;
        await startRecording(selectedMic, selectedSys);
        if (recordingFailureCountRef.current === failureCount) setIsRecording(true);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setIsBusy(false);
    }
  };

  const handlePauseResume = async () => {
    if (isBusy || !isRecording) return;
    setIsBusy(true);
    setError(null);
    try {
      if (isPaused) {
        await resumeRecording();
        setIsPaused(false);
      } else {
        await pauseRecording();
        setIsPaused(true);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setIsBusy(false);
    }
  };

  const handleAddMarker = async () => {
    if (markerBusy) return;
    setMarkerBusy(true);
    try {
      await addRecordingMarker(markerNote);
      setMarkerNote("");
      setNotice("Marker added.");
    } catch (err) { setError(`Unable to add marker: ${String(err)}`); }
    finally { setMarkerBusy(false); }
  };

  const handleRecordingControl = useEffectEvent((action: string) => {
    if (action === "pause" && isRecording) void handlePauseResume();
    if (action === "marker" && isRecording) void handleAddMarker();
    if (action === "stop" && isRecording) void handleToggleRecording();
    if (action === "start" && !isRecording && selectedMic && selectedSys && !isLoadingDevices) {
      void handleToggleRecording();
    }
  });

  useEffect(() => {
    let active = true;
    let unsubscribe: (() => void) | undefined;
    subscribeToRecordingControl((action) => { if (active) handleRecordingControl(action); })
      .then((stop) => { if (active) unsubscribe = stop; else stop(); })
      .catch(() => { if (active) setError("Unable to connect recording controls."); });
    return () => { active = false; unsubscribe?.(); };
  }, []);

  const handleExport = (format: "json" | "txt" | "md" | "srt" | "vtt") => {
    if (transcripts.length === 0) return;

    const { content, mimeType, extension } =
      (format === "srt" || format === "vtt") && transcriptDetail && transcriptDetail.meeting_id === selectedMeetingId
        ? {
            content: subtitles(transcriptDetail.segments, format),
            mimeType: format === "vtt" ? "text/vtt" : "application/x-subrip",
            extension: format,
          }
        : format === "json"
        ? {
            content: JSON.stringify(transcripts, null, 2),
            mimeType: "application/json",
            extension: "json",
          }
        : format === "md"
        ? {
            content: transcripts.map((t) => `**[${formatTime(t.time_ms)}] ${t.speaker.replace(/[\\*_[\]]/g, "\\$&")}** (${t.source})\n\n${t.text}\n`).join("\n"),
            mimeType: "text/markdown",
            extension: "md",
          }
        : {
            content: transcripts
              .map(
                (t) => `[${formatTime(t.time_ms)}] ${t.speaker} (${t.source}):\n${t.text}\n`,
              )
              .join("\n"),
            mimeType: "text/plain",
            extension: "txt",
          };

    const blob = new Blob([content], { type: mimeType });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `transcript_${new Date().toISOString().slice(0, 19).replace(/:/g, "-")}.${extension}`;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    URL.revokeObjectURL(url);
  };

  const formatTime = (timeMs: number) => {
    const totalSeconds = Math.floor(timeMs / 1000);
    const minutes = Math.floor(totalSeconds / 60);
    const seconds = totalSeconds % 60;
    return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  };

  const savedVersions = transcriptDetail?.meeting_id === selectedMeetingId ? transcriptDetail.versions : [];
  const activeVersion = transcriptDetail?.meeting_id === selectedMeetingId ? transcriptDetail.selected_version : null;
  const displayedTab = transcriptTab ?? (activeVersion?.kind === "live" ? "live" : "final");
  const displayedVersions = savedVersions.filter(version => (version.kind === "live") === (displayedTab === "live"));
  const showTranscript = isRecording || (activeVersion
    ? (activeVersion.kind === "live") === (displayedTab === "live")
    : transcriptTab === null);
  const openTranscriptTab = (tab: "live" | "final") => {
    setTranscriptTab(tab);
    setEditingSegment(null);
    setSpeakerEdit(null);
    if (!selectedMeetingId || (activeVersion && (activeVersion.kind === "live") === (tab === "live"))) return;
    const version = savedVersions.find(candidate => (candidate.kind === "live") === (tab === "live"));
    if (version) loadTranscript(selectedMeetingId, version.id);
  };

  const activeTitle = isRecording
    ? "Live Transcript"
    : selectedMeeting
      ? selectedMeeting.title
      : "Live Transcript";

  return (
    <div className="orca-shell">
      {/* Left Sidebar */}
      <aside className="orca-sidebar">
        <div className="orca-brand">
          <div className="orca-brand-left">
            <div className="orca-brand-mark">
              <IconWaveform size={18} />
            </div>
            <div>
              <h1 className="orca-brand-title">Orca</h1>
              <div className="orca-brand-sub">Local Meeting Studio</div>
            </div>
          </div>
          {isRecording && (
            <div className={`orca-live-pill${isPaused ? " is-paused" : ""}`}>
              <span className="orca-live-dot" />
              <span>{isPaused ? "PAUSED" : "RECORDING"}</span>
            </div>
          )}
        </div>

        <nav className="orca-nav" aria-label="Primary navigation">
          <button
            type="button"
            className={`orca-nav-btn${activeView === "studio" ? " is-active" : ""}`}
            onClick={() => setActiveView("studio")}
          >
            <IconTranscript size={16} />
            <span>Studio &amp; Transcripts</span>
          </button>
          <button
            type="button"
            className={`orca-nav-btn${activeView === "settings" ? " is-active" : ""}`}
            onClick={() => setActiveView("settings")}
          >
            <IconFolder size={16} />
            <span>Storage Settings</span>
          </button>
        </nav>

        {selectedMeeting && !isRecording && (
          <div className="orca-meeting-rename">
            {editingTitle ? (
              <form onSubmit={(event) => { event.preventDefault(); void handleRename(); }}>
                <label htmlFor="meeting-title">Meeting title</label>
                <input id="meeting-title" value={titleDraft} maxLength={200} onChange={(event) => setTitleDraft(event.target.value)} autoFocus disabled={savingTitle} />
                <button type="submit" disabled={savingTitle || !titleDraft.trim()}>Save</button>
                <button type="button" disabled={savingTitle} onClick={() => setEditingTitle(false)}>Cancel</button>
              </form>
            ) : (
              <button type="button" className="orca-btn orca-btn-sm" onClick={() => { setTitleDraft(selectedMeeting.title); setEditingTitle(true); }}>Rename meeting</button>
            )}
          </div>
        )}
        {selectedMeeting && !isRecording && <MeetingNotes key={selectedMeeting.meeting_id} meetingId={selectedMeeting.meeting_id} />}
        <MeetingsList
          meetings={meetings}
          selectedMeetingId={selectedMeetingId}
          onSelect={handleSelectMeeting}
          onRefresh={refreshMeetings}
          disabled={isBusy || isRecording}
        />
      </aside>

      {/* Main Workspace */}
      <main className="orca-main">
        {activeView === "settings" ? (
          <>
            <StorageSettingsPanel disabled={isRecording || isBusy} />
            <DiskGuardSettings disabled={isRecording || isBusy} />
            <RecordingHotkeySettings />
            <InstalledModels />
            <TranscriptionSettings />
            <ProcessingQueue />
          </>
        ) : (
          <>
            {/* Top Studio Toolbar */}
            <header className="orca-topbar">
              {!isRecording && isLoadingDevices && (
                <p className="orca-hint">Loading audio devices...</p>
              )}

              {!isRecording && deviceError && (
                <div className="orca-banner orca-banner-error" style={{ flex: 1 }}>
                  <span>{deviceError}</span>
                  <button type="button" className="orca-btn orca-btn-sm" onClick={loadDevices}>
                    Retry device loading
                  </button>
                </div>
              )}

              {!isRecording &&
                !isLoadingDevices &&
                !deviceError &&
                micDevices.length === 0 &&
                sysDevices.length === 0 && (
                  <p className="orca-hint">No audio devices available.</p>
                )}

              {!isRecording &&
                !isLoadingDevices &&
                !deviceError &&
                (micDevices.length > 0 || sysDevices.length > 0) && (
                  <div className="orca-devices">
                    <div className="orca-field">
                      <label htmlFor="orca-mic-select" className="orca-label">
                        <IconMic size={13} />
                        Microphone Input
                      </label>
                      <select
                        id="orca-mic-select"
                        className="orca-select"
                        value={selectedMic}
                        onChange={(e) => setSelectedMic(e.target.value)}
                      >
                        <option value="@default">Follow Windows default</option>
                        {micDevices.map((d) => (
                          <option key={d.id} value={d.id}>
                            {d.name} {d.is_default ? "(Default)" : ""}
                          </option>
                        ))}
                      </select>
                    </div>

                    <div className="orca-field">
                      <label htmlFor="orca-sys-select" className="orca-label">
                        <IconSpeaker size={13} />
                        System Audio (Loopback)
                      </label>
                      <select
                        id="orca-sys-select"
                        className="orca-select"
                        value={selectedSys}
                        onChange={(e) => setSelectedSys(e.target.value)}
                      >
                        <option value="@default">Follow Windows default</option>
                        {sysDevices.map((d) => (
                          <option key={d.id} value={d.id}>
                            {d.name} {d.is_default ? "(Default)" : ""}
                          </option>
                        ))}
                      </select>
                    </div>
                  </div>
                )}

              {isRecording && (
                <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                  <div className={`orca-live-pill${isPaused ? " is-paused" : ""}`}>
                    <span className="orca-live-dot" />
                    <span>{isPaused ? "Session Paused" : "Capturing Dual Streams"}</span>
                  </div>
                  <span className="orca-hint">Native WAV originals are retained; playback audio is compressed on stop</span>
                </div>
              )}

              {isRecording && <div className="orca-devices" aria-label="Audio levels">
                <label>Microphone <meter aria-label="Microphone level" min={0} max={1} value={levels[0]} /></label>
                <label>System audio <meter aria-label="System audio level" min={0} max={1} value={levels[1]} /></label>
              </div>}

              <div className="orca-actions">
                <button
                  type="button"
                  onClick={handleToggleRecording}
                  disabled={isBusy || isLoadingDevices || !selectedMic || !selectedSys}
                  className={`orca-btn ${isRecording ? "orca-btn-stop" : "orca-btn-record"}`}
                >
                  {isRecording ? <IconStop size={14} /> : <IconMic size={15} />}
                  {isRecording ? "Stop Recording" : "Start Recording"}
                </button>

                {isRecording && (
                  <button
                    type="button"
                    onClick={handlePauseResume}
                    disabled={isBusy}
                    className="orca-btn orca-btn-pause"
                  >
                    {isPaused ? <IconPlay size={14} /> : <IconPause size={14} />}
                    {isPaused ? "Resume" : "Pause"}
                  </button>
                )}
              </div>
              {isRecording && <ActiveRecordingMetadata />}
              {isRecording && <form onSubmit={(event) => { event.preventDefault(); void handleAddMarker(); }}>
                <label htmlFor="marker-note">Marker note (optional)</label>{" "}
                <input id="marker-note" className="orca-input" maxLength={500} value={markerNote} onChange={(event) => setMarkerNote(event.target.value)} disabled={markerBusy} />{" "}
                <button type="submit" className="orca-btn orca-btn-sm" disabled={markerBusy || isBusy}>Add marker</button>
              </form>}
            </header>

            {previewWarning && <div className="orca-banner orca-banner-error" role="status">
              Live transcription may be incomplete. You can re-transcribe the saved recording.
            </div>}
            {notice && (
              <div className="orca-banner orca-banner-info" role="status">
                <span>{notice}</span>
                <button
                  type="button"
                  className="orca-btn orca-btn-sm orca-btn-icon"
                  onClick={() => setNotice(null)}
                  aria-label="Dismiss notice"
                >
                  <IconClose size={14} />
                </button>
              </div>
            )}

            {error && (
              <div className="orca-banner orca-banner-error" role="alert">
                <span>{error}</span>
                <button
                  type="button"
                  className="orca-btn orca-btn-sm orca-btn-icon"
                  onClick={() => setError(null)}
                  aria-label="Dismiss error"
                >
                  <IconClose size={14} />
                </button>
              </div>
            )}

            {/* Transcript Card */}
            {selectedMeeting && !isRecording && (selectedMeeting.status === "interrupted" || selectedMeeting.status === "failed") && (
              <div className="orca-recovery-notice" role="status">
                <strong>{selectedMeeting.status === "interrupted" ? "Recording interrupted" : "Recording failed"}</strong>
                <p>Audio and transcript data may be incomplete. Check the recording and transcript below; available audio can be re-transcribed.</p>
              </div>
            )}
            {selectedMeeting && !isRecording && <RecordingPlayer key={selectedMeeting.meeting_id} meeting={selectedMeeting} playerRef={playerRef} />}
            {selectedMeeting && !isRecording && <MeetingMarkers key={selectedMeeting.meeting_id} meetingId={selectedMeeting.meeting_id} onSeek={(timeMs) => playerRef.current?.seek(selectedMeeting.microphone_recording ? "microphone" : "system", timeMs)} />}
            {selectedMeeting && !isRecording && transcriptDetail?.meeting_id === selectedMeetingId && showTranscript && <SpeakerOverview segments={transcriptDetail.segments} onSeek={(source, timeMs) => playerRef.current?.seek(source, timeMs)} />}
            <section className="orca-card" aria-label="Transcript workspace">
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
                      <button type="button" className="orca-btn orca-btn-sm" aria-pressed={displayedTab === "live"} onClick={() => openTranscriptTab("live")}>Live Draft</button>
                      <button type="button" className="orca-btn orca-btn-sm" aria-pressed={displayedTab === "final"} onClick={() => openTranscriptTab("final")}>Final</button>
                    </div>
                  )}
                  {!isRecording && activeVersion && showTranscript && displayedVersions.length > 0 && (
                    <label htmlFor="transcript-version-select" className="orca-version-control">
                      <span>Version</span>
                      <select
                        id="transcript-version-select"
                        className="orca-select"
                        value={activeVersion.id}
                        onChange={(e) => handleSelectVersion(Number(e.target.value))}
                      >
                        {displayedVersions.map((v) => (
                          <option key={v.id} value={v.id}>
                            [{v.kind}] {v.model_name ?? "unknown"}
                            {v.detected_speakers ? ` · ${v.detected_speakers} spk` : ""}
                            {` · ${v.segment_count} segs`}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}

                  {!isRecording && selectedMeetingId && (
                    <button
                      type="button"
                      className="orca-btn orca-btn-sm orca-btn-primary"
                      onClick={() => setIsRetranscribeOpen(true)}
                    >
                      <IconSparkles size={14} />
                      Re-transcribe
                    </button>
                  )}

                  {showTranscript && transcripts.length > 0 && !isRecording && (
                    <>
                      <button
                        type="button"
                        className="orca-btn orca-btn-sm"
                        onClick={() => handleExport("txt")}
                      >
                        <IconDownload size={13} />
                        Export TXT
                      </button>
                      {transcriptDetail?.meeting_id === selectedMeetingId && transcriptDetail.selected_version && <>
                        <button type="button" className="orca-btn orca-btn-sm" onClick={() => handleExport("srt")}>Export SRT</button>
                        <button type="button" className="orca-btn orca-btn-sm" onClick={() => handleExport("vtt")}>Export VTT</button>
                      </>}
                      <button type="button" className="orca-btn orca-btn-sm" onClick={() => handleExport("md")}>
                        <IconDownload size={13} /> Export Markdown
                      </button>
                      <button
                        type="button"
                        className="orca-btn orca-btn-sm"
                        onClick={() => handleExport("json")}
                      >
                        <IconDownload size={13} />
                        Export JSON
                      </button>
                    </>
                  )}
                </div>
              </div>

              <div className="orca-transcript-body">
                {!showTranscript || transcripts.length === 0 ? (
                  <div className="orca-empty-state">
                    <div className="orca-empty-icon">
                      <IconWaveform size={24} />
                    </div>
                    <p className="orca-empty-title">{!showTranscript
                      ? displayedVersions.length > 0 ? "Loading transcript..." : displayedTab === "live" ? "No live draft was saved." : "No final transcript yet."
                      : "No transcript yet."}</p>
                    <p className="orca-empty-desc">
                      {isRecording
                        ? "Listening for speech on your microphone and system audio..."
                        : "Start a recording to see live transcription, or pick a saved meeting from the sidebar."}
                    </p>
                  </div>
                ) : (
                  transcripts.map((t, index) => {
                    const segment = !isRecording && transcriptDetail?.meeting_id === selectedMeetingId ? transcriptDetail.segments[index] : undefined;
                    const isMic = t.source === "microphone";
                    return (
                      <article
                        key={`${t.time_ms}-${t.source}-${t.speaker}-${t.text.slice(0, 24)}`}
                        className={`orca-segment ${isMic ? "is-mic" : "is-sys"}`}
                      >
                        <div className="orca-avatar" aria-hidden="true">
                          {speakerInitials(t.speaker)}
                        </div>
                        <div className="orca-segment-content">
                          <div className="orca-segment-meta">
                            <span>
                              {selectedMeeting && !isRecording && (t.source === "microphone" || t.source === "system") ? (
                                <button type="button" className="orca-segment-seek" onClick={() => playerRef.current?.seek(t.source as "microphone" | "system", t.time_ms)} aria-label={`Seek to ${formatTime(t.time_ms)} in ${t.source} audio`}>[{formatTime(t.time_ms)}]</button>
                              ) : `[${formatTime(t.time_ms)}]`} {t.speaker} (
                              {isMic ? "Microphone" : "System Audio"})
                            </span>
                          </div>
                          {segment && editingSegment === segment.id ? (
                            <form onSubmit={(event) => { event.preventDefault(); void saveSegment(segment.id, segmentDraft); }}>
                              <label htmlFor={`edit-segment-${segment.id}`}>Edit transcript segment</label>
                              <textarea id={`edit-segment-${segment.id}`} className="orca-input" value={segmentDraft} onChange={(event) => setSegmentDraft(event.target.value)} disabled={segmentSaving} />
                              <button type="submit" disabled={segmentSaving || !segmentDraft.trim()}>Save</button>
                              <button type="button" disabled={segmentSaving} onClick={() => setEditingSegment(null)}>Cancel</button>
                            </form>
                          ) : <p className="orca-segment-text">{t.text}</p>}
                          {segment && transcriptDetail && new Set(transcriptDetail.segments.filter((item) => item.source === segment.source).map((item) => item.speaker)).size > 1 && (
                            <label>Assign speaker
                              <select aria-label={`Assign speaker for segment at ${formatTime(segment.start_ms)}`} value={segment.speaker} disabled={speakerSaving} onChange={(event) => void reassignSpeaker(segment.id, event.target.value)}>
                                {[...new Set(transcriptDetail.segments.filter((item) => item.source === segment.source).map((item) => item.speaker))].map((speaker) => <option key={speaker} value={speaker}>{speaker}</option>)}
                              </select>
                            </label>
                          )}
                          {segment && transcriptDetail && transcriptDetail.segments.findIndex((item) => item.source === segment.source && item.speaker === segment.speaker) === index && new Set(transcriptDetail.segments.filter((item) => item.source === segment.source).map((item) => item.speaker)).size > 1 && (
                            <label>Merge speaker into
                              <select aria-label={`Merge ${segment.speaker} into`} value="" disabled={speakerSaving} onChange={(event) => void mergeSpeaker(segment.source, segment.speaker, event.target.value)}>
                                <option value="">Choose speaker</option>
                                {[...new Set(transcriptDetail.segments.filter((item) => item.source === segment.source && item.speaker !== segment.speaker).map((item) => item.speaker))].map((speaker) => <option key={speaker} value={speaker}>{speaker}</option>)}
                              </select>
                            </label>
                          )}
                          {segment && <div>
                            {speakerEdit?.source === segment.source && speakerEdit.name === segment.speaker && transcriptDetail?.segments.findIndex((item) => item.source === segment.source && item.speaker === segment.speaker) === index ? (
                              <form onSubmit={(event) => { event.preventDefault(); void saveSpeaker(); }}>
                                <label>Speaker name <input className="orca-input" maxLength={100} value={speakerDraft} onChange={(event) => setSpeakerDraft(event.target.value)} disabled={speakerSaving} /></label>
                                <button type="submit" disabled={speakerSaving || !speakerDraft.trim()}>Save name</button>
                                <button type="button" disabled={speakerSaving} onClick={() => setSpeakerEdit(null)}>Cancel</button>
                              </form>
                            ) : <button type="button" className="orca-btn orca-btn-sm" disabled={speakerSaving} onClick={() => { setSpeakerEdit({ source: segment.source, name: segment.speaker }); setSpeakerDraft(segment.speaker); }}>Rename speaker</button>}
                          </div>}
                          {segment && editingSegment !== segment.id && <div>
                            <button type="button" className="orca-btn orca-btn-sm" disabled={segmentSaving} onClick={() => { setEditingSegment(segment.id); setSegmentDraft(segment.text); }}>Edit</button>
                            {segment.is_edited && <button type="button" className="orca-btn orca-btn-sm" disabled={segmentSaving} onClick={() => void saveSegment(segment.id, null)}>Restore original</button>}
                          </div>}
                        </div>
                      </article>
                    );
                  })
                )}
              </div>
            </section>
          </>
        )}
      </main>

      {selectedMeetingId && (
        <RetranscribeModal
          meetingId={selectedMeetingId}
          isOpen={isRetranscribeOpen}
          progress={retranscribeProgress}
          onClose={() => setIsRetranscribeOpen(false)}
          onStarted={() => {
            setError(null);
            setNotice("Re-transcription queued...");
          }}
        />
      )}
    </div>
  );
}

export default App;
