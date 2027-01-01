import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CommandError } from "./bindings/BackendError";
import type { AppDiagnosticsDto } from "./bindings/AppDiagnosticsDto";
import type { AudioDevice } from "./bindings/AudioDevice";
import type { DiarizeRequestDto } from "./bindings/DiarizeRequestDto";
import type { MeetingSummaryDto } from "./bindings/MeetingSummaryDto";
import type { ModelInfoDto } from "./bindings/ModelInfoDto";
import type { RetranscribeRequestDto } from "./bindings/RetranscribeRequestDto";
import type { RetranscriptionProgressDto } from "./bindings/RetranscriptionProgressDto";
import type { SearchHitDto } from "./bindings/SearchHitDto";
import type { StorageMigrationMode } from "./bindings/StorageMigrationMode";
import type { StorageMigrationProgressDto } from "./bindings/StorageMigrationProgressDto";
import type { StorageMigrationStateDto } from "./bindings/StorageMigrationStateDto";
import type { TranscriptionSettingsDto } from "./bindings/TranscriptionSettingsDto";
import type { StorageLocationValidationDto } from "./bindings/StorageLocationValidationDto";
import type { StorageSettingsDto } from "./bindings/StorageSettingsDto";
import type { TranscriptDetailDto } from "./bindings/TranscriptDetailDto";
import type { TranscriptEvent } from "./bindings/TranscriptEvent";
import type { TranscriptSegmentDto } from "./bindings/TranscriptSegmentDto";
import type { TranscriptVersionDto } from "./bindings/TranscriptVersionDto";

export type {
  AudioDevice,
  TranscriptEvent,
  DiarizeRequestDto,
  MeetingSummaryDto,
  ModelInfoDto,
  RetranscribeRequestDto,
  RetranscriptionProgressDto,
  SearchHitDto,
  TranscriptDetailDto,
  TranscriptSegmentDto,
  TranscriptVersionDto,
};
export type {
  StorageMigrationMode,
  StorageMigrationProgressDto,
  StorageMigrationStateDto,
  StorageLocationValidationDto,
  StorageSettingsDto,
};
export type BackendError = CommandError;
export interface AudioDevices { microphones: AudioDevice[]; systems: AudioDevice[]; }
export type MeetingMarker = [number, number, string];

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;
const isAudioDevice = (value: unknown): value is AudioDevice => isRecord(value) && typeof value.id === "string" && typeof value.name === "string" && typeof value.is_default === "boolean";
const isSearchHit = (value: unknown): value is SearchHitDto =>
  isRecord(value) &&
  typeof value.meeting_id === "string" &&
  typeof value.kind === "string" &&
  typeof value.snippet === "string" &&
  (typeof value.start_ms === "number" || value.start_ms === null) &&
  (typeof value.source === "string" || value.source === null) &&
  (typeof value.speaker === "string" || value.speaker === null);
const isTranscriptEvent = (value: unknown): value is TranscriptEvent => isRecord(value) && typeof value.time_ms === "number" && typeof value.source === "string" && typeof value.speaker === "string" && typeof value.text === "string";
const isMeetingSummary = (value: unknown): value is MeetingSummaryDto =>
  isRecord(value) &&
  typeof value.meeting_id === "string" &&
  typeof value.title === "string" &&
  typeof value.start_time_ms === "number" &&
  typeof value.duration_ms === "number" &&
  typeof value.status === "string" &&
  (value.microphone_recording === null || typeof value.microphone_recording === "string") &&
  (value.system_recording === null || typeof value.system_recording === "string") &&
  (value.audio_codec === null || typeof value.audio_codec === "string") &&
  typeof value.total_size_bytes === "number" &&
  (value.active_version_id === null || typeof value.active_version_id === "number") &&
  typeof value.version_count === "number" &&
  typeof value.starred === "boolean" && typeof value.has_notes === "boolean" &&
  (value.project === null || typeof value.project === "string") &&
  (value.language === null || typeof value.language === "string") &&
  Array.isArray(value.speakers) && value.speakers.every((speaker) => typeof speaker === "string");
const isModelInfo = (value: unknown): value is ModelInfoDto =>
  isRecord(value) &&
  typeof value.id === "string" &&
  typeof value.name === "string" &&
  typeof value.file_name === "string" &&
  typeof value.size_bytes === "number" &&
  Array.isArray(value.roles) &&
  value.roles.every((r) => typeof r === "string") &&
  (value.max_speakers === null || typeof value.max_speakers === "number") &&
  typeof value.capabilities_verified === "boolean" &&
  Array.isArray(value.languages) &&
  value.languages.every((language) => typeof language === "string") &&
  typeof value.supports_streaming === "boolean";
const isTranscriptVersion = (value: unknown): value is TranscriptVersionDto =>
  isRecord(value) &&
  typeof value.id === "number" &&
  typeof value.meeting_id === "string" &&
  typeof value.created_at_ms === "number" &&
  typeof value.kind === "string" &&
  typeof value.reason === "string" &&
  (value.model_id === null || typeof value.model_id === "string") &&
  (value.model_name === null || typeof value.model_name === "string") &&
  (value.diarization_model_id === null || typeof value.diarization_model_id === "string") &&
  (value.requested_speakers === null || typeof value.requested_speakers === "number") &&
  (value.detected_speakers === null || typeof value.detected_speakers === "number") &&
  typeof value.segment_count === "number";
const isTranscriptSegment = (value: unknown): value is TranscriptSegmentDto =>
  isRecord(value) &&
  typeof value.id === "number" &&
  typeof value.source === "string" &&
  typeof value.speaker === "string" &&
  typeof value.start_ms === "number" &&
  typeof value.end_ms === "number" &&
  typeof value.text === "string" &&
  typeof value.is_edited === "boolean";
const isTranscriptDetail = (value: unknown): value is TranscriptDetailDto =>
  isRecord(value) &&
  typeof value.meeting_id === "string" &&
  (value.active_version_id === null || typeof value.active_version_id === "number") &&
  (value.selected_version === null || isTranscriptVersion(value.selected_version)) &&
  Array.isArray(value.versions) &&
  value.versions.every(isTranscriptVersion) &&
  Array.isArray(value.segments) &&
  value.segments.every(isTranscriptSegment);
const isRetranscriptionProgress = (value: unknown): value is RetranscriptionProgressDto =>
  isRecord(value) &&
  typeof value.job_id === "number" &&
  typeof value.meeting_id === "string" &&
  typeof value.phase === "string" &&
  typeof value.progress === "number" &&
  (value.version_id === null || typeof value.version_id === "number") &&
  (value.warning === null || typeof value.warning === "string") &&
  (value.error === null || typeof value.error === "string");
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

export async function getAppDiagnostics(): Promise<AppDiagnosticsDto> {
  try {
    const result: unknown = await invoke("get_app_diagnostics");
    return result as AppDiagnosticsDto;
  } catch (error) { return rethrow(error); }
}

export async function openAppFolder(folder: "logs" | "data"): Promise<void> {
  try { await invoke("open_app_folder", { folder }); } catch (error) { return rethrow(error); }
}

export async function getAudioDevices(): Promise<AudioDevices> {
  try {
    const result: unknown = await invoke("get_audio_devices");
    if (!Array.isArray(result) || result.length !== 2 || !result.every((group) => Array.isArray(group) && group.every(isAudioDevice))) throw new Error("Invalid audio device response.");
    return { microphones: result[0], systems: result[1] };
  } catch (error) { return rethrow(error); }
}

export async function addRecordingMarker(note: string): Promise<void> {
  try { await invoke("add_recording_marker", { note }); } catch (error) { return rethrow(error); }
}

export async function getDiskGuard(): Promise<[number, number]> {
  try {
    const result: unknown = await invoke("get_disk_guard");
    if (!Array.isArray(result) || result.length !== 2 || !result.every(Number.isSafeInteger)) throw new Error("Invalid disk threshold response.");
    return result as [number, number];
  } catch (error) { return rethrow(error); }
}

export async function setDiskGuard(warningMiB: number, stopMiB: number): Promise<void> {
  try { await invoke("set_disk_guard", { warningMib: warningMiB, stopMib: stopMiB }); } catch (error) { return rethrow(error); }
}

export async function listMeetingMarkers(meetingId: string): Promise<MeetingMarker[]> {
  try {
    const result: unknown = await invoke("list_meeting_markers", { meetingId });
    if (!Array.isArray(result) || !result.every((item) => Array.isArray(item) && item.length === 3 && Number.isSafeInteger(item[0]) && Number.isSafeInteger(item[1]) && item[1] >= 0 && typeof item[2] === "string")) throw new Error("Invalid marker response.");
    return result as MeetingMarker[];
  } catch (error) { return rethrow(error); }
}

export async function addMeetingMarker(meetingId: string, timeMs: number, note: string): Promise<void> {
  try { await invoke("add_meeting_marker", { meetingId, timeMs, note }); } catch (error) { return rethrow(error); }
}

export async function renameMeetingMarker(meetingId: string, markerId: number, note: string): Promise<void> {
  try { await invoke("rename_meeting_marker", { meetingId, markerId, note }); } catch (error) { return rethrow(error); }
}

export async function deleteMeetingMarker(meetingId: string, markerId: number): Promise<void> {
  try { await invoke("delete_meeting_marker", { meetingId, markerId }); } catch (error) { return rethrow(error); }
}

export interface RecordingFile {
  name: string;
  size_bytes: number;
}

export async function listMeetingFiles(meetingId: string): Promise<RecordingFile[]> {
  try {
    const result: unknown = await invoke("list_meeting_files", { meetingId });
    if (!Array.isArray(result) || !result.every((item) => typeof item?.name === "string" && Number.isSafeInteger(item?.size_bytes) && item.size_bytes >= 0)) throw new Error("Invalid file response.");
    return result as RecordingFile[];
  } catch (error) { return rethrow(error); }
}

export async function openMeetingFolder(meetingId: string): Promise<void> {
  try { await invoke("open_meeting_folder", { meetingId }); } catch (error) { return rethrow(error); }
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

export function subscribeToRecordingFailure(handler: () => void): Promise<() => void> {
  return listen("recording-failed", () => handler());
}

export function subscribeToLiveTranscriptionIncomplete(handler: () => void): Promise<() => void> {
  return listen("live-transcription-incomplete", () => handler());
}

export function subscribeToRecoveredRecordings(handler: (meetingIds: string[]) => void): Promise<() => void> {
  return listen<unknown>("recordings-recovered", (event) => {
    const ids = Array.isArray(event.payload) ? event.payload.filter((id): id is string => typeof id === "string") : [];
    handler(ids);
  });
}

/** Returns the meeting IDs of interrupted recordings found since the last check; empty when none. */
export async function takeRecoveryNotice(): Promise<string[]> {
  try {
    const result: unknown = await invoke("take_recovery_notice");
    return Array.isArray(result) ? result.filter((id): id is string => typeof id === "string") : [];
  } catch (error) { return rethrow(error); }
}


export function subscribeToSleepStop(handler: () => void): Promise<() => void> {
  return listen("recording-sleep-stop", () => handler());
}

export function subscribeToLowDiskStop(handler: () => void): Promise<() => void> {
  return listen("recording-low-disk", () => handler());
}

export function subscribeToDiskWarning(handler: () => void): Promise<() => void> {
  return listen("recording-disk-warning", () => handler());
}

export function subscribeToRecordingLevels(handler: (levels: [number, number]) => void): Promise<() => void> {
  return listen<unknown>("recording-levels", (event) => {
    const value = event.payload;
    if (Array.isArray(value) && value.length === 2 && value.every((item) => typeof item === "number" && Number.isFinite(item) && item >= 0 && item <= 1)) handler([value[0], value[1]]);
  });
}

export type SignalWarningKind = "microphone_quiet" | "system_quiet" | "microphone_high" | "system_high";

export function subscribeToSignalWarning(handler: (warning: SignalWarningKind) => void): Promise<() => void> {
  return listen<unknown>("recording-signal-warning", (event) => {
    const warning = event.payload;
    if (warning === "microphone_quiet" || warning === "system_quiet" || warning === "microphone_high" || warning === "system_high") handler(warning);
  });
}

export function subscribeToTranscripts(handler: (event: TranscriptEvent) => void): Promise<() => void> {
  return listen<TranscriptEvent>("transcript", (event) => {
    if (isTranscriptEvent(event.payload)) handler(event.payload);
  });
}

export type MeetingAction = "project" | "tag" | "star" | "unstar" | "trash" | "restore";

export async function organizeMeetings(ids: string[], action: MeetingAction, value = ""): Promise<void> {
  try { await invoke("organize_meetings", { ids, action, value }); }
  catch (error) { return rethrow(error); }
}

export async function listTrash(): Promise<[string, string][]> {
  try {
    const rows: unknown = await invoke("list_trash");
    if (!Array.isArray(rows) || !rows.every((row) => Array.isArray(row) && row.length === 2 && row.every((v) => typeof v === "string"))) throw new Error("Invalid trash response");
    return rows;
  } catch (error) { return rethrow(error); }
}

export async function listMeetings(): Promise<MeetingSummaryDto[]> {
  try {
    const result: unknown = await invoke("list_meetings");
    if (!Array.isArray(result) || !result.every(isMeetingSummary)) throw new Error("Invalid meeting list response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function renameMeeting(meetingId: string, title: string): Promise<void> {
  try { await invoke("rename_meeting", { meetingId, title }); }
  catch (error) { return rethrow(error); }
}

export async function getMeetingNotes(meetingId: string): Promise<string> {
  try {
    const result: unknown = await invoke("get_meeting_notes", { meetingId });
    if (typeof result !== "string") throw new Error("Invalid notes response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function saveMeetingNotes(meetingId: string, notes: string): Promise<void> {
  try { await invoke("save_meeting_notes", { meetingId, notes }); }
  catch (error) { return rethrow(error); }
}

export async function searchMeetingContent(query: string): Promise<SearchHitDto[]> {
  try {
    const result: unknown = await invoke("search_meeting_content", { query });
    if (!Array.isArray(result) || !result.every(isSearchHit)) throw new Error("Invalid search response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function rebuildSearchIndex(): Promise<void> {
  try { await invoke("rebuild_search_index"); }
  catch (error) { return rethrow(error); }
}

export async function listMeetingTags(): Promise<[string, string][]> {
  try {
    const result: unknown = await invoke("list_meeting_tags");
    if (!Array.isArray(result) || !result.every((row) => Array.isArray(row) && row.length === 2 && row.every((item) => typeof item === "string"))) throw new Error("Invalid tags response.");
    return result as [string, string][];
  } catch (error) { return rethrow(error); }
}
export async function addMeetingTag(meetingId: string, name: string): Promise<void> {
  try { await invoke("add_meeting_tag", { meetingId, name }); } catch (error) { return rethrow(error); }
}
export async function removeMeetingTag(meetingId: string, name: string): Promise<void> {
  try { await invoke("remove_meeting_tag", { meetingId, name }); } catch (error) { return rethrow(error); }
}

export async function recordingPlaybackPath(meetingId: string, source: "microphone" | "system"): Promise<string> {
  try {
    const result: unknown = await invoke("recording_playback_path", { meetingId, source });
    if (typeof result !== "string") throw new Error("Invalid recording path.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function saveTranscriptExports(files: { name: string; content: string }[]): Promise<string | null> {
  try { return await invoke<string | null>("save_transcript_exports", { files }); }
  catch (error) { return rethrow(error); }
}

export async function revertTranscript(meetingId: string, versionId: number): Promise<void> {
  try { await invoke("revert_transcript", { meetingId, versionId }); }
  catch (error) { return rethrow(error); }
}

export async function saveEditVersion(meetingId: string, versionId: number, label: string): Promise<number> {
  try { return await invoke<number>("save_edit_version", { meetingId, versionId, label }); }
  catch (error) { return rethrow(error); }
}

export async function deletePreviousTranscriptVersion(meetingId: string, versionId: number): Promise<void> {
  try { await invoke("delete_previous_transcript_version", { meetingId, versionId }); }
  catch (error) { return rethrow(error); }
}

export async function editTranscriptBatch(meetingId: string, versionId: number, changes: [number, string | null][]): Promise<void> {
  try { await invoke("edit_transcript_batch", { meetingId, versionId, changes }); }
  catch (error) { return rethrow(error); }
}

export async function editTranscriptSegment(meetingId: string, versionId: number, segmentId: number, text: string | null): Promise<void> {
  try { await invoke("edit_transcript_segment", { meetingId, versionId, segmentId, text }); }
  catch (error) { return rethrow(error); }
}

export async function mergeTranscriptSpeakers(meetingId: string, versionId: number, source: string, from: string, into: string): Promise<void> {
  try { await invoke("merge_transcript_speakers", { meetingId, versionId, source, from, into }); }
  catch (error) { return rethrow(error); }
}

export async function reassignSegmentSpeaker(meetingId: string, versionId: number, segmentId: number, speaker: string): Promise<void> {
  try { await invoke("reassign_segment_speaker", { meetingId, versionId, segmentId, speaker }); }
  catch (error) { return rethrow(error); }
}

export async function renameTranscriptSpeaker(meetingId: string, versionId: number, source: string, oldName: string, newName: string): Promise<void> {
  try { await invoke("rename_transcript_speaker", { meetingId, versionId, source, oldName, newName }); }
  catch (error) { return rethrow(error); }
}

export async function importModel(): Promise<boolean> {
  try { return (await invoke("import_model")) === true; }
  catch (error) { return rethrow(error); }
}

export async function getDefaultLiveModel(): Promise<string | null> {
  try {
    const value: unknown = await invoke("get_default_live_model");
    if (value !== null && typeof value !== "string") throw new Error("Invalid live model setting");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function setDefaultLiveModel(modelId: string | null): Promise<void> {
  try { await invoke("set_default_live_model", { modelId }); }
  catch (error) { return rethrow(error); }
}

export async function getDefaultFinalModel(): Promise<string | null> {
  try { const value: unknown = await invoke("get_default_final_model"); if (value !== null && typeof value !== "string") throw new Error("Invalid model setting"); return value; }
  catch (error) { return rethrow(error); }
}
export async function setDefaultFinalModel(modelId: string | null): Promise<void> {
  try { await invoke("set_default_final_model", { modelId }); } catch (error) { return rethrow(error); }
}

export type DownloadableModel = {
  id: string;
  name: string;
  role: "asr" | "live" | "vad" | "diarization";
  license: string;
  license_url: string;
  languages: string[];
  family: string;
  description: string;
  streaming: boolean;
  max_speakers: number | null;
  size: number;
  url: string;
  file_name: string;
};

export function listDownloadableModels(): Promise<DownloadableModel[]> {
  return invoke("downloadable_models");
}

export function downloadModel(id: string): Promise<boolean> {
  return invoke("download_model", { id });
}

export function pauseModelDownload(id: string): Promise<boolean> {
  return invoke("pause_model_download", { id });
}

export function subscribeToModelDownloads(onProgress: (progress: { id: string; downloaded: number }) => void) {
  return listen<{ id: string; downloaded: number }>("model-download-progress", (event) => onProgress(event.payload));
}

export async function getDefaultVadModel(): Promise<string | null> {
  try { const value: unknown = await invoke("get_default_vad_model"); if (value !== null && typeof value !== "string") throw new Error("Invalid model setting"); return value; }
  catch (error) { return rethrow(error); }
}
export async function setDefaultVadModel(modelId: string | null): Promise<void> {
  try { await invoke("set_default_vad_model", { modelId }); } catch (error) { return rethrow(error); }
}

export async function getAutomaticTranscription(): Promise<boolean> {
  try {
    const result: unknown = await invoke("get_automatic_transcription");
    if (typeof result !== "boolean") throw new Error("Invalid automatic transcription setting.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function setAutomaticTranscription(enabled: boolean): Promise<void> {
  try { await invoke("set_automatic_transcription", { enabled }); }
  catch (error) { return rethrow(error); }
}

export async function getIdlePluggedScheduling(): Promise<boolean> {
  try {
    const value: unknown = await invoke("get_idle_plugged_scheduling");
    if (typeof value !== "boolean") throw new Error("Invalid scheduling response.");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function setIdlePluggedScheduling(enabled: boolean): Promise<void> {
  try { await invoke("set_idle_plugged_scheduling", { enabled }); }
  catch (error) { return rethrow(error); }
}

const isTranscriptionSettings = (value: unknown): value is TranscriptionSettingsDto => {
  if (typeof value !== "object" || value === null) return false;
  const settings = value as Record<string, unknown>;
  return (settings.preset === "fast" || settings.preset === "balanced" || settings.preset === "accurate")
    && typeof settings.punctuation === "boolean"
    && (settings.language === null || typeof settings.language === "string")
    && Array.isArray(settings.vocabulary)
    && settings.vocabulary.every((term) => typeof term === "string");
};

export async function getTranscriptionSettings(): Promise<TranscriptionSettingsDto> {
  try {
    const value: unknown = await invoke("get_transcription_settings");
    if (!isTranscriptionSettings(value)) throw new Error("Invalid transcription settings.");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function setTranscriptionSettings(settings: TranscriptionSettingsDto): Promise<void> {
  try { await invoke("set_transcription_settings", { settings }); }
  catch (error) { return rethrow(error); }
}

export type MeetingJob = [number, string, string, number, string | null, boolean, number | null];

export interface QueueJob {
  id: number; meeting_id: string; meeting_title: string; status: string; phase: string;
  progress: number; error: string | null; position: number | null; job_type: string;
}

export async function getAutomaticModelBlockedCount(): Promise<number> {
  try {
    const result: unknown = await invoke("automatic_model_blocked_count");
    if (typeof result !== "number" || !Number.isSafeInteger(result) || result < 0) throw new Error("Invalid automatic queue status.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function getProcessingQueue(): Promise<QueueJob[]> {
  try {
    const result: unknown = await invoke("processing_queue");
    if (!Array.isArray(result) || !result.every((row: unknown) => {
      if (typeof row !== "object" || row === null) return false;
      const job = row as Record<string, unknown>;
      return typeof job.id === "number" && typeof job.meeting_id === "string" &&
        typeof job.meeting_title === "string" && typeof job.status === "string" &&
        typeof job.phase === "string" && typeof job.progress === "number" &&
        (job.error === null || typeof job.error === "string") &&
        (job.position === null || typeof job.position === "number") &&
        (job.job_type === "retranscribe" || job.job_type === "diarize");
    })) throw new Error("Invalid processing queue response.");
    return result as QueueJob[];
  } catch (error) { return rethrow(error); }
}

export async function pauseProcessingJob(meetingId: string, jobId: number): Promise<boolean> {
  try { return await invoke<boolean>("pause_processing_job", { meetingId, jobId }); } catch (error) { return rethrow(error); }
}

export async function resumeProcessingJob(meetingId: string, jobId: number): Promise<boolean> {
  try { return await invoke<boolean>("resume_processing_job", { meetingId, jobId }); } catch (error) { return rethrow(error); }
}

export async function getMeetingJobs(meetingId: string): Promise<MeetingJob[]> {
  try {
    const result: unknown = await invoke("meeting_jobs", { meetingId });
    if (!Array.isArray(result) || !result.every((row) => Array.isArray(row) && row.length === 7 && (row[6] === null || typeof row[6] === "number") && typeof row[5] === "boolean" && typeof row[0] === "number" && typeof row[1] === "string" && typeof row[2] === "string" && typeof row[3] === "number" && (row[4] === null || typeof row[4] === "string"))) throw new Error("Invalid job history response.");
    return result as MeetingJob[];
  } catch (error) { return rethrow(error); }
}

export async function retryRetranscription(meetingId: string, jobId: number): Promise<number> {
  try {
    const result: unknown = await invoke("retry_retranscription", { meetingId, jobId });
    if (typeof result !== "number") throw new Error("Invalid retry response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function listModels(): Promise<ModelInfoDto[]> {
  try {
    const result: unknown = await invoke("list_models");
    if (!Array.isArray(result) || !result.every(isModelInfo)) throw new Error("Invalid model list response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export function deleteModel(modelId: string): Promise<void> {
  return invoke("delete_model", { modelId });
}

export async function getMeetingTranscript(
  meetingId: string,
  versionId?: number | null,
): Promise<TranscriptDetailDto> {
  if (!meetingId.trim()) throw new Error("A meeting ID is required.");
  try {
    const result: unknown = await invoke("get_meeting_transcript", {
      meetingId,
      versionId: versionId ?? null,
    });
    if (!isTranscriptDetail(result)) throw new Error("Invalid transcript response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function setActiveTranscriptVersion(
  meetingId: string,
  versionId: number,
): Promise<void> {
  try {
    await invoke("set_active_transcript_version", { meetingId, versionId });
  } catch (error) { return rethrow(error); }
}

export async function startRetranscription(
  request: RetranscribeRequestDto,
): Promise<number> {
  try {
    const result: unknown = await invoke("start_retranscription", { request });
    if (typeof result !== "number") throw new Error("Invalid start_retranscription response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function getDefaultDiarizationModel(): Promise<string | null> {
  try {
    const value: unknown = await invoke("get_default_diarization_model");
    if (value !== null && typeof value !== "string") throw new Error("Invalid model setting");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function setDefaultDiarizationModel(modelId: string | null): Promise<void> {
  try { await invoke("set_default_diarization_model", { modelId }); } catch (error) { return rethrow(error); }
}

export async function getAutoDiarize(): Promise<boolean> {
  try {
    const value: unknown = await invoke("get_auto_diarize");
    if (typeof value !== "boolean") throw new Error("Invalid speaker identification setting.");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function getLivePreviewEnabled(): Promise<boolean> {
  try {
    const value: unknown = await invoke("get_live_preview_enabled");
    if (typeof value !== "boolean") throw new Error("Invalid live preview setting.");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function setLivePreviewEnabled(enabled: boolean): Promise<void> {
  try { await invoke("set_live_preview_enabled", { enabled }); } catch (error) { return rethrow(error); }
}

export async function setAutoDiarize(enabled: boolean): Promise<void> {
  try { await invoke("set_auto_diarize", { enabled }); } catch (error) { return rethrow(error); }
}

export async function getCloseToTray(): Promise<boolean> {
  try {
    const value: unknown = await invoke("get_close_to_tray");
    if (typeof value !== "boolean") throw new Error("Invalid close behavior setting.");
    return value;
  } catch (error) { return rethrow(error); }
}

export async function setCloseToTray(enabled: boolean): Promise<void> {
  try { await invoke("set_close_to_tray", { enabled }); } catch (error) { return rethrow(error); }
}

export async function startDiarization(request: DiarizeRequestDto): Promise<number> {
  try {
    const result: unknown = await invoke("start_diarization", { request });
    if (typeof result !== "number") throw new Error("Invalid start_diarization response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function cancelRetranscription(jobId: number): Promise<boolean> {
  try {
    const result: unknown = await invoke("cancel_retranscription", { jobId });
    return Boolean(result);
  } catch (error) { return rethrow(error); }
}

export function subscribeToRetranscriptionProgress(
  handler: (progress: RetranscriptionProgressDto) => void,
): Promise<() => void> {
  return listen<unknown>("retranscription-progress", (event) => {
    if (isRetranscriptionProgress(event.payload)) handler(event.payload);
  });
}

export async function getStorageSettings(): Promise<StorageSettingsDto> {
  try {
    const result: unknown = await invoke("get_storage_settings");
    if (!isStorageSettings(result)) throw new Error("Invalid storage settings response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export async function checkDatabaseIntegrity(): Promise<boolean> {
  try {
    const result: unknown = await invoke("check_database_integrity");
    if (typeof result !== "boolean") throw new Error("Invalid integrity check response.");
    return result;
  } catch (error) { return rethrow(error); }
}

export interface RebuildReport { candidate_database: string | null; meetings: number; warnings: string[]; can_activate: boolean }

export async function repairRecordings(): Promise<number> {
  try {
    const count: unknown = await invoke("repair_recordings");
    if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 0) {
      throw new Error("Invalid recording repair response.");
    }
    return count;
  } catch (error) { return rethrow(error); }
}

export async function archiveDatabaseFiles(): Promise<string> {
  try {
    const path: unknown = await invoke("archive_database_files");
    if (typeof path !== "string") throw new Error("Invalid database archive response.");
    return path;
  } catch (error) { return rethrow(error); }
}

export async function activateRecovery(): Promise<{ backup_path: string | null }> {
  try {
    const result: unknown = await invoke("activate_recovery");
    if (typeof result !== "object" || result === null || !((result as Record<string, unknown>).backup_path === null || typeof (result as Record<string, unknown>).backup_path === "string")) throw new Error("Invalid recovery activation response.");
    return result as { backup_path: string | null };
  } catch (error) { return rethrow(error); }
}

export interface StorageUsage { name: string; path: string; used_bytes: string | null; available_bytes: string | null; error: string | null }

export async function getStorageUsage(): Promise<StorageUsage[]> {
  try {
    const result: unknown = await invoke("get_storage_usage");
    if (!Array.isArray(result) || !result.every((value: unknown) => {
      if (typeof value !== "object" || value === null) return false;
      const item = value as Record<string, unknown>;
      return typeof item.name === "string" && typeof item.path === "string" && [item.used_bytes, item.available_bytes, item.error].every((field) => field === null || typeof field === "string");
    })) throw new Error("Invalid storage usage response.");
    return result as StorageUsage[];
  } catch (error) { return rethrow(error); }
}

export async function rebuildMeetingRecords(): Promise<RebuildReport> {
  try {
    const result: unknown = await invoke("rebuild_meeting_records");
    if (typeof result !== "object" || result === null) throw new Error("Invalid rebuild report.");
    const report = result as Record<string, unknown>;
    if ((report.candidate_database !== null && typeof report.candidate_database !== "string") || typeof report.meetings !== "number" || typeof report.can_activate !== "boolean" || !Array.isArray(report.warnings) || !report.warnings.every((item: unknown) => typeof item === "string")) throw new Error("Invalid rebuild report.");
    return report as unknown as RebuildReport;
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

export function subscribeToDeviceNotice(handler: (message: string) => void): Promise<() => void> {
  return listen<unknown>("recording-device-notice", ({ payload }) => {
    if (typeof payload === "string") handler(payload);
  });
}

export function subscribeToRecordingControl(handler: (action: string) => void): Promise<() => void> {
  return listen<unknown>("recording-control", ({ payload }) => {
    if (typeof payload === "string") handler(payload);
  });
}

export type RecordingHotkeys = [number, number, number, number];

export async function getRecordingHotkeys(): Promise<RecordingHotkeys> {
  try {
    const value: unknown = await invoke("get_recording_hotkeys");
    if (!Array.isArray(value) || value.length !== 4 || !value.every((key) => Number.isInteger(key) && key >= 0 && key <= 11)) {
      throw new Error("Invalid recording shortcut settings.");
    }
    return value as RecordingHotkeys;
  } catch (error) { return rethrow(error); }
}

/** One entry per action (start, stop, pause, marker); `null` when that shortcut registered or is off. */
export type RecordingHotkeyFailures = [string | null, string | null, string | null, string | null];

export async function setRecordingHotkeys(bindings: RecordingHotkeys): Promise<RecordingHotkeyFailures> {
  try {
    const value: unknown = await invoke("set_recording_hotkeys", { bindings });
    const failures = Array.isArray(value) ? value : [];
    return [0, 1, 2, 3].map((index) => (typeof failures[index] === "string" ? failures[index] : null)) as RecordingHotkeyFailures;
  } catch (error) { return rethrow(error); }
}

export async function updateActiveRecording(field: "title" | "tag", value: string): Promise<void> {
  try { await invoke("update_active_recording", { field, value }); } catch (error) { return rethrow(error); }
}
