import { createRef } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import RecordingPlayer, { type RecordingPlayerHandle } from "./RecordingPlayer";
import { recordingPlaybackPath, type MeetingSummaryDto } from "./api/recorder";
import { AppStoresProvider } from "./state/AppStoresContext";

vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke: vi.fn().mockResolvedValue("/mixed.wav") }));
vi.mock("./api/recorder", () => ({ recordingPlaybackPath: vi.fn(async (_id: string, source: string) => `/${source}.flac`) }));
afterEach(cleanup);

it("switches sources and applies the requested seek when metadata loads", async () => {
  const meeting: MeetingSummaryDto = { word_count: 0, last_modified_ms: 0, transcript_state: "ready", job_id: null, job_type: null, job_status: null, job_progress: 0, job_error: null, meeting_id: "m", title: "Meeting", start_time_ms: 0, duration_ms: 0, status: "completed", microphone_recording: "mic.flac", system_recording: "system.flac", audio_codec: "flac", total_size_bytes: 0, active_version_id: null, project: null, starred: false, language: null, has_notes: false, speakers: [], version_count: 0 };
  const onPosition = vi.fn();
  const playerRef = createRef<RecordingPlayerHandle>();
  render(<RecordingPlayer meeting={meeting} playerRef={playerRef} onPosition={onPosition} />, { wrapper: AppStoresProvider });
  await screen.findByLabelText("Recording audio");
  fireEvent.change(screen.getByLabelText("Playback speed"), {target:{value:"1.5"}});
  act(() => playerRef.current?.seek("system", 5000));
  await waitFor(() => expect(recordingPlaybackPath).toHaveBeenCalledWith("m", "system"));
  const audio = await screen.findByLabelText("Recording audio") as HTMLAudioElement;
  fireEvent.loadedMetadata(audio);
  expect(audio.currentTime).toBe(5);
  expect(audio.playbackRate).toBe(1.5);
  fireEvent.timeUpdate(audio);
  expect(onPosition).toHaveBeenCalledWith("system", 5000);
  expect(screen.getByLabelText("Audio source")).toHaveValue("system");
  fireEvent.change(screen.getByLabelText("Audio source"), { target: { value: "mixed" } });
  const mixed = await screen.findByLabelText("Recording audio") as HTMLAudioElement;
  expect(mixed).toHaveAttribute("src", "/mixed.wav");
  fireEvent.loadedMetadata(mixed);
  expect(mixed.currentTime).toBe(5);
  expect(mixed.playbackRate).toBe(1.5);
  act(() => playerRef.current?.seek("microphone", 8000));
  fireEvent.loadedMetadata(mixed);
  expect(mixed.currentTime).toBe(8);
  expect(screen.getByLabelText("Audio source")).toHaveValue("mixed");
});
