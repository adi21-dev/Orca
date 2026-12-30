import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import LiveCopy from "./LiveCopy";

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, callback: (event: { payload: number }) => void) => {
    callback({ payload: 121000 });
    return () => {};
  },
}));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function setup() {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  render(<section className="orca-card">
    <LiveCopy lines={[
      { time_ms: 60_000, end_ms: 62_000, speaker: "You", text: "hello" },
      { time_ms: 500, end_ms: 700, speaker: "Remote", text: "old" },
    ]} />
    <div className="orca-transcript-body">
      <p className="orca-segment-text">old</p><span>Remote</span>
      <p className="orca-segment-text">hello</p>
    </div>
  </section>);
  return writeText;
}

it("orders both sources, counts silence and includes overlapping speech", async () => {
  const write = setup();
  fireEvent.click(screen.getByText("Copy all"));
  expect(write).toHaveBeenCalledWith("Remote: old\nYou: hello");
  fireEvent.change(screen.getByRole("spinbutton"), { target: { value: "1" } });
  fireEvent.click(screen.getByText("Copy last 1 min"));
  expect(write).toHaveBeenLastCalledWith("You: hello");
  await screen.findByText("Copied to clipboard.");
});

it("copies only the selected speech across rows, excluding controls and labels", async () => {
  const write = setup();
  const range = document.createRange();
  range.setStart(screen.getByText("old").firstChild!, 1);
  range.setEnd(screen.getByText("hello").firstChild!, 3);
  window.getSelection()!.addRange(range);
  fireEvent.click(screen.getByText("Copy selection"));
  expect(write).toHaveBeenCalledWith("ld\nhel");
  await screen.findByText("Copied to clipboard.");
});

it("leaves the clipboard alone on empty selection and reports denied access", async () => {
  const write = setup();
  window.getSelection()?.removeAllRanges();
  fireEvent.click(screen.getByText("Copy selection"));
  expect(write).not.toHaveBeenCalled();
  write.mockRejectedValueOnce(new Error("denied"));
  fireEvent.click(screen.getByText("Copy all"));
  await screen.findByText(/Clipboard unavailable/);
});
