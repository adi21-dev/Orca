import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";

const { invoke, listen } = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

describe("App", () => {
  afterEach(() => cleanup());

  beforeEach(() => {
    invoke.mockReset();
    listen.mockReset();
    listen.mockResolvedValue(vi.fn());
    invoke.mockResolvedValue([
      [{ id: "mic-1", name: "Microphone", is_default: true }],
      [{ id: "sys-1", name: "Speakers", is_default: true }],
    ]);
  });

  it("loads default devices and starts recording with their IDs", async () => {
    render(<App />);

    await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("start_recording", {
        micId: "mic-1",
        sysId: "sys-1",
      })
    );
    expect(screen.getByText("RECORDING")).toBeInTheDocument();
  });

  it("shows a user-facing error when device loading fails", async () => {
    invoke.mockRejectedValueOnce(new Error("device access failed"));

    render(<App />);

    expect(await screen.findByText("Failed to load devices: Error: device access failed")).toBeInTheDocument();
  });

  it("appends transcript events and exports JSON after recording stops", async () => {
    let transcriptHandler: ((event: { payload: unknown }) => void) | undefined;
    listen.mockImplementation((_eventName, handler) => {
      transcriptHandler = handler;
      return Promise.resolve(vi.fn());
    });
    invoke
      .mockResolvedValueOnce([
        [{ id: "mic-1", name: "Microphone", is_default: true }],
        [{ id: "sys-1", name: "Speakers", is_default: true }],
      ])
      .mockResolvedValueOnce("Recording started")
      .mockResolvedValueOnce("Recording stopped");

    const createObjectURL = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:test");
    const revokeObjectURL = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);

    render(<App />);
    await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
    await waitFor(() => expect(screen.getByText("RECORDING")).toBeInTheDocument());

    act(() => {
      transcriptHandler?.({
        payload: { time_ms: 1000, source: "microphone", speaker: "You", text: "Hello" },
      });
    });
    fireEvent.click(screen.getByRole("button", { name: /stop recording/i }));
    await waitFor(() => expect(screen.getByText("Export JSON")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));

    expect(createObjectURL).toHaveBeenCalledOnce();
    expect(click).toHaveBeenCalledOnce();
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:test");

    createObjectURL.mockRestore();
    revokeObjectURL.mockRestore();
    click.mockRestore();
  });
});
