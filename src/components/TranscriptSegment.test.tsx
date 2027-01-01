import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import TranscriptSegment from "./TranscriptSegment";
import { AppStoresProvider } from "../state/AppStoresContext";
import type { TranscriptEvent } from "../api/recorder";

afterEach(cleanup);

const line: TranscriptEvent = { time_ms: 5_000, end_ms: 7_000, source: "microphone", speaker: "Alice", text: "Let us start the review" };

function renderSegment(canSeek: boolean, onSeek = vi.fn()) {
  render(<AppStoresProvider>
    <TranscriptSegment current={-1} flow={false} continuation={false} active={false} transcript={line} segment={undefined}
      sourceSpeakers={[]} isFirst canSeek={canSeek} onSeek={onSeek} />
  </AppStoresProvider>);
  return onSeek;
}

it("seeks to the segment when its text is clicked", () => {
  const onSeek = renderSegment(true);
  fireEvent.click(screen.getByText("Let us start the review"));
  expect(onSeek).toHaveBeenCalledWith("microphone", 5_000);
});

it("does not seek when seeking is unavailable", () => {
  const onSeek = renderSegment(false);
  fireEvent.click(screen.getByText("Let us start the review"));
  expect(onSeek).not.toHaveBeenCalled();
});
