import { selectedSpeech } from "../transcriptCopy";
import { formatTime } from "../transcriptExport";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranscriptView } from "../hooks/useTranscriptView";
import { useAppContext, useMeetingsState, useRecordingState, useTranscriptState, useUiState } from "../state/AppStoresContext";
import { buildSpeakerIndex, firstIndexOfSpeaker } from "../state/speakerIndex";
import { findSelectedMeeting } from "../state/transcriptView";
import { IconWaveform } from "./Icons";
import TranscriptSegment from "./TranscriptSegment";

interface TranscriptListProps {
  activeId: number | null;
  onSeek: (source: "microphone" | "system", timeMs: number) => void;
}

export default function TranscriptList({ onSeek, activeId }: TranscriptListProps) {
  const { stores, actions } = useAppContext();
  const saving = useTranscriptState((s) => s.segmentSaving);
  const [replacement, setReplacement] = useState("");
  const transcripts = useTranscriptState((s) => s.transcripts);
  const detail = useTranscriptState((s) => s.transcriptDetail);
  const isRecording = useRecordingState((s) => s.isRecording);
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const hasSelectedMeeting = useMeetingsState(findSelectedMeeting) !== null;
  const { showTranscript, displayedTab, displayedVersions } = useTranscriptView();
  const noModel = useUiState((s) => s.hasTranscriptionModel) === false;
  // Saved segments line up with live events by index; only use them for the stored meeting.
  const segments =
    !isRecording && detail !== null && detail.meeting_id === selectedMeetingId
      ? detail.segments
      : undefined;
  const speakerIndex = useMemo(() => (segments ? buildSpeakerIndex(segments) : null), [segments]);

  const [copyTimes, setCopyTimes] = useState(false);
  const [copySpeakers, setCopySpeakers] = useState(true);
  const [copyStatus, setCopyStatus] = useState("");
  function formatCopy(text: string, index: number) {
    const line = transcripts[index];
    if (!line) return text;
    return (copyTimes ? "[" + formatTime(line.time_ms) + "] " : "") +
      (copySpeakers ? line.speaker + ": " : "") + text;
  }
  async function copy(text: string) {
    if (!text.trim()) { setCopyStatus("Select transcript text first."); return; }
    try { await navigator.clipboard.writeText(text); setCopyStatus("Copied to clipboard."); }
    catch { setCopyStatus("Clipboard unavailable. Select text and press Ctrl+C."); }
  }
  const [query, setQuery] = useState("");
  const [cursor, setCursor] = useState(0);
  const [flow, setFlow] = useState(false);
  const [paragraphGap, setParagraphGap] = useState(() => {
    const saved = Number(localStorage.getItem("orca.paragraphGapMs"));
    return saved >= 250 && saved <= 10_000 ? String(saved / 1000) : "1.5";
  });
  const gapMs = Number(paragraphGap) * 1000;
  const validGap = gapMs >= 250 && gapMs <= 10_000;
  const bodyRef = useRef<HTMLDivElement>(null);
  const search = useMemo(() => {
    let count = 0;
    const needle = query.trim();
    const lines = needle && segments ? segments.map((line) => {
      const parts: { start: number; end: number; index: number }[] = [];
      const escaped = Array.from(needle, (c) => "\\\\^$.*+?()[]{}|".includes(c) ? "\\" + c : c).join("");
      for (const match of line.text.matchAll(new RegExp(escaped, "giu"))) {
        parts.push({ start: match.index!, end: match.index! + match[0].length, index: count++ });
      }
      return parts;
    }) : [];
    return { count, lines };
  }, [query, segments]);
  const current = search.count ? cursor % search.count : -1;
  const findMatchTimes = useMemo(() => segments?.flatMap((line, index) =>
    search.lines[index]?.length ? [{ source: line.source, ms: line.start_ms }] : []) ?? [], [segments, search]);
  useEffect(() => {
    stores.transcript.setState({ findMatchTimes });
    return () => stores.transcript.setState({ findMatchTimes: [] });
  }, [stores, findMatchTimes]);
  useEffect(() => {
    if (current >= 0) bodyRef.current?.querySelector("mark[aria-current]")?.scrollIntoView?.({block:"center"});
  }, [current, search, flow]);
  const step = (by: number) => {
    if (search.count) setCursor((current + by + search.count) % search.count);
  };

  function replace(all: boolean) {
    const changes: [number, string][] = [];
    segments?.forEach((segment, index) => {
      const hits = search.lines[index]?.filter((hit) => all || hit.index === current);
      if (!hits?.length) return;
      let text = segment.text;
      for (const hit of [...hits].reverse()) text = text.slice(0, hit.start) + replacement + text.slice(hit.end);
      if (text !== segment.text) changes.push([segment.id, text]);
    });
    void actions.replaceSegments(changes);
  }

  if (!showTranscript || transcripts.length === 0) {
    return (
      <div className="orca-transcript-body">
        <div className="orca-empty-state">
          <div className="orca-empty-icon">
            <IconWaveform size={24} />
          </div>
          <p className="orca-empty-title">{!showTranscript
            ? displayedVersions.length > 0 ? "Loading transcript..." : displayedTab === "live" ? (isRecording && noModel ? "No live model installed" : "No live draft was saved.") : "No final transcript yet."
            : "No transcript yet."}</p>
          <p className="orca-empty-desc">
            {isRecording
              ? "Listening for speech on your microphone and system audio..."
              : "Start a recording to see live transcription, or pick a saved meeting from the library."}
          </p>
        </div>
      </div>
    );
  }

  return (
    <>
    {segments && <div className="orca-card-controls orca-find">
      <input type="search" className="orca-input" aria-label="Find in transcript" placeholder="Find in transcript" value={query}
        onChange={(e) => { setQuery(e.target.value); setCursor(0); }}
        onKeyDown={(e) => {
          if (e.key === "Enter") step(e.shiftKey ? -1 : 1);
          if (e.key === "Escape") setQuery("");
        }} />
      {query.trim() && <>
        <span role="status">{current + 1} of {search.count}</span>
        <button className="orca-btn orca-btn-sm" type="button" disabled={!search.count} onClick={() => step(-1)}>Previous match</button>
        <button className="orca-btn orca-btn-sm" type="button" disabled={!search.count} onClick={() => step(1)}>Next match</button>
        <details className="orca-replace-tools">
          <summary>Replace options</summary>
          <div className="orca-card-controls orca-find">
            <input className="orca-input" aria-label="Replace with" placeholder="Replace with" value={replacement}
              onChange={(e) => setReplacement(e.target.value)} />
            <button className="orca-btn orca-btn-sm" type="button" disabled={saving || !search.count}
              onClick={() => replace(false)}>Replace match</button>
            <button className="orca-btn orca-btn-sm" type="button" disabled={saving || !search.count}
              onClick={() => replace(true)}>Replace all matches</button>
          </div>
        </details>
      </>}
      <details className="orca-paragraph-options">
        <summary>Paragraph options</summary>
        <div className="orca-card-controls orca-find">
          <button className="orca-btn orca-btn-sm" type="button" aria-pressed={flow} onClick={() => setFlow(!flow)}>Paragraph view</button>
          {flow && <label>Paragraph break (seconds) <input className="orca-input" type="number"
            min="0.25" max="10" step="0.25" value={paragraphGap} onChange={(e) => {
              const value = e.target.value;
              setParagraphGap(value);
              const ms = Number(value) * 1000;
              if (ms >= 250 && ms <= 10_000) localStorage.setItem("orca.paragraphGapMs", String(ms));
            }} /></label>}
        </div>
      </details>
    </div>}
    {segments && <div className="orca-card-controls orca-find" role="group" aria-label="Copy saved transcript">
      <details className="orca-copy-options">
        <summary>Copy options</summary>
        <label><input type="checkbox" checked={copyTimes} onChange={(e) => setCopyTimes(e.target.checked)} /> Timestamps</label>
        <label><input type="checkbox" checked={copySpeakers} onChange={(e) => setCopySpeakers(e.target.checked)} /> Speakers</label>
      </details>
      <button className="orca-btn orca-btn-sm" type="button" onClick={() => void copy(transcripts.map((line, index) => formatCopy(line.text, index)).join("\n"))}>Copy transcript</button>
      <button className="orca-btn orca-btn-sm" type="button" onMouseDown={(e) => e.preventDefault()}
        onClick={() => void copy(selectedSpeech(bodyRef.current?.parentElement ?? null, formatCopy))}>Copy text selection</button>
      <span role="status">{copyStatus}</span>
    </div>}
    <div ref={bodyRef} className={"orca-transcript-body" + (segments && flow ? " is-flow" : "")}>
      {transcripts.map((event, index) => {
        const segment = segments?.[index];
        const sourceSpeakers = segment && speakerIndex ? speakerIndex.speakersBySource.get(segment.source) ?? [] : [];
        const isFirst =
          segment !== undefined &&
          speakerIndex !== null &&
          firstIndexOfSpeaker(speakerIndex, segment.source, segment.speaker) === index;
        return (
          <TranscriptSegment
            key={`${event.time_ms}-${event.source}-${event.speaker}-${event.text.slice(0, 24)}`}
            onCopy={segments ? () => void copy(formatCopy(event.text, index)) : undefined}
            hits={search.lines[index]}
            current={current}
            flow={Boolean(segments && flow)}
            continuation={index > 0 && event.source === transcripts[index-1].source && event.speaker === transcripts[index-1].speaker && event.time_ms - transcripts[index-1].end_ms < (validGap ? gapMs : 1500)}
            active={segment?.id === activeId}
            transcript={event}
            segment={segment}
            sourceSpeakers={sourceSpeakers}
            isFirst={isFirst}
            canSeek={hasSelectedMeeting && !isRecording}
            onSeek={onSeek}
          />
        );
      })}
    </div>
    </>
  );
}
