import { useState } from "react";
import type { MeetingSummaryDto as Meeting } from "./api/recorder";

/** Lower rank means a better search match; meetings without a content match sort last. */
export type RelevanceRank = Map<string, number>;
type Sorter = (a: Meeting, b: Meeting, relevance: RelevanceRank) => number;
const sorts: Record<string, Sorter> = {
  Date: (a, b) => a.start_time_ms - b.start_time_ms,
  "Last modified": (a, b) => a.last_modified_ms - b.last_modified_ms,
  Title: (a, b) => a.title.localeCompare(b.title),
  Duration: (a, b) => a.duration_ms - b.duration_ms,
  Size: (a, b) => a.total_size_bytes - b.total_size_bytes,
  Versions: (a, b) => a.version_count - b.version_count,
  "Word count": (a, b) => a.word_count - b.word_count,
  Speakers: (a, b) => a.speakers.length - b.speakers.length,
  Project: (a, b) => (a.project ?? "").localeCompare(b.project ?? ""),
  Status: (a, b) => a.status.localeCompare(b.status),
  Relevance: (a, b, relevance) =>
    (relevance.get(a.meeting_id) ?? Number.MAX_SAFE_INTEGER) - (relevance.get(b.meeting_id) ?? Number.MAX_SAFE_INTEGER)
    || b.start_time_ms - a.start_time_ms,
};
type Sort = string;
export type LibraryGroup = "none" | "date" | "project" | "tag";

export const statusLabels = {
  recorded: "Recorded",
  draft: "Live draft only",
  queued: "Queued",
  transcribing: "Transcribing",
  diarizing: "Diarizing",
  ready: "Ready",
  failed: "Failed",
} as const;
export type LibraryStatus = keyof typeof statusLabels;

/** Derives the single library status shown as a badge and used by the status filter. */
export function libraryStatus(meeting: Meeting): LibraryStatus {
  if (meeting.status === "failed" || meeting.job_status === "failed") return "failed";
  if (meeting.job_status === "queued" || meeting.job_status === "paused") return "queued";
  if (meeting.job_status === "running" || meeting.job_status === "pausing" || meeting.job_status === "cancelling") {
    return meeting.job_type === "diarize" ? "diarizing" : "transcribing";
  }
  if (meeting.transcript_state === "ready") return "ready";
  if (meeting.transcript_state === "draft") return "draft";
  return "recorded";
}

export type DatePreset = "" | "today" | "week" | "month";

function startOfDay(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

/** Weeks start on Monday. */
export function startOfWeek(now: Date): Date {
  const day = startOfDay(now);
  day.setDate(day.getDate() - ((day.getDay() + 6) % 7));
  return day;
}

function startOfMonth(now: Date): Date {
  return new Date(now.getFullYear(), now.getMonth(), 1);
}

export function datePresetStart(preset: DatePreset, now: Date): number {
  if (preset === "today") return startOfDay(now).getTime();
  if (preset === "week") return startOfWeek(now).getTime();
  if (preset === "month") return startOfMonth(now).getTime();
  return -Infinity;
}

/** Group label for the date grouping: Today, Yesterday, This week, This month, then month and year. */
export function dateGroupLabel(ms: number, now: Date): string {
  const today = startOfDay(now);
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  const date = new Date(ms);
  const day = startOfDay(date).getTime();
  if (day === today.getTime()) return "Today";
  if (day === yesterday.getTime()) return "Yesterday";
  if (ms >= startOfWeek(now).getTime()) return "This week";
  if (ms >= startOfMonth(now).getTime()) return "This month";
  return date.toLocaleDateString(undefined, { month: "long", year: "numeric" });
}

const empty = { from: "", through: "", preset: "" as DatePreset, minutes: "", maximum: "", speaker: "", project: "", language: "", status: "", source: "", starred: false, notes: false };
const choices = (values: (string | null)[]) => [...new Set(values.filter((v): v is string => Boolean(v)))].sort();

interface LibraryFilterOptions {
  /** True when a content search is active; source then filters search hits instead of recording files. */
  hasQuery: boolean;
  relevance: RelevanceRank;
}

export function useLibraryFilters(all: Meeting[], results: Meeting[], clearSearch: () => void, { hasQuery, relevance }: LibraryFilterOptions) {
  const [filters, setFilters] = useState(empty);
  const [sort, setSort] = useState<Sort>(() => {
    const stored = localStorage.getItem("orca.sort");
    return stored && Object.keys(sorts).includes(stored) ? stored as Sort : "Date";
  });
  const [descending, setDescending] = useState(() => localStorage.getItem("orca.order") !== "asc");
  const [grid, setGrid] = useState(() => localStorage.getItem("orca.libraryLayout") === "grid");
  const [columns, setColumns] = useState(() => localStorage.getItem("orca.libraryColumns") === "1" ? 1 : 2);
  const [group, setGroup] = useState<LibraryGroup>(() => {
    const saved = localStorage.getItem("orca.libraryGroup");
    return saved === "date" || saved === "project" || saved === "tag" ? saved : "none";
  });
  const [compact, setCompact] = useState(() => localStorage.getItem("orca.compact") === "true");
  const from = filters.from ? new Date(filters.from + "T00:00:00").getTime() : -Infinity;
  const through = filters.through ? new Date(filters.through + "T23:59:59.999").getTime() : Infinity;
  const presetStart = datePresetStart(filters.preset, new Date());
  const items = results.filter((m) =>
    m.start_time_ms >= from && m.start_time_ms <= through && m.start_time_ms >= presetStart &&
    m.duration_ms >= Number(filters.minutes) * 60000 &&
    (!filters.maximum || m.duration_ms <= Number(filters.maximum) * 60000) &&
    (!filters.project || m.project === filters.project) &&
    (!filters.language || m.language === filters.language) &&
    (!filters.status || libraryStatus(m) === filters.status) &&
    (!filters.speaker || m.speakers.includes(filters.speaker)) &&
    (hasQuery || !filters.source || (filters.source === "Microphone" ? m.microphone_recording : m.system_recording)) &&
    (!filters.starred || m.starred) && (!filters.notes || m.has_notes)
  ).sort((a, b) => {
    const direction = descending && sort !== "Relevance" ? -1 : 1;
    return sorts[sort](a, b, relevance) * direction;
  });

  function select(key: "project" | "language" | "speaker" | "source", values: string[]) {
    return <label>{key}
      <select className="orca-input" value={filters[key]} aria-label={"Filter by " + key} onChange={(e) => setFilters({...filters, [key]: e.target.value})}>
        <option value="">All</option>
        {values.map((v) => <option value={v} key={v}>{v}</option>)}
      </select>
    </label>;
  }
  const active = Object.values(filters).filter(Boolean).length;
  const chipLabels: [string, string][] = [
    ["Project", filters.project], ["Language", filters.language], ["Speaker", filters.speaker], ["Source", filters.source],
    ["Status", filters.status ? statusLabels[filters.status as LibraryStatus] ?? filters.status : ""],
    ["Date", filters.preset ? filters.preset : ""], ["From", filters.from], ["Through", filters.through],
    ["Min minutes", filters.minutes], ["Max minutes", filters.maximum],
    ["Starred", filters.starred ? "yes" : ""], ["Has notes", filters.notes ? "yes" : ""],
  ].filter((entry): entry is [string, string] => Boolean(entry[1]));
  const chips = chipLabels.length > 0 ? <ul className="orca-filter-chips" aria-label="Active filters">
    {chipLabels.map(([label, value]) => <li className="orca-badge" key={label}>{label}: {value}</li>)}
  </ul> : null;
  const controls = <details className="orca-organize">

    <summary>Filter and sort{active > 0 ? " (" + active + ")" : ""}</summary>
    <div className="orca-filter-grid">
      <label>Library layout <select className="orca-input" value={grid ? "grid" : "list"} onChange={(e) => {
        localStorage.setItem("orca.libraryLayout", e.target.value);
        setGrid(e.target.value === "grid");
      }}><option value="list">List</option><option value="grid">Grid</option></select></label>
      {grid && <label>Grid columns <select className="orca-input" value={columns} onChange={(e) => {
        localStorage.setItem("orca.libraryColumns", e.target.value);
        setColumns(Number(e.target.value));
      }}><option value="1">One</option><option value="2">Two</option></select></label>}
      <label>Group by<select className="orca-input" value={group} onChange={(e) => {
        localStorage.setItem("orca.libraryGroup", e.target.value);
        setGroup(e.target.value as LibraryGroup);
      }}><option value="none">None</option><option value="date">Date</option>
        <option value="project">Project</option><option value="tag">Tag</option></select></label>
      <label>Sort by<select className="orca-input" value={sort} onChange={(e) => {
        localStorage.setItem("orca.sort", e.target.value);
        setSort(e.target.value as Sort);
      }}>{Object.keys(sorts).map((name) => <option key={name}>{name}</option>)}</select></label>
      <button className="orca-btn orca-btn-sm" type="button" onClick={() => {
        localStorage.setItem("orca.order", descending ? "asc" : "desc");
        setDescending(!descending);
      }}>{descending ? "Descending" : "Ascending"}</button>
      {(["from", "through", "minutes", "maximum"] as const).map((key, i) =>
        <label key={key}>{["From", "Through", "Min minutes", "Max minutes"][i]}
          <input className="orca-input" type={i < 2 ? "date" : "number"} min={i < 2 ? undefined : 0}
            value={filters[key]} onChange={(e) => setFilters({...filters, [key]:e.target.value})} />
        </label>)}
      {select("project", choices(all.map((m) => m.project)))}
      <label>Date<select className="orca-input" aria-label="Filter by date" value={filters.preset} onChange={(e) => setFilters({...filters, preset: e.target.value as DatePreset})}>
        <option value="">All dates</option><option value="today">Today</option><option value="week">This week</option><option value="month">This month</option>
      </select></label>
      <label>status<select className="orca-input" aria-label="Filter by status" value={filters.status} onChange={(e) => setFilters({...filters, status: e.target.value})}>
        <option value="">All</option>
        {(Object.keys(statusLabels) as LibraryStatus[]).map((key) => <option value={key} key={key}>{statusLabels[key]}</option>)}
      </select></label>
      {select("speaker", choices(all.flatMap((m) => m.speakers)))}
      {select("language", choices(all.map((m) => m.language)))}
      {select("source", ["Microphone","System audio"])}
      <label><input type="checkbox" checked={filters.notes} onChange={(e) => setFilters({...filters, notes:e.target.checked})} /> Has notes</label>
      <label><input type="checkbox" checked={filters.starred} onChange={(e) => setFilters({...filters, starred:e.target.checked})} /> Starred</label>
      <label><input type="checkbox" checked={compact} onChange={(e) => {
        localStorage.setItem("orca.compact", String(e.target.checked));
        setCompact(e.target.checked);
      }} /> Compact</label>
    </div>
    <button type="button" className="orca-btn orca-btn-sm" onClick={() => { setFilters(empty); clearSearch(); }}>Clear filters and search</button>
  </details>;
  return { items, controls, chips, compact, grid, columns, group, filters };
}
