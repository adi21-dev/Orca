export const THEME_STORAGE_KEY = "orca-theme";

export const THEME_OPTIONS = ["system", "light", "dark"] as const;
export type ThemePreference = (typeof THEME_OPTIONS)[number];

export function parseThemePreference(value: unknown): ThemePreference {
  return THEME_OPTIONS.find((option) => option === value) ?? "system";
}

export function readThemePreference(storage: Storage | undefined = safeLocalStorage()): ThemePreference {
  try {
    return parseThemePreference(storage?.getItem(THEME_STORAGE_KEY));
  } catch {
    return "system";
  }
}

export function writeThemePreference(theme: ThemePreference, storage: Storage | undefined = safeLocalStorage()): void {
  try {
    storage?.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Storage can be unavailable; the theme still applies for this session.
  }
}

export function applyThemePreference(theme: ThemePreference, root: HTMLElement = document.documentElement): void {
  if (theme === "system") {
    delete root.dataset.theme;
  } else {
    root.dataset.theme = theme;
  }
}

function safeLocalStorage(): Storage | undefined {
  return typeof localStorage === "undefined" ? undefined : localStorage;
}
