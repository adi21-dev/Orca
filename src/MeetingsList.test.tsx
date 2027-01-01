import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import MeetingsList from "./MeetingsList";
vi.mock("./api/recorder", () => ({ organizeMeetings: vi.fn().mockResolvedValue(undefined), listTrash: vi.fn().mockResolvedValue([["gone", "Archived"]]), searchMeetingContent: vi.fn().mockResolvedValue([]), listMeetingTags: vi.fn().mockResolvedValue([]), addMeetingTag: vi.fn(), removeMeetingTag: vi.fn() }));
import { organizeMeetings, addMeetingTag, listMeetingTags, searchMeetingContent, type MeetingSummaryDto, type SearchHitDto } from "./api/recorder";

afterEach(cleanup);
const newFields = { word_count: 0, last_modified_ms: 0, transcript_state: "none", job_id: null, job_type: null, job_status: null, job_progress: 0, job_error: null };

it("filters meeting titles case-insensitively and restores the list when cleared", async () => {
  const meeting = (id: string, title: string): MeetingSummaryDto => ({
    meeting_id: id, title, start_time_ms: 0, duration_ms: 0, status: "completed",
    microphone_recording: null, system_recording: null, audio_codec: null,
    total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields,
  });
  render(<MeetingsList meetings={[meeting("1", "Project Alpha"), meeting("2", "Weekly review")]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  const search = screen.getByRole("searchbox", { name: /search meetings/i });
  fireEvent.change(search, { target: { value: " ALPHA " } });
  expect(screen.getByRole("button", { name: /Project Alpha/i })).toBeInTheDocument();
  expect(screen.getByText("Alpha").tagName).toBe("MARK");
  expect(screen.queryByText("Weekly review")).not.toBeInTheDocument();
  fireEvent.change(search, { target: { value: "missing" } });
  await waitFor(() => expect(screen.getByText("No meetings match your search or filters.")).toBeInTheDocument());
  fireEvent.change(search, { target: { value: "" } });
  expect(screen.getByText("Weekly review")).toBeInTheDocument();
});


it("marks interrupted and failed recordings in the list", () => {
  const meeting = (id: string, status: string): MeetingSummaryDto => ({
    meeting_id: id, title: id, start_time_ms: 0, duration_ms: 0, status,
    microphone_recording: null, system_recording: null, audio_codec: null,
    total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields,
  });
  render(<MeetingsList meetings={[meeting("a", "interrupted"), meeting("b", "failed"), meeting("c", "completed")]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  expect(screen.getByText("Interrupted", { selector: ".orca-badge" })).toBeInTheDocument();
  expect(screen.getByText("Failed", { selector: ".orca-badge" })).toBeInTheDocument();
});


it("keeps failure status and Retry visible in compact mode", () => {
  window.localStorage.setItem("orca.compact", "true");
  const meeting: MeetingSummaryDto = { meeting_id: "f", title: "Broken", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: "flac", total_size_bytes: 10, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 1, ...newFields, job_id: 3, job_type: "transcribe", job_status: "failed", job_error: "boom" };
  render(<MeetingsList meetings={[meeting]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  expect(screen.getByText("Failed", { selector: ".orca-badge" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  window.localStorage.removeItem("orca.compact");
});

it("shows active filters outside the closed filter panel", () => {
  const meeting: MeetingSummaryDto = { meeting_id: "s", title: "Status case", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields };
  render(<MeetingsList meetings={[meeting]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  fireEvent.change(screen.getByLabelText("Filter by status"), { target: { value: "failed" } });
  expect(screen.getByRole("list", { name: "Active filters" })).toHaveTextContent("Status: Failed");
});

it("sends the query with its boolean operators' casing intact", async () => {
  const meeting: MeetingSummaryDto = { meeting_id: "m", title: "Meeting", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields };
  vi.mocked(listMeetingTags).mockResolvedValue([]);
  vi.mocked(searchMeetingContent).mockClear().mockResolvedValue([]);
  render(<MeetingsList meetings={[meeting]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  fireEvent.change(screen.getByRole("searchbox", { name: /search meetings/i }), { target: { value: " Alpha OR Beta " } });
  await waitFor(() => expect(searchMeetingContent).toHaveBeenCalledWith("Alpha OR Beta"));
});

it("shows transcription progress as a percentage in the status badge", () => {
  const meeting: MeetingSummaryDto = { meeting_id: "m", title: "Busy", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields, job_id: 7, job_type: "retranscribe", job_status: "running", job_progress: 0.42 };
  render(<MeetingsList meetings={[meeting]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  expect(screen.getByText("Transcribing 42%", { selector: ".orca-badge" })).toBeInTheDocument();
});

it("refreshes an active search after adding a tag", async () => {
  const meeting: MeetingSummaryDto = { meeting_id: "m", title: "Meeting", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields };
  let storedTags: [string, string][] = [];
  vi.mocked(listMeetingTags).mockImplementation(async () => storedTags);
  vi.mocked(addMeetingTag).mockImplementationOnce(async () => { storedTags = [["m", "Roadmap"]]; });
  vi.mocked(searchMeetingContent).mockClear().mockResolvedValue([]);
  render(<MeetingsList meetings={[meeting]} selectedMeetingId="m" onSelect={vi.fn()} onRefresh={vi.fn()} />);
  fireEvent.change(screen.getByRole("searchbox", { name: /search meetings/i }), { target: { value: "roadmap" } });
  await waitFor(() => expect(searchMeetingContent).toHaveBeenCalledTimes(1));
  fireEvent.change(screen.getByLabelText("New tag"), { target: { value: "Roadmap" } });
  fireEvent.click(screen.getByRole("button", { name: "Add" }));
  await waitFor(() => expect(searchMeetingContent).toHaveBeenCalledTimes(2));
});


it("uses the field value to highlight scoped search results", async () => {
  const meeting: MeetingSummaryDto = { meeting_id: "m", title: "Meeting", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields };
  vi.mocked(listMeetingTags).mockResolvedValue([]);
  const hit: SearchHitDto = { meeting_id: "m", kind: "Speaker", snippet: "\u0001Alice\u0002", start_ms: 125_000, source: "system", speaker: "Alice" };
  vi.mocked(searchMeetingContent).mockResolvedValue([hit]);
  render(<MeetingsList meetings={[meeting]} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  fireEvent.change(screen.getByRole("searchbox", { name: /search meetings/i }), { target: { value: "speaker:Alice" } });
  const match = await screen.findByText("Alice");
  expect(match.tagName).toBe("MARK");
  expect(screen.getByRole("button", { name: "Open Speaker match at 2:05" })).toHaveTextContent("Speaker [2:05] Alice: …Alice…");
});

it("opens a timestamped search hit without selecting its parent meeting row", async () => {
  const meeting: MeetingSummaryDto = { meeting_id: "m", title: "Meeting", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields };
  const onSelect = vi.fn();
  const onOpenHit = vi.fn();
  const hit: SearchHitDto = { meeting_id: "m", kind: "Transcript", snippet: "\u0001road\u0002", start_ms: 125_000, source: "system", speaker: "Alice" };
  vi.mocked(listMeetingTags).mockResolvedValue([]);
  vi.mocked(searchMeetingContent).mockResolvedValue([hit]);
  render(<MeetingsList meetings={[meeting]} selectedMeetingId={null} onSelect={onSelect} onOpenHit={onOpenHit} onRefresh={vi.fn()} />);
  fireEvent.change(screen.getByRole("searchbox", { name: /search meetings/i }), { target: { value: "road" } });

  const hitButton = await screen.findByRole("button", { name: /open transcript match at 2:05/i });
  fireEvent.click(hitButton);
  expect(onOpenHit).toHaveBeenCalledWith(hit);
  expect(onSelect).not.toHaveBeenCalled();
});

it("applies project changes to a selection and restores from trash", async () => {
  const item = { project:null, starred:false, language:null, has_notes:false, speakers:[], title:"Review", start_time_ms: 0, duration_ms: 1, status:"completed", microphone_recording:null, system_recording:null, audio_codec:null,total_size_bytes:0,active_version_id:null,version_count:0, ...newFields };
  const refresh = vi.fn();
  render(<MeetingsList meetings={["a","b"].map(meeting_id => ({...item,meeting_id}))} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={refresh} />);
  fireEvent.click(screen.getByText("Organize meetings"));
  fireEvent.click(screen.getByLabelText("Select multiple"));
  fireEvent.click(screen.getByText("Select all results"));
  fireEvent.change(screen.getByLabelText("Project name"), {target:{value:"Orca"}});
  fireEvent.click(screen.getByText("Apply to 2"));
  await waitFor(() => expect(refresh).toHaveBeenCalled());
  expect(organizeMeetings).toHaveBeenCalledWith(["a","b"], "project","Orca");
  fireEvent.click(screen.getByText("Open Trash"));
  fireEvent.click(await screen.findByText("Restore"));
  await waitFor(() => expect(organizeMeetings).toHaveBeenCalledWith(["gone"],"restore",""));
});

it("combines speaker, project and star filters and sorts by duration", () => {
  const item = { project:"Orca", starred:true, language:"en", has_notes:true, speakers:["Sam"], start_time_ms: 0, duration_ms: 1, status:"completed", microphone_recording:null, system_recording:null, audio_codec:null,total_size_bytes:0,active_version_id:null,version_count:0, ...newFields };
  const rows = [{...item,title:"Short",meeting_id:"a"}, {...item,title:"Long",meeting_id:"b",duration_ms:200}, {...item,title:"Other",meeting_id:"c",starred:false}, {...item,title:"External",meeting_id:"d",project:"Home"}, {...item,title:"Unknown",meeting_id:"e",speakers:[]}];
  render(<MeetingsList meetings={rows} selectedMeetingId={null} onSelect={vi.fn()} onRefresh={vi.fn()} />);
  fireEvent.click(screen.getByText("Filter and sort"));
  fireEvent.change(screen.getByLabelText("Filter by project"), {target:{value:"Orca"}});
  fireEvent.change(screen.getByLabelText("Filter by speaker"), {target:{value:"Sam"}});
  fireEvent.click(screen.getByLabelText("Starred", {selector:"input"}));
  fireEvent.change(screen.getByLabelText("Sort by"), {target:{value:"Duration"}});
  expect(screen.getAllByRole("article")).toHaveLength(2);
  expect(screen.getAllByRole("article")[0]).toHaveTextContent("Long");
  fireEvent.click(screen.getByText("Clear filters and search"));
  expect(screen.getAllByRole("article")).toHaveLength(5);
  localStorage.clear();
});
