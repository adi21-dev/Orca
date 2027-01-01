import { useEffect } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import SearchView from "./SearchView";
import { AppStoresProvider, useAppContext } from "../state/AppStoresContext";
import type { AppStores } from "../state/stores";
import type { MeetingSummaryDto, SearchHitDto } from "../api/recorder";
import { rebuildSearchIndex, searchMeetingContent } from "../api/recorder";

vi.mock("../api/recorder", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/recorder")>()),
  searchMeetingContent: vi.fn(),
  rebuildSearchIndex: vi.fn(),
}));

const newFields = { word_count: 0, last_modified_ms: 0, transcript_state: "none", job_id: null, job_type: null, job_status: null, job_progress: 0, job_error: null };
const meeting: MeetingSummaryDto = {
  meeting_id: "m1", title: "Project Sync", start_time_ms: 0, duration_ms: 0, status: "completed",
  microphone_recording: null, system_recording: null, audio_codec: null, total_size_bytes: 0, active_version_id: null,
  project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0, ...newFields,
};
const micHit: SearchHitDto = { meeting_id: "m1", kind: "Transcript", snippet: "we need \u0001budget\u0002 approval", start_ms: 65_000, source: "microphone", speaker: "Alice" };
const sysHit: SearchHitDto = { meeting_id: "m1", kind: "Transcript", snippet: "\u0001budget\u0002 again", start_ms: 1_000, source: "system", speaker: "Bob" };

let stores: AppStores;

function Probe({ meetings }: { meetings: MeetingSummaryDto[] }) {
  const app = useAppContext();
  stores = app.stores;
  useEffect(() => { stores.meetings.setState({ meetings }); }, [meetings]);
  return null;
}

function renderSearch() {
  return render(<AppStoresProvider><Probe meetings={[meeting]} /><SearchView /></AppStoresProvider>);
}

beforeEach(() => {
  localStorage.clear();
  vi.mocked(searchMeetingContent).mockReset().mockResolvedValue([micHit, sysHit]);
  vi.mocked(rebuildSearchIndex).mockReset().mockResolvedValue(undefined);
});
afterEach(cleanup);

it("sends the selected scope, shows hit details, and filters by audio source", async () => {
  renderSearch();
  fireEvent.change(screen.getByRole("searchbox", { name: /search meeting content/i }), { target: { value: "budget" } });
  fireEvent.change(screen.getByRole("combobox", { name: "Scope" }), { target: { value: "speaker" } });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));

  await waitFor(() => expect(screen.getByText("2 results")).toBeInTheDocument());
  expect(searchMeetingContent).toHaveBeenCalledWith("speaker:budget");
  expect(screen.getAllByText("Project Sync")).toHaveLength(2);
  expect(screen.getByText("Speaker: Alice")).toBeInTheDocument();
  expect(screen.getByText("Time: 01:05")).toBeInTheDocument();
  expect(screen.getAllByText("budget", { selector: "mark" })).toHaveLength(2);

  fireEvent.change(screen.getByRole("combobox", { name: "Filter by audio source" }), { target: { value: "system" } });
  expect(screen.getByText("1 result")).toBeInTheDocument();
  expect(screen.queryByText("Speaker: Alice")).not.toBeInTheDocument();
});

it("opens the meeting at the clicked hit and remembers the search", async () => {
  renderSearch();
  fireEvent.change(screen.getByRole("searchbox", { name: /search meeting content/i }), { target: { value: "budget" } });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  const openButton = await screen.findByRole("button", { name: /Project Sync.*Speaker: Alice/ });
  fireEvent.click(openButton);

  expect(stores.meetings.getState().selectedMeetingId).toBe("m1");
  expect(stores.meetings.getState().pendingSearchHit).toEqual(micHit);
  expect(stores.ui.getState().activeView).toBe("studio");
  expect(JSON.parse(localStorage.getItem("orca.recentSearches") ?? "[]")).toEqual(["budget"]);
  expect(screen.getByRole("button", { name: "budget" })).toBeInTheDocument();
});

it("rebuilds the search index from the search screen", async () => {
  renderSearch();
  fireEvent.click(screen.getByRole("button", { name: /rebuild search index/i }));
  await waitFor(() => expect(screen.getByText("Search index rebuilt.")).toBeInTheDocument());
  expect(rebuildSearchIndex).toHaveBeenCalledTimes(1);
});
