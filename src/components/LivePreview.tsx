import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { TranscriptPartialEvent } from "../api/bindings/TranscriptPartialEvent";
import { listenWhileMounted } from "../hooks/listenWhileMounted";

// Tentative text is replaced, never appended to saved segments or exports.
export default function LivePreview() {
  const [drafts, setDrafts] = useState<Record<string, TranscriptPartialEvent>>({});
  const [unavailable, setUnavailable] = useState(false);
  useEffect(() => listenWhileMounted(
    () => listen<TranscriptPartialEvent>("transcript-partial", ({ payload }) => {
      if (payload.source !== "microphone" && payload.source !== "system") return;
      setDrafts((current) => ({ ...current, [payload.source]: payload }));
    }),
    () => setUnavailable(true),
  ), []);

  return <>
    {unavailable && <p role="status">Live preview unavailable. Recording continues.</p>}
    {Object.values(drafts).filter((line) => line.committed || line.tentative).map((line) => (
      <p className="orca-live-preview" key={line.source}>
        <strong>{line.source === "microphone" ? "You" : "Remote"} · Draft </strong>
        {line.committed}<em>{line.tentative}</em>
      </p>
    ))}
  </>;
}
