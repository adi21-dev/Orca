import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import * as recorder from "./api/recorder";

vi.mock("./api/recorder", () => ({
  getAudioDevices: vi.fn(),
  startRecording: vi.fn(),
  stopRecording: vi.fn(),
  pauseRecording: vi.fn(),
  resumeRecording: vi.fn(),
  subscribeToTranscripts: vi.fn(),
}));

describe("App", () => {
  afterEach(() => cleanup());

  beforeEach(() => {
    vi.mocked(recorder.getAudioDevices).mockReset().mockResolvedValue({
      microphones: [{ id: "mic-1", name: "Microphone", is_default: true }],
      systems: [{ id: "sys-1", name: "Speakers", is_default: true }],
    });
    vi.mocked(recorder.startRecording).mockReset().mockResolvedValue("Recording started");
    vi.mocked(recorder.stopRecording).mockReset().mockResolvedValue("Recording stopped");
    vi.mocked(recorder.pauseRecording).mockReset().mockResolvedValue("Recording paused");
    vi.mocked(recorder.resumeRecording).mockReset().mockResolvedValue("Recording resumed");
    vi.mocked(recorder.subscribeToTranscripts).mockReset().mockResolvedValue(vi.fn());
  });

  it("shows an explicit loading state while devices are loading", async () => {
    let resolveDevices: (devices: recorder.AudioDevices) => void = () => undefined;
    vi.mocked(recorder.getAudioDevices).mockImplementationOnce(() => new Promise((resolve) => {
      resolveDevices = resolve;
    }));

    render(<App />);
    expect(screen.getByText("Loading audio devices...")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /start recording/i })).toBeDisabled();

    resolveDevices({ microphones: [], systems: [] });
    await waitFor(() => expect(screen.getByText("No audio devices available.")).toBeInTheDocument());
  });

  it("retries device loading after an error", async () => {
    vi.mocked(recorder.getAudioDevices)
      .mockRejectedValueOnce(new Error("device access failed"))
      .mockResolvedValueOnce({
        microphones: [{ id: "mic-1", name: "Microphone", is_default: true }],
        systems: [{ id: "sys-1", name: "Speakers", is_default: true }],
      });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry device loading" }));
    await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
    expect(recorder.getAudioDevices).toHaveBeenCalledTimes(2);
  });

  it("shows an empty transcript state", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
    expect(screen.getByText("No transcript yet.")).toBeInTheDocument();
  });

  it("loads default devices and starts recording with their IDs", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
    await waitFor(() => expect(recorder.startRecording).toHaveBeenCalledWith("mic-1", "sys-1"));
    expect(screen.getByText("RECORDING")).toBeInTheDocument();
  });

  it("shows a user-facing error when device loading fails", async () => {
    vi.mocked(recorder.getAudioDevices).mockRejectedValueOnce(new Error("device access failed"));
    render(<App />);
    expect(await screen.findByText("Failed to load devices: Error: device access failed")).toBeInTheDocument();
  });

  it("shows a user-facing error when transcript listener registration fails", async () => {
    vi.mocked(recorder.subscribeToTranscripts).mockRejectedValueOnce(new Error("listener failed"));
    render(<App />);
    expect(await screen.findByText("Failed to listen for transcripts: Error: listener failed")).toBeInTheDocument();
  });

  it("cleans up the transcript listener on unmount", async () => {
    const unlisten = vi.fn();
    vi.mocked(recorder.subscribeToTranscripts).mockResolvedValueOnce(unlisten);
    const { unmount } = render(<App />);
    await waitFor(() => expect(recorder.subscribeToTranscripts).toHaveBeenCalled());
    unmount();
    expect(unlisten).toHaveBeenCalledOnce();
  });

  it("cleans up a listener that registers after unmount", async () => {
    const unlisten = vi.fn();
    let resolveListener: (cleanup: () => void) => void = () => undefined;
    vi.mocked(recorder.subscribeToTranscripts).mockImplementationOnce(() => new Promise((resolve) => {
      resolveListener = resolve;
    }));
    const { unmount } = render(<App />);
    unmount();
    resolveListener(unlisten);
    await waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
  });

  it("appends transcript events and exports JSON after recording stops", async () => {
    let transcriptHandler: ((event: recorder.TranscriptEvent) => void) | undefined;
    vi.mocked(recorder.subscribeToTranscripts).mockImplementation(async (handler) => {
      transcriptHandler = handler;
      return (() => undefined);
    });
    const createObjectURL = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:test");
    const revokeObjectURL = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);

    render(<App />);
    await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
    await waitFor(() => expect(screen.getByText("RECORDING")).toBeInTheDocument());
    act(() => transcriptHandler?.({ time_ms: 1000, source: "microphone", speaker: "You", text: "Hello" }));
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
