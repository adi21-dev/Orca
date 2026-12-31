import { Fragment, useEffect, useState } from "react";
import { addMeetingTag, listMeetingTags, removeMeetingTag, rebuildSearchIndex, retryRetranscription, searchMeetingContent, type MeetingSummaryDto, type SearchHitDto } from "./api/recorder";
import { listTrash, organizeMeetings, type MeetingAction } from "./api/recorder";
import { dateGroupLabel, libraryStatus, statusLabels, useLibraryFilters, type RelevanceRank } from "./LibraryFilters";
import { invoke } from "@tauri-apps/api/core";
import TrashRetention from "./TrashRetention";
import BulkRetranscribe from "./BulkRetranscribe";
import LibraryCatalog, { loadCatalog, type CatalogItem } from "./LibraryCatalog";
import ExportOptions from "./ExportOptions";
import { IconRefresh } from "./components/Icons";

interface MeetingsListProps {
  meetings: MeetingSummaryDto[];
  selectedMeetingId: string | null;
  onSelect: (meetingId: string) => void;
  onOpenHit?: (hit: SearchHitDto) => void;
  onRefresh: () => void;
  onTrashed?: () => void;
  disabled?: boolean;
}

function formatDuration(ms: number): string {
  const totalSeconds = Math.floor(ms / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}m ${String(seconds).padStart(2, "0")}s`;
}

function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatDateShort(ms: number): string {
  const date = new Date(ms);
  return date.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function highlightMatch(text: string, query: string) {
  if (!query) return text;
  const index = text.toLocaleLowerCase().indexOf(query);
  if (index < 0) return text;
  return <>{text.slice(0, index)}<mark>{text.slice(index, index + query.length)}</mark>{text.slice(index + query.length)}</>;
}

function renderSnippet(snippet: string) {
  const pieces: { text: string; start: number; highlighted: boolean }[] = [];
  let cursor = 0;
  while (cursor < snippet.length) {
    const start = snippet.indexOf("\u0001", cursor);
    if (start < 0) {
      pieces.push({ text: snippet.slice(cursor), start: cursor, highlighted: false });
      break;
    }
    if (start > cursor) pieces.push({ text: snippet.slice(cursor, start), start: cursor, highlighted: false });
    const end = snippet.indexOf("\u0002", start + 1);
    if (end < 0) {
      pieces.push({ text: snippet.slice(start + 1), start, highlighted: true });
      break;
    }
    pieces.push({ text: snippet.slice(start + 1, end), start, highlighted: true });
    cursor = end + 1;
  }
  return (
    <>
      {pieces.map((piece) => piece.highlighted
        ? <mark key={piece.start}>{piece.text}</mark>
        : <Fragment key={piece.start}>{piece.text}</Fragment>)}
    </>
  );
}

function formatTimestamp(ms: number): string {
  const totalSeconds = Math.floor(ms / 1000);
  return `${Math.floor(totalSeconds / 60)}:${String(totalSeconds % 60).padStart(2, "0")}`;
}

const recentSearchesKey = "orca.recentSearches";
const maxRecentSearches = 8;

function loadRecentSearches(): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(recentSearchesKey) ?? "[]");
    return Array.isArray(stored) ? stored.filter((item): item is string => typeof item === "string").slice(0, maxRecentSearches) : [];
  } catch {
    return [];
  }
}

function rememberSearch(recent: string[], term: string): string[] {
  const next = [term, ...recent.filter((item) => item !== term)].slice(0, maxRecentSearches);
  localStorage.setItem(recentSearchesKey, JSON.stringify(next));
  return next;
}

/** Progress is stored as a 0–1 fraction; tolerate percentages for robustness. */
function percentLabel(progress: number): number {
  return Math.round(progress <= 1 ? progress * 100 : progress);
}

function LibraryStatusBadge({ meeting, disabled, onRetry }: { meeting: MeetingSummaryDto; disabled: boolean; onRetry: () => void }) {
  const status = libraryStatus(meeting);
  if (status === "failed") {
    return (
      <span className="orca-badge is-warning">
        {statusLabels.failed}
        {meeting.job_id !== null && <button type="button" className="orca-btn orca-btn-sm" disabled={disabled} onClick={onRetry}>Retry</button>}
      </span>
    );
  }
  const label = status === "transcribing"
    ? `${statusLabels.transcribing} ${percentLabel(meeting.job_progress)}%`
    : statusLabels[status];
  return <span className="orca-badge">{label}</span>;
}

export default function MeetingsList({
  meetings,
  selectedMeetingId,
  onSelect,
  onOpenHit,
  onRefresh, onTrashed,
  disabled = false,
}: MeetingsListProps) {
  const [bulk, setBulk] = useState(false);
  const [checked, setChecked] = useState<string[]>([]);
  const [action, setAction] = useState<MeetingAction>("project");
  const [value, setValue] = useState("");
  const [trash, setTrash] = useState<[string, string][] | null>(null);
  const [busy, setBusy] = useState(false);
  const [issue, setIssue] = useState("");
  const [projectCatalog, setProjectCatalog] = useState<CatalogItem[]>([]);
  const [tagCatalog, setTagCatalog] = useState<CatalogItem[]>([]);
  useEffect(() => {
    let active = true;
    void Promise.all([loadCatalog("project"), loadCatalog("tag")]).then(([projects, labels]) => {
      if (active) { setProjectCatalog(projects); setTagCatalog(labels); }
    }).catch(() => {});
    return () => { active = false; };
  }, [meetings]);
  const [tags, setTags] = useState<[string, string][]>([]);
  const [tagFilter, setTagFilter] = useState("");
  const [tagDraft, setTagDraft] = useState("");
  const [tagBusy, setTagBusy] = useState(false);
  const [tagError, setTagError] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    listMeetingTags().then((result) => { if (active) setTags(result); }).catch(() => { if (active) setTagError("Unable to load tags."); });
    return () => { active = false; };
  }, [meetings]);
  async function changeTag(action: "add" | "remove", name: string) {
    if (!selectedMeetingId || tagBusy) return;
    setTagBusy(true); setTagError(null);
    try {
      if (action === "add") await addMeetingTag(selectedMeetingId, name);
      else await removeMeetingTag(selectedMeetingId, name);
      const updated = await listMeetingTags();
      setTags(updated);
      if (tagFilter && !updated.some((tag) => tag[1] === tagFilter)) setTagFilter("");
      if (action === "add") setTagDraft("");
    } catch { setTagError("Unable to update tags. Please try again."); }
    finally { setTagBusy(false); }
  }
  const tagNames = [...new Set(tags.map((tag) => tag[1]))];
  const selectedTags = tags.filter((tag) => tag[0] === selectedMeetingId);
  const [search, setSearch] = useState("");
  // The raw query keeps AND/OR/NOT and scope prefixes case-sensitive for the backend parser.
  const trimmedSearch = search.trim();
  const query = trimmedSearch.toLocaleLowerCase();
  const scopedMatch = /^(title|notes|tag|speaker|transcript|marker):/i.exec(query);
  const highlightQuery = scopedMatch ? query.slice(scopedMatch[0].length).trim() : query;
  const [matches, setMatches] = useState<SearchHitDto[]>([]);
  const [searchError, setSearchError] = useState(false);
  const [loading, setLoading] = useState(false);
  const [recentSearches, setRecentSearches] = useState(loadRecentSearches);
  const [indexRevision, setIndexRevision] = useState(0);
  const [indexStatus, setIndexStatus] = useState<string | null>(null);
  const [retryError, setRetryError] = useState<string | null>(null);
  useEffect(() => {
    if (!query) return;
    let active = true;
    const timer = setTimeout(() => {
      searchMeetingContent(trimmedSearch).then((result) => {
        if (!active) return;
        setMatches(result);
        setLoading(false);
        setRecentSearches((recent) => rememberSearch(recent, trimmedSearch));
      })
        .catch(() => { if (active) { setSearchError(true); setLoading(false); } });
    }, 200);
    return () => { active = false; clearTimeout(timer); };
  }, [query, trimmedSearch, meetings, tags, indexRevision]);
  const results = meetings.filter((meeting) => (!tagFilter || tags.some((tag) => tag[0] === meeting.meeting_id && tag[1] === tagFilter)) && ((!scopedMatch && meeting.title.toLocaleLowerCase().includes(query)) || (!!query && matches.some((hit) => hit.meeting_id === meeting.meeting_id)) ));
  // Matches arrive ranked by relevance; a meeting's rank is its first hit's position.
  const relevance: RelevanceRank = new Map();
  matches.forEach((hit, index) => { if (!relevance.has(hit.meeting_id)) relevance.set(hit.meeting_id, index); });

  const { items, controls, compact, grid, columns, group, filters } = useLibraryFilters(meetings, results, () => {
    setSearch(""); setTagFilter(""); setMatches([]); setLoading(false); setSearchError(false);
  }, { hasQuery: !!query, relevance });
  // With a text query, the source filter keeps only meetings with a hit from that source.
  const hitSource = filters.source === "Microphone" ? "microphone" : filters.source === "System audio" ? "system" : null;
  const visibleHits = (meetingId: string) => matches.filter((hit) => hit.meeting_id === meetingId && (!query || !hitSource || hit.source === hitSource));
  const filteredMeetings = query && hitSource ? items.filter((meeting) => visibleHits(meeting.meeting_id).length > 0) : items;
  const grouped = new Map<string | null, MeetingSummaryDto[]>();
  const tagsByMeeting = new Map<string, string[]>();
  for (const [id, tag] of tags) {
    const labels = tagsByMeeting.get(id);
    if (labels) labels.push(tag);
    else tagsByMeeting.set(id, [tag]);
  }
  const now = new Date();
  for (const meeting of filteredMeetings) {
    const keys = group === "date" ? [dateGroupLabel(meeting.start_time_ms, now)]
      : group === "project" ? [meeting.project]
      : group === "tag" ? tagsByMeeting.get(meeting.meeting_id) ?? [null] : [null];
    for (const key of keys) {
      const members = grouped.get(key);
      if (members) members.push(meeting);
      else grouped.set(key, [meeting]);
    }
  }
  const targets = bulk ? checked : selectedMeetingId ? [selectedMeetingId] : [];
  async function apply(ids: string[], kind: MeetingAction, name = "") {
    if (busy || disabled || !ids.length) return;
    if (kind === "trash" && !window.confirm(`Move ${ids.length} meeting(s) to Trash? You can restore them later.`)) return;
    setIssue("");
    setBusy(true);
    try {
      await organizeMeetings(ids, kind, name);
      if (kind === "trash" && selectedMeetingId && ids.includes(selectedMeetingId)) onTrashed?.();
      if (kind === "restore") setTrash((rows) => rows?.filter(([id]) => !ids.includes(id)) ?? null);
      if (kind === "trash") setTrash(null);
      setChecked([]);
      setValue("");
      onRefresh();
    } catch { setIssue("Unable to update the selection. Check for active jobs and refresh."); }
    finally { setBusy(false); }
  }

  async function permanentlyDelete(id: string, title: string) {
    if (busy || disabled || !window.confirm("Permanently delete “" + title + "” and its local recordings, transcripts, and metadata? This cannot be undone.")) return;
    setBusy(true);
    setIssue("");
    try {
      await invoke("permanently_delete_meeting", { meetingId: id });
      setTrash((rows) => rows?.filter(([key]) => key !== id) ?? null);
      onRefresh();
    } catch (error) { setIssue(String(error)); }
    finally { setBusy(false); }
  }

  async function retryJob(meeting: MeetingSummaryDto) {
    if (meeting.job_id === null || disabled) return;
    setRetryError(null);
    try {
      await retryRetranscription(meeting.meeting_id, meeting.job_id);
      onRefresh();
    } catch (error) { setRetryError(String(error)); }
  }

  async function rebuildIndex() {
    setIndexStatus("Rebuilding search index…");
    try {
      await rebuildSearchIndex();
      setIndexRevision((value) => value + 1);
      setIndexStatus("Search index rebuilt.");
    } catch (error) { setIndexStatus(String(error)); }
  }

  return (
    <section className="orca-meetings" aria-label="Saved Meetings">
      <div className="orca-meetings-header">
        <h1>Library</h1>
        <button
          type="button"
          className="orca-btn orca-btn-sm orca-btn-icon"
          onClick={onRefresh}
          disabled={disabled}
          title="Refresh saved meetings"
          aria-label="Refresh"
        >
          <IconRefresh size={14} />
        </button>
      </div>

      <div className="library-search">
      <input
        type="search"
        className="orca-input orca-meetings-search"
        aria-label="Search meetings"
        placeholder="Search meetings (e.g. speaker:Alice)"
        value={search}
        onChange={(event) => { setMatches([]); setSearchError(false); setLoading(!!event.target.value.trim()); setSearch(event.target.value); }}
      />
      {!search && recentSearches.length > 0 && <div className="orca-recent-searches">
        <span className="orca-label">Recent searches</span>
        {recentSearches.map((term) => <button type="button" className="orca-badge" key={term}
          onClick={() => { setMatches([]); setSearchError(false); setLoading(true); setSearch(term); }}>{term}</button>)}
        <button type="button" className="orca-btn orca-btn-sm" onClick={() => { localStorage.removeItem(recentSearchesKey); setRecentSearches([]); }}>Clear recent</button>
      </div>}
      <button type="button" className="orca-btn orca-btn-sm" onClick={() => void rebuildIndex()} disabled={disabled}>Rebuild search index</button>
      {indexStatus && <div role="status">{indexStatus}</div>}

      <label className="orca-label" htmlFor="tag-filter">Filter by tag</label>
      <select id="tag-filter" className="orca-input orca-meetings-search" value={tagFilter} onChange={(event) => setTagFilter(event.target.value)}>
        <option value="">All tags</option>
        {tagNames.map((name) => <option value={name} key={name}>{name}</option>)}
      </select>
      </div>
      {controls}
      <details className="orca-organize">
        <summary>Organize meetings</summary>
        <label><input type="checkbox" checked={bulk} onChange={(e) => { setChecked([]); setBulk(e.target.checked); }} /> Select multiple</label>
        {bulk && <button type="button" onClick={() => setChecked(filteredMeetings.map((m) => m.meeting_id))}>Select all results</button>}
        <form onSubmit={(e) => { e.preventDefault(); void apply(targets, action, value); }}>
          <select className="orca-input" aria-label="Library action" value={action} onChange={(e) => { setAction(e.target.value as MeetingAction); setValue(""); }}>
            <option value="project">Set project</option><option value="tag">Add tag</option>
            <option value="star">Star</option><option value="unstar">Remove star</option>
            <option value="trash">Move to Trash</option>
          </select>
          {(action === "project" || action === "tag") && <input className="orca-input" aria-label={action === "tag" ? "Tag name" : "Project name"}
            list={action === "tag" ? "existing-tags" : "existing-projects"} value={value} maxLength={action === "tag" ? 50 : 100}
            placeholder={action === "tag" ? "Tag" : "Leave empty to clear project"} onChange={(e) => setValue(e.target.value)} />}
          <datalist id="existing-projects">{[...new Set([...projectCatalog.map((item) => item[1]),...meetings.map((m) => m.project)])].map((name) => name && <option key={name} value={name} />)}</datalist>
          <button className="orca-btn orca-btn-sm" disabled={busy || disabled || !targets.length || (action === "tag" && !value.trim())}>Apply to {targets.length}</button>
        </form>
        <button type="button" className="orca-btn orca-btn-sm" disabled={busy || disabled} onClick={() => {
          if (trash) { setTrash(null); return; }
          setBusy(true);
          void listTrash().then(setTrash).catch(() => setIssue("Unable to open Trash.")).finally(() => setBusy(false));
        }}>{trash ? "Close Trash" : "Open Trash"}</button>
        {trash && <TrashRetention disabled={disabled || busy} />}
        {trash?.length === 0 && <p>Trash is empty.</p>}
        {trash?.map(([id, title]) => <div key={id}>{title} <button type="button" disabled={busy || disabled} onClick={() => void apply([id], "restore")}>Restore</button> <button type="button" disabled={busy || disabled}
          onClick={() => void permanentlyDelete(id, title)}>Delete permanently</button></div>)}
        <LibraryCatalog disabled={disabled || busy} onChanged={onRefresh} />
        {bulk && <BulkRetranscribe ids={checked} disabled={disabled || busy} />}
        <ExportOptions meetings={bulk && checked.length
          ? meetings.filter((meeting) => checked.includes(meeting.meeting_id))
          : filteredMeetings} />
        {issue && <p role="alert">{issue}</p>}
      </details>
      {selectedMeetingId && <div className="orca-meeting-tags">
        <span className="orca-label">Tags for selected meeting</span>
        {selectedTags.map((tag) => <button type="button" className="orca-badge" key={tag[1]} disabled={tagBusy || disabled} onClick={() => void changeTag("remove", tag[1])} aria-label={`Remove tag ${tag[1]}`}>{tag[1]} ×</button>)}
        <form onSubmit={(event) => { event.preventDefault(); if (tagDraft.trim()) void changeTag("add", tagDraft.trim()); }}>
          <input className="orca-input" aria-label="New tag" placeholder="Add a tag" list="existing-tags" maxLength={50} value={tagDraft} onChange={(event) => setTagDraft(event.target.value)} disabled={tagBusy || disabled} />
          <datalist id="existing-tags">{[...new Set([...tagNames,...tagCatalog.map((item) => item[1])])].map((name) => <option key={name} value={name} />)}</datalist>
          <button className="orca-btn orca-btn-sm" disabled={tagBusy || disabled || !tagDraft.trim()}>Add</button>
        </form>
      </div>}
      {tagError && <div role="alert">{tagError}</div>}
      {searchError && <div role="alert">Unable to search meeting content.</div>}
      {retryError && <div role="alert">{retryError}</div>}
      {loading && <div role="status">Searching meeting content…</div>}
      {meetings.length === 0 ? (
        <div className="orca-meetings-empty">
          No saved recordings yet.
          <br />
          Start a session to capture and compress audio locally.
        </div>
      ) : filteredMeetings.length === 0 && !loading ? (
        <div className="orca-meetings-empty" role="status">No meetings match your search or filters.</div>
      ) : (
        <div className={"orca-meetings-list" + (compact ? " is-compact" : "") + (grid ? " is-grid grid-" + columns : "")}>
          {[...grouped].map(([name, members]) => <Fragment key={JSON.stringify(name)}>
          {group !== "none" && <h3 className="orca-library-group">{name ?? (group === "tag" ? "Untagged" : "No project")} <small>({members.length})</small></h3>}
          {members.map((meeting) => {
            const isSelected = meeting.meeting_id === selectedMeetingId;
            const codecLabel = meeting.audio_codec ? meeting.audio_codec.toUpperCase() : "RAW";
            return (
              <article
                key={meeting.meeting_id}
                className={`orca-meeting-item${isSelected ? " is-selected" : ""}${disabled ? " is-disabled" : ""}`}
              >
                <div className="orca-meeting-row">
                  {bulk && <input type="checkbox" disabled={busy || disabled} aria-label={`Select ${meeting.title}`} checked={checked.includes(meeting.meeting_id)}
                    onChange={(e) => setChecked(e.target.checked ? [...checked, meeting.meeting_id] : checked.filter((id) => id !== meeting.meeting_id))} />}
                  {meeting.starred && <span aria-label="Starred">★</span>}
                  <button
                    type="button"
                    className="orca-meeting-title-button"
                    disabled={disabled}
                    onClick={() => onSelect(meeting.meeting_id)}
                    aria-current={isSelected ? "true" : undefined}
                  >
                    <span className="orca-meeting-name">{highlightMatch(meeting.title, highlightQuery)}</span>
                  </button>
                  <span className="orca-meeting-meta">{formatDuration(meeting.duration_ms)}</span>
                </div>
                <div className="orca-meeting-meta">{formatDateShort(meeting.start_time_ms)}</div>
                {query && visibleHits(meeting.meeting_id).slice(0, 3).map((hit) => {
                  const timestamp = hit.start_ms === null ? null : formatTimestamp(hit.start_ms);
                  const speaker = hit.speaker ? ` ${hit.speaker}` : "";
                  return (
                    <button
                      type="button"
                      className="orca-meeting-hit"
                      key={`${hit.kind}-${hit.start_ms}-${hit.source}-${hit.speaker}-${hit.snippet}`}
                      disabled={disabled}
                      aria-label={timestamp === null ? `Open ${hit.kind} search match` : `Open ${hit.kind} match at ${timestamp}`}
                      onClick={() => onOpenHit ? onOpenHit(hit) : onSelect(meeting.meeting_id)}
                    >
                      {hit.kind}{timestamp === null ? "" : ` [${timestamp}]`}{speaker}: …{renderSnippet(hit.snippet)}…
                    </button>
                  );
                })}
                <div className="orca-meeting-badges">
                  {meeting.project && <span className="orca-badge" style={{borderColor: projectCatalog.find((item) => item[1] === meeting.project)?.[2] || undefined}}>{meeting.project}</span>}
                  {meeting.status === "interrupted" && <span className="orca-badge is-warning">Interrupted</span>}
                  <LibraryStatusBadge meeting={meeting} disabled={disabled} onRetry={() => void retryJob(meeting)} />
                  {tagsByMeeting.get(meeting.meeting_id)?.map((tag) => <span className="orca-badge" key={tag}
                    style={{borderColor: tagCatalog.find((item) => item[1] === tag)?.[2] || undefined}}>{tag}</span>)}
                  <span className="orca-badge is-codec">{codecLabel}</span>
                  <span className="orca-badge" title="Playback audio size; native originals are not included">{formatBytes(meeting.total_size_bytes)} playback</span>
                  <span className="orca-badge">
                    {meeting.version_count} v{meeting.version_count === 1 ? "" : "s"}
                  </span>
                </div>
              </article>
            );
          })}
          </Fragment>)}
        </div>
      )}
    </section>
  );
}
