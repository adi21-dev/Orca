# Open Items

This document tracks planned or deferred work outside the current V1 baseline. It is not a list of implemented behavior. Current V1 behavior is summarized at the end of this document and in the root README.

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

Rust threads should not be forcibly terminated. If Whisper inference can ignore cooperative cancellation, move inference into a separate worker process:

- Send transcription requests to the worker process.
- Send cooperative cancellation requests.
- Terminate the worker process if it exceeds the shutdown timeout.
- Preserve audio files and mark transcription incomplete or failed.
- Restart the worker process for a future recording.

## Persistent data follow-ups

- Wire speaker, audio-file, and processing-job tables into application workflows and UI.
- Improve repair flows so they can report or recover missing audio and transcript content where possible.
- Add a recording heartbeat so startup recovery can distinguish a crashed process from an intentionally active recording.

## Current behavior

- Capture/read failures stop recording safely.
- Partial WAV files are preserved.
- Failed meetings are marked as failed.
- Sleep-gap detection is implemented as a safe-stop fallback.
- Transcription shutdown is cooperative with a bounded timeout and diagnostic logging.
