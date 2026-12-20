import { useEffect, useState } from "react";
import { addMeetingTag, listMeetingTags, removeMeetingTag, searchMeetingContent, type MeetingSummaryDto } from "./api/recorder";
import { IconRefresh } from "./components/Icons";

interface MeetingsListProps {
  meetings: MeetingSummaryDto[];
  selectedMeetingId: string | null;
  onSelect: (meetingId: string) => void;
  onRefresh: () => void;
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

export default function MeetingsList({
  meetings,
  selectedMeetingId,
  onSelect,
  onRefresh,
  disabled = false,
}: MeetingsListProps) {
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
  const query = search.trim().toLocaleLowerCase();
  const scopedMatch = /^(title|notes|tag|speaker|transcript):/i.exec(query);
  const highlightQuery = scopedMatch ? query.slice(scopedMatch[0].length).trim() : query;
  const [matches, setMatches] = useState<[string, string, string][]>([]);
  const [searchError, setSearchError] = useState(false);
  const [loading, setLoading] = useState(false);
  useEffect(() => {
    if (!query) return;
    let active = true;
    const timer = setTimeout(() => {
      searchMeetingContent(query).then((result) => { if (active) { setMatches(result); setLoading(false); } })
        .catch(() => { if (active) { setSearchError(true); setLoading(false); } });
    }, 200);
    return () => { active = false; clearTimeout(timer); };
  }, [query, meetings, tags]);
  const filteredMeetings = meetings.filter((meeting) => (!tagFilter || tags.some((tag) => tag[0] === meeting.meeting_id && tag[1] === tagFilter)) && ((!scopedMatch && meeting.title.toLocaleLowerCase().includes(query)) || (!!query && matches.some((match) => match[0] === meeting.meeting_id)) ));

  return (
    <section className="orca-meetings" aria-label="Saved Meetings">
      <div className="orca-meetings-header">
        <h2 className="orca-meetings-title">Saved Meetings</h2>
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

      <input
        type="search"
        className="orca-input orca-meetings-search"
        aria-label="Search meetings"
        placeholder="Search meetings (e.g. speaker:Alice)"
        value={search}
        onChange={(event) => { setMatches([]); setSearchError(false); setLoading(!!event.target.value.trim()); setSearch(event.target.value); }}
      />

      <label className="orca-label" htmlFor="tag-filter">Filter by tag</label>
      <select id="tag-filter" className="orca-input orca-meetings-search" value={tagFilter} onChange={(event) => setTagFilter(event.target.value)}>
        <option value="">All tags</option>
        {tagNames.map((name) => <option value={name} key={name}>{name}</option>)}
      </select>
      {selectedMeetingId && <div className="orca-meeting-tags">
        <span className="orca-label">Tags for selected meeting</span>
        {selectedTags.map((tag) => <button type="button" className="orca-badge" key={tag[1]} disabled={tagBusy || disabled} onClick={() => void changeTag("remove", tag[1])} aria-label={`Remove tag ${tag[1]}`}>{tag[1]} ×</button>)}
        <form onSubmit={(event) => { event.preventDefault(); if (tagDraft.trim()) void changeTag("add", tagDraft.trim()); }}>
          <input className="orca-input" aria-label="New tag" placeholder="Add a tag" list="existing-tags" maxLength={50} value={tagDraft} onChange={(event) => setTagDraft(event.target.value)} disabled={tagBusy || disabled} />
          <datalist id="existing-tags">{tagNames.map((name) => <option key={name} value={name} />)}</datalist>
          <button className="orca-btn orca-btn-sm" disabled={tagBusy || disabled || !tagDraft.trim()}>Add</button>
        </form>
      </div>}
      {tagError && <div role="alert">{tagError}</div>}
      {searchError && <div role="alert">Unable to search notes and transcripts.</div>}
      {loading && <div role="status">Searching notes and transcripts…</div>}
      {meetings.length === 0 ? (
        <div className="orca-meetings-empty">
          No saved recordings yet.
          <br />
          Start a session to capture and compress audio locally.
        </div>
      ) : filteredMeetings.length === 0 && !loading ? (
        <div className="orca-meetings-empty" role="status">No meetings match your search or tag filter.</div>
      ) : (
        <div className="orca-meetings-list">
          {filteredMeetings.map((meeting) => {
            const isSelected = meeting.meeting_id === selectedMeetingId;
            const codecLabel = meeting.audio_codec ? meeting.audio_codec.toUpperCase() : "RAW";
            return (
              <button
                key={meeting.meeting_id}
                type="button"
                disabled={disabled}
                onClick={() => onSelect(meeting.meeting_id)}
                className={`orca-meeting-item${isSelected ? " is-selected" : ""}`}
                aria-current={isSelected ? "true" : undefined}
              >
                <div className="orca-meeting-row">
                  <span className="orca-meeting-name">{highlightMatch(meeting.title, highlightQuery)}</span>
                  <span className="orca-meeting-meta">{formatDuration(meeting.duration_ms)}</span>
                </div>
                <div className="orca-meeting-meta">{formatDateShort(meeting.start_time_ms)}</div>
                {query && matches.filter((match) => match[0] === meeting.meeting_id).slice(0, 1).map((match) => <div className="orca-meeting-meta" key={match[1]}>{match[1]}: …{highlightMatch(match[2], highlightQuery)}…</div>)}
                <div className="orca-meeting-badges">
                  {(meeting.status === "interrupted" || meeting.status === "failed") && <span className="orca-badge is-warning">{meeting.status === "interrupted" ? "Interrupted" : "Failed"}</span>}
                  <span className="orca-badge is-codec">{codecLabel}</span>
                  <span className="orca-badge" title="Playback audio size; native originals are not included">{formatBytes(meeting.total_size_bytes)} playback</span>
                  <span className="orca-badge">
                    {meeting.version_count} v{meeting.version_count === 1 ? "" : "s"}
                  </span>
                </div>
              </button>
            );
          })}
        </div>
      )}
    </section>
  );
}
