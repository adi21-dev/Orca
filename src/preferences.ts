import type { AudioDevice } from "./api/bindings/AudioDevice";
import type { ExportOptions, ExportFormat } from "./transcriptExport";
import { defaultExportOptions } from "./transcriptExport";

export const DENSITY_OPTIONS = ["comfortable", "compact"] as const;
export type Density = (typeof DENSITY_OPTIONS)[number];

export const FONT_SIZE_OPTIONS = ["default", "large"] as const;
export type FontSize = (typeof FONT_SIZE_OPTIONS)[number];

export const EXPORT_FORMATS: readonly ExportFormat[] = ["txt", "md", "json", "srt", "vtt"];

export interface ExportDefaults {
  format: ExportFormat;
  options: ExportOptions;
}

export const DEFAULT_EXPORT_DEFAULTS: ExportDefaults = { format: "txt", options: defaultExportOptions };

export const PREFERENCE_KEYS = {
  defaultMic: "orca-default-mic",
  defaultSystem: "orca-default-system",
  density: "orca-density",
  fontSize: "orca-font-size",
  exportDefaults: "orca-export-defaults",
} as const;

type PreferenceStorage = Pick<Storage, "getItem" | "setItem">;

function browserStorage(): PreferenceStorage | undefined {
  return typeof localStorage === "undefined" ? undefined : localStorage;
}

function readString(key: string, storage: PreferenceStorage | undefined): string | null {
  try {
    return storage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function writeString(key: string, value: string, storage: PreferenceStorage | undefined): void {
  try {
    storage?.setItem(key, value);
  } catch {
    // Storage can be unavailable; the choice still applies for this session.
  }
}

/** An empty string means "follow the Windows default device". */
export function readDefaultDevice(kind: "mic" | "system", storage = browserStorage()): string {
  const key = kind === "mic" ? PREFERENCE_KEYS.defaultMic : PREFERENCE_KEYS.defaultSystem;
  return readString(key, storage) ?? "";
}

export function writeDefaultDevice(kind: "mic" | "system", deviceId: string, storage = browserStorage()): void {
  const key = kind === "mic" ? PREFERENCE_KEYS.defaultMic : PREFERENCE_KEYS.defaultSystem;
  writeString(key, deviceId, storage);
}

/** Picks the saved device when it is still present, otherwise the Windows default, otherwise the first device. */
export function resolveDeviceSelection(devices: AudioDevice[], preferredId: string): string | null {
  if (devices.length === 0) return null;
  return (
    devices.find((device) => device.id === preferredId)?.id ??
    devices.find((device) => device.is_default)?.id ??
    devices[0].id
  );
}

export function parseDensity(value: unknown): Density {
  return DENSITY_OPTIONS.find((option) => option === value) ?? "comfortable";
}

export function parseFontSize(value: unknown): FontSize {
  return FONT_SIZE_OPTIONS.find((option) => option === value) ?? "default";
}

export function readDensity(storage = browserStorage()): Density {
  return parseDensity(readString(PREFERENCE_KEYS.density, storage));
}

export function writeDensity(density: Density, storage = browserStorage()): void {
  writeString(PREFERENCE_KEYS.density, density, storage);
}

export function readFontSize(storage = browserStorage()): FontSize {
  return parseFontSize(readString(PREFERENCE_KEYS.fontSize, storage));
}

export function writeFontSize(fontSize: FontSize, storage = browserStorage()): void {
  writeString(PREFERENCE_KEYS.fontSize, fontSize, storage);
}

/** Falls back field by field, so a stored value from an older build never breaks the export UI. */
export function parseExportDefaults(raw: string | null): ExportDefaults {
  if (!raw) return DEFAULT_EXPORT_DEFAULTS;
  try {
    const parsed = JSON.parse(raw) as { format?: unknown; options?: Partial<Record<keyof ExportOptions, unknown>> };
    const format = EXPORT_FORMATS.find((option) => option === parsed.format) ?? DEFAULT_EXPORT_DEFAULTS.format;
    const options = { ...defaultExportOptions };
    for (const key of Object.keys(defaultExportOptions) as (keyof ExportOptions)[]) {
      const value = parsed.options?.[key];
      if (typeof value === "boolean") options[key] = value;
    }
    return { format, options };
  } catch {
    return DEFAULT_EXPORT_DEFAULTS;
  }
}

export function readExportDefaults(storage = browserStorage()): ExportDefaults {
  return parseExportDefaults(readString(PREFERENCE_KEYS.exportDefaults, storage));
}

export function writeExportDefaults(defaults: ExportDefaults, storage = browserStorage()): void {
  writeString(PREFERENCE_KEYS.exportDefaults, JSON.stringify(defaults), storage);
}

/** Applies density and font size as data attributes; CSS in appearance.css does the rest. */
export function applyAppearance(
  density: Density,
  fontSize: FontSize,
  root: HTMLElement = document.documentElement,
): void {
  root.dataset.density = density;
  root.dataset.fontSize = fontSize;
}
