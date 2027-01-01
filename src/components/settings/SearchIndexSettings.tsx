import { useState } from "react";
import { rebuildSearchIndex } from "../../api/recorder";

type IndexStatus = { kind: "idle" } | { kind: "running" } | { kind: "done" } | { kind: "error"; message: string };

export default function SearchIndexSettings({ disabled }: { disabled: boolean }) {
  const [status, setStatus] = useState<IndexStatus>({ kind: "idle" });

  async function rebuild() {
    setStatus({ kind: "running" });
    try {
      await rebuildSearchIndex();
      setStatus({ kind: "done" });
    } catch (cause) {
      setStatus({ kind: "error", message: `Search index rebuild failed: ${String(cause)}` });
    }
  }

  const running = status.kind === "running";
  return (
    <section className="preferences-section" aria-labelledby="search-index-heading">
      <h2 id="search-index-heading">Search index</h2>
      <p>Rebuild the search index if search results look out of date. Rebuilding can take a while for large libraries.</p>
      <button type="button" className="orca-btn" disabled={disabled || running} onClick={() => void rebuild()}>
        {running ? "Rebuilding search index…" : status.kind === "error" ? "Retry rebuild" : "Rebuild search index"}
      </button>
      {status.kind === "done" && <p role="status">Search index rebuilt.</p>}
      {status.kind === "error" && <p role="alert">{status.message}</p>}
    </section>
  );
}
