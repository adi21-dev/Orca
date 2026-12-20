import { useState } from "react";
import { updateActiveRecording } from "./api/recorder";

export default function ActiveRecordingMetadata() {
  const [title, setTitle] = useState("");
  const [tag, setTag] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  async function save(field: "title" | "tag", value: string) {
    if (busy || !value.trim()) return;
    setBusy(true);
    setNotice("");
    setError("");
    try {
      await updateActiveRecording(field, value.trim());
      if (field === "tag") setTag("");
      setNotice(field === "title" ? "Recording title saved." : "Tag added.");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  return <details>
    <summary>Recording title and tags</summary>
    <form onSubmit={(event) => { event.preventDefault(); void save("title", title); }}>
      <label>Recording title <input className="orca-input" maxLength={200} value={title} onChange={(event) => setTitle(event.target.value)} disabled={busy} /></label>
      <button type="submit" className="orca-btn orca-btn-sm" disabled={busy || !title.trim()}>Save title</button>
    </form>
    <form onSubmit={(event) => { event.preventDefault(); void save("tag", tag); }}>
      <label>Recording tag <input className="orca-input" maxLength={50} value={tag} onChange={(event) => setTag(event.target.value)} disabled={busy} /></label>
      <button type="submit" className="orca-btn orca-btn-sm" disabled={busy || !tag.trim()}>Add tag</button>
    </form>
    {notice && <p role="status">{notice}</p>}
    {error && <p role="alert">{error}</p>}
  </details>;
}
