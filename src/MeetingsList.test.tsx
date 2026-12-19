import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import MeetingsList from "./MeetingsList";
vi.mock("./api/recorder", () => ({ searchMeetingContent: vi.fn().mockResolvedValue([]), listMeetingTags: vi.fn().mockResolvedValue([]), addMeetingTag: vi.fn(), removeMeetingTag: vi.fn() }));
import type { MeetingSummaryDto } from "./api/recorder";

afterEach(cleanup);

it("filters meeting titles case-insensitively and restores the list when cleared", async () => {
  const meeting = (id: string, title: string): MeetingSummaryDto => ({
    meeting_id: id, title, start_time_ms: 0, duration_ms: 0, status: "completed",
    microphone_recording: null, system_recording: null, audio_codec: null,
    total_size_bytes: 0, active_version_id: null, version_count: 0,
  });
  render(<MeetingsList meetings={[meeting("1", "Project Alpha"), meeting("2", "Weekly review")]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  const search = screen.getByRole("searchbox", { name: /search meetings/i });
  fireEvent.change(search, { target: { value: " ALPHA " } });
  expect(screen.getByText("Project Alpha")).toBeInTheDocument();
  expect(screen.queryByText("Weekly review")).not.toBeInTheDocument();
  fireEvent.change(search, { target: { value: "missing" } });
  await waitFor(() => expect(screen.getByText("No meetings match your search or tag filter.")).toBeInTheDocument());
  fireEvent.change(search, { target: { value: "" } });
  expect(screen.getByText("Weekly review")).toBeInTheDocument();
});


it("marks interrupted and failed recordings in the list", () => {
  const meeting = (id: string, status: string): MeetingSummaryDto => ({
    meeting_id: id, title: id, start_time_ms: 0, duration_ms: 0, status,
    microphone_recording: null, system_recording: null, audio_codec: null,
    total_size_bytes: 0, active_version_id: null, version_count: 0,
  });
  render(<MeetingsList meetings={[meeting("a", "interrupted"), meeting("b", "failed"), meeting("c", "completed")]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  expect(screen.getByText("Interrupted")).toBeInTheDocument();
  expect(screen.getByText("Failed")).toBeInTheDocument();
  expect(screen.getAllByText(/Interrupted|Failed/)).toHaveLength(2);
});
