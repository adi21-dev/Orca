import { describe, expect, it } from "vitest";
import { THEME_STORAGE_KEY, applyThemePreference, parseThemePreference, readThemePreference } from "./theme";

function memoryStorage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
  } as unknown as Storage;
}

describe("theme preference", () => {
  it("falls back to system for missing or unknown stored values", () => {
    expect(readThemePreference(memoryStorage())).toBe("system");
    expect(readThemePreference(memoryStorage({ [THEME_STORAGE_KEY]: "neon" }))).toBe("system");
    expect(parseThemePreference("dark")).toBe("dark");
  });

  it("applies explicit overrides and removes the attribute for system", () => {
    const root = { dataset: {} as DOMStringMap } as unknown as HTMLElement;
    applyThemePreference("light", root);
    expect(root.dataset.theme).toBe("light");
    applyThemePreference("system", root);
    expect(root.dataset.theme).toBeUndefined();
  });
});
