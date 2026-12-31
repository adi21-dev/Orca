import { useEffect, useState } from "react";

export const SHORTCUTS: ReadonlyArray<{ keys: string; action: string }> = [
  { keys: "?", action: "Show or hide this shortcut list" },
  { keys: "Esc", action: "Close this list, or clear the transcript search" },
  { keys: "Enter / Shift+Enter", action: "Next or previous match in the transcript search" },
  { keys: "Ctrl+Alt+F1 to F12", action: "Recording shortcuts (set in Settings > Recording)" },
];

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName);
}

export default function KeyboardShortcuts() {
  const [open, setOpen] = useState(false);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpen(false);
        return;
      }
      if (event.key === "?" && !isTyping(event.target) && !event.ctrlKey && !event.metaKey && !event.altKey) {
        event.preventDefault();
        setOpen((value) => !value);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  if (!open) return null;

  return (
    <div className="orca-overlay" onClick={() => setOpen(false)}>
      <section className="orca-card" role="dialog" aria-modal="true" aria-label="Keyboard shortcuts"
        onClick={(event) => event.stopPropagation()}>
        <div className="orca-card-header">
          <h2>Keyboard shortcuts</h2>
          <button type="button" className="orca-btn orca-btn-sm" onClick={() => setOpen(false)}>Close</button>
        </div>
        <dl>
          {SHORTCUTS.map((shortcut) => (
            <div key={shortcut.keys}>
              <dt><kbd>{shortcut.keys}</kbd></dt>
              <dd>{shortcut.action}</dd>
            </div>
          ))}
        </dl>
      </section>
    </div>
  );
}
