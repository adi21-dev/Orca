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
  checkStorageLocation: vi.fn(),
  getStorageSettings: vi.fn(),
  saveStorageSettings: vi.fn(),
  getStorageMigrationState: vi.fn(),
  migrateStorage: vi.fn(),
  confirmStorageMoveCleanup: vi.fn(),
  subscribeToStorageMigrationProgress: vi.fn(),
}));

const devices: recorder.AudioDevices = {
  microphones: [{ id: "mic-1", name: "Microphone", is_default: true }],
  systems: [{ id: "sys-1", name: "Speakers", is_default: true }],
};

const transcript: recorder.TranscriptEvent = {
  time_ms: 65_000,
  source: "microphone",
  speaker: "You",
  text: "Hello from the microphone",
};

const storageSettings: recorder.StorageSettingsDto = {
  data_root: "C:\\Users\\test\\Orca",
  recordings_root: null,
  models_root: null,
};

async function readyToRecord() {
  await waitFor(() => expect(screen.getAllByRole("combobox")).toHaveLength(2));
}

async function startRecording() {
  await readyToRecord();
  fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
  await waitFor(() => expect(screen.getByText("RECORDING")).toBeInTheDocument());
}

describe("App", () => {
  beforeEach(() => {
    vi.mocked(recorder.getAudioDevices).mockReset().mockResolvedValue(devices);
    vi.mocked(recorder.startRecording).mockReset().mockResolvedValue("Recording started");
    vi.mocked(recorder.stopRecording).mockReset().mockResolvedValue("Recording stopped");
    vi.mocked(recorder.pauseRecording).mockReset().mockResolvedValue("Recording paused");
    vi.mocked(recorder.resumeRecording).mockReset().mockResolvedValue("Recording resumed");
    vi.mocked(recorder.subscribeToTranscripts).mockReset().mockResolvedValue(vi.fn());
    vi.mocked(recorder.checkStorageLocation).mockReset().mockImplementation(async (path) => ({
      path,
      available_bytes: "1073741824",
      warnings: [],
    }));
    vi.mocked(recorder.getStorageSettings).mockReset().mockResolvedValue(storageSettings);
    vi.mocked(recorder.saveStorageSettings).mockReset().mockResolvedValue(storageSettings);
    vi.mocked(recorder.getStorageMigrationState).mockReset().mockResolvedValue(null);
    vi.mocked(recorder.migrateStorage).mockReset().mockResolvedValue(storageSettings);
    vi.mocked(recorder.confirmStorageMoveCleanup).mockReset().mockResolvedValue(undefined);
    vi.mocked(recorder.subscribeToStorageMigrationProgress).mockReset().mockResolvedValue(vi.fn());
  });

  afterEach(() => cleanup());

  it("loads default devices and enables recording", async () => {
    render(<App />);
    await readyToRecord();
    const selects = screen.getAllByRole("combobox");
    expect(selects[0]).toHaveValue("mic-1");
    expect(selects[1]).toHaveValue("sys-1");
    expect(screen.getByRole("button", { name: /start recording/i })).toBeEnabled();
  });

  it("shows loading and empty-device states", async () => {
    let resolveDevices: (value: recorder.AudioDevices) => void = () => undefined;
    vi.mocked(recorder.getAudioDevices).mockImplementationOnce(() => new Promise((resolve) => { resolveDevices = resolve; }));
    render(<App />);
    expect(screen.getByText("Loading audio devices...")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /start recording/i })).toBeDisabled();
    resolveDevices({ microphones: [], systems: [] });
    await waitFor(() => expect(screen.getByText("No audio devices available.")).toBeInTheDocument());
  });

  it("renders a device error and retries successfully", async () => {
    vi.mocked(recorder.getAudioDevices).mockRejectedValueOnce(new Error("device access failed"));
    render(<App />);
    expect(await screen.findByText("Failed to load devices: Error: device access failed")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry device loading" }));
    await readyToRecord();
    expect(recorder.getAudioDevices).toHaveBeenCalledTimes(2);
  });

  it("starts and stops recording with the selected devices", async () => {
    render(<App />);
    await startRecording();
    expect(recorder.startRecording).toHaveBeenCalledWith("mic-1", "sys-1");
    fireEvent.click(screen.getByRole("button", { name: /stop recording/i }));
    await waitFor(() => expect(screen.getByRole("button", { name: /start recording/i })).toBeEnabled());
    expect(recorder.stopRecording).toHaveBeenCalledOnce();
  });

  it("disables recording controls while start is pending", async () => {
    let resolveStart: (value: string) => void = () => undefined;
    vi.mocked(recorder.startRecording).mockImplementationOnce(() => new Promise((resolve) => { resolveStart = resolve; }));
    render(<App />);
    await readyToRecord();
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
    expect(screen.getByRole("button", { name: /start recording/i })).toBeDisabled();
    resolveStart("started");
    await waitFor(() => expect(screen.getByText("RECORDING")).toBeInTheDocument());
  });

  it("pauses and resumes recording", async () => {
    render(<App />);
    await startRecording();
    fireEvent.click(screen.getByRole("button", { name: /pause/i }));
    await waitFor(() => expect(screen.getByText("PAUSED")).toBeInTheDocument());
    expect(recorder.pauseRecording).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: /resume/i }));
    await waitFor(() => expect(screen.getByText("RECORDING")).toBeInTheDocument());
    expect(recorder.resumeRecording).toHaveBeenCalledOnce();
  });

  it("disables pause while pause is pending", async () => {
    let resolvePause: (value: string) => void = () => undefined;
    vi.mocked(recorder.pauseRecording).mockImplementationOnce(() => new Promise((resolve) => { resolvePause = resolve; }));
    render(<App />);
    await startRecording();
    fireEvent.click(screen.getByRole("button", { name: /pause/i }));
    expect(screen.getByRole("button", { name: /pause/i })).toBeDisabled();
    resolvePause("paused");
    await waitFor(() => expect(screen.getByText("PAUSED")).toBeInTheDocument());
  });

  it("shows an empty transcript before live events arrive", async () => {
    render(<App />);
    await readyToRecord();
    expect(screen.getByText("No transcript yet.")).toBeInTheDocument();
    expect(screen.queryByText(transcript.text)).not.toBeInTheDocument();
  });

  it("renders live transcript events with formatted time and source", async () => {
    let onTranscript: ((event: recorder.TranscriptEvent) => void) | undefined;
    vi.mocked(recorder.subscribeToTranscripts).mockImplementation(async (handler) => {
      onTranscript = handler;
      return (() => undefined);
    });
    render(<App />);
    await readyToRecord();
    act(() => onTranscript?.(transcript));
    expect(await screen.findByText(transcript.text)).toBeInTheDocument();
    expect(screen.getByText("[01:05] You (Microphone)")).toBeInTheDocument();
  });

  it("exports populated transcripts as TXT and JSON", async () => {
    let onTranscript: ((event: recorder.TranscriptEvent) => void) | undefined;
    vi.mocked(recorder.subscribeToTranscripts).mockImplementation(async (handler) => {
      onTranscript = handler;
      return (() => undefined);
    });
    const createObjectURL = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:test");
    const revokeObjectURL = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);
    const BlobConstructor = vi.spyOn(globalThis, "Blob");
    render(<App />);
    await readyToRecord();
    act(() => onTranscript?.(transcript));
    expect(await screen.findByRole("button", { name: "Export TXT" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Export TXT" }));
    fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
    expect(BlobConstructor).toHaveBeenCalledTimes(2);
    expect(createObjectURL).toHaveBeenCalledTimes(2);
    expect(click).toHaveBeenCalledTimes(2);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:test");
    BlobConstructor.mockRestore();
    createObjectURL.mockRestore();
    revokeObjectURL.mockRestore();
    click.mockRestore();
  });

  it("does not show export controls for an empty transcript", async () => {
    render(<App />);
    await readyToRecord();
    expect(screen.queryByRole("button", { name: /export/i })).not.toBeInTheDocument();
  });

  it("renders recording and listener errors", async () => {
    vi.mocked(recorder.startRecording).mockRejectedValueOnce(new Error("start failed"));
    vi.mocked(recorder.subscribeToTranscripts).mockRejectedValueOnce(new Error("listener failed"));
    render(<App />);
    await readyToRecord();
    expect(await screen.findByText("Failed to listen for transcripts: Error: listener failed")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
    expect(await screen.findByText("Error: start failed")).toBeInTheDocument();
  });

  it("cleans up a registered listener on unmount", async () => {
    const unlisten = vi.fn();
    vi.mocked(recorder.subscribeToTranscripts).mockResolvedValueOnce(unlisten);
    const { unmount } = render(<App />);
    await waitFor(() => expect(recorder.subscribeToTranscripts).toHaveBeenCalled());
    unmount();
    expect(unlisten).toHaveBeenCalledOnce();
  });

  it("cleans up a listener that resolves after unmount", async () => {
    const unlisten = vi.fn();
    let resolveListener: (cleanup: () => void) => void = () => undefined;
    vi.mocked(recorder.subscribeToTranscripts).mockImplementationOnce(() => new Promise((resolve) => { resolveListener = resolve; }));
    const { unmount } = render(<App />);
    unmount();
    resolveListener(unlisten);
    await waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
  });
});
