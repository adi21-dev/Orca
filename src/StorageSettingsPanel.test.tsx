import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import StorageSettingsPanel from "./StorageSettingsPanel";
import * as recorder from "./api/recorder";

vi.mock("./api/recorder", () => ({
  checkDatabaseIntegrity: vi.fn().mockResolvedValue(true),
  rebuildMeetingRecords: vi.fn(),
  activateRecovery: vi.fn(),
  archiveDatabaseFiles: vi.fn(),
  repairRecordings: vi.fn(),
  getStorageUsage: vi.fn(),
  checkStorageLocation: vi.fn(),
  confirmStorageMoveCleanup: vi.fn(),
  getStorageMigrationState: vi.fn(),
  getStorageSettings: vi.fn(),
  migrateStorage: vi.fn(),
  saveStorageSettings: vi.fn(),
  subscribeToStorageMigrationProgress: vi.fn(),
}));

const settings: recorder.StorageSettingsDto = {
  data_root: "C:\\Orca",
  recordings_root: null,
  models_root: null,
};

describe("StorageSettingsPanel", () => {
  beforeEach(() => {
    vi.mocked(recorder.checkStorageLocation).mockReset().mockImplementation(async (path) => ({
      path,
      available_bytes: "1073741824",
      warnings: [],
    }));
    vi.mocked(recorder.getStorageSettings).mockReset().mockResolvedValue(settings);
    vi.mocked(recorder.getStorageMigrationState).mockReset().mockResolvedValue(null);
    vi.mocked(recorder.saveStorageSettings).mockReset().mockResolvedValue(settings);
    vi.mocked(recorder.migrateStorage).mockReset().mockResolvedValue(settings);
    vi.mocked(recorder.confirmStorageMoveCleanup).mockReset().mockResolvedValue(undefined);
    vi.mocked(recorder.subscribeToStorageMigrationProgress).mockReset().mockResolvedValue(vi.fn());
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("reports recovered files and retention of originals", async () => {
    vi.mocked(recorder.repairRecordings).mockResolvedValue(2);
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Repair recordings" }));
    expect(await screen.findByText("Recovered 2 WAV files. Original files were kept.")).toBeInTheDocument();
  });

  it("reports a successful database integrity check", async () => {
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Check database" }));
    expect(await screen.findByText("Database integrity check passed.")).toBeInTheDocument();
  });

  it("shows the separate recovery copy and any missing recording warnings", async () => {
    vi.mocked(recorder.rebuildMeetingRecords).mockResolvedValue({ candidate_database: "C:\\backup\\meetings.db", meetings: 2, warnings: ["Missing recording: audio.wav"], can_activate: false });
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Build recovery copy" }));
    expect(await screen.findByText(/Recovery copy contains 2 meetings/)).toBeInTheDocument();
    expect(screen.getByText("Missing recording: audio.wav")).toBeInTheDocument();
  });

  it("reports damaged records without presenting a recovery copy", async () => {
    vi.mocked(recorder.rebuildMeetingRecords).mockResolvedValue({ candidate_database: null, meetings: 0, warnings: ["Could not restore record damaged.json: invalid JSON"], can_activate: false });
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Build recovery copy" }));
    expect(await screen.findByText("No recovery copy was created.")).toBeInTheDocument();
    expect(screen.getByText(/damaged.json/)).toBeInTheDocument();
  });

  it("activates a reviewed recovery copy after confirmation and shows the backup", async () => {
    vi.mocked(recorder.rebuildMeetingRecords).mockResolvedValue({ candidate_database: "C:\\recovery\\meetings.db", meetings: 2, warnings: [], can_activate: true });
    vi.mocked(recorder.activateRecovery).mockResolvedValue({ backup_path: "C:\\backup\\original.db" });
    vi.spyOn(window, "confirm").mockReturnValue(true);
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Build recovery copy" }));
    fireEvent.click(await screen.findByRole("button", { name: "Activate recovery copy" }));
    await waitFor(() => expect(recorder.activateRecovery).toHaveBeenCalledOnce());
    expect(await screen.findByText(/Original database backup/)).toBeInTheDocument();
  });

  it("explains missing operational state before activating a missing-database recovery", async () => {
    vi.mocked(recorder.rebuildMeetingRecords).mockResolvedValue({ candidate_database: "C:\\recovery\\meetings.db", meetings: 1, warnings: ["Queue, checkpoints, and application settings could not be copied from the original database."], can_activate: true });
    vi.mocked(recorder.activateRecovery).mockResolvedValue({ backup_path: null });
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Build recovery copy" }));
    fireEvent.click(await screen.findByRole("button", { name: "Activate recovery copy" }));
    expect(confirm).toHaveBeenCalledWith(expect.stringMatching(/queue, checkpoints, and settings cannot be recovered/));
    expect(await screen.findByText(/original database was missing/)).toBeInTheDocument();
  });

  it("displays measured usage and unavailable folders", async () => {
    vi.mocked(recorder.getStorageUsage).mockResolvedValue([
      { name: "Data", path: "C:\\Orca", used_bytes: "1073741824", available_bytes: "2147483648", error: null },
      { name: "Models", path: "D:\\Models", used_bytes: null, available_bytes: null, error: "offline" },
    ]);
    render(<StorageSettingsPanel disabled={false} />);
    fireEvent.click(await screen.findByRole("button", { name: "Measure storage" }));
    expect(await screen.findByText(/1.00 GiB used, 2.00 GiB free/)).toBeInTheDocument();
    expect(screen.getByText(/Unavailable: offline/)).toBeInTheDocument();
  });

  it("saves optional locations as null when their fields are blank", async () => {
    render(<StorageSettingsPanel disabled={false} />);
    await screen.findByDisplayValue(settings.data_root);
    fireEvent.change(screen.getByLabelText("Recordings folder"), { target: { value: "D:\\Recordings" } });
    fireEvent.click(screen.getByRole("button", { name: "Save locations" }));

    await waitFor(() => {
      expect(recorder.saveStorageSettings).toHaveBeenCalledWith({
        data_root: settings.data_root,
        recordings_root: "D:\\Recordings",
        models_root: null,
      });
    });
  });

  it("offers source deletion only after a verified Move and requires confirmation", async () => {
    const destinationSettings = { ...settings, data_root: "D:\\Orca" };
    vi.mocked(recorder.migrateStorage).mockResolvedValue(destinationSettings);
    vi.mocked(recorder.getStorageMigrationState)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce({
        source_root: settings.data_root,
        destination_root: destinationSettings.data_root,
        mode: "move",
        verified: true,
        switched: true,
      });
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
    render(<StorageSettingsPanel disabled={false} />);
    await screen.findByDisplayValue(settings.data_root);
    fireEvent.change(screen.getByLabelText("Destination folder"), { target: { value: destinationSettings.data_root } });
    fireEvent.click(screen.getByRole("button", { name: "Move data" }));

    await screen.findByRole("button", { name: "Permanently remove verified old folder" });
    expect(recorder.migrateStorage).toHaveBeenCalledWith(destinationSettings.data_root, "move");
    expect(recorder.confirmStorageMoveCleanup).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Permanently remove verified old folder" }));
    await waitFor(() => expect(recorder.confirmStorageMoveCleanup).toHaveBeenCalledOnce());
    expect(confirm).toHaveBeenCalledOnce();
  });

  it("shows a drive warning and requires acknowledgement before migrating", async () => {
    vi.mocked(recorder.checkStorageLocation).mockImplementation(async (path) => ({
      path,
      available_bytes: "1073741824",
      warnings: ["This location is on removable storage."],
    }));
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    render(<StorageSettingsPanel disabled={false} />);
    await screen.findByDisplayValue(settings.data_root);
    fireEvent.change(screen.getByLabelText("Destination folder"), { target: { value: "E:\\Orca" } });
    fireEvent.click(screen.getByRole("button", { name: "Copy data" }));

    expect(await screen.findByText(/removable storage/)).toBeInTheDocument();
    expect(confirm).toHaveBeenCalledOnce();
    expect(recorder.migrateStorage).not.toHaveBeenCalled();
  });
});
