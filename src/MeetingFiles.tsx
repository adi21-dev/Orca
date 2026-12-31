import { useEffect, useState } from "react";
import { listMeetingFiles, openMeetingFolder, type RecordingFile } from "./api/recorder";

export function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export default function MeetingFiles({ meetingId }: { meetingId: string }) {
  const [files, setFiles] = useState<RecordingFile[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    listMeetingFiles(meetingId)
      .then((items) => { if (active) { setFiles(items); setError(""); } })
      .catch(() => { if (active) setError("Unable to list this meeting's files."); });
    return () => { active = false; };
  }, [meetingId]);

  const openFolder = () => {
    openMeetingFolder(meetingId).catch(() => setError("Unable to open the recording folder."));
  };

  return <section aria-label="Meeting files">
    <h3>Files</h3>
    {error && <p role="alert">{error}</p>}
    {!files && !error && <p role="status">Loading files…</p>}
    {files && files.length === 0 && <p>No files are stored for this meeting.</p>}
    {files && files.length > 0 && <ul>{files.map((file) => (
      <li key={file.name}>{file.name} · {formatFileSize(file.size_bytes)}</li>
    ))}</ul>}
    <button type="button" onClick={openFolder}>Open folder</button>
  </section>;
}
