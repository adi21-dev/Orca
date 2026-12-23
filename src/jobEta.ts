import { useCallback, useState } from "react";

type Sample = { start: number; initial: number; last: number; changed: number; advances: number };
type Observation = { id: number; status: string; progress: number };

export function observeProgress(previous: Sample | undefined, progress: number, now: number): Sample {
  if (!previous || progress < previous.last || now - previous.changed > 90_000) {
    return { start: now, initial: progress, last: progress, changed: now, advances: 0 };
  }
  if (progress === previous.last) return previous;
  return { ...previous, last: progress, changed: now, advances: previous.advances + 1 };
}

export function estimateTime(sample: Sample | undefined): string {
  if (!sample || sample.advances < 2 || sample.last >= 1) return "";
  const elapsed = sample.changed - sample.start;
  const delta = sample.last - sample.initial;
  if (elapsed < 15_000 || delta < 0.02) return "";
  const minutes = Math.ceil((elapsed * (1 - sample.last)) / (delta * 60_000));
  return minutes <= 1 ? " \u00b7 about a minute left" : " \u00b7 about " + minutes + " min left";
}

export function useJobEta() {
  const [samples, setSamples] = useState<Map<number, Sample>>(() => new Map());
  const observe = useCallback((jobs: Observation[]) => {
    const now = performance.now();
    setSamples(previous => {
      const next = new Map<number, Sample>();
      for (const job of jobs) {
        if (job.status === "running") {
          next.set(job.id, observeProgress(previous.get(job.id), job.progress, now));
        }
      }
      return next;
    });
  }, []);
  return { observe, eta: (id: number) => estimateTime(samples.get(id)) };
}
