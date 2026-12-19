import { useEffect, useState } from "react";
import { searchMeetingContent, type MeetingSummaryDto } from "./api/recorder";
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

export default function MeetingsList({
  meetings,
  selectedMeetingId,
  onSelect,
  onRefresh,
  disabled = false,
}: MeetingsListProps) {
  const [search, setSearch] = useState("");
  const query = search.trim().toLocaleLowerCase();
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
  }, [query, meetings]);
  const filteredMeetings = meetings.filter((meeting) => meeting.title.toLocaleLowerCase().includes(query) || (!!query && matches.some((match) => match[0] === meeting.meeting_id)));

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
        placeholder="Search meetings"
        value={search}
        onChange={(event) => { setMatches([]); setSearchError(false); setLoading(!!event.target.value.trim()); setSearch(event.target.value); }}
      />

      {searchError && <div role="alert">Unable to search notes and transcripts.</div>}
      {loading && <div role="status">Searching notes and transcripts…</div>}
      {meetings.length === 0 ? (
        <div className="orca-meetings-empty">
          No saved recordings yet.
          <br />
          Start a session to capture and compress audio locally.
        </div>
      ) : filteredMeetings.length === 0 && !loading ? (
        <div className="orca-meetings-empty" role="status">No meetings match your search.</div>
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
                  <span className="orca-meeting-name">{meeting.title}</span>
                  <span className="orca-meeting-meta">{formatDuration(meeting.duration_ms)}</span>
                </div>
                <div className="orca-meeting-meta">{formatDateShort(meeting.start_time_ms)}</div>
                {query && matches.filter((match) => match[0] === meeting.meeting_id).slice(0, 1).map((match) => <div className="orca-meeting-meta" key={match[1]}>{match[1]}: …{match[2]}…</div>)}
                <div className="orca-meeting-badges">
                  <span className="orca-badge is-codec">{codecLabel}</span>
                  <span className="orca-badge">{formatBytes(meeting.total_size_bytes)}</span>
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
