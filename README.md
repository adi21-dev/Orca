# Orca

Orca is a Windows-only, local meeting recorder built with Tauri v2, Rust, React, Vite, and TypeScript. V1 captures microphone and system audio through WASAPI, resamples both streams to 16 kHz mono, transcribes locally with a Whisper GGUF model, and displays live transcript events. Runtime audio and transcription stay on the machine; no API key or network service is required.

## V1 capabilities

- Select a microphone and system-audio loopback device, with Windows defaults marked.
- Start, pause, resume, and stop one recording at a time.
- Transcribe five-second audio chunks in a background worker.
- Label microphone audio as `You` and system audio as `Remote`.
- Capture separate native-format WAV streams and 16 kHz mono derived streams; derived audio is normally compressed to FLAC.
- Export transcript text as TXT, Markdown, JSON, SRT, or VTT from the transcript header's **Export** menu (subtitle export requires a saved transcript). Technical transcript tools (speaker identification, re-transcription, version history, revert all) sit under **Transcript tools**; search index rebuilding lives in **Settings > Advanced**.

The current application also has a saved-meeting list, search and tags, persistent transcript versions and editing, source-specific playback, model import, background retranscription, and an optional diarization path. Search prefix-matches the final term and does not support arbitrary mid-word substring matches. These workflows are incomplete relative to V2 and have not all been validated end to end. See the [P0 verification audit](docs/p0-verification-audit.md) and [V2 roadmap](docs/todo.md).

## Prerequisites

Development currently targets Windows 10/11 because capture uses WASAPI.

- WebView2 Runtime.
- Node.js 20+ and pnpm 10 (`npm i -g pnpm`).
- Rust 1.92+ with edition 2024.
- Visual Studio Build Tools with **Desktop development with C++** and MSVC.
- CMake 3.20+ on `PATH`.

`transcribe-cpp` builds its vendored C++/ggml inference engine locally. The first Rust build can take several minutes and consume multiple gigabytes in `src-tauri/target`.

## Runtime model setup

Model weights are not committed and are not bundled with the app. Install a model from the **Installed models** panel (download from the catalog or import a local `.gguf` file with the file picker), or place one in the app's models folder. Recording works without a model; transcription needs one.

For a manual download into the models folder:

```powershell
New-Item -ItemType Directory -Force src-tauri\models | Out-Null
Invoke-WebRequest `
  -Uri "https://huggingface.co/handy-computer/whisper-base.en-gguf/resolve/main/whisper-base.en-Q5_K_M.gguf" `
  -OutFile "src-tauri\models\whisper-base.en-Q5_K_M.gguf"
```

`storage::resolve_model_path` uses the configured default model, then the recommended `whisper-base.en-Q5_K_M.gguf` if it is present in the models folder. If neither exists, transcription reports that no model is installed. The Content Security Policy in [`src-tauri/tauri.conf.json`](src-tauri/tauri.conf.json) restricts scripts and connections to the app itself; the asset protocol is used only for local audio playback.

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

On a resource-constrained Windows machine, try `$env:CARGO_BUILD_JOBS = "1"` before the build to limit native compilation parallelism. The first bundle build also needs access to Tauri's WiX and NSIS downloads unless those tools are already cached. See the [P0 audit](docs/p0-verification-audit.md) for the locally observed build results and limitations.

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

Each meeting uses a validated directory under the active recordings root (`<data-root>/recordings/<meeting-id>` by default; an override is used directly). Capture writes separate native-format WAV streams alongside derived 16 kHz mono streams. Long native streams are split into numbered WAV parts; `native_audio.json` describes their formats and filenames. After recording, the application attempts FLAC compression of the derived streams and removes a derived WAV after successful compression and database update. Native streams are retained. Move and Copy use resumable file copies with SHA-256 verification; Start fresh requires an empty destination. All modes preserve the old source by default. After a verified Move, the user must explicitly confirm old-folder deletion. Network and removable drive warnings are shown before migration. Unavailable or unwritable folders do not switch the active root. Startup detects stale recordings and attempts WAV recovery. Capture requires at least 100 MiB free space by default; warning and stop thresholds can be configured. Stop flushes partial audio and waits up to five seconds for cooperative live-transcription shutdown. Capture retries disconnected devices independently and reopens them after a prolonged interruption. Follow Windows default is available for either source. See the [audit](docs/p0-verification-audit.md) for the baseline and [capture plan](docs/p1-capture-plan.md) for remaining work.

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

- Device reconnection and sleep/wake handling need physical Windows device validation.
- Live transcription shutdown is cooperative; final retranscription uses a supervised child process.
- Persistent transcripts, editing, library and search exist, but remain incomplete relative to the V2 requirements.
- Model management, installer/update decisions, broader export formats, diarization, and end-to-end/performance coverage are deferred.

See [`docs/open-items.md`](docs/open-items.md) for operational recovery and persistence follow-ups, and [`docs/todo.md`](docs/todo.md) for the broader V2 roadmap.

## License

Orca is licensed under the MIT License; see [`LICENSE`](LICENSE). Verify the licenses and redistribution terms for bundled model weights and native inference dependencies before distributing builds.
