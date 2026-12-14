import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CommandError } from "./bindings/BackendError";
import type { AudioDevice } from "./bindings/AudioDevice";
import type { MeetingSummaryDto } from "./bindings/MeetingSummaryDto";
import type { StorageMigrationMode } from "./bindings/StorageMigrationMode";
import type { StorageMigrationProgressDto } from "./bindings/StorageMigrationProgressDto";
import type { StorageMigrationStateDto } from "./bindings/StorageMigrationStateDto";
import type { StorageLocationValidationDto } from "./bindings/StorageLocationValidationDto";
import type { StorageSettingsDto } from "./bindings/StorageSettingsDto";
import type { TranscriptEvent } from "./bindings/TranscriptEvent";

export type { AudioDevice, TranscriptEvent, MeetingSummaryDto };
export type {
  StorageMigrationMode,
  StorageMigrationProgressDto,
  StorageMigrationStateDto,
  StorageLocationValidationDto,
  StorageSettingsDto,
};
export type BackendError = CommandError;
export interface AudioDevices { microphones: AudioDevice[]; systems: AudioDevice[]; }

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;
const isAudioDevice = (value: unknown): value is AudioDevice => isRecord(value) && typeof value.id === "string" && typeof value.name === "string" && typeof value.is_default === "boolean";
const isTranscriptEvent = (value: unknown): value is TranscriptEvent => isRecord(value) && typeof value.time_ms === "number" && typeof value.source === "string" && typeof value.speaker === "string" && typeof value.text === "string";
const isMeetingSummary = (value: unknown): value is MeetingSummaryDto => isRecord(value) && typeof value.meeting_id === "string" && typeof value.title === "string" && typeof value.start_time_ms === "number" && typeof value.duration_ms === "number" && typeof value.status === "string" && (value.microphone_recording === null || typeof value.microphone_recording === "string") && (value.system_recording === null || typeof value.system_recording === "string");
const isStorageSettings = (value: unknown): value is StorageSettingsDto => isRecord(value) && typeof value.data_root === "string" && (value.recordings_root === null || typeof value.recordings_root === "string") && (value.models_root === null || typeof value.models_root === "string");
const isMigrationMode = (value: unknown): value is StorageMigrationMode => value === "move" || value === "copy" || value === "start_fresh";
const isMigrationProgress = (value: unknown): value is StorageMigrationProgressDto => isRecord(value) && typeof value.completed_files === "number" && typeof value.total_files === "number" && (value.current_file === null || typeof value.current_file === "string") && (value.phase === "copying" || value.phase === "verifying" || value.phase === "switching");
const isMigrationState = (value: unknown): value is StorageMigrationStateDto => isRecord(value) && typeof value.source_root === "string" && typeof value.destination_root === "string" && isMigrationMode(value.mode) && typeof value.verified === "boolean" && typeof value.switched === "boolean";
const isStorageLocationValidation = (value: unknown): value is StorageLocationValidationDto => isRecord(value) && typeof value.path === "string" && typeof value.available_bytes === "string" && Array.isArray(value.warnings) && value.warnings.every((warning) => typeof warning === "string");
const rethrow = (error: unknown): never => {
  const backendError = isRecord(error) && typeof error.message === "string" ? error.message : String(error);
  throw new Error(backendError);
};
const requireDeviceId = (id: string, name: string): string => {
  if (typeof id !== "string" || id.trim() === "") throw new Error(`${name} device is required.`);
  return id;
};

export async function getAudioDevices(): Promise<AudioDevices> {
  try {
    const result: unknown = await invoke("get_audio_devices");
    if (!Array.isArray(result) || result.length !== 2 || !result.every((group) => Array.isArray(group) && group.every(isAudioDevice))) throw new Error("Invalid audio device response.");
    return { microphones: result[0], systems: result[1] };
  } catch (error) { return rethrow(error); }
}

export async function startRecording(micId: string, sysId: string): Promise<string> {
  const validMicId = requireDeviceId(micId, "Microphone");
  const validSysId = requireDeviceId(sysId, "System audio");
  try {
    const result: unknown = await invoke("start_recording", { micId: validMicId, sysId: validSysId });
    if (typeof result !== "string") throw new Error("Invalid start_recording response.");
    return result;
  } catch (error) { return rethrow(error); }
}

async function recordingCommand(command: "stop_recording" | "pause_recording" | "resume_recording"): Promise<string> {
  try {
    const result: unknown = await invoke(command);
    if (typeof result !== "string") throw new Error(`Invalid ${command} response.`);
    return result;
  } catch (error) { return rethrow(error); }
}
export const stopRecording = () => recordingCommand("stop_recording");
export const pauseRecording = () => recordingCommand("pause_recording");
export const resumeRecording = () => recordingCommand("resume_recording");

export function subscribeToTranscripts(handler: (event: TranscriptEvent) => void): Promise<() => void> {
  return listen<TranscriptEvent>("transcript", (event) => {
    if (isTranscriptEvent(event.payload)) handler(event.payload);
  });
}

export async function listMeetings(): Promise<MeetingSummaryDto[]> {
  try {
    const result: unknown = await invoke("list_meetings");
    if (!Array.isArray(result) || !result.every(isMeetingSummary)) throw new Error("Invalid meeting list response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function getStorageSettings(): Promise<StorageSettingsDto> {
  try {
    const result: unknown = await invoke("get_storage_settings");
    if (!isStorageSettings(result)) throw new Error("Invalid storage settings response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function saveStorageSettings(settings: StorageSettingsDto): Promise<StorageSettingsDto> {
  try {
    const result: unknown = await invoke("save_storage_settings", { settings });
    if (!isStorageSettings(result)) throw new Error("Invalid storage settings response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function checkStorageLocation(path: string): Promise<StorageLocationValidationDto> {
  if (!path.trim()) throw new Error("A storage directory is required.");
  try {
    const result: unknown = await invoke("check_storage_location", { path });
    if (!isStorageLocationValidation(result)) throw new Error("Invalid storage location response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function getStorageMigrationState(): Promise<StorageMigrationStateDto | null> {
  try {
    const result: unknown = await invoke("get_storage_migration_state");
    if (result === null) return null;
    if (!isMigrationState(result)) throw new Error("Invalid storage migration state response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function migrateStorage(
  destination: string,
  mode: StorageMigrationMode,
): Promise<StorageSettingsDto> {
  if (!destination.trim()) throw new Error("A destination directory is required.");
  try {
    const result: unknown = await invoke("migrate_storage", { destination, mode });
    if (!isStorageSettings(result)) throw new Error("Invalid storage settings response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function confirmStorageMoveCleanup(): Promise<void> {
  try {
    await invoke("confirm_storage_move_cleanup");
  } catch (error) { return rethrow(error); }
}

export function subscribeToStorageMigrationProgress(
  handler: (progress: StorageMigrationProgressDto) => void,
): Promise<() => void> {
  return listen<unknown>("storage-migration-progress", (event) => {
    if (isMigrationProgress(event.payload)) handler(event.payload);
  });
}
