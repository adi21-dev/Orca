# Orca

A local, offline meeting recorder for Windows. Orca captures your microphone **and**
your system audio (whatever is playing through your speakers/headphones), transcribes
both streams in near real time with Whisper, and shows a live, speaker-tagged
transcript in a Tauri desktop UI.

Nothing leaves your machine: audio capture, resampling, and speech-to-text all run
locally.

## Features

- **Dual-stream capture** — microphone via WASAPI capture, system audio via WASAPI
  loopback, recorded simultaneously.
- **Live transcription** — audio is resampled to 16 kHz mono and transcribed in
  5-second chunks; results are pushed to the UI as they arrive.
- **Speaker labels** — microphone segments are tagged `You`, system audio is tagged
  `Remote`.
- **WAV capture** — the two 16 kHz streams are also written to `mic_16k.wav` and
  `sys_16k.wav` for later use.
- **Fully local** — no API keys, no network calls at runtime.

## Requirements

Windows only (the capture backend is WASAPI).

| Tool | Notes |
| --- | --- |
| Windows 10/11 | WebView2 runtime (preinstalled on 11, usually present on 10) |
| [Node.js](https://nodejs.org/) 20+ | |
| [pnpm](https://pnpm.io/) | `npm i -g pnpm` — the Tauri config invokes `pnpm` |
| [Rust](https://rustup.rs/) 1.85+ | edition 2024 is used |
| Visual Studio Build Tools | "Desktop development with C++" workload (MSVC) |
| [CMake](https://cmake.org/) 3.20+ | on `PATH` |

CMake and MSVC are required because the `transcribe-cpp` crate compiles the
vendored C++/ggml inference engine from source during `cargo build`. The first
build takes several minutes and produces a multi-GB `src-tauri/target` directory.

## 1. Get the model

The app expects a Whisper GGUF model at:

```
src-tauri/models/whisper-base.en-Q5_K_M.gguf
```

Model weights are not committed to this repository. Download the Q5_K_M
quantization (64 MB) from Hugging Face:

```powershell
New-Item -ItemType Directory -Force src-tauri\models | Out-Null
Invoke-WebRequest `
  -Uri "https://huggingface.co/handy-computer/whisper-base.en-gguf/resolve/main/whisper-base.en-Q5_K_M.gguf" `
  -OutFile "src-tauri\models\whisper-base.en-Q5_K_M.gguf"
```

Other quantizations (`Q8_0`, `Q6_K`, `Q4_K_M`, `F16`, `F32`) are available in the
same repository. If you switch, update `MODEL_PATH` in
[`src-tauri/src/lib.rs`](src-tauri/src/lib.rs).

## 2. Run in development

```powershell
pnpm install
pnpm tauri dev
```

Click **Start Recording**, play some audio, and the transcript should fill in a few
seconds at a time. The WAV files are written to `src-tauri/` while the app runs
(that directory is the working directory under `tauri dev`).

## 3. Build a release bundle

```powershell
pnpm tauri build
```

The installer and executable are written to `src-tauri/target/release/bundle/`.

> **Known limitation:** the model path is currently resolved relative to the
> process working directory (`models/whisper-base.en-Q5_K_M.gguf`), and the model
> is not declared in `tauri.conf.json` under `bundle.resources`. The app therefore
> runs from source (`pnpm tauri dev`) but a packaged build will not find the model
> unless it is placed in a `models/` folder next to the working directory. To make
> the installer self-contained, bundle the model as a Tauri resource and resolve it
> with `app.path().resolve(...)` instead of a relative path.

## How it works

```
WASAPI capture (mic) ─┐
                      ├─► resample to 16 kHz mono ─► 5 s chunks ─► Whisper worker ─► "transcript" event ─► React UI
WASAPI loopback (sys) ┘
```

- `start_recording` spawns one capture thread per stream plus a single
  transcription worker thread.
- Capture threads use `rubato` to resample device audio to 16 kHz mono and send
  fixed 5-second chunks over an `mpsc` channel.
- The worker loads the GGUF model once via `transcribe-cpp` and runs inference per
  chunk.
- Each result is emitted to the frontend as a `transcript` event containing
  `time_ms`, `source`, `speaker`, and `text`.
- `stop_recording` signals the threads, flushes the remaining buffer, and joins.

## Project layout

```
orca/
├─ src/                     React frontend (Vite)
│  └─ App.tsx               Recording controls + live transcript view
├─ src-tauri/
│  ├─ src/lib.rs            Audio capture, resampling, transcription worker
│  ├─ src/main.rs           Tauri entry point
│  ├─ models/               Local GGUF model (git-ignored)
│  ├─ capabilities/         Tauri permissions
│  └─ tauri.conf.json       Window, bundle, and dev-server config
├─ package.json
└─ pnpm-lock.yaml
```

## Troubleshooting

| Symptom | Cause / fix |
| --- | --- |
| UI opens, transcript stays empty, console shows `Failed to load Whisper model` | Model missing or in the wrong place. It must be at `src-tauri/models/whisper-base.en-Q5_K_M.gguf` when running `pnpm tauri dev`. |
| `cmake` not found during build | Install CMake and make sure it is on `PATH`. |
| `link.exe` not found / MSVC errors | Install Visual Studio Build Tools with the C++ workload. |
| No system audio transcribed | Windows may mute or restrict loopback for the active output device; check the default playback device. |
| Build is slow / disk fills up | Expected: the C++ engine compiles from source. `src-tauri/target` can exceed 5 GB. |

## License

No license file is included yet. Add one before distributing or publishing the
repository. The bundled Whisper `base.en` model is Apache-2.0; the `transcribe-cpp`
engine is MIT.
