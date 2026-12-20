# P0 verification audit

Baseline: repository commit `a02e443`, with the working tree inspected during this audit. This is a code and automated-test review, not a V1/V2 acceptance run. **Partial** means relevant implementation exists but the complete criterion is missing or has not been verified; it is not a passing acceptance result. File links identify representative evidence rather than every relevant implementation.

## Acceptance criteria

| Criterion | Assessment | Evidence and remaining verification |
| --- | --- | --- |
| V2-01 Live preview and copy | Partial | [Live worker](../src-tauri/src/transcription/worker.rs) emits and persists segments. The [UI](../src/App.tsx) lacks the required all/last-N/selection copy workflow. Verify latency and capture isolation with real devices. |
| V2-02 Separate automatic final transcript | Partial | [Scheduler](../src-tauri/src/transcription/retranscribe.rs) queues automatic jobs and [UI](../src/App.tsx) selects transcript versions. Dedicated draft/final tabs and an end-to-end automatic run remain to be validated. |
| V2-03 Remote diarization | Partial | [Retranscription](../src-tauri/src/transcription/retranscribe.rs) optionally runs a diarization model on system audio. A real multi-speaker model and meeting test are needed; this review did not establish accuracy. |
| V2-04 Speaker correction and search | Partial | [Storage](../src-tauri/src/storage.rs) implements rename, merge, reassignment, and content search; unit tests cover pieces. Verify the whole UI-to-search workflow and persistence across restart with real diarization output. |
| V2-05 Checksum-verified folder migration | Partial | [Storage migration](../src-tauri/src/storage_settings.rs) includes verification, resumability and explicit cleanup; automated tests pass. Real large-folder and interruption validation remain outstanding. |
| V2-06 Search to matching timestamp | Partial | [Meeting list](../src/MeetingsList.tsx) offers search and snippets; [storage](../src-tauri/src/storage.rs) uses substring queries, not FTS5. Results do not navigate to a matching timestamp. |
| V2-07 Library filters and sorting | Not met | [Library](../src/MeetingsList.tsx) has a tag filter, but not the required combination of date, project, status and speaker filters or five sort fields. |
| V2-08 Meeting metadata | Partial | Title, notes and tags have UI and commands. Projects, markers and the complete required automatic metadata are not exposed as a complete workflow. See [commands](../src-tauri/src/commands.rs) and [meeting list](../src/MeetingsList.tsx). |
| V2-09 Non-destructive editing and history | Partial | [Storage](../src-tauri/src/storage.rs) retains original text and supports a backend restore; the UI supports editing and selecting transcript versions. Undo/redo, visible revert and complete editing history remain. |
| V2-10 Audio-synced viewing | Partial | [Player](../src/RecordingPlayer.tsx) can seek to a segment's source and time, but segment clicks seek rather than start playback and there is no playing-segment highlight. |
| V2-11 Five export formats | Partial | [UI](../src/App.tsx) has TXT, Markdown, JSON, SRT and VTT paths; SRT/VTT require saved segments. Automated frontend coverage is not a complete real-app export/interoperability test; JSON exports displayed transcript entries, not a full-fidelity meeting backup. |
| V2-12 Crash recovery | Partial | [Startup](../src-tauri/src/lib.rs), [meeting recovery](../src-tauri/src/meetings/mod.rs), and [WAV repair](../src-tauri/src/audio/codec.rs) include recovery paths and unit tests. A real process crash during capture and subsequent playback must still be tested. |
| V2-13 Device reconnect | Not met | Capture failure stops the current recording; reconnect, gap insertion and event logging are not implemented as the criterion requires. See [capture](../src-tauri/src/audio/mod.rs). |
| V2-14 V1 regressions | Unverified | The referenced AC-01–AC-15 definitions are not present in this checkout. Locate the source and test them, including Google Meet and Teams. |
| V2-15 Offline operation | Unverified | Local models and inference are implemented, but no complete network-isolated recording/transcription/diarization/search run was performed. |

## Important implementation findings

- **Audio originals:** [capture](../src-tauri/src/audio/mod.rs) writes 16 kHz, mono, 16-bit WAV after resampling; it does not preserve native-quality input. It attempts FLAC conversion and removes the WAV after successful conversion and database update. [Codec](../src-tauri/src/audio/codec.rs) uses 16-bit output. The V2 original-audio and compression policy must be resolved before altering this behavior.
- **Inference isolation:** final retranscription uses a supervised [child process](../src-tauri/src/transcription/isolated.rs). Live inference runs in a [thread](../src-tauri/src/transcription/worker.rs), with a five-second cooperative shutdown wait in capture. Do not assume the child-process cancellation guarantee applies to live inference.
- **Models:** [catalog](../src-tauri/src/models_catalog.rs) scans/imports GGUF files and infers roles from names. Managed downloads, verified catalog metadata and model lifecycle controls remain open.
- **Queue:** persistent jobs, checkpoints, cancellation, retry and recovery code exist. The scheduler defers work during active recording and low battery. Complete queue controls, ETA and end-to-end recovery validation remain open.
- **Benchmark artifacts:** the previously checked-off runner, protocol and findings files are absent from this checkout and the available local branch history. Commit `820eadd` introduced the checked item in a documentation-only change without adding those artifacts. No authorized benchmark corpus or results were found. They may exist outside this repository; their existence elsewhere was not verified.
- **V1 acceptance criteria:** the first V2 PRD commit, `fa1834d`, already referenced AC-01–AC-15 without defining them. A search of available local branch history found no separate criteria document. Do not invent or label replacement criteria as the original requirements.
- **Export count:** V2-11 names five formats. The previous roadmap reference to six formats had no corresponding sixth format in the PRD criterion.

## Checks performed

On Windows with Node 24.13.0, pnpm 12.26.0 and Rust/Cargo 1.100.0:

| Check | Result |
| --- | --- |
| `pnpm typecheck` | Passed. |
| `pnpm lint` | Passed. |
| `pnpm test -- --run` | Passed: 6 files, 33 tests. |
| `cargo test --manifest-path src-tauri/Cargo.toml --offline` | Passed: 84 unit tests; compiler emitted existing unsafe-code, dead-code and unused-dependency warnings. |
| `cargo fmt --manifest-path src-tauri/Cargo.toml --check` | Passed after applying rustfmt to the existing Rust sources. |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features --offline` | Passed with warnings: 19 in the library and 448 in the library test target (18 duplicated), including unsafe code, dead code, and many test `expect` calls. The manifest also reports two unused dependencies. |
| `pnpm tauri build` | The first run failed in the native `transcribe-cpp-sys` CMake/MSBuild install step, without a specific compiler diagnostic. Its build script also warned that creating a short-path junction in the sandbox was denied; that warning is not a confirmed cause. Building the generated native install project directly with one MSBuild worker succeeded, and a subsequent Tauri build with `CARGO_BUILD_JOBS=1` completed the optimized executable. That run then failed to download WiX because the sandbox could not resolve GitHub. |
| `pnpm tauri bundle` | With network access, Tauri downloaded and hash-validated WiX and NSIS, and generated both MSI and NSIS installers from the existing release executable. Tauri warned it could not patch the bundle-type marker when bundling the already-patched executable; updater behavior and installation were not tested. This was an incremental build following the manual native install, not a clean-build validation. |

These checks do not validate physical devices, model quality, network isolation or long-running behavior. CI specifies different tool versions, so local results do not establish CI compatibility.

## Remaining P0 decisions and validation

1. Recover the authoritative V1 acceptance criteria and the missing benchmark artifacts, or explicitly replace them.
2. Decide native-original retention and compression policy; required languages; remote-speaker limit; acceleration; speaker-library scope; and installer/update policy.
3. Establish an authorized audio corpus and benchmark streaming latency, batch speed, peak memory, diarization, VAD and resource use across agreed hardware tiers.
4. Execute physical-device, crash/restart, offline, and full export scenarios; record reproducible results against each acceptance criterion above.
5. Investigate the clippy warning baseline, reproduce the native build from a clean checkout using the CI toolchain, and test installation, startup, and update behavior of the installers.

P0 is not complete until these decisions and evidence are recorded; this audit is the starting baseline, not a release approval.
