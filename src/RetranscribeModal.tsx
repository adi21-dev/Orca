import { useJobEta } from "./jobEta";
import { useEffect, useRef, useState } from "react";
import {
  cancelRetranscription,
  getMeetingJobs,
  pauseProcessingJob,
  resumeProcessingJob,
  type MeetingJob,
  listModels,
  getDefaultFinalModel,
  getDefaultVadModel,
  retryRetranscription,
  startRetranscription,
  type ModelInfoDto,
  type RetranscriptionProgressDto,
} from "./api/recorder";
import { IconClose, IconSparkles } from "./components/Icons";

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
  const dialogRef = useRef<HTMLDivElement>(null);
  const { observe, eta } = useJobEta();
  const [jobs, setJobs] = useState<MeetingJob[] | null>(null);
  const [jobsError, setJobsError] = useState(false);
  const [models, setModels] = useState<ModelInfoDto[] | null>(null);
  const [selectedAsrId, setSelectedAsrId] = useState("");
  const [selectedLanguage, setSelectedLanguage] = useState("");
  const [selectedVadId, setSelectedVadId] = useState("");
  const [selectedDiarizeId, setSelectedDiarizeId] = useState("");
  const [speakersValue, setSpeakersValue] = useState("auto");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const loadingModels = isOpen && models === null && error === null;
  const modelList = models ?? [];
  const asrModels = modelList.filter((m) => m.roles.includes("asr"));
  const diarizeModels = modelList.filter((m) => m.roles.includes("diarize"));
  const selectedDiarizer = diarizeModels.find((m) => m.id === selectedDiarizeId) ?? null;
  const languageOptions = asrModels.find((m) => m.id === selectedAsrId)?.languages ?? [];

  const isRunning =
    progress !== null &&
    progress.meeting_id === meetingId &&
    progress.phase !== "completed" &&
    progress.phase !== "failed" &&
    progress.phase !== "paused" &&
    progress.phase !== "cancelled";

  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    Promise.all([listModels(), getDefaultFinalModel(), getDefaultVadModel()])
      .then(([result, preferred, preferredVad]) => {
        if (cancelled) return;
        setModels(result);
        setError(null);
        const defaultAsr = result.find((m) => m.roles.includes("asr") && (!preferred || m.id === preferred));
        setSelectedAsrId(defaultAsr?.id ?? "");
        if (preferred && !defaultAsr) setError("The default transcription model is unavailable. Choose another model or update the default in settings.");
        const defaultVad = result.find((m) => m.roles.includes("vad") && m.id === preferredVad);
        setSelectedVadId(defaultVad?.id ?? "");
        const defaultDiarize = result.find((m) => m.roles.includes("diarize"));
        if (defaultDiarize) {
          setSelectedDiarizeId((prev) => prev || defaultDiarize.id);
        }
      })
      .catch((err) => {
        if (!cancelled) setError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen) return;
    let active = true;
    const refresh = () => getMeetingJobs(meetingId).then((result) => {
      if (active) {
        observe(result.map(([id, , status, progress]) => ({ id, status, progress })));
        setJobs(result);
        setJobsError(false);
      }
    }).catch(() => { if (active) setJobsError(true); });
    void refresh();
    const timer = window.setInterval(() => void refresh(), 2000);
    return () => { active = false; window.clearInterval(timer); };
  }, [isOpen, meetingId, progress, observe]);

  useEffect(() => {
    if (!isOpen) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialogRef.current?.focus();
    return () => { if (previous?.isConnected) previous.focus(); };
  }, [isOpen]);

  if (!isOpen) return null;

  const requestedSpeakers = speakersValue === "auto" ? null : Number(speakersValue);
  const exceedsDiarizerLimit =
    selectedDiarizer !== null &&
    selectedDiarizer.max_speakers !== null &&
    requestedSpeakers !== null &&
    requestedSpeakers > selectedDiarizer.max_speakers;
  const autoExceedsDiarizerLimit =
    selectedDiarizer !== null && selectedDiarizer.max_speakers !== null && requestedSpeakers === null;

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
        ...(selectedVadId ? { vad_model_id: selectedVadId } : {}),
        ...(selectedLanguage && languageOptions.includes(selectedLanguage)
          ? { language: selectedLanguage }
          : {}),
      });
      onStarted(jobId);
    } catch (err) {
      setError(String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleRetry = async (jobId: number) => {
    if (submitting || isRunning) return;
    setSubmitting(true);
    setError(null);
    try { onStarted(await retryRetranscription(meetingId, jobId)); }
    catch (cause) { setError(`Unable to retry processing: ${String(cause)}`); }
    finally { setSubmitting(false); }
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
      className="orca-modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="Re-transcribe recording"
      ref={dialogRef}
      tabIndex={-1}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          onClose();
        } else if (event.key === "Tab") {
          const focusable = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(
            'button:not(:disabled), select:not(:disabled), input:not(:disabled), textarea:not(:disabled), summary, a[href], [tabindex]:not([tabindex="-1"])',
          )).filter((element) => {
            const closedDetails = element.closest("details:not([open])");
            return !closedDetails || element.tagName === "SUMMARY";
          });
          if (focusable.length === 0) { event.preventDefault(); return; }
          const current = focusable.indexOf(document.activeElement as HTMLElement);
          if (event.shiftKey && current <= 0) {
            event.preventDefault(); focusable[focusable.length - 1].focus();
          } else if (!event.shiftKey && (current === -1 || current === focusable.length - 1)) {
            event.preventDefault(); focusable[0].focus();
          }
        }
      }}
    >
      <div className="orca-modal">
        <div className="orca-modal-header">
          <div>
            <h3 className="orca-modal-title">Re-transcribe Recording</h3>
            <details>
              <summary>Processing history</summary>
              {jobsError ? <p>Unable to load processing history.</p> : jobs === null ? <p>Loading history...</p> : jobs.length === 0 ? <p>No processing jobs yet.</p> : <ul>
                {jobs.map(([id, kind, status, fraction, jobError, canRetry, position]) => <li key={id}>
                  {kind} - {status} ({Math.round(fraction * 100)}%){position !== null && ` · queue position ${position}`}
                  {status === "running" && eta(id)}
                  {status === "queued" && <span> (waits during recording or when battery is at 20% or less)</span>}
                  {jobError && <span> — {jobError}</span>}
                  {["queued", "running", "interrupted"].includes(status) && <button type="button" onClick={() => void pauseProcessingJob(meetingId, id).then(() => getMeetingJobs(meetingId)).then(setJobs).catch((cause) => setError(String(cause)))}>Pause</button>}
                  {status === "paused" && <button type="button" onClick={() => void resumeProcessingJob(meetingId, id).then(() => getMeetingJobs(meetingId)).then(setJobs).catch((cause) => setError(String(cause)))}>Resume</button>}
                  {["queued", "running", "interrupted", "paused", "pausing"].includes(status) && <button type="button" onClick={() => void cancelRetranscription(id).then(() => getMeetingJobs(meetingId)).then(setJobs).catch((cause) => setError(String(cause)))}>Cancel</button>}
                  {canRetry && ["failed", "interrupted", "cancelled"].includes(status) && <button type="button" disabled={submitting || isRunning} onClick={() => void handleRetry(id)}>Retry</button>}
                </li>)}
              </ul>}
            </details>
            <p className="orca-modal-desc">
              Creates a new transcript version without modifying the original audio or earlier
              versions.
            </p>
          </div>
          <button
            type="button"
            className="orca-btn orca-btn-sm orca-btn-icon"
            onClick={onClose}
            aria-label="Close modal"
          >
            <IconClose size={16} />
          </button>
        </div>

        <div className="orca-modal-body">
          {loadingModels ? (
            <p className="orca-hint">Loading installed models...</p>
          ) : (
            <>
              <div className="orca-field">
                <label htmlFor="retranscribe-asr-model" className="orca-label">
                  Transcription Model (ASR)
                </label>
                <select
                  id="retranscribe-asr-model"
                  className="orca-select"
                  value={selectedAsrId}
                  disabled={isRunning || asrModels.length === 0}
                  onChange={(e) => {
                    setSelectedAsrId(e.target.value);
                    setSelectedLanguage("");
                  }}
                >
                  {asrModels.length === 0 ? (
                    <option value="">No ASR models found</option>
                  ) : (
                    asrModels.map((model) => (
                      <option key={model.id} value={model.id}>
                        {model.name} ({formatSizeMb(model.size_bytes)}, local)
                      </option>
                    ))
                  )}
                </select>
              </div>

              {languageOptions.length > 0 && (
                <div className="orca-field">
                  <label htmlFor="retranscribe-language" className="orca-label">Language</label>
                  <select
                    id="retranscribe-language"
                    className="orca-select"
                    value={selectedLanguage}
                    disabled={isRunning}
                    onChange={(e) => setSelectedLanguage(e.target.value)}
                  >
                    <option value="">Meeting or default language</option>
                    {languageOptions.map((code) => (
                      <option key={code} value={code}>{code}</option>
                    ))}
                  </select>
                </div>
              )}

              <div className="orca-field">
                <label htmlFor="retranscribe-vad" className="orca-label">Speech detection model</label>
                <select id="retranscribe-vad" className="orca-select" value={selectedVadId}
                  disabled={isRunning} onChange={event => setSelectedVadId(event.target.value)}>
                  <option value="">Basic silence detection</option>
                  {modelList.filter(model => model.roles.includes("vad")).map(model =>
                    <option key={model.id} value={model.id}>{model.name}</option>)}
                </select>
              </div>

              <div className="orca-field">
                <label htmlFor="retranscribe-speakers" className="orca-label">
                  Number of Speakers (Remote Audio)
                </label>
                <select
                  id="retranscribe-speakers"
                  className="orca-select"
                  value={speakersValue}
                  disabled={isRunning}
                  onChange={(e) => setSpeakersValue(e.target.value)}
                >
                  {SPEAKER_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>

              <div className="orca-field">
                <label htmlFor="retranscribe-diarizer" className="orca-label">
                  Speaker Diarization Model
                </label>
                {diarizeModels.length > 0 ? (
                  <select
                    id="retranscribe-diarizer"
                    className="orca-select"
                    value={selectedDiarizeId}
                    disabled={isRunning || requestedSpeakers === 1}
                    onChange={(e) => setSelectedDiarizeId(e.target.value)}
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
                  <p className="orca-hint">
                    No diarization model found in your models folder. Add a Sortformer{" "}
                    <code>.gguf</code> model to enable multi-speaker separation on remote audio.
                  </p>
                )}
                {exceedsDiarizerLimit && (
                  <p className="orca-hint orca-hint-warn">
                    Selected model supports up to {selectedDiarizer.max_speakers} speakers; extra
                    speakers may be grouped together.
                  </p>
                )}
                {autoExceedsDiarizerLimit && (
                  <p className="orca-hint orca-hint-warn">
                    Automatic detection is limited to {selectedDiarizer.max_speakers} speakers. If this
                    meeting has more remote speakers, extra speakers may be grouped together; correct
                    their labels in the Speakers tab.
                  </p>
                )}
              </div>
            </>
          )}

          {isRunning && progress && (
            <div>
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: "12.5px",
                  marginBottom: "6px",
                  color: "var(--text-secondary)",
                }}
              >
                <span style={{ textTransform: "capitalize" }}>
                  {progress.phase.replace("_", " ")}
                </span>
                <span style={{ fontFamily: "var(--font-mono)" }}>
                  {Math.round(progress.progress * 100)}%
                </span>
              </div>
              <div className="orca-progress-track">
                <div
                  className="orca-progress-fill"
                  style={{ width: `${Math.min(100, Math.max(5, progress.progress * 100))}%` }}
                />
              </div>
            </div>
          )}

          {error && <div className="orca-banner orca-banner-error">{error}</div>}
        </div>

        <div className="orca-modal-footer">
          {isRunning && (
            <button
              type="button"
              className="orca-btn orca-btn-danger-outline"
              onClick={handleCancel}
            >
              Cancel Job
            </button>
          )}
          <button type="button" className="orca-btn" onClick={onClose}>
            Close
          </button>
          {!isRunning && (
            <button
              type="button"
              className="orca-btn orca-btn-primary"
              disabled={!selectedAsrId || submitting || loadingModels}
              onClick={handleStart}
            >
              <IconSparkles size={14} />
              {submitting ? "Starting..." : "Re-transcribe"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
