import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import SearchIndexSettings from "./SearchIndexSettings";
import { rebuildSearchIndex } from "../../api/recorder";

vi.mock("../../api/recorder", () => ({
  rebuildSearchIndex: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(rebuildSearchIndex).mockReset();
});
afterEach(cleanup);

it("reports a failed rebuild and retries it from the same control", async () => {
  vi.mocked(rebuildSearchIndex)
    .mockRejectedValueOnce(new Error("disk full"))
    .mockResolvedValueOnce(undefined);
  render(<SearchIndexSettings disabled={false} />);

  fireEvent.click(screen.getByRole("button", { name: "Rebuild search index" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Search index rebuild failed: Error: disk full");

  fireEvent.click(screen.getByRole("button", { name: "Retry rebuild" }));
  await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Search index rebuilt."));
  expect(rebuildSearchIndex).toHaveBeenCalledTimes(2);
});
