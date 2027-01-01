import { useMemo, useRef, useState, type FormEvent } from "react";
import { rebuildSearchIndex, searchMeetingContent, type SearchHitDto } from "../api/recorder";
import { loadRecentSearches, rememberSearch } from "../recentSearches";
import { useAppContext, useMeetingsState } from "../state/AppStoresContext";
import { formatTime } from "../transcriptExport";
import { renderSnippet } from "../searchSnippet";
import { IconRefresh } from "./Icons";

const scopeLabels = {
  all: "All content",
  transcript: "Transcript",
  speaker: "Speaker",
  title: "Title",
  notes: "Notes",
  tag: "Tag",
  marker: "Marker",
} as const;
type Scope = keyof typeof scopeLabels;
type SourceFilter = "any" | "microphone" | "system";

/** Backend scopes are `scope:` prefixes on the query text. */
function scopedQuery(scope: Scope, term: string): string {
  return scope === "all" ? term : `${scope}:${term}`;
}

function filterBySource(hits: SearchHitDto[], source: SourceFilter): SearchHitDto[] {
  return source === "any" ? hits : hits.filter((hit) => hit.source === source);
}

export default function SearchView() {
  const { actions } = useAppContext();
  const meetings = useMeetingsState((s) => s.meetings);
  const meetingsById = useMemo(() => new Map(meetings.map((m) => [m.meeting_id, m])), [meetings]);
  const [draft, setDraft] = useState("");
  const [scope, setScope] = useState<Scope>("all");
  const [source, setSource] = useState<SourceFilter>("any");
  const [hits, setHits] = useState<SearchHitDto[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [error, setError] = useState("");
  const [recent, setRecent] = useState(loadRecentSearches);
  const [indexStatus, setIndexStatus] = useState("");
  const [rebuilding, setRebuilding] = useState(false);
  const latestRequest = useRef(0);

  async function runSearch(term: string) {
    const trimmed = term.trim();
    if (!trimmed) return;
    const request = ++latestRequest.current;
    setDraft(trimmed);
    setRecent(rememberSearch(recent, trimmed));
    setSearching(true);
    setError("");
    try {
      const found = await searchMeetingContent(scopedQuery(scope, trimmed));
      if (request === latestRequest.current) setHits(found);
    } catch (err) {
      if (request === latestRequest.current) {
        setHits(null);
        setError(`Search failed: ${String(err)}`);
      }
    } finally {
      if (request === latestRequest.current) setSearching(false);
    }
  }

  async function rebuildIndex() {
    setRebuilding(true);
    setIndexStatus("Rebuilding search index…");
    try {
      await rebuildSearchIndex();
      setIndexStatus("Search index rebuilt.");
    } catch (err) {
      setIndexStatus(`Rebuild failed: ${String(err)}`);
    } finally {
      setRebuilding(false);
    }
  }

  const visibleHits = hits ? filterBySource(hits, source) : null;

  return <section className="orca-search-view" aria-label="Search meetings">
    <h2>Search</h2>
    <form className="orca-card-controls" role="search" onSubmit={(event: FormEvent) => { event.preventDefault(); void runSearch(draft); }}>
      <input type="search" className="orca-input" aria-label="Search meeting content" placeholder="Search transcripts, speakers, titles, notes…"
        value={draft} onChange={(event) => setDraft(event.target.value)} />
      <label>Scope <select aria-label="Scope" className="orca-input" value={scope} onChange={(event) => setScope(event.target.value as Scope)}>
        {Object.entries(scopeLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
      </select></label>
      <label>Audio <select aria-label="Filter by audio source" className="orca-input" value={source} onChange={(event) => setSource(event.target.value as SourceFilter)}>
        <option value="any">Any audio</option>
        <option value="microphone">Microphone</option>
        <option value="system">System audio</option>
      </select></label>
      <button type="submit" className="orca-btn" disabled={searching || !draft.trim()}>{searching ? "Searching…" : "Search"}</button>
      <button type="button" className="orca-btn" disabled={rebuilding} onClick={() => void rebuildIndex()}>
        <IconRefresh /> Rebuild search index
      </button>
    </form>
    {indexStatus && <p role="status">{indexStatus}</p>}
    {error && <p role="alert">{error}</p>}

    {recent.length > 0 && <nav aria-label="Recent searches">
      <h3>Recent searches</h3>
      {recent.map((term) => <button key={term} type="button" className="orca-btn orca-btn-sm" onClick={() => void runSearch(term)}>{term}</button>)}
    </nav>}

    {visibleHits && <>
      <p role="status">{visibleHits.length} {visibleHits.length === 1 ? "result" : "results"}</p>
      <ul className="orca-search-results">
        {visibleHits.map((hit, index) => {
          const meeting = meetingsById.get(hit.meeting_id);
          return <li key={`${hit.meeting_id}-${hit.kind}-${hit.start_ms ?? "x"}-${index}`}>
            <button type="button" className="orca-search-hit" onClick={() => actions.selectMeeting(hit.meeting_id, hit)}>
              <strong>{meeting?.title ?? "Unknown meeting"}</strong>
              <span>{meeting ? new Date(meeting.start_time_ms).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : ""}</span>
              <span>Speaker: {hit.speaker ?? "—"}</span>
              <span>Time: {hit.start_ms == null ? "—" : formatTime(hit.start_ms)}</span>
              <span className="orca-badge">{hit.kind}</span>
              <span className="orca-search-snippet">{renderSnippet(hit.snippet)}</span>
            </button>
          </li>;
        })}
      </ul>
    </>}
  </section>;
}
