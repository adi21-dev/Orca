import { useState, type ReactNode } from "react";
import { useMeetingsState } from "./state/AppStoresContext";

export type RecordingTab = "transcript" | "notes" | "details" | "speakers" | "files";

const TAB_LABELS: Record<RecordingTab, string> = {
  transcript: "Transcript",
  notes: "Notes",
  details: "Details",
  speakers: "Speakers",
  files: "Files",
};
const TABS = Object.keys(TAB_LABELS) as RecordingTab[];

/** Every panel stays mounted so switching tabs keeps each section's state. */
export default function RecordingTabs({ panels }: { panels: Record<RecordingTab, ReactNode> }) {
  const [selected, setSelected] = useState<RecordingTab>("transcript");
  const hasSearchHit = useMeetingsState((s) => s.pendingSearchHit !== null);
  // Adjusted during render so the transcript is visible before the hit is scrolled to.
  if (hasSearchHit && selected !== "transcript") setSelected("transcript");
  return <div className="orca-recording-tabs">
    <div role="tablist" aria-label="Recording sections" className="orca-tab-strip">
      {TABS.map((tab) => <button key={tab} id={`recording-tab-${tab}`} type="button" role="tab"
        aria-selected={selected === tab} aria-controls={`recording-panel-${tab}`}
        onClick={() => setSelected(tab)}>{TAB_LABELS[tab]}</button>)}
    </div>
    {TABS.map((tab) => <div key={tab} id={`recording-panel-${tab}`} role="tabpanel"
      aria-labelledby={`recording-tab-${tab}`} hidden={selected !== tab}>{panels[tab]}</div>)}
  </div>;
}
