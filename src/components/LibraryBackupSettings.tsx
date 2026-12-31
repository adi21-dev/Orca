import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type ImportReport = { imported: number; skipped: number };

export default function LibraryBackupSettings({ disabled }: { disabled: boolean }) {
  const [exportFolder, setExportFolder] = useState("");
  const [importFolder, setImportFolder] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  const run = (action: Promise<string | ImportReport>, describe: (result: string | ImportReport) => string) => {
    setBusy(true); setMessage("");
    void action
      .then((result) => setMessage(describe(result)))
      .catch((err) => setMessage(String(err)))
      .finally(() => setBusy(false));
  };

  return <section aria-label="Library backup">
    <h2 className="orca-card-title">Library backup</h2>
    <p className="orca-meta">Export writes a backup folder with your meetings, transcripts and recordings. Import adds meetings that are not already in this library; it never overwrites or deletes existing meetings.</p>
    <label>Folder for the backup (absolute path) <input value={exportFolder} disabled={disabled || busy}
      onChange={(e) => setExportFolder(e.target.value)} /></label>
    <button type="button" disabled={disabled || busy || !exportFolder.trim()}
      onClick={() => run(invoke<string>("export_library_backup", { destination: exportFolder.trim() }),
        (path) => `Backup written to ${String(path)}`)}>Export library</button>
    <label>Backup folder to import (absolute path) <input value={importFolder} disabled={disabled || busy}
      onChange={(e) => setImportFolder(e.target.value)} /></label>
    <button type="button" disabled={disabled || busy || !importFolder.trim()}
      onClick={() => run(invoke<ImportReport>("import_library_backup", { source: importFolder.trim() }),
        (report) => {
          const r = report as ImportReport;
          return `Imported ${r.imported} meeting${r.imported === 1 ? "" : "s"}; skipped ${r.skipped} already in this library.`;
        })}>Import backup</button>
    {message && <p role="status">{message}</p>}
  </section>;
}
