import { describe, expect, it } from "vitest";
import {
  parseExportDefaults,
  parseDensity,
  parseFontSize,
  readDefaultDevice,
  resolveDeviceSelection,
  writeDefaultDevice,
} from "./preferences";
import type { AudioDevice } from "./api/bindings/AudioDevice";

function device(id: string, isDefault = false): AudioDevice {
  return { id, name: id, is_default: isDefault } as AudioDevice;
}

function memoryStorage(): Pick<Storage, "getItem" | "setItem"> {
  const values = new Map<string, string>();
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => { values.set(key, value); },
  };
}

describe("resolveDeviceSelection", () => {
  const devices = [device("a"), device("b", true), device("c")];

  it("prefers the saved device when it is still connected", () => {
    expect(resolveDeviceSelection(devices, "c")).toBe("c");
  });

  it("falls back to the Windows default when the saved device is missing", () => {
    expect(resolveDeviceSelection(devices, "gone")).toBe("b");
  });

  it("falls back to the first device when there is no default", () => {
    expect(resolveDeviceSelection([device("x"), device("y")], "")).toBe("x");
  });

  it("returns null when no devices exist", () => {
    expect(resolveDeviceSelection([], "a")).toBeNull();
  });
});

describe("device preference storage", () => {
  it("round-trips the saved microphone and defaults to follow-Windows", () => {
    const storage = memoryStorage();
    expect(readDefaultDevice("mic", storage)).toBe("");
    writeDefaultDevice("mic", "usb-mic", storage);
    expect(readDefaultDevice("mic", storage)).toBe("usb-mic");
  });
});

describe("appearance parsing", () => {
  it("rejects unknown density and font size values", () => {
    expect(parseDensity("huge")).toBe("comfortable");
    expect(parseDensity("compact")).toBe("compact");
    expect(parseFontSize(undefined)).toBe("default");
    expect(parseFontSize("large")).toBe("large");
  });
});

describe("parseExportDefaults", () => {
  it("uses defaults for missing or corrupt stored data", () => {
    expect(parseExportDefaults(null).format).toBe("txt");
    expect(parseExportDefaults("{not json").format).toBe("txt");
  });

  it("keeps valid stored values and ignores invalid ones", () => {
    const parsed = parseExportDefaults(JSON.stringify({
      format: "srt",
      options: { timestamps: false, speakers: "yes" },
    }));
    expect(parsed.format).toBe("srt");
    expect(parsed.options.timestamps).toBe(false);
    expect(parsed.options.speakers).toBe(true);
  });

  it("falls back to txt for an unknown format", () => {
    expect(parseExportDefaults(JSON.stringify({ format: "docx" })).format).toBe("txt");
  });
});
