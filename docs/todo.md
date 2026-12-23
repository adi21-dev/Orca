# Orca V2 Todo

Complete V2 roadmap based on the [Product Requirements Document](./Product%20Requirements%20Document%20(PRD)%20v2.md). This is not an audit of the current implementation: unchecked items describe planned scope, not confirmed missing features.

The prioritized implementation plans cover [P1 capture](./p1-capture-plan.md), [P2 storage and background processing](./p2-storage-processing-plan.md) and [P3 model management and final transcription](./p3-models-final-transcription-plan.md).

## Implementation order

Follow Phases 0–9, matching PRD milestones M0–M9. Complete the technology decisions and data/API foundation first. Within each phase, work through the checklist in order. Phase 8 UI work can overlap Phases 2–4 once the API boundary is stable; build the functional UI for each feature in its own phase rather than waiting for the redesign.

Add focused tests with each phase. Phase 9 is the final cross-feature validation, not the start of testing. Preserve V1 behavior, original audio, offline core operation, and CPU-only support throughout.

## Phase 0 — Validate technology and resolve scope (M0)

- [ ] Resolve the PRD section 13 decisions: required languages beyond English and Hindi (Marathi is optional), acceptable remote-speaker limit, optional Windows accelerator backends, speaker-library scope, default compression policy, and portable build versus installer/auto-update.
- [ ] Restore or add a local CPU batch benchmark runner, provenance-checked manifest example, protocol, and findings record. These artifacts are not present in this checkout; see the [verification audit](./p0-verification-audit.md).
- [ ] Add peak process RAM measurement to the benchmark, covering model load and inference; evaluate `sysinfo` and document whether readings are sampled or true OS high-water marks, including their limitations.
- [ ] Benchmark transcribe.cpp through transcribe-cpp on representative CPU-only, integrated-graphics, and discrete-GPU systems. Measure live latency, final-pass speed, memory, optional backend compatibility, and automatic CPU fallback. No benchmark runner or authorized corpus/model results were found in this checkout.
- [ ] Add a separate native-streaming benchmark with configurable 500 ms and 1000 ms audio-feed intervals, if supported by the selected engine API. Measure time from first speech to first non-empty output, partial-text revisions, and feed-to-output latency; distinguish simulation from real-time capture and define scoring before comparison. Test the VAD-gated 5-second batch fallback separately.
- [ ] Compare streaming-capable live models and final ASR models for the agreed languages. Test the model lease/Busy constraint for concurrent source streams and live/final jobs, including cancellation and errors.
- [ ] Evaluate Silero VAD and natural-pause segmentation, model input limits, timestamp accuracy, and resampling to 16 kHz mono PCM.
- [ ] Compare Sortformer with the Multitalker Parakeet and Granite Speech candidates for remote-speaker diarization, overlap handling, speaker-count limits, speed, and memory.
- [ ] Establish a fixed authorized audio test set for word error rate and diarization regression tests. Validate the PRD's provisional targets before adopting acceptance thresholds. No corpus is currently available.
- [ ] Select and pin engine/model versions, supported backends, Fast/Balanced/Accurate presets, conservative CPU-only settings, concurrency limits, and hardware-tier performance targets.

Completion gate: technology choices and unresolved scope decisions are recorded; required capture and processing remain usable without a GPU. M0 is not complete until the unresolved decisions and corpus-, streaming-, diarization-, and hardware-tier evaluations are supported by evidence and recorded.

## Phase 1 — Establish storage and typed APIs (M1)

- [ ] Define Rust module boundaries for capture, recorder, audio preparation, engine abstraction, live ASR, diarization, job queue, transcript core, storage, export, and thin Tauri commands/events.
- [ ] Define shared data contracts and generate typed frontend bindings from Rust types. Validate IPC inputs and file paths, return user-safe errors, and establish least-privilege capabilities and a strict content security policy.
- [ ] Implement versioned SQLite schemas and transactional access for meetings, sources, capture events, transcript versions/segments, speakers, tags/projects, markers, jobs, settings, and model registry. Keep diarization results independent of transcript text and allow many speakers per source.
- [ ] Establish the data-root layout, per-meeting metadata JSON, transcript-version JSON, original audio checksums, and atomic stage outputs. Keep the database rebuildable from disk.
- [ ] Add schema migrations with pre-migration backups and automatic V1 data migration. Test that existing recordings and transcripts remain readable.
- [ ] Add configurable data, recordings, and model folders with persistent settings. Validate writability and free space; warn about network/removable drives and handle unavailable locations.
- [ ] Implement Move, Copy, and Start fresh flows with progress, resumable checksum verification, and atomic location switching. Never delete source data before verification and user confirmation.
- [ ] Test storage transactions, migration interruption/restart, invalid paths, unavailable drives, and V1 compatibility.

Completion gate: V1 data opens through the new API, and folder migration can be interrupted and resumed without losing source files. Covers V2-05.

## Phase 2 — Harden recording and capture (M2)

- [ ] Preserve shared-mode WASAPI microphone/loopback capture, separate native-quality WAV originals on a common timeline, and start/pause/resume/stop behavior. Never change routing, default devices, or microphone gain.
- [ ] Isolate capture threads from transcription, diarization, database operations, and UI work.
- [ ] Implement crash-safe WAV writing or chunk files, unfinished-recording detection, and recovery on next launch.
- [ ] Add device reconnect and Follow default behavior with silence inserted for gaps, timestamped capture events, and non-blocking notifications.
- [ ] Add configurable low-disk warnings and graceful stop before disk exhaustion, preserving existing and partial recordings.
- [ ] Add source level meters, silence/clipping warnings, timestamped markers with optional notes, and configurable global hotkeys with conflict detection.
- [ ] Add tray controls and an unmistakable recording indicator across the window, title, and tray.
- [ ] Persist recording metadata: device formats, pause/event history, timestamps, total/active duration, paths, sizes, checksums, and application version. Allow title and tag changes during recording.
- [ ] Test simulated crashes, device unplug/replug and default-device changes, disk exhaustion, pause/resume timing, and capture under processing load. Re-run V1 capture acceptance cases.

Completion gate: recording survives a device disconnect, interrupted recordings are recoverable, and processing cannot cause capture dropouts. Covers V2-12, V2-13, and the capture portion of V2-14.

## Phase 3 — Build final transcription and background jobs (M3)

- [ ] Wrap transcribe-cpp behind the engine trait with model/session lifecycle, capability probing, CPU baseline, runtime-compatible accelerator selection, and automatic CPU fallback.
- [ ] Build the model catalog and manager for ASR, VAD, and diarization: role, languages, quantization, size, speed/memory information, independently pinned model versions, user-initiated resumable downloads verified against trusted SHA-256 hashes, local GGUF import, updates, and deletion. Do not bundle models in the installer.
- [ ] Add separate live/final/VAD/diarization selections, benchmarked presets, active-backend and real-time-speed display, and clear unsupported-model/language states.
- [ ] Implement native-WAV-to-16-kHz-mono audio preparation while retaining untouched originals.
- [ ] Implement a persistent job queue with atomic checkpoints, bounded concurrency, pause/cancel/retry, restart recovery, progress, ETA, queue position, and actionable failure reasons.
- [ ] Add automatic-after-stop, manual, and idle/plugged-in policies. Defer heavy work during recording by default and support load/battery-aware scheduling.
- [ ] Run final ASR separately on each original source using Silero VAD speech regions; split oversized regions at quiet points and use punctuation/inverse text normalization only when supported.
- [ ] Persist segment timing, source, speaker ID, text, available token/word timestamps, language, model, quantization, and settings. Merge sources chronologically without losing overlapping speech; default microphone attribution to You.
- [ ] Retain independent live/final transcript versions, support re-transcription with different settings, and make the completed final transcript the default view. Never derive final text from the live draft or overwrite audio.
- [ ] Add the job queue screen and per-meeting processing status. Test restart/retry/cancel, model/backend failures, silence hallucination mitigation, timestamp drift, and overlap merge logic.

Completion gate: stopping a recording queues a final transcript according to policy, and interrupted jobs resume without overwriting earlier versions. Covers V2-02.

## Phase 4 — Add live draft transcription (M4)

- [ ] Feed separate microphone/system live paths through resampling, VAD, and the selected streaming model. Use one instance per concurrent source or tested turn-taking on one instance for lower-memory systems.
- [ ] Prefer native streaming; use VAD-gated fixed 5-second chunks only when native streaming is unusable.
- [ ] Show rolling source-labeled You/Remote text in a clearly marked Live Draft panel. Do not run live diarization.
- [ ] Add Copy all, Copy last N minutes, and Copy selection without stopping capture; retain the draft after recording ends.
- [ ] Add global and per-recording preview toggles, adaptive resource limits, and a Preview lagging state. Slow or pause preview before capture is affected.
- [ ] Coordinate shared-model live and final jobs with bounded scheduling and explicit Busy, queue, or defer behavior; release leases on completion, cancellation, and error without blocking capture. Test conflicts and resource limits for separate instances.
- [ ] Test model lease conflicts, dual-source timing, draft persistence, copy behavior, and load shedding. Measure the under-5-second latency target and zero capture dropouts during a 2-hour recording.

Completion gate: live text can be copied during recording, remains distinct from final text, and yields resources to capture. Covers V2-01.

## Phase 5 — Add diarization and speaker correction (M5)

- [ ] Implement independent, resumable post-recording diarization jobs on saved system audio, with per-meeting disable/re-run controls and an expected-speaker-count hint.
- [ ] Persist generic Remote 1, Remote 2, and subsequent labels independently of ASR text. Show the selected model's limits, including Sortformer's 4-speaker limit, and allow manual correction.
- [ ] Align transcript segments or tokens to the greatest-overlap speaker interval; split segments at speaker changes and preserve overlapping source speech.
- [ ] Keep microphone attribution as You. Add configurable silence-based paragraphing (default 1.5 seconds); optional room-microphone diarization stays off by default.
- [ ] Add per-meeting speaker rename, color, notes, merge, segment/range reassignment, and segment splitting. Persist corrections without claiming real identities.
- [ ] Add talk time, segment counts, and play-sample controls; label machine assignments as auto-detected.
- [ ] Test independent re-runs, overlap alignment, manual corrections, and speaker-count accuracy against the internal test set. Connect rename/correction events to search updates in Phase 6.

Completion gate: a multi-speaker meeting has distinct remote labels, and speaker corrections persist. Covers V2-03 and persistence for V2-04; search propagation is verified in Phase 6.

## Phase 6 — Add metadata, search, and library organization (M6)

- [ ] Complete metadata editing for titles, searchable notes, colored tags, one project per meeting, participants optionally linked to speakers, starred/pinned state, and markers with notes. Surface automatic recording/model/language/status metadata.
- [ ] Add project/tag create, rename, recolor, merge, delete, autocomplete, and usage counts.
- [ ] Build FTS5 indexing for transcripts, titles, notes, tags, speaker names, and markers. Update incrementally after edits/renames/metadata changes and provide index rebuilding.
- [ ] Add plain-word, phrase, prefix, AND/OR/NOT, and field-scoped queries with relevance (bm25) or date ordering.
- [ ] Add global search snippets, highlighted terms, meeting/date/speaker/timestamp context, and combinable date, duration, tag, project, speaker, source, language, status, and starred filters.
- [ ] Add in-transcript search with highlighting, match counts, and next/previous navigation. Open results at the matching segment; complete audio seeking with Phase 7 playback.
- [ ] Add library list/grid views, adjustable columns, compact mode, persistent sort choices across all PRD fields, date/project/tag grouping, and filters including has notes.
- [ ] Add recording/queued/transcribing/diarizing/ready/failed/live-draft-only badges, progress, and retry actions. Add bulk tagging, project moves, re-transcription, and deletion; connect bulk export in Phase 9.
- [ ] Implement Trash with configurable retention (default 30 days), restore, audio-only deletion that keeps transcripts, and permanent removal of files/index entries. Define filesystem limitations before promising secure erasure.
- [ ] Test query syntax, filters, incremental updates after text/speaker changes, trash/restore, and metadata persistence. Benchmark search under 200 ms for 1,000 meetings (about 1,000 hours).

Completion gate: users can organize and find meetings, and speaker renames update results. Covers V2-04, V2-07, V2-08, and the search portion of V2-06.

## Phase 7 — Build audio-synced viewing and non-destructive editing (M7)

- [ ] Complete meeting detail tabs: Live Draft, Final Transcript, Speakers, Details, and Audio and Files, with metadata header and marker/search side panel.
- [ ] Add chronological Segments and Flowing paragraph views with timestamps, speaker colors/names, and source icons.
- [ ] Add play/pause/seek, 0.5x–2x speed, active-segment highlighting, and click-to-seek. Support microphone, system, and playback-only mixed audio without altering originals.
- [ ] Precompute waveform peaks and render both sources, speaker regions, markers, and search hits without decoding long recordings in the UI.
- [ ] Add inline editing as a layer over the machine transcript, undo/redo, Revert segment, and Revert all.
- [ ] Add labeled versions for re-transcription and editing sessions, comparison, restoration, and user-controlled deletion of previous versions.
- [ ] Add find/replace and custom vocabulary with per-model capability probing. Explain unsupported vocabulary/context prompts and offer find/replace instead.
- [ ] Add copy segment/selection/whole transcript with timestamp and speaker-label options.
- [ ] Connect global search and marker navigation to audio seeking. Test editing/version restoration, original-text recovery, synchronized playback, and search-index updates after corrections.

Completion gate: search results and transcript segments seek to the correct audio; edits can be reverted or restored from history. Completes V2-06 and covers V2-09 and V2-10.

## Phase 8 — Complete navigation, settings, and accessibility (M8)

- [ ] Establish design tokens and reusable components, with light/dark/system themes, adjustable density, and font size. Start this work after Phase 1 if needed by feature screens.
- [ ] Complete Record, Library, Search, Speakers, and Settings navigation, Library project/tag shortcuts, and the persistent recording/job/storage status bar. Keep cross-meeting speaker-library UI conditional on the scope decision.
- [ ] Organize settings into General, Audio, Recording, Transcription, Speakers, Storage, Appearance, Export defaults, Privacy, and About/Diagnostics; wire controls to implemented behavior.
- [ ] Add first-run data-folder selection, microphone/system-audio tests, user-approved model selection/download, and privacy explanation.
- [ ] Add full keyboard navigation, shortcut help, visible focus, screen-reader labels, sufficient contrast, and reduced-motion support.
- [ ] Add small-window layouts, remembered window size/position, virtualized library/transcript lists, empty/loading/error states with next actions, and non-blocking notifications.
- [ ] Validate navigation and state consistency across screens, themes, onboarding, accessibility, and multi-hour transcript/library scrolling. Keep recording state visible everywhere.

Completion gate: the complete workflow is usable by keyboard, in both themes, and at small window sizes without hiding recording state.

## Phase 9 — Add export, recovery tools, and release validation (M9)

- [ ] Add TXT, Markdown, full-fidelity JSON, SRT, and VTT export.
- [ ] Add original/edited-text selection and timestamp, speaker, source, marker, note, and metadata-header options. Export one meeting, a selection, or search results; support batch export to a chosen folder.
- [ ] Add original-stream and mixed-WAV audio export. Gate optional FLAC/MP3 copies on the scope decision; never replace originals without explicit opt-in.
- [ ] Add portable meeting/full-library backups and import on another machine, preserving audio, transcript versions, speakers, markers, and metadata.
- [ ] Add storage usage by meeting/type, largest meetings, free space, and cleanup tools. Add database check/repair and rebuild-from-disk using self-describing meeting files.
- [ ] Verify privacy and security: offline recording/transcription/diarization/search, no telemetry by default, explicit user-initiated optional networking, least-privilege Tauri permissions, strict CSP, and sanitized paths.
- [ ] Run unit/integration regressions for storage, search, merge/alignment, migration, versions, and recovery. Validate crashes, power loss, unavailable drives, full disks, interrupted jobs, and interrupted migrations.
- [ ] Validate performance/resource behavior across the M0 hardware tiers: UI interactions under 100 ms, 2-hour meeting open under 500 ms, libraries of 1,000+ meetings, recordings of 4+ hours, and resumable migrations over 50 GB. Recheck the provisional transcription/diarization targets agreed in M0.
- [ ] Locate the V1 AC-01 through AC-15 definitions, then run them alongside PRD criteria V2-01 through V2-15. Verify the five transcript export formats named in V2-11 and CPU-only operation.
- [ ] Run the PRD end-to-end scenario in Google Meet and Microsoft Teams: two remote participants, metadata/marker entry, live copy, headset reconnect, final transcript/diarization, speaker rename/text edit, search-to-audio, folder migration, and Markdown/SRT/JSON export.
- [ ] Produce and validate the Windows 10/11 release artifact selected in Phase 0. Add installer/auto-update only if explicitly included in scope.

Completion gate: all V2 acceptance criteria and V1 regressions pass; backup/import and recovery preserve data. Covers V2-11, V2-14, and V2-15 alongside cross-phase validation.

## Optional and stretch work — schedule only after a scope decision

- [ ] Cross-meeting speaker library: evaluate a separate embedding model first; opt-in local suggestions require user confirmation. The PRD's FR-D11 marks this as stretch even though M5 lists it; do not make it a release blocker without resolving that conflict.
- [ ] Typo-tolerant search suggestions, recent searches, and saved searches.
- [ ] Opt-in audio retention/compression rules with an explicit preview before removal; keep transcripts.
- [ ] Optional compressed audio export/storage and installer/auto-update work approved in Phase 0.

## Out of scope for V2

AI summaries/action items/meeting chat, cloud sync/accounts/collaboration/sharing, calendar integration, automatic meeting detection, browser extensions, automatic real-identity recognition, mobile apps, macOS/Linux delivery, and per-application capture. Keep the architecture ready for future platform adapters without adding those releases to this roadmap.
