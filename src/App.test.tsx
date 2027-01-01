import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import InstalledModels from "./InstalledModels";
import App from "./App";
import RetranscribeModal from "./RetranscribeModal";
import TranscriptionSettings from "./TranscriptionSettings";
import * as recorder from "./api/recorder";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: vi.fn().mockReturnValue({
    isMaximized: vi.fn().mockResolvedValue(false),
    isFocused: vi.fn().mockResolvedValue(true),
    onResized: vi.fn().mockResolvedValue(() => {}),
    onFocusChanged: vi.fn().mockResolvedValue(() => {}),
    minimize: vi.fn().mockRejectedValue(new Error("window unavailable")),
    toggleMaximize: vi.fn().mockResolvedValue(undefined),
    close: vi.fn().mockResolvedValue(undefined),
  }),
}));

vi.mock("./api/recorder", () => ({
  updateActiveRecording: vi.fn().mockResolvedValue(undefined),
  getAppDiagnostics: vi.fn().mockResolvedValue({
    app_version: "0.0.0", os: "windows", arch: "x86_64",
    data_folder: "~\\Orca", log_folder: "~\\Orca\\logs", log_file_bytes: 0,
  }),
  openAppFolder: vi.fn().mockResolvedValue(undefined),
  getAudioDevices: vi.fn(),
  addRecordingMarker: vi.fn().mockResolvedValue(undefined),
  listMeetingMarkers: vi.fn().mockResolvedValue([]),
  listMeetingFiles: vi.fn().mockResolvedValue([]),
  startRecording: vi.fn(),
  stopRecording: vi.fn(),
  pauseRecording: vi.fn(),
  resumeRecording: vi.fn(),
  subscribeToTranscripts: vi.fn(),
  subscribeToLowDiskStop: vi.fn().mockResolvedValue(() => {}),
  subscribeToRecordingControl: vi.fn().mockResolvedValue(() => {}),
  subscribeToDeviceNotice: vi.fn().mockResolvedValue(() => {}),
  subscribeToDiskWarning: vi.fn().mockResolvedValue(() => {}),
  subscribeToRecordingLevels: vi.fn().mockResolvedValue(() => {}),
  subscribeToSignalWarning: vi.fn().mockResolvedValue(() => {}),
  getRecordingHotkeys: vi.fn().mockResolvedValue([0, 0, 0, 0]),
  setRecordingHotkeys: vi.fn().mockResolvedValue([null, null, null, null]),
  getDiskGuard: vi.fn().mockResolvedValue([500, 100]),
  setDiskGuard: vi.fn().mockResolvedValue(undefined),
  subscribeToSleepStop: vi.fn().mockResolvedValue(() => {}),
  subscribeToRecordingFailure: vi.fn().mockResolvedValue(() => {}),
  subscribeToLiveTranscriptionIncomplete: vi.fn().mockResolvedValue(() => {}),
  listMeetings: vi.fn(),
  editTranscriptSegment: vi.fn().mockResolvedValue(undefined),
  renameTranscriptSpeaker: vi.fn().mockResolvedValue(undefined),
  reassignSegmentSpeaker: vi.fn().mockResolvedValue(undefined),
  mergeTranscriptSpeakers: vi.fn().mockResolvedValue(undefined),
  recordingPlaybackPath: vi.fn().mockResolvedValue("C:/recording.flac"),
  listMeetingTags: vi.fn().mockResolvedValue([]),
  addMeetingTag: vi.fn(),
  removeMeetingTag: vi.fn(),
  searchMeetingContent: vi.fn().mockResolvedValue([]),
  getMeetingNotes: vi.fn().mockResolvedValue(""),
  saveMeetingNotes: vi.fn().mockResolvedValue(undefined),
  listModels: vi.fn(),
  getMeetingJobs: vi.fn().mockResolvedValue([]),
  pauseProcessingJob: vi.fn().mockResolvedValue(true),
  resumeProcessingJob: vi.fn().mockResolvedValue(true),
  getDefaultVadModel: vi.fn().mockResolvedValue(null),
  getDefaultDiarizationModel: vi.fn().mockResolvedValue(null),
  setDefaultDiarizationModel: vi.fn().mockResolvedValue(undefined),
  getAutoDiarize: vi.fn().mockResolvedValue(true),
  setAutoDiarize: vi.fn().mockResolvedValue(undefined),
  startDiarization: vi.fn(),
  listDownloadableModels: vi.fn().mockResolvedValue([]),
  getCloseToTray: vi.fn().mockResolvedValue(true),
  setCloseToTray: vi.fn().mockResolvedValue(undefined),
  subscribeToModelDownloads: vi.fn().mockResolvedValue(() => undefined),
  setDefaultVadModel: vi.fn().mockResolvedValue(undefined),
  getDefaultLiveModel: vi.fn().mockResolvedValue(null),
  setDefaultLiveModel: vi.fn().mockResolvedValue(undefined),
  getDefaultFinalModel: vi.fn().mockResolvedValue(null),
  setDefaultFinalModel: vi.fn().mockResolvedValue(undefined),
  getAutomaticTranscription: vi.fn().mockResolvedValue(true),
  setAutomaticTranscription: vi.fn().mockResolvedValue(undefined),
  getIdlePluggedScheduling: vi.fn().mockResolvedValue(false),
  getLivePreviewEnabled: vi.fn().mockResolvedValue(true),
  setLivePreviewEnabled: vi.fn().mockResolvedValue(undefined),
  getAutomaticModelBlockedCount: vi.fn().mockResolvedValue(0),
  getProcessingQueue: vi.fn().mockResolvedValue([]),
  setIdlePluggedScheduling: vi.fn().mockResolvedValue(undefined),
  getTranscriptionSettings: vi.fn().mockResolvedValue({ preset: "balanced", punctuation: true, language: null, vocabulary: [] }),
  setTranscriptionSettings: vi.fn().mockResolvedValue(undefined),
  importModel: vi.fn(),
  getMeetingTranscript: vi.fn(),
  setActiveTranscriptVersion: vi.fn(),
  startRetranscription: vi.fn(),
  retryRetranscription: vi.fn(),
  cancelRetranscription: vi.fn(),
  subscribeToRecoveredRecordings: vi.fn().mockResolvedValue(() => {}),
  takeRecoveryNotice: vi.fn().mockResolvedValue(false),
  subscribeToRetranscriptionProgress: vi.fn(),
  checkStorageLocation: vi.fn(),
  checkDatabaseIntegrity: vi.fn().mockResolvedValue(true),
  getStorageSettings: vi.fn(),
  saveStorageSettings: vi.fn(),
  getStorageMigrationState: vi.fn(),
  migrateStorage: vi.fn(),
  confirmStorageMoveCleanup: vi.fn(),
  subscribeToStorageMigrationProgress: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: vi.fn().mockReturnValue(false),
  convertFileSrc: vi.fn((path: string) => path),
  invoke: vi.fn().mockResolvedValue([]),
}));

const devices: recorder.AudioDevices = {
  microphones: [{ id: "mic-1", name: "Microphone", is_default: true }],
  systems: [{ id: "sys-1", name: "Speakers", is_default: true }],
};

const transcript: recorder.TranscriptEvent = {
  time_ms: 65_000,
  end_ms: 67_000,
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
  await waitFor(() => expect(screen.getAllByRole("combobox").filter((element) => ["orca-mic-select", "orca-sys-select"].includes(element.id))).toHaveLength(2));
}

async function startRecording() {
  await readyToRecord();
  fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
  await waitFor(() => expect(screen.getByText("RECORDING")).toBeInTheDocument());
}

const summaryDefaults = {
  word_count: 0, last_modified_ms: 0, transcript_state: "ready",
  job_id: null, job_type: null, job_status: null, job_progress: 0, job_error: null,
};

describe("App", () => {
  beforeEach(() => {
    vi.mocked(isTauri).mockReturnValue(false);
    vi.mocked(recorder.getAudioDevices).mockReset().mockResolvedValue(devices);
    vi.mocked(recorder.startRecording).mockReset().mockResolvedValue("Recording started");
    vi.mocked(recorder.stopRecording).mockReset().mockResolvedValue("Recording stopped");
    vi.mocked(recorder.pauseRecording).mockReset().mockResolvedValue("Recording paused");
    vi.mocked(recorder.resumeRecording).mockReset().mockResolvedValue("Recording resumed");
    vi.mocked(recorder.subscribeToTranscripts).mockReset().mockResolvedValue(vi.fn());
    vi.mocked(recorder.subscribeToLiveTranscriptionIncomplete).mockReset().mockResolvedValue(vi.fn());
    vi.mocked(recorder.subscribeToRecordingLevels).mockReset().mockResolvedValue(vi.fn());
    vi.mocked(recorder.addRecordingMarker).mockReset().mockResolvedValue(undefined);
    vi.mocked(recorder.listMeetingMarkers).mockReset().mockResolvedValue([]);
    vi.mocked(recorder.listMeetings).mockReset().mockResolvedValue([]);
    vi.mocked(recorder.listModels).mockReset().mockResolvedValue([
      {
        id: "local:whisper-base.en-Q5_K_M.gguf",
        name: "whisper-base.en-Q5_K_M",
        file_name: "whisper-base.en-Q5_K_M.gguf",
        size_bytes: 58_000_000,
        roles: ["asr"],
        max_speakers: null,
        capabilities_verified: true,
        languages: ["en"],
        supports_streaming: false,
      },
    ]);
    vi.mocked(recorder.getMeetingTranscript).mockReset().mockResolvedValue({
      meeting_id: "m1",
      active_version_id: 1,
      selected_version: null,
      versions: [],
      segments: [],
    });
    vi.mocked(recorder.setActiveTranscriptVersion).mockReset().mockResolvedValue(undefined);
    vi.mocked(recorder.startRetranscription).mockReset().mockResolvedValue(42);
    vi.mocked(recorder.cancelRetranscription).mockReset().mockResolvedValue(true);
    vi.mocked(recorder.subscribeToRetranscriptionProgress).mockReset().mockResolvedValue(vi.fn());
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

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("pauses and resumes a queued transcription job", async () => {
    vi.mocked(recorder.getMeetingJobs).mockResolvedValueOnce([[12, "retranscribe", "queued", 0.25, null, true, 1]])
      .mockResolvedValueOnce([[12, "retranscribe", "paused", 0.25, null, true, null]])
      .mockResolvedValue([[12, "retranscribe", "queued", 0.25, null, true, 1]]);
    render(<RetranscribeModal meetingId="m" isOpen progress={null} onClose={vi.fn()} onStarted={vi.fn()} />);
    fireEvent.click(await screen.findByRole("button", { name: "Pause" }));
    await waitFor(() => expect(recorder.pauseProcessingJob).toHaveBeenCalledWith("m", 12));
    fireEvent.click(await screen.findByRole("button", { name: "Resume" }));
    await waitFor(() => expect(recorder.resumeProcessingJob).toHaveBeenCalledWith("m", 12));
  });

  it("warns about low disk space while recording continues", async () => {
    let onWarning = () => {};
    vi.mocked(recorder.subscribeToDiskWarning).mockImplementationOnce(async (handler) => {
      onWarning = handler;
      return () => {};
    });
    render(<App />);
    await startRecording();
    act(() => onWarning());
    expect(screen.getByText(/disk space is running low/i)).toBeInTheDocument();
    expect(screen.getByText("RECORDING")).toBeInTheDocument();
  });

  it("shows live source levels while recording", async () => {
    let onLevels: (levels: [number, number]) => void = () => {};
    vi.mocked(recorder.subscribeToRecordingLevels).mockImplementationOnce(async (handler) => {
      onLevels = handler;
      return () => {};
    });
    render(<App />);
    await startRecording();
    act(() => onLevels([0.5, 0.25]));
    expect(screen.getByLabelText("Microphone level")).toHaveAttribute("value", "0.5");
    expect(screen.getByLabelText("System audio level")).toHaveAttribute("value", "0.25");
  });

  it("adds a recording marker with an optional note", async () => {
    render(<App />);
    await startRecording();
    fireEvent.click(screen.getByText("Marker note"));
    fireEvent.change(screen.getByLabelText(/marker note/i), { target: { value: "Decision" } });
    fireEvent.click(screen.getByRole("button", { name: /add marker/i }));
    await waitFor(() => expect(recorder.addRecordingMarker).toHaveBeenCalledWith("Decision"));
    expect(screen.getByText("Marker added.")).toBeInTheDocument();
  });

  it("keeps recording active when live transcription is incomplete", async () => {
    let onWarning = () => {};
    vi.mocked(recorder.subscribeToLiveTranscriptionIncomplete).mockImplementationOnce(async (handler) => {
      onWarning = handler;
      return () => {};
    });
    render(<App />);
    await startRecording();
    act(() => onWarning());
    expect(screen.getByText(/live transcription may be incomplete/i)).toBeInTheDocument();
    expect(screen.getByText("RECORDING")).toBeInTheDocument();
    expect(recorder.stopRecording).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /stop recording/i }));
    await waitFor(() => expect(recorder.stopRecording).toHaveBeenCalled());
    expect(screen.getByText(/live transcription may be incomplete/i)).toBeInTheDocument();
  });

  it("shows an informational no-model message while recording continues", async () => {
    let onWarning = () => {};
    vi.mocked(recorder.listModels).mockResolvedValue([]);
    vi.mocked(recorder.subscribeToLiveTranscriptionIncomplete).mockImplementationOnce(async (handler) => {
      onWarning = handler;
      return () => {};
    });
    render(<App />);
    await startRecording();
    act(() => onWarning());
    expect(screen.getAllByText(/no live model installed/i).length).toBeGreaterThan(0);
    expect(screen.queryByText(/may be incomplete/i)).not.toBeInTheDocument();
    expect(screen.getByText("RECORDING")).toBeInTheDocument();
  });

  it("offers dismissible first-run model setup with size and licence until dismissed", async () => {
    vi.mocked(recorder.listModels).mockResolvedValue([]);
    vi.mocked(recorder.listDownloadableModels).mockResolvedValue([
      {
        id: "whisper-base-en-q5",
        name: "Whisper base English",
        role: "asr",
        license: "MIT",
        license_url: "https://example.com/license",
        languages: ["en"],
        family: "whisper",
        description: "Fast English transcription",
        streaming: false,
        max_speakers: null,
        size: 58_000_000,
        url: "https://example.com/model.gguf",
        file_name: "whisper-base-en-q5.gguf",
      },
    ]);
    window.localStorage.removeItem("orca.firstRunModelsDismissed");
    const { unmount } = render(<App />);
    await readyToRecord();
    expect(screen.queryByText(/Licence:/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByText("Set up transcription"));
    expect(await screen.findByText(/Licence:/)).toHaveTextContent("55 MB");
    expect(screen.getByRole("link", { name: "MIT" })).toHaveAttribute("href", "https://example.com/license");
    fireEvent.click(screen.getByRole("button", { name: "Dismiss model setup" }));
    expect(screen.queryByText("Set up a transcription model")).not.toBeInTheDocument();
    unmount();
    render(<App />);
    await waitFor(() => expect(recorder.listModels).toHaveBeenCalled());
    expect(screen.queryByText("Set up a transcription model")).not.toBeInTheDocument();
    window.localStorage.removeItem("orca.firstRunModelsDismissed");
  });

  it("retries a failed model catalog and links to model settings from first-run setup", async () => {
    vi.mocked(recorder.listModels).mockResolvedValue([]);
    vi.mocked(recorder.listDownloadableModels)
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce([]);
    window.localStorage.removeItem("orca.firstRunModelsDismissed");
    render(<App />);
    await readyToRecord();
    fireEvent.click(screen.getByText("Set up transcription"));
    expect(await screen.findByRole("alert")).toHaveTextContent("Unable to load the model catalog.");
    fireEvent.click(screen.getByRole("button", { name: "Retry model catalog" }));
    expect(await screen.findByText("No recommended models are available.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open model settings" }));
    expect(await screen.findByRole("button", { name: "Transcription", current: "page" })).toBeInTheDocument();
    window.localStorage.removeItem("orca.firstRunModelsDismissed");
  });

  it("does not show onboarding tips inside an active recording", async () => {
    window.localStorage.removeItem("orca.onboardingDismissed");
    render(<App />);
    await readyToRecord();
    expect(screen.getByRole("region", { name: "Getting started tips" })).toBeInTheDocument();
    await startRecording();
    expect(screen.queryByRole("region", { name: "Getting started tips" })).not.toBeInTheDocument();
  });

  it("does not replace the current transcript when another meeting finishes", async () => {
    let onProgress: (value: recorder.RetranscriptionProgressDto) => void = () => {};
    vi.mocked(recorder.subscribeToRetranscriptionProgress).mockImplementationOnce(async (handler) => { onProgress = handler; return () => {}; });
    render(<App />);
    await waitFor(() => expect(recorder.subscribeToRetranscriptionProgress).toHaveBeenCalled());
    act(() => onProgress({ job_id: 12, meeting_id: "other", phase: "completed", progress: 1, version_id: 5, warning: null, error: null }));
    expect(recorder.getMeetingTranscript).not.toHaveBeenCalled();
  });

  it("persists the automatic transcription setting", async () => {
    vi.mocked(recorder.getAutomaticTranscription).mockResolvedValueOnce(true);
    render(<TranscriptionSettings />);
    const checkbox = await screen.findByRole("checkbox", { name: /automatically transcribe new recordings/i });
    await waitFor(() => expect(checkbox).toBeChecked());
    fireEvent.click(checkbox);
    await waitFor(() => expect(recorder.setAutomaticTranscription).toHaveBeenCalledWith(false));
    await waitFor(() => expect(checkbox).not.toBeChecked());
  });

  it("persists the idle and power scheduling setting", async () => {
    render(<TranscriptionSettings />);
    const checkbox = await screen.findByRole("checkbox", { name: /plugged in and idle/i });
    await waitFor(() => expect(checkbox).toBeEnabled());
    fireEvent.click(checkbox);
    await waitFor(() => expect(recorder.setIdlePluggedScheduling).toHaveBeenCalledWith(true));
    await waitFor(() => expect(checkbox).toBeChecked());
  });

  it("saves the live model independently of the final pass", async () => {
    render(<InstalledModels />);
    const option = await screen.findByRole("option", { name: /whisper-base.*Batch/ });
    const select = screen.getByLabelText("Live preview model");
    fireEvent.change(select, { target: { value: option.getAttribute("value") } });
    await waitFor(() => expect(select).toHaveValue("local:whisper-base.en-Q5_K_M.gguf"));
    expect(recorder.setDefaultLiveModel).toHaveBeenCalledWith("local:whisper-base.en-Q5_K_M.gguf");
    expect(recorder.setDefaultFinalModel).not.toHaveBeenCalled();
  });

  it("saves punctuation, model-limited language, and vocabulary", async () => {
    vi.mocked(recorder.getTranscriptionSettings).mockResolvedValueOnce({ preset: "balanced", punctuation: true, language: null, vocabulary: ["Orca"] });
    vi.mocked(recorder.getDefaultFinalModel).mockResolvedValueOnce("local:m.gguf");
    vi.mocked(recorder.listModels).mockResolvedValueOnce([
      { id: "local:m.gguf", name: "M", file_name: "m.gguf", size_bytes: 10, roles: ["asr"], max_speakers: null, capabilities_verified: true, languages: ["en", "de"], supports_streaming: false },
    ]);
    render(<TranscriptionSettings />);
    const language = await screen.findByLabelText("Transcription language");
    const options = within(language).getAllByRole("option").map((option) => option.textContent);
    expect(options).toEqual(["Auto-detect", "en", "de"]);
    fireEvent.change(screen.getByLabelText("Resource preset"), { target: { value: "accurate" } });
    fireEvent.change(language, { target: { value: "de" } });
    fireEvent.click(screen.getByRole("checkbox", { name: /automatic punctuation/i }));
    fireEvent.change(screen.getByLabelText("Custom vocabulary"), { target: { value: "Orca\n\n Acme " } });
    fireEvent.click(screen.getByRole("button", { name: "Save transcription settings" }));
    await waitFor(() => expect(recorder.setTranscriptionSettings).toHaveBeenCalledWith({ preset: "accurate", punctuation: false, language: "de", vocabulary: ["Orca", "Acme"] }));
  });

  it("rejects vocabulary terms longer than 64 characters without saving", async () => {
    render(<TranscriptionSettings />);
    const vocabulary = await screen.findByLabelText("Custom vocabulary");
    fireEvent.change(vocabulary, { target: { value: "x".repeat(65) } });
    fireEvent.click(screen.getByRole("button", { name: "Save transcription settings" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("64 characters");
    expect(recorder.setTranscriptionSettings).not.toHaveBeenCalled();
  });

  it("selects the saved final model for manual retranscription", async () => {
    vi.mocked(recorder.getDefaultFinalModel).mockResolvedValueOnce("local:chosen.gguf");
    vi.mocked(recorder.listModels).mockResolvedValueOnce([
      { id: "local:first.gguf", name: "First", file_name: "first.gguf", size_bytes: 10, roles: ["asr"], max_speakers: null, capabilities_verified: true, languages: ["en"], supports_streaming: false },
      { id: "local:chosen.gguf", name: "Chosen", file_name: "chosen.gguf", size_bytes: 10, roles: ["asr"], max_speakers: null, capabilities_verified: true, languages: ["en"], supports_streaming: false },
    ]);
    render(<RetranscribeModal meetingId="m" isOpen progress={null} onClose={() => {}} onStarted={() => {}} />);
    await waitFor(() => expect(screen.getByLabelText("Transcription Model (ASR)")).toHaveValue("local:chosen.gguf"));
  });

  it("shows queued position and cancels a queued job from history", async () => {
    vi.mocked(recorder.getMeetingJobs).mockResolvedValueOnce([[12, "retranscribe", "queued", 0, null, true, 2]])
      .mockResolvedValueOnce([[12, "retranscribe", "cancelled", 0, null, true, null]]);
    vi.mocked(recorder.cancelRetranscription).mockResolvedValueOnce(true);
    render(<RetranscribeModal meetingId="m" isOpen progress={null} onClose={() => {}} onStarted={() => {}} />);
    expect(await screen.findByText(/queue position 2/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(recorder.cancelRetranscription).toHaveBeenCalledWith(12));
    expect(await screen.findByText(/retranscribe - cancelled/)).toBeInTheDocument();
  });

  it("shows an unexpected recording failure and restores controls", async () => {
    let onFailure: () => void = () => {};
    vi.mocked(recorder.subscribeToRecordingFailure).mockImplementationOnce(async (handler) => { onFailure = handler; return () => {}; });
    render(<App />);
    await startRecording();
    act(() => onFailure());
    expect(screen.getByText(/Recording stopped unexpectedly/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /start recording/i })).toBeInTheDocument();
  });

  it("does not show recording if failure arrives before start returns", async () => {
    let onFailure: () => void = () => {};
    let resolveStart: (value: string) => void = () => {};
    vi.mocked(recorder.subscribeToRecordingFailure).mockImplementationOnce(async (handler) => { onFailure = handler; return () => {}; });
    vi.mocked(recorder.startRecording).mockImplementationOnce(() => new Promise((resolve) => { resolveStart = resolve; }));
    render(<App />);
    await readyToRecord();
    fireEvent.click(screen.getByRole("button", { name: /start recording/i }));
    act(() => onFailure());
    await act(async () => resolveStart("Recording started"));
    expect(screen.getByText(/Recording stopped unexpectedly/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /start recording/i })).toBeInTheDocument();
  });

  it("reports a sleep interruption and restores recording controls", async () => {
    let onSleep: () => void = () => {};
    vi.mocked(recorder.subscribeToSleepStop).mockImplementationOnce(async (handler) => { onSleep = handler; return () => {}; });
    render(<App />);
    await startRecording();
    act(() => onSleep());
    expect(screen.getByText(/Recording stopped after sleep or a prolonged interruption/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /start recording/i })).toBeInTheDocument();
  });

  it("shows low disk stop and resets recording controls", async () => {
    let onLowDisk: () => void = () => {};
    vi.mocked(recorder.subscribeToLowDiskStop).mockImplementationOnce(async (handler) => { onLowDisk = handler; return () => {}; });
    render(<App />);
    await startRecording();
    act(() => onLowDisk());
    expect(screen.getByText(/Recording stopped because disk space is low/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /start recording/i })).toBeInTheDocument();
  });

  it("loads default devices and enables recording", async () => {
    render(<App />);
    await readyToRecord();
    const selects = screen.getAllByRole("combobox").filter((element) => ["orca-mic-select", "orca-sys-select"].includes(element.id));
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

  it("preserves the library search while switching workspaces", async () => {
    render(<App />);
    await readyToRecord();
    const library = screen.getByRole("button", { name: /^Library/ });
    fireEvent.click(library);
    const search = screen.getByRole("searchbox", { name: /search meetings/i });
    fireEvent.change(search, { target: { value: "planning" } });
    fireEvent.click(screen.getByRole("button", { name: "Studio" }));
    expect(screen.queryByRole("searchbox")).toBeNull();
    fireEvent.click(library);
    expect(screen.getByRole("searchbox")).toHaveValue("planning");
  });

  it("shows the studio before live events arrive", async () => {
    render(<App />);
    await readyToRecord();
    expect(screen.getByRole("heading", { name: "New recording" })).toBeInTheDocument();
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

  it("exports populated transcripts as TXT, JSON and Markdown", async () => {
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
    fireEvent.click(await screen.findByText("Export"));
    expect(await screen.findByRole("button", { name: "Export TXT" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Export TXT" }));
    fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
    fireEvent.click(screen.getByRole("button", { name: "Export Markdown" }));
    expect(BlobConstructor).toHaveBeenCalledWith([expect.stringContaining("**[01:05] You**")], { type: "text/markdown" });
    expect(BlobConstructor).toHaveBeenCalledTimes(3);
    expect(createObjectURL).toHaveBeenCalledTimes(3);
    expect(click).toHaveBeenCalledTimes(3);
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

  it("keeps capture controls available when navigating away from recording", async () => {
    render(<App />);
    await startRecording();
    fireEvent.click(screen.getByRole("button", { name: /^Library/ }));
    expect(screen.getByRole("button", { name: /stop recording/i })).toBeVisible();
    expect(screen.getByRole("button", { name: /^Pause$/ })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Return to recording" }));
    expect(screen.getByRole("heading", { name: "Recording" })).toBeVisible();
  });

  it("opens saved review without capture setup and returns to the library query", async () => {
    vi.mocked(recorder.listMeetings).mockResolvedValue([{
      ...summaryDefaults, meeting_id: "m1", title: "Design review",
      start_time_ms: 1_700_000_000_000, duration_ms: 60_000, status: "completed",
      microphone_recording: null, system_recording: null, audio_codec: null,
      total_size_bytes: 0, active_version_id: null, project: null, starred: false,
      language: null, has_notes: false, speakers: [], version_count: 0,
    }]);
    render(<App />);
    await readyToRecord();
    fireEvent.click(screen.getByRole("button", { name: /^Library/ }));
    const query = screen.getByRole("searchbox", { name: /search meetings/i });
    fireEvent.change(query, { target: { value: "Design" } });
    fireEvent.click(await screen.findByRole("button", { name: "Design review" }));
    expect(screen.queryByLabelText("Microphone Input")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /start recording/i })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Back to library" }));
    expect(screen.getByRole("searchbox", { name: /search meetings/i })).toHaveValue("Design");
  });

  it("restores each library scroll position and opens a different meeting at the top", async () => {
    vi.mocked(recorder.listMeetings).mockResolvedValue([{
      ...summaryDefaults, meeting_id: "m1", title: "Design review",
      start_time_ms: 1_700_000_000_000, duration_ms: 60_000, status: "completed",
      microphone_recording: null, system_recording: null, audio_codec: null,
      total_size_bytes: 0, active_version_id: null, project: null, starred: false,
      language: null, has_notes: false, speakers: [], version_count: 0,
    }]);
    render(<App />);
    await readyToRecord();
    const main = document.querySelector<HTMLElement>("main#workspace");
    if (!main) throw new Error("workspace missing");
    let scrollTop = 0;
    Object.defineProperty(main, "scrollTop", { configurable: true, get: () => scrollTop, set: (value: number) => { scrollTop = value; } });
    fireEvent.click(screen.getByRole("button", { name: /^Library/ }));
    scrollTop = 240;
    fireEvent.scroll(main);
    fireEvent.click(await screen.findByRole("button", { name: "Design review" }));
    expect(scrollTop).toBe(0);
    scrollTop = 90;
    fireEvent.scroll(main);
    fireEvent.click(screen.getByRole("button", { name: "Back to library" }));
    expect(scrollTop).toBe(240);
  });

  it("opens General settings first and keeps index maintenance out of search", async () => {
    render(<App />);
    await readyToRecord();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByRole("button", { name: "General" })).toHaveAttribute("aria-current", "page");
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    expect(screen.queryByRole("button", { name: /rebuild search index/i })).not.toBeInTheDocument();
    expect(screen.getByText("Filters")).toBeInTheDocument();
  });

  it("reports native window control failures instead of silently ignoring them", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Minimize window" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not minimize window");
    fireEvent.click(screen.getByRole("button", { name: "Close window" }));
    await waitFor(() => expect(getCurrentWindow().close).toHaveBeenCalled());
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

  it("opens a transcript search result at its source timestamp", async () => {
    const meeting: recorder.MeetingSummaryDto = {
      meeting_id: "search-meeting",
      ...summaryDefaults,
      title: "Search meeting",
      start_time_ms: 1_700_000_000_000,
      duration_ms: 180_000,
      status: "completed",
      microphone_recording: "C:\\data\\search-meeting\\mic.flac",
      system_recording: "C:\\data\\search-meeting\\sys.flac",
      audio_codec: "flac",
      total_size_bytes: 1_048_576,
      active_version_id: 1,
      project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 1,
    };
    const version: recorder.TranscriptVersionDto = {
      id: 1,
      meeting_id: meeting.meeting_id,
      created_at_ms: meeting.start_time_ms,
      kind: "retranscribe",
      reason: "manual",
      model_id: "model",
      model_name: "Model",
      diarization_model_id: null,
      requested_speakers: null,
      detected_speakers: null,
      segment_count: 1,
    };
    const hit: recorder.SearchHitDto = {
      meeting_id: meeting.meeting_id,
      kind: "Transcript",
      snippet: "\u0001roadmap\u0002",
      start_ms: 125_000,
      source: "system",
      speaker: "Remote",
    };
    vi.mocked(recorder.listMeetings).mockResolvedValue([meeting]);
    vi.mocked(recorder.searchMeetingContent).mockReset().mockResolvedValue([hit]);
    vi.mocked(recorder.getMeetingTranscript).mockResolvedValueOnce({
      meeting_id: meeting.meeting_id,
      active_version_id: 1,
      selected_version: version,
      versions: [version],
      segments: [{
        id: 15,
        source: "system",
        speaker: "Remote",
        start_ms: 125_000,
        end_ms: 130_000,
        text: "Discuss the roadmap",
        original_text: null, words_json: null, is_edited: false,
      }],
    });
    const setCurrentTime = vi.spyOn(HTMLMediaElement.prototype, "currentTime", "set");

    render(<App />);
    await readyToRecord();
    fireEvent.click(screen.getByRole("button", { name: /^Library/ }));
    fireEvent.change(screen.getByRole("searchbox", { name: /search meetings/i }), { target: { value: "roadmap" } });
    fireEvent.click(await screen.findByRole("button", { name: "Open Transcript match at 2:05" }));
    await waitFor(() => expect(screen.getByText("Discuss the roadmap")).toBeInTheDocument());
    await waitFor(() => expect(screen.getByLabelText("Audio source")).toHaveValue("system"));
    const audio = await screen.findByLabelText("Recording audio");
    fireEvent.loadedMetadata(audio);
    await waitFor(() => expect(setCurrentTime).toHaveBeenCalledWith(125));
    expect(screen.getByRole("button", { name: "Final" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.timeUpdate(audio);
    expect(screen.getByText("Discuss the roadmap").closest("article")).toHaveAttribute("aria-current", "time");
    setCurrentTime.mockRestore();
    const find = screen.getByLabelText("Find in transcript");
    fireEvent.change(find, {target:{value:"s"}});
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Previous match"));
    expect(screen.getByText("3 of 3")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Paragraph view"));
    expect(document.querySelectorAll(".is-flow mark")).toHaveLength(3);
    fireEvent.keyDown(find, {key:"Enter"});
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
    fireEvent.change(find, {target:{value:"["}});
    expect(screen.getByText("0 of 0")).toBeInTheDocument();
  });

  it("identifies speakers with the default diarizer and shows the detected count", async () => {
    const meeting: recorder.MeetingSummaryDto = {      meeting_id: "m-1",
      ...summaryDefaults,
      title: "Standup",
      start_time_ms: 1_700_000_000_000,
      duration_ms: 120_000,
      status: "completed",
      microphone_recording: "C:\\data\\m-1\\mic.flac",
      system_recording: "C:\\data\\m-1\\sys.flac",
      audio_codec: "flac",
      total_size_bytes: 1_048_576,
      active_version_id: 1,
      project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 1,
    };
    const version: recorder.TranscriptVersionDto = {
      id: 1,
      meeting_id: "m-1",
      created_at_ms: meeting.start_time_ms,
      kind: "retranscribe",
      reason: "manual",
      model_id: "asr",
      model_name: "ASR",
      diarization_model_id: null,
      requested_speakers: null,
      detected_speakers: 3,
      segment_count: 1,
    };
    vi.mocked(recorder.listMeetings).mockResolvedValue([meeting]);
    vi.mocked(recorder.getMeetingTranscript).mockResolvedValue({
      meeting_id: "m-1",
      active_version_id: 1,
      selected_version: version,
      versions: [version],
      segments: [{ id: 10, source: "system", speaker: "Remote 1", start_ms: 5_000, end_ms: 10_000, text: "Saved segment text", original_text: null, words_json: null, is_edited: false }],
    });
    vi.mocked(recorder.getDefaultDiarizationModel).mockResolvedValue("sortformer");
    vi.mocked(recorder.startDiarization).mockResolvedValue(7);

    render(<App />);
    await readyToRecord();

    fireEvent.click(await within(screen.getByRole("region", { name: "Recent meetings" })).findByText("Standup"));
    expect(await screen.findByText("Speakers auto-detected: 3")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Identify speakers" }));
    await waitFor(() =>
      expect(recorder.startDiarization).toHaveBeenCalledWith({
        meeting_id: "m-1",
        diarization_model_id: "sortformer",
        num_speakers: null,
      }),
    );
  });

  it("keeps technical transcript tools inside a disclosure and export plus undo outside it", async () => {
    const meeting: recorder.MeetingSummaryDto = {
      meeting_id: "m-disclosure",
      ...summaryDefaults,
      title: "Disclosure",
      start_time_ms: 1_700_000_000_000,
      duration_ms: 4_000,
      status: "completed",
      microphone_recording: null,
      system_recording: "C:\\data\\m-disclosure\\sys.flac",
      audio_codec: "flac",
      total_size_bytes: 1_048_576,
      active_version_id: 1,
      project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 1,
    };

    const version: recorder.TranscriptVersionDto = {
      id: 1,
      meeting_id: "m-disclosure",
      created_at_ms: meeting.start_time_ms,
      kind: "retranscribe",
      reason: "manual",
      model_id: "asr",
      model_name: "ASR",
      diarization_model_id: null,
      requested_speakers: null,
      detected_speakers: 3,
      segment_count: 1,
    };
    vi.mocked(recorder.listMeetings).mockResolvedValue([meeting]);
    vi.mocked(recorder.getMeetingTranscript).mockResolvedValue({
      meeting_id: "m-disclosure",
      active_version_id: 1,
      selected_version: version,
      versions: [version],
      segments: [{ id: 11, source: "system", speaker: "Remote 1", start_ms: 0, end_ms: 4_000, text: "Disclosure segment", original_text: null, words_json: null, is_edited: false }],
    });

    render(<App />);
    await readyToRecord();
    fireEvent.click(await within(screen.getByRole("region", { name: "Recent meetings" })).findByText("Disclosure"));

    const identify = await screen.findByRole("button", { name: "Identify speakers" });
    expect(identify.closest("details")).toHaveClass("orca-transcript-tools");
    expect(screen.queryByRole("button", { name: "Undo edit" })).toBeNull();
    expect(screen.getByRole("button", { name: "Export" }).closest("details")).toBeNull();
  });

  it("asks for a speaker model before identifying speakers when none is selected", async () => {
    const meeting: recorder.MeetingSummaryDto = {
      meeting_id: "m-2",
      ...summaryDefaults,
      title: "Review",
      start_time_ms: 1_700_000_000_000,
      duration_ms: 60_000,
      status: "completed",
      microphone_recording: "C:\\data\\m-2\\mic.flac",
      system_recording: "C:\\data\\m-2\\sys.flac",
      audio_codec: "flac",
      total_size_bytes: 1_048_576,
      active_version_id: 1,
      project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 1,
    };
    const version: recorder.TranscriptVersionDto = {
      id: 1,
      meeting_id: "m-2",
      created_at_ms: meeting.start_time_ms,
      kind: "retranscribe",
      reason: "manual",
      model_id: "asr",
      model_name: "ASR",
      diarization_model_id: null,
      requested_speakers: null,
      detected_speakers: null,
      segment_count: 1,
    };
    vi.mocked(recorder.listMeetings).mockResolvedValue([meeting]);
    vi.mocked(recorder.getMeetingTranscript).mockResolvedValue({
      meeting_id: "m-2",
      active_version_id: 1,
      selected_version: version,
      versions: [version],
      segments: [{ id: 11, source: "system", speaker: "Remote", start_ms: 0, end_ms: 4_000, text: "Hello", original_text: null, words_json: null, is_edited: false }],
    });
    vi.mocked(recorder.getDefaultDiarizationModel).mockResolvedValue(null);
    vi.mocked(recorder.startDiarization).mockClear();

    render(<App />);
    await readyToRecord();

    fireEvent.click(await within(screen.getByRole("region", { name: "Recent meetings" })).findByText("Review"));
    fireEvent.click(await screen.findByRole("button", { name: "Identify speakers" }));
    expect(await screen.findByText(/Choose one in Settings/)).toBeInTheDocument();
    expect(recorder.startDiarization).not.toHaveBeenCalled();
  });

  it("loads a saved meeting and starts re-transcription with chosen model and speakers", async () => {
    vi.mocked(recorder.listMeetings).mockResolvedValue([
      {
        meeting_id: "m-1",
        ...summaryDefaults,
        title: "Standup",
        start_time_ms: 1_700_000_000_000,
        duration_ms: 120_000,
        status: "completed",
        microphone_recording: "C:\\data\\m-1\\mic.flac",
        system_recording: "C:\\data\\m-1\\sys.flac",
        audio_codec: "flac",
        total_size_bytes: 1_048_576,
        active_version_id: 1,
        project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 1,
      },
    ]);
    vi.mocked(recorder.getMeetingTranscript).mockResolvedValue({
      meeting_id: "m-1",
      active_version_id: 1,
      selected_version: {
        id: 1,
        meeting_id: "m-1",
        created_at_ms: 1_700_000_000_000,
        kind: "live",
        reason: "live_capture",
        model_id: "whisper-base.en-Q5_K_M.gguf",
        model_name: "whisper-base.en-Q5_K_M.gguf",
        diarization_model_id: null,
        requested_speakers: null,
        detected_speakers: null,
        segment_count: 1,
      },
      versions: [
        {
          id: 1,
          meeting_id: "m-1",
          created_at_ms: 1_700_000_000_000,
          kind: "live",
          reason: "live_capture",
          model_id: "whisper-base.en-Q5_K_M.gguf",
          model_name: "whisper-base.en-Q5_K_M.gguf",
          diarization_model_id: null,
          requested_speakers: null,
          detected_speakers: null,
          segment_count: 1,
        },
      ],
      segments: [
        {
          id: 10,
          source: "system",
          speaker: "Remote",
          start_ms: 5_000,
          end_ms: 10_000,
          text: "Saved segment text",
          original_text: null, words_json: null, is_edited: false,
        },
      ],
    });

    render(<App />);
    await readyToRecord();

    fireEvent.click(await within(screen.getByRole("region", { name: "Recent meetings" })).findByText("Standup"));
    expect(await screen.findByText("Saved segment text")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Final" }));
    expect(screen.getByText("No final transcript yet.")).toBeInTheDocument();
    expect(screen.queryByText("Saved segment text")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Live Draft" }));
    expect(screen.getByText("Saved segment text")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Rename speaker" }));
    fireEvent.change(screen.getByLabelText("Speaker name"), { target: { value: "Alice" } });
    fireEvent.click(screen.getByRole("button", { name: "Save name" }));
    await waitFor(() => expect(recorder.renameTranscriptSpeaker).toHaveBeenCalledWith("m-1", 1, "system", "Remote", "Alice"));

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Edit transcript segment"), { target: { value: "Corrected text" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(recorder.editTranscriptSegment).toHaveBeenCalledWith("m-1", 1, 10, "Corrected text"));
    const undo = screen.getByRole("button", { name: "Undo edit" });
    await waitFor(() => expect(undo).toBeEnabled());
    fireEvent.click(undo);
    await waitFor(() => expect(recorder.editTranscriptSegment).toHaveBeenLastCalledWith("m-1", 1, 10, "Saved segment text"));
    const redo = screen.getByRole("button", { name: "Redo edit" });
    await waitFor(() => expect(redo).toBeEnabled());
    fireEvent.click(redo);
    await waitFor(() => expect(recorder.editTranscriptSegment).toHaveBeenLastCalledWith("m-1", 1, 10, "Corrected text"));


    screen.getByRole("button", { name: "Re-transcribe" }).focus();
    fireEvent.click(screen.getByRole("button", { name: "Re-transcribe" }));
    expect(await screen.findByRole("dialog", { name: "Re-transcribe recording" })).toBeInTheDocument();
    const openedDialog = screen.getByRole("dialog", { name: "Re-transcribe recording" });
    expect(openedDialog).toHaveFocus();
    fireEvent.keyDown(openedDialog, { key: "Tab" });
    expect(screen.getByText("Processing history")).toHaveFocus();
    fireEvent.keyDown(openedDialog, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Re-transcribe recording" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Re-transcribe" })).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "Re-transcribe" }));

    await waitFor(() =>
      expect(screen.getByLabelText("Transcription Model (ASR)")).toHaveValue(
        "local:whisper-base.en-Q5_K_M.gguf",
      ),
    );

    fireEvent.change(screen.getByLabelText("Number of Speakers (Remote Audio)"), {
      target: { value: "3" },
    });
    const dialog = screen.getByRole("dialog", { name: "Re-transcribe recording" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Re-transcribe" }));

    await waitFor(() =>
      expect(recorder.startRetranscription).toHaveBeenCalledWith({
        meeting_id: "m-1",
        asr_model_id: "local:whisper-base.en-Q5_K_M.gguf",
        diarization_model_id: null,
        num_speakers: 3,
      }),
    );
  });
});
