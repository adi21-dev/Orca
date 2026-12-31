import { useJobEta } from "./jobEta";
import { useCallback, useEffect, useState } from "react";
import { cancelRetranscription, getAutomaticModelBlockedCount, getProcessingQueue, pauseProcessingJob, resumeProcessingJob, retryRetranscription, type QueueJob } from "./api/recorder";

function jobTypeLabel(jobType: QueueJob["job_type"]): string {
  return jobType === "diarize" ? "Speaker identification" : "Transcription";
}


export default function ProcessingQueue() {
  const { observe, eta } = useJobEta();
  const [jobs, setJobs] = useState<QueueJob[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<number | null>(null);
  const [blockedCount, setBlockedCount] = useState<number | null>(null);
  const [blockedError, setBlockedError] = useState(false);
  const refresh = useCallback(async () => {
    const [queue, blockers] = await Promise.allSettled([getProcessingQueue(), getAutomaticModelBlockedCount()]);
    if (queue.status === "fulfilled") { observe(queue.value); setJobs(queue.value); setError(null); }
    else setError(String(queue.reason));
    if (blockers.status === "fulfilled") { setBlockedCount(blockers.value); setBlockedError(false); }
    else setBlockedError(true);
  }, [observe]);
  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 3000);
    return () => window.clearInterval(timer);
  }, [refresh]);
  const act = async (job: QueueJob, action: () => Promise<unknown>) => {
    setPending(job.id);
    try { await action(); await refresh(); }
    catch (cause) { setError(String(cause)); }
    finally { setPending(null); }
  };
  return <section className="orca-card" aria-label="Processing queue">
    <h2>Processing queue</h2>
    <p>Recent jobs across all meetings. Processing waits while a recording is active or the battery is low.</p>
    {blockedCount !== null && blockedCount > 0 && <p role="status">{blockedCount} meeting{blockedCount === 1 ? " is" : "s are"} waiting for an automatic transcription model. Check the default speech and speech detection models in settings.</p>}
    {blockedError && <p role="alert">Unable to check whether automatic transcriptions are waiting for a model.</p>}
    {error && <p role="alert">Unable to update the queue: {error}</p>}
    {jobs === null ? <p>Loading queue...</p> : jobs.length === 0 ? <p>No processing jobs yet.</p> : <ul>
      {jobs.map((job) => <li key={job.id}>
        <strong>{job.meeting_title}</strong> — {jobTypeLabel(job.job_type)} · {job.status} {job.phase !== job.status && `(${job.phase === "waiting_for_power" ? "connect to power to continue" : job.phase === "waiting_for_idle" ? "waiting for five minutes without keyboard or mouse activity" : job.phase})`} · {Math.round(job.progress * 100)}%
        {job.status === "running" && eta(job.id)}
        {job.position !== null && ` · queue position ${job.position}`}
        {job.error && <span> — {job.error}</span>}
        {["queued", "running", "interrupted"].includes(job.status) && <button type="button" disabled={pending !== null} onClick={() => void act(job, () => pauseProcessingJob(job.meeting_id, job.id))}>Pause</button>}
        {job.status === "paused" && <button type="button" disabled={pending !== null} onClick={() => void act(job, () => resumeProcessingJob(job.meeting_id, job.id))}>Resume</button>}
        {["queued", "running", "interrupted", "paused", "pausing"].includes(job.status) && <button type="button" disabled={pending !== null} onClick={() => void act(job, () => cancelRetranscription(job.id))}>Cancel</button>}
        {["failed", "cancelled"].includes(job.status) && <button type="button" disabled={pending !== null} onClick={() => void act(job, () => retryRetranscription(job.meeting_id, job.id))}>Retry</button>}
      </li>)}
    </ul>}
  </section>;
}
