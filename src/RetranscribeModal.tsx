import { useEffect, useState } from "react";
import {
  cancelRetranscription,
  listModels,
  startRetranscription,
  type ModelInfoDto,
  type RetranscriptionProgressDto,
} from "./api/recorder";

interface RetranscribeModalProps {
  meetingId: string;
  isOpen: boolean;
  progress: RetranscriptionProgressDto | null;
  onClose: () => void;
  onStarted: (jobId: number) => void;
}

function formatSizeMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(0)} MB`;
}

const SPEAKER_OPTIONS: Array<{ label: string; value: string }> = [
  { label: "Auto-detect", value: "auto" },
  { label: "1 speaker", value: "1" },
  { label: "2 speakers", value: "2" },
  { label: "3 speakers", value: "3" },
  { label: "4 speakers", value: "4" },
  { label: "5 speakers", value: "5" },
  { label: "6 speakers", value: "6" },
];

export default function RetranscribeModal({
  meetingId,
  isOpen,
  progress,
  onClose,
  onStarted,
}: RetranscribeModalProps) {
  const [models, setModels] = useState<ModelInfoDto[]>([]);
  const [loadingModels, setLoadingModels] = useState(false);
  const [selectedAsrId, setSelectedAsrId] = useState("");
  const [selectedDiarizeId, setSelectedDiarizeId] = useState("");
  const [speakersValue, setSpeakersValue] = useState("auto");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const asrModels = models.filter((m) => m.roles.includes("asr"));
  const diarizeModels = models.filter((m) => m.roles.includes("diarize"));
  const selectedDiarizer = diarizeModels.find((m) => m.id === selectedDiarizeId) ?? null;

  const isRunning =
    progress !== null &&
    progress.meeting_id === meetingId &&
    progress.phase !== "completed" &&
    progress.phase !== "failed" &&
    progress.phase !== "cancelled";

  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    setLoadingModels(true);
    setError(null);
    listModels()
      .then((result) => {
        if (cancelled) return;
        setModels(result);
        const defaultAsr = result.find((m) => m.roles.includes("asr"));
        if (defaultAsr) {
          setSelectedAsrId((prev) => prev || defaultAsr.id);
        }
        const defaultDiarize = result.find((m) => m.roles.includes("diarize"));
        if (defaultDiarize) {
          setSelectedDiarizeId((prev) => prev || defaultDiarize.id);
        }
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoadingModels(false);
      });
    return () => {
      cancelled = true;
    };
  }, [isOpen]);

  if (!isOpen) return null;

  const requestedSpeakers = speakersValue === "auto" ? null : Number(speakersValue);
  const exceedsDiarizerLimit =
    selectedDiarizer !== null &&
    selectedDiarizer.max_speakers !== null &&
    requestedSpeakers !== null &&
    requestedSpeakers > selectedDiarizer.max_speakers;

  const handleStart = async () => {
    if (!selectedAsrId || submitting || isRunning) return;
    setSubmitting(true);
    setError(null);
    try {
      const jobId = await startRetranscription({
        meeting_id: meetingId,
        asr_model_id: selectedAsrId,
        diarization_model_id:
          requestedSpeakers === 1 || !selectedDiarizeId ? null : selectedDiarizeId,
        num_speakers: requestedSpeakers,
      });
      onStarted(jobId);
    } catch (err) {
      setError(String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleCancel = async () => {
    if (!progress || !isRunning) return;
    try {
      await cancelRetranscription(progress.job_id);
    } catch (err) {
      setError(String(err));
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Re-transcribe recording"
      style={{
        position: "fixed",
        inset: 0,
        backgroundColor: "rgba(0, 0, 0, 0.4)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        zIndex: 1000,
      }}
    >
      <div
        style={{
          backgroundColor: "white",
          borderRadius: "10px",
          padding: "24px",
          width: "100%",
          maxWidth: "480px",
          boxShadow: "0 10px 25px rgba(0, 0, 0, 0.15)",
        }}
      >
        <h3 style={{ marginTop: 0, marginBottom: "16px", fontSize: "18px" }}>
          Re-transcribe Recording
        </h3>

        {loadingModels ? (
          <p style={{ color: "#718096", fontSize: "14px" }}>Loading installed models...</p>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: "14px" }}>
            <div>
              <label
                htmlFor="retranscribe-asr-model"
                style={{ display: "block", fontSize: "13px", fontWeight: 600, marginBottom: "4px" }}
              >
                Transcription Model (ASR)
              </label>
              <select
                id="retranscribe-asr-model"
                value={selectedAsrId}
                disabled={isRunning || asrModels.length === 0}
                onChange={(e) => setSelectedAsrId(e.target.value)}
                style={{
                  width: "100%",
                  padding: "8px",
                  borderRadius: "4px",
                  border: "1px solid #cbd5e0",
                }}
              >
                {asrModels.length === 0 ? (
                  <option value="">No ASR models found</option>
                ) : (
                  asrModels.map((model) => (
                    <option key={model.id} value={model.id}>
                      {model.name} ({formatSizeMb(model.size_bytes)}
                      {model.is_bundled ? ", bundled" : ", local"})
                    </option>
                  ))
                )}
              </select>
            </div>

            <div>
              <label
                htmlFor="retranscribe-speakers"
                style={{ display: "block", fontSize: "13px", fontWeight: 600, marginBottom: "4px" }}
              >
                Number of Speakers (Remote Audio)
              </label>
              <select
                id="retranscribe-speakers"
                value={speakersValue}
                disabled={isRunning}
                onChange={(e) => setSpeakersValue(e.target.value)}
                style={{
                  width: "100%",
                  padding: "8px",
                  borderRadius: "4px",
                  border: "1px solid #cbd5e0",
                }}
              >
                {SPEAKER_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>

            <div>
              <label
                htmlFor="retranscribe-diarizer"
                style={{ display: "block", fontSize: "13px", fontWeight: 600, marginBottom: "4px" }}
              >
                Speaker Diarization Model
              </label>
              {diarizeModels.length > 0 ? (
                <select
                  id="retranscribe-diarizer"
                  value={selectedDiarizeId}
                  disabled={isRunning || requestedSpeakers === 1}
                  onChange={(e) => setSelectedDiarizeId(e.target.value)}
                  style={{
                    width: "100%",
                    padding: "8px",
                    borderRadius: "4px",
                    border: "1px solid #cbd5e0",
                  }}
                >
                  <option value="">None (label remote audio as &quot;Remote&quot;)</option>
                  {diarizeModels.map((model) => (
                    <option key={model.id} value={model.id}>
                      {model.name} ({formatSizeMb(model.size_bytes)}
                      {model.max_speakers ? `, up to ${model.max_speakers} speakers` : ""})
                    </option>
                  ))}
                </select>
              ) : (
                <p style={{ margin: 0, fontSize: "12px", color: "#718096" }}>
                  No diarization model found in your models folder. Add a Sortformer{" "}
                  <code>.gguf</code> model to enable multi-speaker separation on remote audio.
                </p>
              )}
              {exceedsDiarizerLimit && (
                <p style={{ margin: "6px 0 0", fontSize: "12px", color: "#975a16" }}>
                  Selected model supports up to {selectedDiarizer.max_speakers} speakers; extra
                  speakers may be grouped together.
                </p>
              )}
            </div>
          </div>
        )}

        {isRunning && progress && (
          <div style={{ marginTop: "16px" }}>
            <div style={{ display: "flex", justifyContent: "space-between", fontSize: "13px", marginBottom: "4px" }}>
              <span>Phase: {progress.phase.replace("_", " ")}</span>
              <span>{Math.round(progress.progress * 100)}%</span>
            </div>
            <div style={{ height: "8px", backgroundColor: "#edf2f7", borderRadius: "4px", overflow: "hidden" }}>
              <div
                style={{
                  width: `${Math.min(100, Math.max(5, progress.progress * 100))}%`,
                  height: "100%",
                  backgroundColor: "#3182ce",
                  transition: "width 0.2s ease",
                }}
              />
            </div>
          </div>
        )}

        {error && (
          <div
            style={{
              marginTop: "14px",
              padding: "10px",
              backgroundColor: "#fed7d7",
              color: "#9b2c2c",
              borderRadius: "4px",
              fontSize: "13px",
            }}
          >
            {error}
          </div>
        )}

        <div style={{ display: "flex", justifyContent: "flex-end", gap: "8px", marginTop: "20px" }}>
          {isRunning ? (
            <button
              type="button"
              onClick={handleCancel}
              style={{
                padding: "8px 16px",
                borderRadius: "6px",
                border: "1px solid #e53e3e",
                backgroundColor: "white",
                color: "#e53e3e",
                cursor: "pointer",
              }}
            >
              Cancel Job
            </button>
          ) : null}
          <button
            type="button"
            onClick={onClose}
            style={{
              padding: "8px 16px",
              borderRadius: "6px",
              border: "1px solid #cbd5e0",
              backgroundColor: "white",
              cursor: "pointer",
            }}
          >
            Close
          </button>
          {!isRunning && (
            <button
              type="button"
              disabled={!selectedAsrId || submitting || loadingModels}
              onClick={handleStart}
              style={{
                padding: "8px 16px",
                borderRadius: "6px",
                border: "none",
                backgroundColor: "#3182ce",
                color: "white",
                fontWeight: 600,
                cursor: !selectedAsrId || submitting ? "not-allowed" : "pointer",
                opacity: !selectedAsrId || submitting ? 0.6 : 1,
              }}
            >
              {submitting ? "Starting..." : "Re-transcribe"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
