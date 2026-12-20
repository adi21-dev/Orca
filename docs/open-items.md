# Open Items

This document tracks operational follow-ups. For the current code audit and validation status, see [P0 verification](./p0-verification-audit.md). Some implementation now exists for the items below; remaining work is identified by scope rather than implying a feature is entirely absent.

## Windows audio recovery

### Device reconnection

**Scope: medium to large**

- Listen for Windows audio-device changes.
- Detect when the selected microphone or output device disappears.
- Match a replacement device when possible.
- Recreate WASAPI clients and capture streams.
- Reinitialize formats and resamplers.
- Add retry limits and user-facing status messages.
- Test unplugged microphones, Bluetooth devices, and default-device changes.

### Sleep and wake recovery

**Scope: medium to large**

- Listen for Windows suspend/resume events.
- Pause or stop capture before suspension.
- Reinitialize WASAPI after resume.
- Detect stale audio clients.
- Preserve timestamps and partial audio.
- Mark the meeting failed if recovery is unsuccessful.
- Test sleep, hibernate, lock, unlock, and monitor power changes.

## Transcription worker isolation

### Safe handling of stuck inference

**Scope: architectural**

Final retranscription already uses a supervised child process. Live transcription still runs in a thread and uses bounded cooperative shutdown. Evaluate isolating live inference if it can ignore cancellation:

- Send transcription requests to the worker process.
- Send cooperative cancellation requests.
- Terminate the worker process if it exceeds the shutdown timeout.
- Preserve audio files and mark transcription incomplete or failed.
- Restart the worker process for a future recording.

## Persistent data follow-ups

- Complete the existing speaker, audio-file, and processing-job workflows and UI.
- Improve repair flows so they can report or recover missing audio and transcript content where possible.
- Validate the existing recording heartbeat and startup recovery against real crashes and concurrently active processes.

## Current behavior

- Capture/read failures stop recording safely.
- Partial WAV files are preserved.
- Failed meetings are marked as failed.
- Sleep-gap detection is implemented as a safe-stop fallback.
- Transcription shutdown is cooperative with a bounded timeout and diagnostic logging.
