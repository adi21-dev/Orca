import { expect, it } from "vitest";
import { estimateTime, observeProgress } from "./jobEta";

it("requires sustained progress and forgets stalls and restarted attempts", () => {
  const initial = observeProgress(undefined, 0.1, 0);
  const first = observeProgress(initial, 0.15, 10_000);
  expect(estimateTime(first)).toBe("");
  const second = observeProgress(first, 0.2, 20_000);
  expect(estimateTime(second)).toBe(" \u00b7 about 3 min left");
  expect(estimateTime(observeProgress(second, 0.1, 25_000))).toBe("");
  expect(estimateTime(observeProgress(second, 0.2, 120_000))).toBe("");
  expect(estimateTime(observeProgress(second, 1, 30_000))).toBe("");
});
