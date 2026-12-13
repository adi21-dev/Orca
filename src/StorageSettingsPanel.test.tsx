import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import StorageSettingsPanel from "./StorageSettingsPanel";
import * as recorder from "./api/recorder";

vi.mock("./api/recorder", () => ({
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
