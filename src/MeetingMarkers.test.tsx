import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as recorder from "./api/recorder";
import MeetingMarkers from "./MeetingMarkers";

vi.mock("./api/recorder", () => ({
  listMeetingMarkers: vi.fn(),
  addMeetingMarker: vi.fn(),
  renameMeetingMarker: vi.fn(),
  deleteMeetingMarker: vi.fn(),
}));

afterEach(() => cleanup());

beforeEach(() => {
  vi.mocked(recorder.listMeetingMarkers).mockReset().mockResolvedValue([[7, 65000, "Decision"]]);
  vi.mocked(recorder.addMeetingMarker).mockReset().mockResolvedValue(undefined);
  vi.mocked(recorder.renameMeetingMarker).mockReset().mockResolvedValue(undefined);
  vi.mocked(recorder.deleteMeetingMarker).mockReset().mockResolvedValue(undefined);
});

it("shows a saved marker and seeks to its audio position", async () => {
  const onSeek = vi.fn();
  render(<MeetingMarkers meetingId="meeting" onSeek={onSeek} />);
  fireEvent.click(await screen.findByRole("button", { name: "1:05" }));
  expect(screen.getByText(/Decision/)).toBeInTheDocument();
  expect(onSeek).toHaveBeenCalledWith(65000);
});

it("adds a marker at the entered seconds and reloads the list", async () => {
  render(<MeetingMarkers meetingId="meeting" onSeek={vi.fn()} />);
  await screen.findByRole("button", { name: "1:05" });
  const form = screen.getByRole("form", { name: "Add marker" });
  fireEvent.change(form.querySelector('input[type="number"]')!, { target: { value: "30" } });
  fireEvent.change(screen.getByLabelText("Note"), { target: { value: "Action" } });
  fireEvent.click(screen.getByRole("button", { name: "Add marker" }));
  await waitFor(() => expect(recorder.addMeetingMarker).toHaveBeenCalledWith("meeting", 30000, "Action"));
  await waitFor(() => expect(recorder.listMeetingMarkers).toHaveBeenCalledTimes(2));
});

it("renames a marker note from the inline editor", async () => {
  render(<MeetingMarkers meetingId="meeting" onSeek={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Rename marker at 1:05" }));
  fireEvent.change(screen.getByLabelText("Marker note"), { target: { value: "Renamed" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(recorder.renameMeetingMarker).toHaveBeenCalledWith("meeting", 7, "Renamed"));
});

it("deletes a marker", async () => {
  render(<MeetingMarkers meetingId="meeting" onSeek={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Delete marker at 1:05" }));
  await waitFor(() => expect(recorder.deleteMeetingMarker).toHaveBeenCalledWith("meeting", 7));
});

it("rejects a negative marker time without calling the backend", async () => {
  render(<MeetingMarkers meetingId="meeting" onSeek={vi.fn()} />);
  await screen.findByRole("button", { name: "1:05" });
  const form = screen.getByRole("form", { name: "Add marker" });
  fireEvent.change(form.querySelector('input[type="number"]')!, { target: { value: "-1" } });
  fireEvent.submit(form);
  expect(await screen.findByRole("alert")).toHaveTextContent("Enter a marker time of 0 seconds or more.");
  expect(recorder.addMeetingMarker).not.toHaveBeenCalled();
});
