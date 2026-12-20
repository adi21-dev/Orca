import { useCallback, useEffect, useState } from "react";
import { cancelRetranscription, getProcessingQueue, pauseProcessingJob, resumeProcessingJob, retryRetranscription, type QueueJob } from "./api/recorder";

export default function ProcessingQueue() {
  const [jobs, setJobs] = useState<QueueJob[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<number | null>(null);
  const refresh = useCallback(async () => {
    try { setJobs(await getProcessingQueue()); setError(null); }
    catch (cause) { setError(String(cause)); }
  }, []);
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
    {error && <p role="alert">Unable to update the queue: {error}</p>}
    {jobs === null ? <p>Loading queue...</p> : jobs.length === 0 ? <p>No processing jobs yet.</p> : <ul>
      {jobs.map((job) => <li key={job.id}>
        <strong>{job.meeting_title}</strong> — {job.status} {job.phase !== job.status && `(${job.phase === "waiting_for_power" ? "waiting for power" : job.phase === "waiting_for_idle" ? "waiting for idle" : job.phase})`} · {Math.round(job.progress * 100)}%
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
