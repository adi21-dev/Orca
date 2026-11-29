import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface AudioDevice { id: string; name: string; is_default: boolean; }
export interface TranscriptEvent { time_ms: number; source: string; speaker: string; text: string; }
export interface BackendError { code: string; message: string; }
export interface AudioDevices { microphones: AudioDevice[]; systems: AudioDevice[]; }

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;
const isAudioDevice = (value: unknown): value is AudioDevice => isRecord(value) && typeof value.id === "string" && typeof value.name === "string" && typeof value.is_default === "boolean";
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
    if (isRecord(event.payload) && typeof event.payload.time_ms === "number" && typeof event.payload.source === "string" && typeof event.payload.speaker === "string" && typeof event.payload.text === "string") handler(event.payload as TranscriptEvent);
  });
}
