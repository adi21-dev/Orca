import { useState, useEffect, useCallback } from "react";
import StorageSettingsPanel from "./StorageSettingsPanel";
import MeetingsList from "./MeetingsList";
import RetranscribeModal from "./RetranscribeModal";
import {
  getAudioDevices,
  getMeetingTranscript,
  listMeetings,
  pauseRecording,
  resumeRecording,
  setActiveTranscriptVersion,
  startRecording,
  stopRecording,
  subscribeToRetranscriptionProgress,
  subscribeToTranscripts,
  type AudioDevice,
  type MeetingSummaryDto,
  type RetranscriptionProgressDto,
  type TranscriptDetailDto,
  type TranscriptEvent,
} from "./api/recorder";

function App() {
  const [isRecording, setIsRecording] = useState(false);
  const [isPaused, setIsPaused] = useState(false);
  const [isBusy, setIsBusy] = useState(false);
  const [transcripts, setTranscripts] = useState<TranscriptEvent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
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
  const [transcriptDetail, setTranscriptDetail] = useState<TranscriptDetailDto | null>(null);
  const [isRetranscribeOpen, setIsRetranscribeOpen] = useState(false);
  const [retranscribeProgress, setRetranscribeProgress] =
    useState<RetranscriptionProgressDto | null>(null);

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
    loadDevices();
    refreshMeetings();

    let unlistenTranscript: (() => void) | undefined;
    let unlistenRetranscribe: (() => void) | undefined;
    let isUnmounted = false;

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
        setIsRetranscribeOpen(false);
        refreshMeetings();
        loadTranscript(progress.meeting_id, progress.version_id);
      } else if (progress.phase === "failed") {
        setError(progress.error ? `Re-transcription failed: ${progress.error}` : "Re-transcription failed.");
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
      unlistenTranscript?.();
      unlistenRetranscribe?.();
    };
  }, [loadDevices, loadTranscript, refreshMeetings]);

  const handleSelectMeeting = (meetingId: string) => {
    setSelectedMeetingId(meetingId);
    setNotice(null);
    loadTranscript(meetingId);
  };

  const handleSelectVersion = async (versionId: number) => {
    if (!selectedMeetingId) return;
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
        setSelectedMeetingId(null);
        setTranscriptDetail(null);
        setTranscripts([]);
        await startRecording(selectedMic, selectedSys);
        setIsRecording(true);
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

  const handleExport = (format: "json" | "txt") => {
    if (transcripts.length === 0) return;

    const { content, mimeType, extension } =
      format === "json"
        ? {
            content: JSON.stringify(transcripts, null, 2),
            mimeType: "application/json",
            extension: "json",
          }
        : {
            content: transcripts
              .map(
                (t) =>
                  `[${formatTime(t.time_ms)}] ${t.speaker} (${t.source}):\n${t.text}\n`,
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

  return (
    <div style={{ padding: "24px", fontFamily: "system-ui, sans-serif", maxWidth: "900px", margin: "0 auto" }}>
      <header style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "24px" }}>
        <h1 style={{ margin: 0 }}>
          Orca <span style={{ fontSize: "0.5em", color: "#718096" }}>v1.0</span>
        </h1>
        {isRecording && (
          <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
            <span
              style={{
                width: "12px",
                height: "12px",
                borderRadius: "50%",
                backgroundColor: isPaused ? "#d69e2e" : "#e53e3e",
                animation: isPaused ? "none" : "pulse 1.5s infinite",
              }}
            ></span>
            <span style={{ fontWeight: "bold", color: isPaused ? "#d69e2e" : "#e53e3e" }}>
              {isPaused ? "PAUSED" : "RECORDING"}
            </span>
          </div>
        )}
      </header>

      <StorageSettingsPanel disabled={isRecording || isBusy} />

      {/* Device Selection */}
      {!isRecording && isLoadingDevices && <p>Loading audio devices...</p>}
      {!isRecording && deviceError && (
        <div
          style={{
            padding: "12px",
            marginBottom: "16px",
            backgroundColor: "#fed7d7",
            color: "#9b2c2c",
            borderRadius: "6px",
            border: "1px solid #fc8181",
          }}
        >
          <span>{deviceError}</span>
          <button onClick={loadDevices} style={{ marginLeft: "12px" }}>
            Retry device loading
          </button>
        </div>
      )}
      {!isRecording && !isLoadingDevices && !deviceError && micDevices.length === 0 && sysDevices.length === 0 && (
        <p>No audio devices available.</p>
      )}
      {!isRecording && !isLoadingDevices && !deviceError && (micDevices.length > 0 || sysDevices.length > 0) && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "1fr 1fr",
            gap: "16px",
            marginBottom: "24px",
            padding: "16px",
            backgroundColor: "#f7fafc",
            borderRadius: "8px",
          }}
        >
          <div>
            <label style={{ display: "block", fontSize: "14px", fontWeight: "600", marginBottom: "4px" }}>
              Microphone Input
            </label>
            <select
              value={selectedMic}
              onChange={(e) => setSelectedMic(e.target.value)}
              style={{ width: "100%", padding: "8px", borderRadius: "4px", border: "1px solid #cbd5e0" }}
            >
              {micDevices.map((d) => (
                <option key={d.id} value={d.id}>
                  {d.name} {d.is_default ? "(Default)" : ""}
                </option>
              ))}
            </select>
          </div>
          <div>
            <label style={{ display: "block", fontSize: "14px", fontWeight: "600", marginBottom: "4px" }}>
              System Audio (Loopback)
            </label>
            <select
              value={selectedSys}
              onChange={(e) => setSelectedSys(e.target.value)}
              style={{ width: "100%", padding: "8px", borderRadius: "4px", border: "1px solid #cbd5e0" }}
            >
              {sysDevices.map((d) => (
                <option key={d.id} value={d.id}>
                  {d.name} {d.is_default ? "(Default)" : ""}
                </option>
              ))}
            </select>
          </div>
        </div>
      )}

      {/* Controls */}
      <div style={{ display: "flex", gap: "12px", marginBottom: "24px", flexWrap: "wrap" }}>
        <button
          onClick={handleToggleRecording}
          disabled={isBusy || isLoadingDevices || !selectedMic || !selectedSys}
          style={{
            padding: "12px 24px",
            fontSize: "16px",
            fontWeight: "600",
            backgroundColor: isRecording ? "#e53e3e" : "#38a169",
            color: "white",
            border: "none",
            borderRadius: "6px",
            cursor: isBusy ? "not-allowed" : "pointer",
            opacity: isBusy ? 0.6 : 1,
            display: "flex",
            alignItems: "center",
            gap: "8px",
          }}
        >
          {isRecording ? "Stop Recording" : "Start Recording"}
        </button>

        {isRecording && (
          <button
            onClick={handlePauseResume}
            disabled={isBusy}
            style={{
              padding: "12px 24px",
              fontSize: "16px",
              fontWeight: "600",
              backgroundColor: isPaused ? "#38a169" : "#d69e2e",
              color: "white",
              border: "none",
              borderRadius: "6px",
              cursor: "pointer",
            }}
          >
            {isPaused ? "Resume" : "Pause"}
          </button>
        )}

        {!isRecording && selectedMeetingId && (
          <button
            type="button"
            onClick={() => setIsRetranscribeOpen(true)}
            style={{
              padding: "12px 16px",
              borderRadius: "6px",
              border: "none",
              backgroundColor: "#3182ce",
              color: "white",
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            Re-transcribe
          </button>
        )}

        {transcripts.length > 0 && !isRecording && (
          <div style={{ display: "flex", gap: "8px", marginLeft: "auto" }}>
            <button
              onClick={() => handleExport("txt")}
              style={{
                padding: "12px 16px",
                borderRadius: "6px",
                border: "1px solid #cbd5e0",
                backgroundColor: "white",
                cursor: "pointer",
              }}
            >
              Export TXT
            </button>
            <button
              onClick={() => handleExport("json")}
              style={{
                padding: "12px 16px",
                borderRadius: "6px",
                border: "1px solid #cbd5e0",
                backgroundColor: "white",
                cursor: "pointer",
              }}
            >
              Export JSON
            </button>
          </div>
        )}
      </div>

      {!isRecording && (
        <MeetingsList
          meetings={meetings}
          selectedMeetingId={selectedMeetingId}
          onSelect={handleSelectMeeting}
          onRefresh={refreshMeetings}
          disabled={isBusy}
        />
      )}

      {notice && (
        <div
          style={{
            padding: "12px",
            marginBottom: "16px",
            backgroundColor: "#ebf8ff",
            color: "#2c5282",
            borderRadius: "6px",
            border: "1px solid #90cdf4",
          }}
        >
          {notice}
        </div>
      )}

      {error && (
        <div
          style={{
            padding: "12px",
            marginBottom: "16px",
            backgroundColor: "#fed7d7",
            color: "#9b2c2c",
            borderRadius: "6px",
            border: "1px solid #fc8181",
          }}
        >
          {error}
        </div>
      )}

      {/* Version Switcher */}
      {!isRecording && transcriptDetail && transcriptDetail.versions.length > 0 && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            marginBottom: "10px",
            fontSize: "13px",
          }}
        >
          <label htmlFor="transcript-version-select" style={{ fontWeight: 600, color: "#4a5568" }}>
            Transcript Version:
          </label>
          <select
            id="transcript-version-select"
            value={transcriptDetail.selected_version?.id ?? ""}
            onChange={(e) => handleSelectVersion(Number(e.target.value))}
            style={{
              padding: "6px 10px",
              borderRadius: "4px",
              border: "1px solid #cbd5e0",
              maxWidth: "70%",
            }}
          >
            {transcriptDetail.versions.map((v) => (
              <option key={v.id} value={v.id}>
                [{v.kind}] {v.model_name ?? "unknown model"}
                {v.detected_speakers ? ` · ${v.detected_speakers} spk` : ""}
                {` · ${v.segment_count} segs`}
              </option>
            ))}
          </select>
        </div>
      )}

      {/* Transcript Viewer */}
      <div
        style={{
          border: "1px solid #e2e8f0",
          padding: "16px",
          height: "420px",
          overflowY: "auto",
          borderRadius: "8px",
          backgroundColor: "#ffffff",
        }}
      >
        {transcripts.length === 0 ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              justifyContent: "center",
              height: "100%",
              color: "#a0aec0",
            }}
          >
            <p>No transcript yet.</p>
          </div>
        ) : (
          transcripts.map((t, idx) => (
            <div
              key={`${t.time_ms}-${t.source}-${t.speaker}-${idx}`}
              style={{
                marginBottom: "16px",
                padding: "12px",
                backgroundColor: t.source === "microphone" ? "#ebf8ff" : "#fffff0",
                borderRadius: "6px",
                borderLeft: `4px solid ${t.source === "microphone" ? "#3182ce" : "#d69e2e"}`,
              }}
            >
              <div
                style={{
                  fontSize: "12px",
                  fontWeight: "700",
                  color: t.source === "microphone" ? "#2b6cb0" : "#975a16",
                  marginBottom: "4px",
                }}
              >
                [{formatTime(t.time_ms)}] {t.speaker} (
                {t.source === "microphone" ? "Microphone" : "System Audio"})
              </div>
              <div style={{ fontSize: "15px", lineHeight: "1.5", color: "#2d3748" }}>{t.text}</div>
            </div>
          ))
        )}
      </div>

      {selectedMeetingId && (
        <RetranscribeModal
          meetingId={selectedMeetingId}
          isOpen={isRetranscribeOpen}
          progress={retranscribeProgress}
          onClose={() => setIsRetranscribeOpen(false)}
          onStarted={() => {
            setError(null);
            setNotice("Re-transcription started...");
          }}
        />
      )}

      <style>{`
        @keyframes pulse {
          0% { opacity: 1; }
          50% { opacity: 0.4; }
          100% { opacity: 1; }
        }
      `}</style>
    </div>
  );
}

export default App;
