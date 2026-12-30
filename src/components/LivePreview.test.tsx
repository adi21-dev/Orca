import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { TranscriptPartialEvent } from "../api/bindings/TranscriptPartialEvent";
import LivePreview from "./LivePreview";

let receive: (event: { payload: TranscriptPartialEvent }) => void;
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, callback: typeof receive) => {
    receive = callback;
    return () => {};
  },
}));
afterEach(cleanup);

it("revises each preview independently and removes it when finalized", () => {
  render(<LivePreview />);
  const push = (source: string, tentative: string) => act(() => {
    receive({ payload: { start_ms: 10, source, committed: "", tentative } });
  });
  push("microphone", "four");
  push("system", "meeting");
  push("microphone", "Friday");
  expect(screen.queryByText("four")).toBeNull();
  expect(screen.getByText("Friday")).toBeInTheDocument();
  push("microphone", "");
  expect(screen.queryByText("Friday")).toBeNull();
  expect(screen.getByText("meeting")).toBeInTheDocument();
});
