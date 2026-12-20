import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import MeetingMarkers from "./MeetingMarkers";

vi.mock("./api/recorder", () => ({
  listMeetingMarkers: vi.fn().mockResolvedValue([[7, 65000, "Decision"]]),
}));

it("shows a saved marker and seeks to its audio position", async () => {
  const onSeek = vi.fn();
  render(<MeetingMarkers meetingId="meeting" onSeek={onSeek} />);
  fireEvent.click(await screen.findByRole("button", { name: "1:05" }));
  expect(screen.getByText(/Decision/)).toBeInTheDocument();
  expect(onSeek).toHaveBeenCalledWith(65000);
});
