import type { MeetingSummaryDto } from "./api/recorder";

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

export default function MeetingsList({
  meetings,
  selectedMeetingId,
  onSelect,
  onRefresh,
  disabled = false,
}: MeetingsListProps) {
  return (
    <section
      aria-label="Saved Meetings"
      style={{
        marginBottom: "24px",
        padding: "16px",
        backgroundColor: "#f7fafc",
        borderRadius: "8px",
        border: "1px solid #e2e8f0",
      }}
    >
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "12px" }}>
        <h2 style={{ margin: 0, fontSize: "16px", fontWeight: 600 }}>Saved Meetings</h2>
        <button
          type="button"
          onClick={onRefresh}
          disabled={disabled}
          style={{
            padding: "6px 12px",
            fontSize: "13px",
            borderRadius: "4px",
            border: "1px solid #cbd5e0",
            backgroundColor: "white",
            cursor: disabled ? "not-allowed" : "pointer",
          }}
        >
          Refresh
        </button>
      </div>

      {meetings.length === 0 ? (
        <p style={{ margin: 0, fontSize: "14px", color: "#718096" }}>No saved recordings yet.</p>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: "8px", maxHeight: "220px", overflowY: "auto" }}>
          {meetings.map((meeting) => {
            const isSelected = meeting.meeting_id === selectedMeetingId;
            const dateLabel = new Date(meeting.start_time_ms).toLocaleString();
            const codecLabel = meeting.audio_codec ? meeting.audio_codec.toUpperCase() : "N/A";
            return (
              <button
                key={meeting.meeting_id}
                type="button"
                disabled={disabled}
                onClick={() => onSelect(meeting.meeting_id)}
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  textAlign: "left",
                  width: "100%",
                  padding: "10px 12px",
                  borderRadius: "6px",
                  border: isSelected ? "2px solid #3182ce" : "1px solid #cbd5e0",
                  backgroundColor: isSelected ? "#ebf8ff" : "white",
                  cursor: disabled ? "not-allowed" : "pointer",
                }}
              >
                <div>
                  <div style={{ fontWeight: 600, fontSize: "14px", color: "#2d3748" }}>
                    {meeting.title}
                  </div>
                  <div style={{ fontSize: "12px", color: "#718096", marginTop: "2px" }}>
                    {dateLabel} · {formatDuration(meeting.duration_ms)} · {meeting.status}
                  </div>
                </div>
                <div style={{ textAlign: "right", fontSize: "12px", color: "#4a5568" }}>
                  <div>
                    <strong>{codecLabel}</strong> · {formatBytes(meeting.total_size_bytes)}
                  </div>
                  <div style={{ color: "#718096" }}>
                    {meeting.version_count} version{meeting.version_count === 1 ? "" : "s"}
                  </div>
                </div>
              </button>
            );
          })}
        </div>
      )}
    </section>
  );
}
