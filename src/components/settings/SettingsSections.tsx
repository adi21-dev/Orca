import { useEffect, useState } from "react";
import { getAppDiagnostics, openAppFolder, type AudioDevice } from "../../api/recorder";
import type { AppDiagnosticsDto } from "../../api/bindings/AppDiagnosticsDto";
import { useAppContext, useRecordingState } from "../../state/AppStoresContext";
import {
  DENSITY_OPTIONS,
  EXPORT_FORMATS,
  FONT_SIZE_OPTIONS,
  applyAppearance,
  readDefaultDevice,
  readDensity,
  readExportDefaults,
  readFontSize,
  resolveDeviceSelection,
  writeDefaultDevice,
  writeDensity,
  writeExportDefaults,
  writeFontSize,
  type Density,
  type ExportDefaults,
  type FontSize,
} from "../../preferences";
import { defaultExportOptions, type ExportOptions } from "../../transcriptExport";
import {
  applyThemePreference,
  readThemePreference,
  writeThemePreference,
  type ThemePreference,
} from "../../theme";

export function AudioSettings({ disabled }: { disabled: boolean }) {
  const { stores } = useAppContext();
  const micDevices = useRecordingState((s) => s.micDevices);
  const sysDevices = useRecordingState((s) => s.sysDevices);
  const [mic, setMic] = useState(() => readDefaultDevice("mic"));
  const [system, setSystem] = useState(() => readDefaultDevice("system"));

  const choose = (kind: "mic" | "system", deviceId: string) => {
    writeDefaultDevice(kind, deviceId);
    if (kind === "mic") setMic(deviceId);
    else setSystem(deviceId);
    const devices = kind === "mic" ? micDevices : sysDevices;
    const resolved = resolveDeviceSelection(devices, deviceId);
    if (resolved) {
      stores.recording.setState(kind === "mic" ? { selectedMic: resolved } : { selectedSys: resolved });
    }
  };

  return <section aria-label="Audio settings">
    <h2>Audio</h2>
    <p className="muted">Used as the default when recording starts. If the saved device is unplugged, the Windows default is used instead.</p>
    <DeviceSelect label="Microphone" value={mic} devices={micDevices} disabled={disabled} onChange={(id) => choose("mic", id)} />
    <DeviceSelect label="System audio" value={system} devices={sysDevices} disabled={disabled} onChange={(id) => choose("system", id)} />
    {disabled && <p className="muted">Stop recording to change the default devices.</p>}
  </section>;
}

function DeviceSelect({ label, value, devices, disabled, onChange }: {
  label: string;
  value: string;
  devices: AudioDevice[];
  disabled: boolean;
  onChange: (deviceId: string) => void;
}) {
  return <label>
    {label}{" "}
    <select value={value} disabled={disabled} onChange={(event) => onChange(event.target.value)}>
      <option value="">Follow Windows default</option>
      {devices.map((device) => <option key={device.id} value={device.id}>{device.name}</option>)}
    </select>
  </label>;
}

export function AppearanceSettings() {
  const [theme, setTheme] = useState<ThemePreference>(readThemePreference);
  const [density, setDensity] = useState<Density>(readDensity);
  const [fontSize, setFontSize] = useState<FontSize>(readFontSize);

  const changeTheme = (next: ThemePreference) => {
    setTheme(next);
    writeThemePreference(next);
    applyThemePreference(next);
  };
  const changeDensity = (next: Density) => {
    setDensity(next);
    writeDensity(next);
    applyAppearance(next, fontSize);
  };
  const changeFontSize = (next: FontSize) => {
    setFontSize(next);
    writeFontSize(next);
    applyAppearance(density, next);
  };

  return <section aria-label="Appearance settings">
    <h2>Appearance</h2>
    <label>Theme{" "}
      <select value={theme} onChange={(event) => changeTheme(event.target.value as ThemePreference)}>
        <option value="system">System</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>
    <label>Density{" "}
      <select value={density} onChange={(event) => changeDensity(event.target.value as Density)}>
        {DENSITY_OPTIONS.map((option) => <option key={option} value={option}>{option === "compact" ? "Compact" : "Comfortable"}</option>)}
      </select>
    </label>
    <label>Font size{" "}
      <select value={fontSize} onChange={(event) => changeFontSize(event.target.value as FontSize)}>
        {FONT_SIZE_OPTIONS.map((option) => <option key={option} value={option}>{option === "large" ? "Large" : "Default"}</option>)}
      </select>
    </label>
  </section>;
}

const EXPORT_OPTION_LABELS: Record<keyof ExportOptions, string> = {
  original: "Use original wording",
  timestamps: "Include timestamps",
  speakers: "Include speakers",
  sources: "Include audio source",
  metadata: "Include meeting details",
  notes: "Include notes",
  markers: "Include markers",
};

export function ExportDefaultsSettings() {
  const [defaults, setDefaults] = useState<ExportDefaults>(readExportDefaults);

  const update = (next: ExportDefaults) => {
    setDefaults(next);
    writeExportDefaults(next);
  };
  const toggle = (key: keyof ExportOptions) => {
    update({ ...defaults, options: { ...defaults.options, [key]: !defaults.options[key] } });
  };

  return <section aria-label="Export defaults">
    <h2>Export defaults</h2>
    <p className="muted">Preselected in the export options. Changes apply the next time an export panel opens.</p>
    <label>Default format{" "}
      <select value={defaults.format} onChange={(event) => update({ ...defaults, format: event.target.value as ExportDefaults["format"] })}>
        {EXPORT_FORMATS.map((format) => <option key={format} value={format}>{format.toUpperCase()}</option>)}
      </select>
    </label>
    {(Object.keys(defaultExportOptions) as (keyof ExportOptions)[]).map((key) =>
      <label key={key}>
        <input type="checkbox" checked={defaults.options[key]} onChange={() => toggle(key)} /> {EXPORT_OPTION_LABELS[key]}
      </label>)}
  </section>;
}

export function PrivacySettings() {
  return <section aria-label="Privacy">
    <h2>Privacy</h2>
    <ul>
      <li>Recordings, transcripts, notes, and the database stay on this computer, in the data folder shown under About.</li>
      <li>Transcription runs locally. Audio is not uploaded to any service.</li>
      <li>The only network access is downloading speech models you choose to install, over HTTPS from the built-in model catalog.</li>
      <li>Logs stay local. They record operations and errors, not transcript text.</li>
    </ul>
  </section>;
}

export function AboutSettings() {
  const [diagnostics, setDiagnostics] = useState<AppDiagnosticsDto | null>(null);
  const [message, setMessage] = useState("");

  useEffect(() => {
    getAppDiagnostics()
      .then(setDiagnostics)
      .catch((error: unknown) => setMessage("Could not load diagnostics: " + String(error)));
  }, []);

  const copy = async () => {
    if (!diagnostics) return;
    const text = [
      "Orca " + diagnostics.app_version,
      "OS: " + diagnostics.os + " (" + diagnostics.arch + ")",
      "Data folder: " + diagnostics.data_folder,
      "Log folder: " + diagnostics.log_folder,
      "Log size: " + diagnostics.log_file_bytes + " bytes",
    ].join("\n");
    try {
      await navigator.clipboard.writeText(text);
      setMessage("Diagnostics copied.");
    } catch {
      setMessage("Copy failed. Select the text above manually.");
    }
  };

  const open = (folder: "logs" | "data") => {
    openAppFolder(folder).catch((error: unknown) => setMessage("Could not open folder: " + String(error)));
  };

  return <section aria-label="About and diagnostics">
    <h2>About</h2>
    {diagnostics && <dl>
      <dt>Version</dt><dd>{diagnostics.app_version}</dd>
      <dt>System</dt><dd>{diagnostics.os} ({diagnostics.arch})</dd>
      <dt>Data folder</dt><dd><code>{diagnostics.data_folder}</code></dd>
      <dt>Log folder</dt><dd><code>{diagnostics.log_folder}</code></dd>
    </dl>}
    <div className="orca-row">
      <button className="orca-btn orca-btn-sm" type="button" onClick={() => open("data")}>Open data folder</button>
      <button className="orca-btn orca-btn-sm" type="button" onClick={() => open("logs")}>Open log folder</button>
      <button className="orca-btn orca-btn-sm" type="button" disabled={!diagnostics} onClick={() => void copy()}>Copy diagnostics</button>
    </div>
    {message && <p role="status">{message}</p>}
  </section>;
}
