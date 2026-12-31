import { useLiveDrafts } from "../hooks/useLiveDrafts";

// Everything in this preview is draft text, including its committed part,
// until the recorder finalizes it into the transcript.
export default function LivePreview() {
  const { drafts, unavailable } = useLiveDrafts();
  return <>
    {unavailable && <p role="status">Live preview unavailable. Recording continues.</p>}
    {drafts.length > 0 && <section className="orca-live-preview-group" aria-label="Live draft">
      <p className="orca-live-preview-note">Live draft, not saved until finalized</p>
      {drafts.map((line) => (
        <p className="orca-live-preview" key={line.source}>
          <strong>{line.source === "microphone" ? "You" : "Remote"} · Draft </strong>
          {line.committed}<em>{line.tentative}</em>
        </p>
      ))}
    </section>}
  </>;
}
