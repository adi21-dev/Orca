import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import ProcessingQueue from "./ProcessingQueue";
import * as recorder from "./api/recorder";

vi.mock("./api/recorder", () => ({
  getProcessingQueue: vi.fn(), getAutomaticModelBlockedCount: vi.fn().mockResolvedValue(0), pauseProcessingJob: vi.fn(), resumeProcessingJob: vi.fn(),
  cancelRetranscription: vi.fn(), retryRetranscription: vi.fn(),
}));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it("shows jobs from multiple meetings and pauses the selected job", async () => {
  vi.mocked(recorder.getProcessingQueue).mockResolvedValue([
    { id: 1, meeting_id: "a", meeting_title: "Planning", status: "running", phase: "transcribing", progress: 0.5, error: null, position: null, job_type: "retranscribe" },
    { id: 2, meeting_id: "b", meeting_title: "Review", status: "queued", phase: "queued", progress: 0, error: null, position: 1, job_type: "diarize" },
  ]);
  vi.mocked(recorder.pauseProcessingJob).mockResolvedValue(true);
  render(<ProcessingQueue />);
  expect(await screen.findByText("Planning")).toBeInTheDocument();
  expect(screen.getByText("Review")).toBeInTheDocument();
  fireEvent.click(screen.getAllByRole("button", { name: "Pause" })[1]);
  await waitFor(() => expect(recorder.pauseProcessingJob).toHaveBeenCalledWith("b", 2));
});

it("explains when automatic transcription is waiting for a model", async () => {
  vi.mocked(recorder.getProcessingQueue).mockResolvedValue([]);
  vi.mocked(recorder.getAutomaticModelBlockedCount).mockResolvedValueOnce(2);
  render(<ProcessingQueue />);
  expect(await screen.findByText(/2 meetings are waiting for an automatic transcription model/)).toBeInTheDocument();
});
