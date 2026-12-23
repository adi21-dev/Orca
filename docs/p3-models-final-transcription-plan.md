# P3 implementation plan for model management and final transcription

**Status — in progress.** Final jobs prefer verified native WAV inventories, share resampler state across part rotations and record which sources used saved playback. The worker now writes prepared PCM to temporary files and reads ASR in regions of up to 30 seconds and VAD in windows of up to 120 seconds. Orca's current batch diarization accepts up to ten minutes of system audio. Transcript text and checkpoint metadata still grow with recording length.

Installed Models offers user-initiated downloads for pinned Whisper Base English and Silero VAD. Orca uses the Windows HTTPS client, keeps interrupted partial files for resume, and checks the exact size and digest before publishing the model under a revision-specific filename. The real Silero download, resume and local model-load smoke test passed. Models installed from this catalog are checked again when jobs pin their inputs. Managed updates and deletion, model-free installer onboarding, richer transcript timing, benchmarked presets and end-to-end acceptance remain open. [CPU benchmark protocol and result](./p3-benchmark.md)

Baseline commit `9bf51ae`. This phase completes the final transcription portion of [roadmap M3](./todo.md#phase-3--build-final-transcription-and-background-jobs-m3) using the [P2 storage and queue contract](./p2-storage-processing-plan.md). It covers [PRD](./Product%20Requirements%20Document%20(PRD)%20v2.md) FR-T6a through FR-T17, V2-02 and the transcription portion of V2-15.

**User outcome.** A user can install verified models or import local files, record both sources, stop, and get a separate Final transcript offline on a CPU-only Windows machine. They can change settings, run another pass and reopen either version. Recording remains available without models.

## Starting point

| Area | Present in Orca | P3 change |
| --- | --- | --- |
| Engine | Cargo.lock resolves transcribe-cpp 0.5.1. [Live](../src-tauri/src/transcription/worker.rs) and [final](../src-tauri/src/transcription/retranscribe.rs) workers call it directly. | Isolate model and session handling, probe capabilities and expose actual backend and speed. |
| Models | [Catalog](../src-tauri/src/models_catalog.rs) scans GGUF files, infers roles from names and supports local import. The registry table exists. [Tauri resources](../src-tauri/tauri.conf.json) include a models wildcard. | Verify identities and roles, support managed installs and updates, remove the bundled resource dependency. |
| Audio | P1 preserves native WAV parts and inventories. The final worker loads configured source files into memory and uses fixed 30-second chunks with an RMS silence threshold. | Prepare bounded 16 kHz mono input from originals and plan speech regions independently per source. |
| Jobs | P2 provides storage leases, an [isolated worker](../src-tauri/src/transcription/isolated.rs), scheduling, queue controls, checkpoint identity, recovery and ETA. | Extend the saved request and checkpoint format. Keep one heavy worker and the current scheduler. |
| Results | [Storage](../src-tauri/src/storage.rs) publishes versions transactionally. [App](../src/App.tsx) has a version selector and editing controls. | Preserve richer timing and provenance through rebuilds, separate draft and final views, and make successful final output discoverable. |

## Sequence and priorities

| Order | Deliverable | Depends on | Exit check |
| --- | --- | --- | --- |
| P3.1 | CPU baseline, measurement tools and test fixtures | P2 | Reproducible baseline and capability report |
| P3.2 | Engine adapter and versioned job contracts | P3.1 | One local model runs through the adapter and existing jobs still open |
| P3.3 | Local registry, role selection and first run | P3.2 | Offline import works on a clean install with no bundled model |
| P3.4 | Native audio preparation | P3.1, P3.2 | Both sources retain their original timeline across parts |
| P3.5 | VAD and resumable final recognition | P3.3, P3.4 | Stop produces a CPU final result with no duplicate or lost regions |
| P3.6 | Final and Live Draft views, history and recovery | P3.5 | V2-02 passes including restart and rebuild |
| P3.7 | Verified downloads, updates and removal | P3.3 | Interrupted transfers resume safely and installed models work offline |
| P3.8 | Presets, backend selection and performance validation | P3.5, P3.7 | Measured defaults, clear capability limits and CPU fallback |
| P3.9 | Windows acceptance and handoff | All above | Evidence recorded against every exit check |

Prioritize the offline path through P3.6. Downloads can proceed after P3.3 independently of audio work. Start collecting model and hardware evidence in P3.1. Optional GPU support must never delay or disable the CPU path.

## P3.1 — Establish the baseline

- [ ] Reproduce today's final pass on a short authorized sample. Record the exact crate and native build, model digest and license, input format, thread count, hardware, backend and output. Check local model provenance before using it as a reference.
- [ ] Add a local benchmark command, a manifest example, scoring instructions and a results template. Keep private audio, reference text and weights outside Git. Generate synthetic fixtures for silence, impulses, overlap, resampling and multipart timing. Use consented speech for recognition quality.
- [ ] Measure model load time, elapsed time, audio duration, peak process memory including the worker, CPU use, word error rate by language, false text on silence and timestamp error. Define real-time factor as processing seconds divided by audio seconds. Report startup separately.
- [ ] Test English and Hindi as the working language scope from the roadmap. Track mixed speech and optional Marathi separately. Record model coverage explicitly. The PRD leaves language scope open.

**Decision gate.** Resolve the [P0 evidence gaps](./p0-verification-audit.md) relevant to final recognition. Record which ASR and Silero VAD artifacts work, trusted download sources, licenses, model limits and supported settings. Continue engineering with deterministic test doubles when assets are unavailable. Real quality claims and preset recommendations require measured runs.

## P3.2 — Introduce the engine boundary and upgrade contracts

- [ ] Add a Rust engine interface for capability discovery, model loading, session creation, batch recognition, VAD, cancellation and release. Keep transcribe-cpp types inside the adapter. Preserve current optional speaker alignment and expose the streaming capabilities needed by the next phase.
- [ ] Probe actual role, languages, input limits, timing precision, punctuation, inverse text normalization and vocabulary support. Distinguish unsupported from unknown. Return typed errors for busy sessions, invalid weights, missing dependencies, unsupported options, resource exhaustion and cancellation.
- [ ] Introduce versioned final-job requests containing source selection, pinned model revisions and hashes, language, VAD settings, recognition options and backend preference. Resolve defaults at enqueue time. Changing defaults must leave queued jobs reproducible.
- [ ] Generate typed frontend contracts for model information, install state, settings, capabilities, runtime statistics and result metadata. Keep paths, validation and file operations in Rust. Preserve existing IPC readers during migration.
- [ ] Upgrade from schema 9 with a verified backup. Read previous requests and versions, retain existing model references where unambiguous, and flag unresolved ones for repair. Keep old checkpoints only when compatible. Extend [snapshots](../src-tauri/src/snapshots.rs) and rebuild readers in the same change as any persisted format change.

**Tests.** Fake engine success, busy, cancellation, failure and resource release. Upgrade a P2 library containing edited text, a selected version, a paused job and a missing model. Restore its backup and read its old snapshots.

## P3.3 — Make local models usable without a network

- [ ] Separate catalog metadata from installed artifacts. Store stable ID, revision, role, family, languages, quantization, byte size, SHA-256, license, origin, relative location, capability results and verification state. Reconcile missing drives, duplicate imports and changed files.
- [ ] Validate local GGUF files in isolation. Detect wrong roles and corrupt files. Identify unmatched imports as local with a computed digest. A computed digest alone cannot establish publisher trust.
- [ ] Extend [Installed Models](../src/InstalledModels.tsx) and [Transcription Settings](../src/TranscriptionSettings.tsx) with independent Live, Final, VAD and optional diarization selections. Show language compatibility, missing prerequisites and how to resolve them. Preserve a valid existing final default.
- [ ] Replace hardcoded model resolution in storage, live inference and capture metadata. Remove the Tauri model resource wildcard after clean-install and upgrade paths work. Preserve previously installed files and offer explicit import of legacy resources.
- [ ] Make first run offer local import, model download when available, or recording without transcription. If a required model is missing, expose the blocked meeting and resume eligible work once dependencies are satisfied, exactly once.

**Tests.** Start with an empty models folder, import offline, restart, move the data root, disconnect a custom models drive and reconnect it. Confirm recording works throughout. Inspect packaged contents for accidental model weights.

## P3.4 — Prepare original audio safely

- [ ] Read each source's native inventory in part order. Verify containment, checksums, format, sample counts and gaps. Prefer intact originals. For legacy recordings with no native inventory, use the best existing saved source and disclose its provenance. Report damaged originals explicitly.
- [ ] Stream decoding, downmixing and resampling to 16 kHz mono floating-point PCM in bounded buffers. Carry resampler state across compatible parts and account for delay and flush samples. Map output sample ranges back to the recording timeline across pauses, reconnects and format changes.
- [ ] Check cancellation and disk space between blocks. If caching is needed, key it by source digest and preparation version, publish atomically and clean only owned temporary files. Never rewrite originals.

**Tests.** Mono, stereo, multichannel, integer and float WAV, 44.1/48 kHz, split files, changed sample rates, one absent source, corrupt parts and a long recording. Compare impulse positions and duration with known references and verify unchanged source hashes.

## P3.5 — Replace fixed chunks with resumable speech regions

- [ ] Run a separate Silero VAD session per source. Record thresholds, padding and minimum durations. Merge touching padded intervals and split oversized speech at a quiet point within the model limit. Use non-overlapping sample ranges and guarantee forward progress.
- [ ] Persist the region plan before recognition. Include audio hashes, timeline mapping, preparation and segmentation versions, VAD model and parameters, ASR revision, language and effective options in checkpoint compatibility checks. Reuse complete compatible regions and invalidate dependent stages on changes.
- [ ] Run ASR separately for microphone and system. Enable punctuation and number normalization only when supported. Preserve available token or word times and detected language. Mark region-level timing when finer timestamps are unavailable.
- [ ] Convert times to meeting offsets, label microphone speech You, preserve existing remote labels when available, and merge deterministically by time and source without discarding overlap. Silence should finish with a clear no-speech result.
- [ ] Honor manual, automatic-after-stop and idle/plugged-in policies. Defer heavy work when recording starts, save progress at safe boundaries and release models on every exit. Distinguish transient failure from cancellation and permanent incompatibility.

**Tests.** Continuous speech beyond the input limit, speech near part boundaries, silence, overlap and simultaneous starts. Interrupt VAD, recognition and publication. Requeue with the same and changed inputs. Assert one published result per successful attempt and no changes to prior versions on failure.

## P3.6 — Publish and present independent versions

- [ ] Store final text, source, speaker, timings, language, settings and effective engine, model, quantization and backend in one transaction. Keep live drafts and user corrections independently readable. Rebuild from published files and compare the recovered metadata and active selection.
- [ ] Add Live Draft and Final tabs. Default to the new final version on success. Keep the draft and prior results accessible during processing and after errors. Show queued, blocked, running, paused, failed, no-speech and completed states using P2 job data.
- [ ] Extend [re-transcription](../src/RetranscribeModal.tsx) with compatible language, model and supported options. Show the settings used for each result. Switching versions must preserve edits, speaker corrections and playback navigation.

**V2-02 gate.** Record two sources, stop, observe one automatic job, open Final, switch back to Live Draft, re-run with different settings, restart and restore the previous version. Repeat with preview off and confirm the final pass is independent of live text.

## P3.7 — Distribute and maintain models

- [ ] Ship a reviewed, versioned catalog of immutable artifact references with trusted hashes, sizes and license information. Define how independent catalog updates are authenticated before accepting new download destinations or checksums.
- [ ] Start network access only on explicit user action. Show size, license, destination, progress and available space. Support pause, resume, cancel and retry. Validate redirects, byte ranges and artifact identity before appending to a partial download.
- [ ] Stage on the target volume, verify size and SHA-256, probe compatibility, then publish atomically. Retain the working revision until the new one passes. Prevent deletion of leased or queued revisions and explain which jobs depend on them.
- [ ] Coordinate installs with P2 migration and storage leases. Recover interrupted installs after restart. Delete only managed files after confirmation. Preserve user-owned import sources.

**Tests.** Local HTTP fixtures for dropped connections, ignored ranges, changed revisions, invalid hashes, cancellation and low disk. Interrupt an update and verify the previous version remains usable. Verify offline restart and inference with networking disabled.

## P3.8 — Validate performance and choose defaults

- [ ] Provide CPU-only and automatic backend selection. Enable optional accelerators only after runtime detection and a successful probe. On accelerator failure, release resources and attempt CPU once. Preserve compatible progress and show the reason for fallback.
- [ ] Display actual backend, current phase and measured processing speed. Distinguish measured values from catalog estimates. Keep P2's conservative concurrency until resource tests justify changes.
- [ ] Compare Fast, Balanced and Accurate configurations on authorized samples. Record quality, speed, memory, supported languages and constraints. Pick defaults from those results. Mark untested hardware tiers and unsupported options explicitly.

## P3.9 — Acceptance and handoff

| Gate | Required evidence |
| --- | --- |
| Upgrade and recovery | P2 fixture, pre-upgrade restore, interrupted and resumed jobs, old and new snapshot rebuilds with edits and timing intact |
| Offline CPU | Clean Windows install, local imports, network-disabled capture through Final, restart, re-run and playback |
| Model lifecycle | Verified download and resume, failed update rollback, missing drive recovery and safe removal |
| Quality and resources | Authorized corpus results, silence and overlap cases, timing accuracy, long-session memory and capture under load |
| UI and packaging | WebView2 test over real commands, separate tabs and history, release executable and inspected installer contents |
| Regression | Frontend lint, type check, tests and build, Rust formatting, Clippy and tests, Tauri release build, P1 and P2 recovery cases |

Record commands, commit, hardware, model digests, measured outcomes and unresolved limitations in a P3 acceptance report. Keep P3 open until required gates have evidence. Native streaming preview and copy controls belong to M4. Independent diarization jobs and speaker correction workflows belong to M5.

**First implementation change.** Add the CPU baseline runner and fixture manifest, capture the current fixed-chunk output, then introduce the engine adapter behind the existing isolated worker. Compare both paths before changing segmentation or replacing model discovery.
