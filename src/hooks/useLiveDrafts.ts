import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { TranscriptPartialEvent } from "../api/bindings/TranscriptPartialEvent";
import { listenWhileMounted } from "./listenWhileMounted";

export type LiveDrafts = {
  drafts: TranscriptPartialEvent[];
  unavailable: boolean;
};

// Draft (partial) text is replaced on every update and never saved.
export function useLiveDrafts(): LiveDrafts {
  const [bySource, setBySource] = useState<Record<string, TranscriptPartialEvent>>({});
  const [unavailable, setUnavailable] = useState(false);
  useEffect(() => listenWhileMounted(
    () => listen<TranscriptPartialEvent>("transcript-partial", ({ payload }) => {
      if (payload.source !== "microphone" && payload.source !== "system") return;
      setBySource((current) => ({ ...current, [payload.source]: payload }));
    }),
    () => setUnavailable(true),
  ), []);
  const drafts = Object.values(bySource).filter((line) => line.committed || line.tentative);
  return { drafts, unavailable };
}
