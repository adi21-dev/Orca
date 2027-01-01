import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import AudioRetentionSettings from "./AudioRetentionSettings";
import KeyboardShortcuts from "./KeyboardShortcuts";
import OnboardingCard, { ONBOARDING_DISMISSED_KEY } from "./OnboardingCard";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const invokeMock = vi.mocked(invoke);

beforeEach(() => {
  window.localStorage.clear();
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (command: string) => {
    if (command === "get_audio_retention_days") return 0;
    if (command === "preview_audio_retention") return 2;
    return undefined;
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("shows onboarding once and remembers a skip", () => {
  render(<OnboardingCard />);
  fireEvent.click(screen.getByRole("button", { name: "Hide tips" }));
  expect(screen.queryByLabelText("Getting started tips")).toBeNull();
  expect(window.localStorage.getItem(ONBOARDING_DISMISSED_KEY)).toBe("true");
});

it("does not show onboarding when it was already dismissed", () => {
  window.localStorage.setItem(ONBOARDING_DISMISSED_KEY, "true");
  render(<OnboardingCard />);
  expect(screen.queryByLabelText("Getting started tips")).toBeNull();
});

it("toggles the shortcut list with ? but not while typing in a field", () => {
  render(<><input aria-label="Name" /><KeyboardShortcuts /></>);
  fireEvent.keyDown(screen.getByLabelText("Name"), { key: "?" });
  expect(screen.queryByRole("dialog", { name: "Keyboard shortcuts" })).toBeNull();

  fireEvent.keyDown(document.body, { key: "?" });
  expect(screen.getByRole("dialog", { name: "Keyboard shortcuts" })).toBeTruthy();

  fireEvent.keyDown(document.body, { key: "Escape" });
  expect(screen.queryByRole("dialog", { name: "Keyboard shortcuts" })).toBeNull();
});

it("saves audio retention days only after confirmation", async () => {
  vi.spyOn(window, "confirm").mockReturnValue(true);
  render(<AudioRetentionSettings disabled={false} />);
  await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>(/Delete old meeting audio automatically/).disabled).toBe(false));
  fireEvent.click(screen.getByLabelText(/Delete old meeting audio automatically/));
  await waitFor(() => expect(screen.getByText("2 meetings would lose audio now with this setting.")).toBeTruthy());

  fireEvent.click(screen.getByRole("button", { name: "Save audio cleanup" }));

  await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("set_audio_retention_days", { days: 30 }));
  expect(window.confirm).toHaveBeenCalledWith(expect.stringContaining("2 meetings will lose audio now"));
});
