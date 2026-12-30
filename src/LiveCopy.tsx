import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

type Line = { time_ms: number; end_ms: number; speaker: string; text: string };

function selectedSpeech(card: HTMLElement | null) {
  const selection = window.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return "";
  const range = selection.getRangeAt(0);
  const body = card?.querySelector(".orca-transcript-body");
  if (!body?.contains(range.commonAncestorContainer)) return "";
  const parts: string[] = [];
  body.querySelectorAll(".orca-segment-text").forEach((line) => {
    if (!range.intersectsNode(line)) return;
    const part = document.createRange();
    part.selectNodeContents(line);
    if (line.contains(range.startContainer)) part.setStart(range.startContainer, range.startOffset);
    if (line.contains(range.endContainer)) part.setEnd(range.endContainer, range.endOffset);
    if (part.toString().trim()) parts.push(part.toString());
  });
  return parts.join("\n");
}

export default function LiveCopy({ lines }: { lines: readonly Line[] }) {
  const [minutes, setMinutes] = useState("5");
  const [message, setMessage] = useState("");
  const clockRef = useRef<number | null>(null);
  const count = Number(minutes);
  useEffect(() => {
    const subscription = listen<number>("recording-position", ({ payload }) => {
      clockRef.current = payload;
    });
    void subscription.catch(() => setMessage("Recording time unavailable."));
    return () => { void subscription.then((stop) => stop(), () => {}); };
  }, []);

  async function copy(text: string) {
    if (!text.trim()) {
      setMessage("No transcript text to copy.");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      setMessage("Copied to clipboard.");
    } catch {
      setMessage("Clipboard unavailable. Select text and press Ctrl+C.");
    }
  }

  function copyLines(recent: boolean) {
    if (recent && clockRef.current === null) {
      setMessage("Waiting for recording time.");
      return;
    }
    const cutoff = recent ? Number(clockRef.current) - count * 60_000 : -Infinity;
    const text = lines.filter((line) => line.end_ms >= cutoff)
      .sort((a, b) => a.time_ms - b.time_ms)
      .map((line) => line.speaker + ": " + line.text).join("\n");
    void copy(text);
  }

  return (
    <div className="orca-card-controls" role="group" aria-label="Copy live transcript">
      <button className="orca-btn orca-btn-sm" type="button" onClick={() => copyLines(false)}>Copy all</button>
      <label>Minutes <input type="number" min="1" step="1" style={{ width: "5em" }}
        value={minutes} onChange={(event) => setMinutes(event.target.value)} /></label>
      <button className="orca-btn orca-btn-sm" type="button" disabled={!Number.isSafeInteger(count) || count < 1}
        onClick={() => copyLines(true)}>Copy last {minutes} min</button>
      <button className="orca-btn orca-btn-sm" type="button" onMouseDown={(event) => event.preventDefault()}
        onClick={(event) => void copy(selectedSpeech(event.currentTarget.closest(".orca-card")))}>Copy selection</button>
      <span role="status">{message}</span>
    </div>
  );
}
