import { useState } from "react";
import type { MeetingSummaryDto as Meeting } from "./api/recorder";

const sorts = {
  Date: (a: Meeting, b: Meeting) => a.start_time_ms - b.start_time_ms,
  Title: (a: Meeting, b: Meeting) => a.title.localeCompare(b.title),
  Duration: (a: Meeting, b: Meeting) => a.duration_ms - b.duration_ms,
  Size: (a: Meeting, b: Meeting) => a.total_size_bytes - b.total_size_bytes,
  Versions: (a: Meeting, b: Meeting) => a.version_count - b.version_count,
  Project: (a: Meeting, b: Meeting) => (a.project ?? "").localeCompare(b.project ?? ""),
  Status: (a: Meeting, b: Meeting) => a.status.localeCompare(b.status),
};
type Sort = keyof typeof sorts;
export type LibraryGroup = "none" | "date" | "project" | "tag";
const empty = { from: "", through: "", minutes: "", maximum: "", speaker: "", project: "", language: "", status: "", source: "", starred: false, notes: false };
const choices = (values: (string | null)[]) => [...new Set(values.filter((v): v is string => Boolean(v)))].sort();

export function useLibraryFilters(all: Meeting[], results: Meeting[], clearSearch: () => void) {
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
  const items = results.filter((m) =>
    m.start_time_ms >= from && m.start_time_ms <= through &&
    m.duration_ms >= Number(filters.minutes) * 60000 &&
    (!filters.maximum || m.duration_ms <= Number(filters.maximum) * 60000) &&
    (!filters.project || m.project === filters.project) &&
    (!filters.language || m.language === filters.language) &&
    (!filters.status || m.status === filters.status) &&
    (!filters.speaker || m.speakers.includes(filters.speaker)) &&
    (!filters.source || (filters.source === "Microphone" ? m.microphone_recording : m.system_recording)) &&
    (!filters.starred || m.starred) && (!filters.notes || m.has_notes)
  ).sort((a,b) => sorts[sort](a,b) * (descending ? -1 : 1));

  function select(key: "project" | "language" | "status" | "speaker" | "source", values: string[]) {
    return <label>{key}
      <select className="orca-input" value={filters[key]} aria-label={"Filter by " + key} onChange={(e) => setFilters({...filters, [key]: e.target.value})}>
        <option value="">All</option>
        {values.map((v) => <option value={v} key={v}>{v}</option>)}
      </select>
    </label>;
  }
  const active = Object.values(filters).filter(Boolean).length;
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
      {select("status", choices(all.map((m) => m.status)))}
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
  return { items, controls, compact, grid, columns, group };
}
