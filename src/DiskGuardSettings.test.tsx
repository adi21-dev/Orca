import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import DiskGuardSettings from "./DiskGuardSettings";
import { setDiskGuard } from "./api/recorder";

vi.mock("./api/recorder", () => ({
  getDiskGuard: vi.fn().mockResolvedValue([500, 100]),
  setDiskGuard: vi.fn().mockResolvedValue(undefined),
}));

it("validates and saves disk warning and stop thresholds", async () => {
  render(<DiskGuardSettings disabled={false} />);
  const warning = await screen.findByLabelText("Warn below (MiB)");
  await waitFor(() => expect(warning).toBeEnabled());
  const stop = screen.getByLabelText("Stop below (MiB)");
  fireEvent.change(warning, { target: { value: "200" } });
  fireEvent.change(stop, { target: { value: "200" } });
  expect(screen.getByRole("button", { name: "Save thresholds" })).toBeDisabled();
  fireEvent.change(stop, { target: { value: "150" } });
  fireEvent.click(screen.getByRole("button", { name: "Save thresholds" }));
  await waitFor(() => expect(setDiskGuard).toHaveBeenCalledWith(200, 150));
  expect(await screen.findByText("Disk thresholds saved.")).toBeInTheDocument();
});
