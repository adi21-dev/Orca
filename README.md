# Orca

Orca is a Windows-only, local meeting recorder built with Tauri v2, Rust, React, Vite, and TypeScript. V1 captures microphone and system audio through WASAPI, resamples both streams to 16 kHz mono, transcribes locally with a Whisper GGUF model, and displays live transcript events. Runtime audio and transcription stay on the machine; no API key or network service is required.

## V1 capabilities

- Select a microphone and system-audio loopback device, with Windows defaults marked.
- Start, pause, resume, and stop one recording at a time.
- Transcribe five-second audio chunks in a background worker.
- Label microphone audio as `You` and system audio as `Remote`.
- Preserve separate 16 kHz mono WAV files and recording metadata.
- Export the current in-memory transcript as TXT or JSON.

V1 does **not** yet provide a meeting library, search, diarization, synchronized playback, or editable transcript persistence. The storage panel covers data-folder configuration; the broader settings and library workflows remain deferred in [`docs/open-items.md`](docs/open-items.md) and [`docs/todo.md`](docs/todo.md).

## Prerequisites

Development currently targets Windows 10/11 because capture uses WASAPI.

- WebView2 Runtime.
- Node.js 20+ and pnpm 10 (`npm i -g pnpm`).
- Rust 1.85+ with edition 2024.
- Visual Studio Build Tools with **Desktop development with C++** and MSVC.
- CMake 3.20+ on `PATH`.

`transcribe-cpp` builds its vendored C++/ggml inference engine locally. The first Rust build can take several minutes and consume multiple gigabytes in `src-tauri/target`.

## Runtime model setup

Model weights are not committed. Download the expected model into `src-tauri/models/`:

```powershell
New-Item -ItemType Directory -Force src-tauri\models | Out-Null
Invoke-WebRequest `
  -Uri "https://huggingface.co/handy-computer/whisper-base.en-gguf/resolve/main/whisper-base.en-Q5_K_M.gguf" `
  -OutFile "src-tauri\models\whisper-base.en-Q5_K_M.gguf"
```

The model identifier is `models/whisper-base.en-Q5_K_M.gguf`. `storage::resolve_model_path` first checks the configured models folder, then falls back to the Tauri resource directory; [`src-tauri/tauri.conf.json`](src-tauri/tauri.conf.json) bundles `models/*`. A different quantization requires changing the resource name and configuration consistently. Model distribution and model management remain open product work.

## Development and release

```powershell
pnpm install
pnpm tauri dev
```

Use the device selectors, then **Start Recording**. Release bundles are built with:

```powershell
pnpm tauri build
```

Bundles are written under `src-tauri/target/release/bundle/`.

## Architecture

```text
WASAPI microphone + loopback
        -> decode/downmix -> rubato resample (16 kHz mono)
        -> WAV writers + audio channel
        -> Whisper worker (transcribe-cpp) -> Tauri "transcript" event -> React UI
```

### Rust modules

- `src-tauri/src/main.rs`: Windows entry point; calls the library runner.
- `src-tauri/src/lib.rs`: Tauri builder, managed state, command registration, startup recovery, and exit handling.
- `commands.rs`: typed Tauri commands for device enumeration, recording controls, and storage settings/migration.
- `audio/`: WASAPI capture, decoding/downmixing, resampling, WAV output, heartbeat, and cooperative shutdown.
- `transcription/worker.rs`: model/resource resolution, bounded startup retries, Whisper inference, silence filtering, and event emission.
- `meetings/`: recording metadata, SQLite updates, heartbeat, and status transitions.
- `storage.rs`, `storage_settings.rs`: SQLite migrations and V1 data import, configured roots, safe folder migration, recording-path validation, model validation, and free-space checks.
- `models.rs`, `state.rs`, `errors.rs`, `pipeline.rs`: serializable payloads, concurrency state, safe command errors/retry policy, and pipeline delegation.

### Typed frontend boundary

[`src/api/recorder.ts`](src/api/recorder.ts) is the frontend API boundary. It wraps Tauri `invoke` and `listen`, validates device, transcript, and storage payloads at runtime, validates selected device IDs before IPC, and exposes typed recording and storage operations. Shared DTOs are generated from Rust with `ts-rs` into [`src/api/bindings/`](src/api/bindings/). `App.tsx` owns the V1 controls, while `StorageSettingsPanel.tsx` manages storage locations and migration feedback.

### Storage and lifecycle

The default data root remains the Tauri app-data directory. SQLite now lives at `database/meetings.db`; the legacy `orca.sqlite` is retained, backed up, and migrated transactionally, including V1 transcript segments, audio references, jobs, and meeting duration metadata. Storage-root settings are kept in the OS app-config directory so they remain available when data moves. Recordings and models can use separate folder overrides.

Each meeting uses a validated directory under the active recordings root (`<data-root>/recordings/<meeting-id>` by default; an override is used directly) with `recording_metadata.json`, `microphone-<id>.wav`, and `system-<id>.wav`. Move and Copy use resumable file copies with SHA-256 verification; Start fresh requires an empty destination. All modes preserve the old source by default. After a verified Move, the user must explicitly confirm old-folder deletion. Network and removable drive warnings are shown before migration. Unavailable or unwritable folders do not switch the active root. Startup marks stale `recording` rows as `interrupted` after a 30-second heartbeat timeout. Capture requires at least 100 MiB free space. Stop flushes partial audio, finalizes WAV files, and waits up to five seconds for cooperative transcription shutdown. Device/capture/inference failures mark the meeting failed while preserving partial WAV files. Sleep gaps of two seconds or more use the safe-stop path. Application exit also stops the active recording and preserves partial output.

Rust commands return a serializable `{ code, message }` error shape with stable user-safe messages; detailed causes are logged through `tracing`. The frontend converts IPC failures to `Error` objects and displays concise retry/error states.

## Project layout

```text
src/                         React/Vite frontend and typed IPC wrapper
src-tauri/src/                Rust/Tauri application modules
src-tauri/models/             Local GGUF model (not committed)
src-tauri/capabilities/      Tauri permissions
src-tauri/tauri.conf.json    Tauri build, resource, window, and CSP configuration
docs/                        Deferred work and product planning
.github/workflows/checks.yml CI checks and Windows bundle build
```

## Testing and CI

Run focused local checks:

```powershell
pnpm typecheck
pnpm lint
pnpm test -- --run
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features
cargo test --manifest-path src-tauri/Cargo.toml
```

GitHub Actions runs frontend typecheck/lint/tests on Ubuntu, Rust formatting/clippy/tests on Windows, and a dependent Windows Tauri bundle build. The bundle job uploads release artifacts and build logs when available. CI installs dependencies with the frozen pnpm lockfile and verifies CMake plus `cl.exe`.

## CPU-first hardware policy

V1 treats CPU execution as the baseline: the local Whisper path uses `transcribe-cpp`/ggml and does not require a GPU, CUDA, or a vendor-specific accelerator. Hardware acceleration, GPU backend selection, performance targets, and model-size policy are deferred until they are benchmarked against the supported Windows baseline. See [`docs/todo.md`](docs/todo.md).

## Known limitations and open items

- Windows audio-device changes, unplug/reconnect, Bluetooth transitions, and sleep/wake recovery are not fully handled; the current behavior is safe-stop and preservation of partial output.
- Transcription shutdown is cooperative; a stuck inference cannot be forcibly terminated in-process.
- The UI transcript is currently session-scoped; persistent transcript editing, library/search workflows, and full use of storage tables are deferred.
- Model management, installer/update decisions, broader export formats, diarization, and end-to-end/performance coverage are deferred.

See [`docs/open-items.md`](docs/open-items.md) for operational recovery and persistence follow-ups, and [`docs/todo.md`](docs/todo.md) for the broader V2 roadmap.

## License

Orca is licensed under the MIT License; see [`LICENSE`](LICENSE). Verify the licenses and redistribution terms for bundled model weights and native inference dependencies before distributing builds.
