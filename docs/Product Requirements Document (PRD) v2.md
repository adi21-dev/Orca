# Product Requirements Document (PRD) v2

## Orca: Local Meeting Recorder & Transcription System

**Version:** 2.0 | **Platform:** Windows 10/11 (cross-platform-ready architecture) | **Stack:** Tauri 2, React + TypeScript, Rust, transcribe.cpp (transcribe-cpp crate, GGUF models), SQLite | **Processing model:** Local-first, fully offline | **Hardware policy:** CPU-first and hardware-agnostic; optional GPU acceleration with automatic fallback | **Status:** Draft for review

## 1. Overview

### 1.1 Where V1 stands

V1 delivers reliable, application-agnostic capture of microphone and system audio on Windows (WASAPI shared mode and loopback), with start, pause, resume and stop controls, device selection and a basic transcript display. It proved the core engineering bet: meetings can be recorded without virtual audio cables, platform integrations or cloud services.

The current limitations are: a basic UI, a fixed storage location, no search, no real metadata, no way to correct transcripts, and speaker attribution limited to You versus Remote.

### 1.2 V2 vision

Turn the recorder into a complete, private meeting-transcript workspace: capture a meeting, read a live preview while it happens, get a high-quality final transcript with identified speakers afterward, then organize, search, correct and export it, all on the user's own machine.

### 1.3 V2 goals

1. **Two-tier transcription:** an instant live preview during recording (copyable at any moment) plus a separate, higher-quality final transcript produced afterward.
2. **Speaker diarization:** separate multiple remote speakers using a local model, with renameable and reassignable speaker labels.
3. **Rich metadata:** titles, tags, projects, notes, bookmarks, participants and automatic technical metadata.
4. **Fast full-text search** (SQLite FTS5) within a transcript and across every meeting.
5. **Library management:** filters, sorting, grouping, bulk actions.
6. **User-controlled storage:** configurable data folder with safe migration.
7. **Transcript editing** with synchronized audio playback.
8. **A redesigned, polished UI** with a proper information architecture.
9. **Stronger reliability:** crash recovery, a resumable job queue, device hot-swapping.

### 1.3.1 Non-goals for V2

- AI summaries, action items, meeting chat or any LLM feature (deferred to a later version).
- Cloud sync, accounts, collaboration or sharing.
- Calendar integration, automatic meeting detection, browser extensions.
- Identifying real people automatically by voice across the internet (speaker names are always user-assigned).
- Mobile apps. macOS and Linux delivery (architecture stays ready, delivery is not in scope).

### 1.4 Assumptions

- **Provisional engine: transcribe.cpp** [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) is an MIT-licensed, ggml-based speech-to-text library with Rust bindings. It is the baseline candidate for M0, not a final engine decision. Its model catalog and Rust API evolve; validate the pinned release, model availability, licenses, and Windows behavior during M0. Whisper is one of its model families and transcribe.cpp is a separate project from whisper.cpp. Section 8.7 records the current evaluation and the remaining validation.
- Orca must run on CPU-only systems, including machines without a discrete GPU. GPU acceleration is optional, must be detected at runtime, and must always fall back to a supported CPU path without reducing core recording or transcription functionality.
- The product name is **Orca**.
- Existing V1 recordings must remain readable and be migrated automatically.
- Language scope is assumed to be English-first until the language question in section 13 is answered. The available models cover different language sets.

## 2. Users and Key Scenarios

| Scenario | What the user needs |
| --- | --- |
| Mid-meeting reference | Glance at or copy the last few minutes of live text instantly, without stopping the recording |
| After the meeting | A clean, speaker-labeled, searchable transcript with the right title and tags |
| Weeks later | Find the meeting where a specific decision or term came up, then jump to that moment in the audio |
| Clean-up | Fix misheard words, rename Remote 1 to a real name, merge duplicate speakers |
| Housekeeping | Move all data to a bigger drive, delete old meetings, see disk usage |
| Sharing | Export a transcript as TXT, Markdown, JSON, SRT or VTT |

## 3. Feature Overview

| Area | V1 | V2 |
| --- | --- | --- |
| Capture | Mic + loopback, pause/resume | Adds level meters, device hot-swap, crash recovery, markers |
| Transcription | Basic output | Live preview tab + final transcript tab, background job queue, model manager |
| Speakers | You / Remote | Local diarization, renameable labels, merge/split/reassign |
| Metadata | Title, times, devices | Tags, projects, notes, bookmarks, participants, language, model info |
| Search | None | FTS5 in-transcript and global search with filters and snippets |
| Library | Simple list | Filters, sorting, grouping, bulk actions, status badges |
| Editing | None | Text edit, version history, audio-synced playback |
| Storage | Fixed folder | Configurable folder, safe migration, disk usage, retention rules |
| Export | TXT, MD, JSON | Adds SRT, VTT, selective export |
| UI | Single basic screen | Sidebar navigation, themes, shortcuts, tray controls |

## 4. Functional Requirements

### 4.1 Capture (carried over and hardened)

All V1 capture requirements (FR-01 to FR-05, NFR-01) remain in force: shared-mode WASAPI only, no exclusive access, no default-device changes, no mic gain changes, separate WAV files per source on a common timeline.

V2 additions:

- **FR-C1 Live level meters** for microphone and system audio, so users can see both streams are alive.
- **FR-C2 Device hot-swap:** if the microphone or output device disconnects or changes, capture reconnects automatically (or on the new default if the user chose Follow default), inserts silence for the gap, logs the event in the recording metadata and shows a non-blocking notification.
- **FR-C3 Crash-safe recording:** WAV headers are updated periodically (or audio is written in chunk files) so a crash leaves a recoverable recording. On next launch the app offers Recover unfinished recording.
- **FR-C4 Disk-space guard:** warn at a configurable threshold, stop gracefully before the disk fills, and never corrupt existing files.
- **FR-C5 Markers:** during recording the user can press a hotkey or button to drop a timestamped bookmark, optionally with a short note.
- **FR-C6 Global hotkeys** for start, stop, pause/resume and add marker (user-configurable, with conflict detection).
- **FR-C7 Tray icon** showing recording state, with quick controls. A clear, always-visible recording indicator is mandatory.
- **FR-C8 Silence and clipping detection** surfaced as warnings (for example, no system audio detected for 30 seconds).

### 4.2 Two-tier transcription

Transcription has two distinct products with different purposes, shown in separate tabs inside every meeting.

#### 4.2.1 Live Preview (during recording)

- **FR-T1** Show rolling text within a few seconds of speech, for both microphone and system sources, labeled You and Remote. Live labels are source-based only; no diarization runs during recording.
- **FR-T2** A Copy button copies the visible live text (Copy all, Copy last N minutes, Copy selection) at any moment, without interrupting recording.
- **FR-T3** Live preview is explicitly marked as a draft. It may contain errors and is not the permanent record.
- **FR-T4** Live preview must never affect capture. If the system is under load, preview degrades (slower updates or paused) rather than capture dropping samples. The UI shows a Preview lagging indicator.
- **FR-T5** Live preview uses the selected engine's streaming API with a small streaming-capable model and Silero VAD to skip silence. M0 evaluates suitable candidates from the current transcribe.cpp catalog (including Moonshine Streaming, Parakeet streaming variants, and Nemotron Speech Streaming where supported) and may benchmark other engines or models, including WLK's Qwen3 causal streaming implementation, as comparison candidates. WLK itself is not a required runtime dependency. If the selected model has no usable native streaming mode, fall back to fixed 5-second chunks gated by VAD. Evaluate a stable-text commitment policy, such as LocalAgreement, only where the chosen model and engine support it. Choose the model and policy from measured latency, accuracy, and resource use. Live preview can be toggled off in settings and per recording.
- **FR-T6** The live text is kept with the meeting as a draft transcript (viewable after the meeting) until the final transcript replaces it as the default view.
- **FR-T6a** Implementation constraint: follow the concurrency and model-lifecycle behavior of the pinned engine version. If an active stream reserves a model or concurrent runs are serialized, coordinate microphone, system, and final jobs by bounded queueing, deferral, or separate model instances. Surface an explicit Busy/failure state if the engine reports one; never block capture while waiting for inference. Release sessions and resources on completion, cancellation, or error. Separate instances still require bounded CPU and memory use.

#### 4.2.2 Final Transcript (after recording)

- **FR-T7** When recording stops, a job is automatically queued (configurable: automatic, manual, or when idle or plugged in) to produce the final transcript from the original WAV files.
- **FR-T8** The final pass uses Silero VAD to find natural pauses in each saved source. Each speech region (split at the quietest point if it exceeds the model's input limit) is transcribed in batch, with punctuation and inverse text normalization enabled where the model supports them. The user picks the model (candidates: Parakeet TDT 0.6B, English-only v2 or multilingual v3, or the Whisper family for broader language coverage; coverage per model card).
- **FR-T9** Final transcript segments carry: start/end time, source, speaker ID, text, token or word timestamps when the model provides them, detected language, and the model, quantization and settings used.
- **FR-T10** Microphone and system streams are transcribed separately, then aligned with diarization and merged chronologically with correct handling of overlapping speech.
- **FR-T11** Re-run transcription at any time with a different model, language or settings. Previous versions are retained until the user deletes them, and a transcript never overwrites the original audio.
- **FR-T12** Progress, ETA, queue position and failure reasons are visible per meeting. Failed jobs can be retried. Jobs resume after an app restart.
- **FR-T13** Hallucination on silence and timestamp drift are mitigated by design: VAD gating keeps silence away from the model, and regions are bounded by natural pauses, so there are no overlapping chunks to de-duplicate.

#### 4.2.3 Model manager

- **FR-T14 Model catalog:** a settings page lists models with family, role (ASR, VAD, diarization), languages, quantization, size, expected speed and memory, drawn from transcribe.cpp's published catalog and the handy-computer repositories on Hugging Face. Models are not bundled in the installer: first-run onboarding offers a user-initiated, resumable download verified against a trusted SHA-256 hash, or a local GGUF import. Pin model versions independently of app releases; users can update or delete models. Core processing works offline once the required models are available.
- **FR-T15** Separate model selection for live preview, final transcript, VAD and diarization, with presets (Fast, Balanced, Accurate) whose defaults for the baseline hardware are set in M0.
- **FR-T16 Backend and device:** CPU is the required baseline backend. Optional Vulkan or CUDA acceleration may be used only when detected and validated on the current system. The app must not require, assume, or name a specific GPU model, must select only an available compatible device, fall back to CPU automatically, and show the active backend and real-time speed.
- **FR-T17 Audio preparation:** the engine takes 16 kHz mono PCM. The recorder keeps native-quality WAV originals, and a resample and downmix stage produces engine input for both live and final passes.

### 4.3 Speaker diarization

- **FR-D1** Source-based attribution remains the foundation: all microphone audio defaults to the label You, and all system audio is processed for diarization. Live preview stays source-based only.
- **FR-D2** The system-audio stream is diarized after recording with a local model. The default candidate is Streaming Sortformer (4 speakers) from the transcribe.cpp catalog, compared in M0 with other currently supported diarization models, including Multitalker Parakeet and Granite Speech where available. Streaming diarization during recording is not required for V2. Speakers appear as Remote 1, Remote 2 and so on. The user may set an expected speaker count before re-running.
- **FR-D3** The Sortformer model is limited to 4 simultaneous speakers. For meetings with more remote speakers the app must say so on the Speakers tab and let the user correct labels manually.
- **FR-D4** Diarization only answers who spoke when. An alignment stage assigns each transcript segment (or token, when timestamps exist) to the speaker with the greatest time overlap, and splits a segment where the speaker changes.
- **FR-D5** Microphone paragraphing: a silence gap in the microphone stream (default 1.5 seconds, configurable) starts a new paragraph. This is formatting only and never creates a new speaker. Optional diarization of the microphone stream, for several people sharing one room microphone, is off by default.
- **FR-D6** **Speaker management panel** per meeting: rename a speaker (applies to every segment), assign a color and note, merge two speakers, reassign a segment or range, and split a segment and assign each part.
- **FR-D7** Each speaker shows talk time, segment count and a play sample button so the user can identify who it is by listening.
- **FR-D8** Diarization runs as its own background job, can be re-run independently of transcription, and can be turned off per meeting.
- **FR-D9** The app never claims to know real identities. Labels are generic or user-provided.
- **FR-D10** The data model supports many speakers per source and keeps diarization results independent of transcript text so either can be regenerated.
- **FR-D11 (stretch, may move to V2.1)** A local speaker library that suggests names across meetings. This needs a speaker-embedding model, and the transcribe.cpp catalog lists no standalone one, so it is included only if M0 finds a suitable model. Suggestions are never applied without user confirmation.

### 4.4 Metadata

Each meeting stores two kinds of metadata.

**User-editable:**

- Title (editable at any time, with an auto-suggested default such as Meeting, 29 Nov 2026, 10:30).
- Description or notes (free text, searchable).
- Tags (multiple, with autocomplete and color).
- Project or folder (single, user-defined).
- Participants (free text list, optionally linked to speakers).
- Starred or pinned flag.
- Markers and bookmarks with notes.

**Automatic:**

- Meeting ID, created, started and ended timestamps, duration, active (unpaused) duration.
- Microphone and output device names and format details.
- Pause history and capture events (device changes, gaps, errors).
- Audio file paths, sizes, sample rates and checksums.
- Detected language, transcription models and settings used, word count, speaker count.
- Recording, transcription and diarization status.
- Application version used.

### 4.5 Search (FTS5)

- **FR-S1 Global search** across all meetings: transcript text, titles, notes, tags, speaker names and markers.
- **FR-S2 In-transcript search** with highlighted matches, match counter and next/previous navigation.
- **FR-S3** Results show a snippet with highlighted terms, meeting title, date, speaker and timestamp. Clicking a result opens the meeting at that moment and seeks the audio.
- **FR-S4** Query syntax: plain words, quoted phrases, prefix matching, AND/OR/NOT, and a field scope (for example speaker:Alice). Typo-tolerant suggestions are a stretch goal.
- **FR-S5 Search filters** combinable with text queries: date range, duration, tags, project, speaker, source (You/Remote), language, status, starred.
- **FR-S6** Results can be ranked by relevance (bm25) or sorted by date.
- **FR-S7** Search index updates incrementally when transcripts are edited, speakers renamed or metadata changed, and can be rebuilt from settings.
- **FR-S8** Recent searches and saved searches (stretch).
- **FR-S9** Performance target: results in under 200 ms for a library of 1,000 meetings (about 1,000 hours).

### 4.6 Library: filters, sorting and organization

- **FR-L1 Views:** list and card/grid view, adjustable columns, compact mode.
- **FR-L2 Sorting** by date, title, duration, last modified, word count, speaker count and status, ascending or descending, remembered between sessions.
- **FR-L3 Filtering** by date range (with presets such as Today, This week, This month), tags, project, status (recording, queued, processing, done, failed), duration range, speaker, language, starred and has notes.
- **FR-L4 Grouping** by date (Today, Yesterday, This week, Month), project or tag.
- **FR-L5 Projects and tags:** create, rename, recolor, merge and delete, with counts shown.
- **FR-L6 Bulk actions:** multi-select to tag, move to project, export, re-transcribe, delete.
- **FR-L7 Status badges** per meeting: Recorded, Live draft only, Transcribing (with percent), Diarizing, Ready, Failed (with retry).
- **FR-L8 Safe deletion:** delete moves to a Trash for a configurable period (default 30 days) before permanent removal, with options to delete audio only (keeping the transcript) or the whole meeting. Permanent deletion securely removes files and index entries.

### 4.7 Transcript viewer and editor

- **FR-V1** Chronological view with timestamps, speaker names, colors and source icons, plus a toggle between Segments view and a Flowing (paragraph) view.
- **FR-V2 Audio playback synchronized with text:** play, pause, seek, playback speed (0.5x to 2x), the current segment highlighted, and click any segment to jump to it. Choice of playing the microphone, the system audio or a mixed preview (mixing is for playback only, the originals are untouched).
- **FR-V3 Waveform timeline** showing both sources, speaker regions, markers and search hits.
- **FR-V4 Text editing:** edit any segment inline with undo/redo. Edits are stored as a layer over the original machine transcript, so the original is always recoverable (Revert segment, Revert all).
- **FR-V5 Version history:** each re-transcription and each editing session creates a labeled version that can be compared or restored.
- **FR-V6** Find and replace within a transcript (useful for correcting a repeatedly misheard name or term).
- **FR-V7** Custom vocabulary: a user-managed list of names and terms that is passed to the engine through its vocabulary option. Only models that report vocabulary or context-prompt support honor it (probed per model), so the UI shows whether the active model supports it and otherwise offers find-and-replace corrections.
- **FR-V8** Copy segment, selection or whole transcript, with options (include or omit timestamps and speaker labels).
- **FR-V9** Tabs inside a meeting: **Live Draft**, **Final Transcript**, **Speakers**, **Details (metadata)**, **Audio and Files**.

### 4.8 Export and import

- **FR-E1 Formats:** TXT, Markdown, JSON (full fidelity including speakers, versions, markers and metadata), and SRT and VTT (subtitle formats).
- **FR-E2 Options:** include timestamps, speaker names, source labels, markers, notes and metadata header, plus choice between original and edited text.
- **FR-E3** Export a single meeting, a selection, or the current search results. Batch export to a chosen folder.
- **FR-E4** Export audio: original streams, a mixed WAV, or compressed (FLAC or MP3) copies. Compressed copies are optional and never replace the originals unless the user opts in.
- **FR-E5 Full backup:** export a meeting (or the whole library) as a portable archive (audio, transcripts, metadata) and import it on another machine.

### 4.9 Storage and data management

- **FR-M1 Configurable data folder:** users can choose where recordings, transcripts, database and models are stored. Separate overrides for models and recordings are allowed (for example recordings on an external drive).
- **FR-M2 Safe migration:** changing the folder offers Move existing data, Copy, or Start fresh. Migration is verified by checksums, resumable, atomic from the user's point of view, and never deletes the source until verified and confirmed.
- **FR-M3** The app validates the new location: it exists, is writable and has enough free space, and warns about network or removable drives (and handles them being unavailable gracefully).
- **FR-M4 Storage dashboard:** total usage, usage per meeting, by file type, largest meetings, free space and a cleanup assistant.
- **FR-M5 Retention rules (optional):** automatically delete or compress audio after N days while keeping transcripts, with explicit user opt-in and a preview before anything is removed.
- **FR-M6** Database integrity: automatic schema migrations with a pre-migration backup, a Check and repair tool, and a Rebuild library from disk function that reconstructs the database from the files and metadata JSON.
- **FR-M7** Every meeting folder stays self-describing (a metadata JSON file next to the audio) so data is recoverable even without the database.

### 4.10 Settings

Organized into: General (language, startup behavior, tray), Audio (default devices, follow-default behavior, sample format), Recording (hotkeys, auto-markers, silence warnings), Transcription (models, live preview on/off, VAD, language, custom vocabulary, queue policy), Speakers (diarization model, default behavior, speaker library), Storage (folders, retention, trash), Appearance (theme, density, font size), Export defaults, Privacy, and About/Diagnostics.

## 5. User Interface Requirements

### 5.1 Information architecture

A persistent left sidebar with: **Record**, **Library**, **Search**, **Speakers**, **Settings**. Project and tag shortcuts sit under Library. A slim status bar shows the recording state, the active job queue and storage warnings across all screens.

### 5.2 Screens

| Screen | Contents |
| --- | --- |
| Record | Large start/stop control, pause/resume, timer, mic and system level meters, device pickers, live preview panel with copy actions, marker button, title field (editable during recording), tags quick-add |
| Library | Filter bar, sort control, view toggle, grouped meeting list with status badges, bulk-action bar, trash access |
| Meeting detail | Header (title, date, tags, project, star), audio player with waveform, tabs: Live Draft, Final Transcript, Speakers, Details, Files. Side panel for search-in-transcript and markers |
| Global search | Search box with filter chips, result list with snippets and jump-to-timestamp |
| Speakers | Speaker library (opt-in) with names, sample clips and usage across meetings |
| Settings | Sections listed in 4.10 |
| Job queue | Active, queued and completed transcription/diarization jobs with progress, pause, cancel and retry |

### 5.3 UX requirements

- Light, dark and system themes. Adjustable density and font size.
- Full keyboard navigation and shortcuts (a shortcut cheat sheet is available in-app).
- Responsive layout down to a small window size, remembered window position and size.
- Virtualized lists so long transcripts (several hours) and large libraries scroll smoothly.
- Empty states, skeleton loaders, clear error messages with a next action, and non-blocking toasts.
- Accessibility: semantic markup, visible focus, sufficient contrast, screen-reader labels, and respect for reduced-motion settings.
- The recording indicator must always be unmistakable (color, icon, tray state and window title).
- First-run onboarding: choose the data folder, test microphone and system audio, download or select a model, explain privacy.

## 6. Non-Functional Requirements

- **NFR-1 Non-invasive capture** (unchanged from V1): shared mode only, no routing or default-device changes.
- **NFR-2 Capture isolation:** capture threads run independently of transcription, diarization, database and UI work. Zero tolerance for capture dropouts caused by processing load.
- **NFR-3 Responsiveness:** UI interactions under 100 ms, with no main-thread blocking. Meeting open under 500 ms for a 2-hour meeting.
- **NFR-4 Resource budget:** Orca must adapt to the available CPU cores, system memory, storage, and optional accelerator. It must provide a conservative CPU-only mode for lower-spec systems, avoid assuming a fixed RAM or VRAM capacity, and expose model/resource presets so users can trade speed, memory, and quality. Live preview must degrade or pause before capture is affected.
- **NFR-5 Privacy:** no telemetry by default, no network access required for any core function, no audio or text ever leaves the device. Any optional network use (such as model download) is initiated by the user and clearly shown.
- **NFR-6 Reliability:** survive crashes, power loss, device changes and full disks without destroying original audio. All long operations are resumable.
- **NFR-7 Data integrity:** checksums for audio files, transactional database writes, schema versioning and migrations with backups.
- **NFR-8 Scalability:** library of 1,000+ meetings and individual meetings of 4+ hours.
- **NFR-9 Maintainability:** modular crates and clear interfaces (see section 8), automated tests for storage, search, merge and migration logic.
- **NFR-10 Security:** least-privilege Tauri capabilities and a strict content security policy. Sanitized file paths, and no arbitrary command execution from the frontend.

## 7. Processing Pipeline

```
Capture (mic + loopback, native format) --> crash-safe WAV writer (originals)
        |
        +--> resample to 16 kHz mono --> Silero VAD --> live streaming model
             (one instance per source) --> Live Draft (UI events)

Recording stopped
        |
        v
Job queue (persistent) --> resample --> Silero VAD regions --> final ASR (per source)
        |
        v
Diarization of system audio (Sortformer) --> speaker intervals
        |
        v
Alignment + merge (mic = You, paragraphs by silence gap) --> Transcript version v1
        |
        v
SQLite + FTS5 index update --> Meeting status: Ready
```

Key rules: live preview and final transcription are independent products. The final job always reads the original WAVs, never the live text. Each stage writes its result atomically and records its model, settings and version.

## 8. Technical Architecture

### 8.1 Module boundaries (Rust)

| Module | Responsibility |
| --- | --- |
| audio-capture (platform adapters) | WASAPI mic and loopback today, trait-based so macOS and Linux backends can be added |
| recorder | Timeline sync, chunked writers, pause/resume, device events, crash recovery |
| audio-prep | Resample and downmix native audio to 16 kHz mono f32 for the engine |
| live-asr | Silero VAD gating, streaming sessions per source, one model instance per concurrent stream, event emission |
| asr-engine (trait) | Engine abstraction with a transcribe-cpp implementation: model and session lifecycle, backend and device selection, VAD sessions, run options (punctuation, vocabulary) |
| diarization | Local diarization of saved system audio, alignment with ASR segments, speaker-level post-processing |
| pipeline / job-queue | Persistent job queue, concurrency limits, retries, resource scheduling |
| transcript-core | Segment model, merge logic, versions, edit layers |
| storage | SQLite access, migrations, FTS5, file layout, folder migration, trash, model registry |
| export | TXT, MD, JSON, SRT, VTT writers |
| app-api (Tauri commands/events) | Thin, typed boundary to the frontend |

### 8.2 Frontend

- React + TypeScript with a typed API layer generated from Rust types (for example specta or ts-rs) to avoid drift.
- State: a server-state cache (TanStack Query) for library and transcript data, a light store (Zustand) for UI state, and Tauri events for live preview and job progress.
- Component library with a design system (tokens for color, spacing and typography) and virtualized lists (TanStack Virtual).
- Waveform rendering from precomputed peak files so long recordings do not decode in the UI.

### 8.3 Diarization approach (recommended)

Prefer a diarization model supported by the selected ASR engine so Orca does not add a second inference runtime without evidence it is needed. The default candidate is Streaming Sortformer (diar\_streaming\_sortformer\_4spk-v2.1), run on the saved system-audio WAV after recording; M0 compares its accuracy, resource use, and runtime with other currently supported candidates, including Multitalker Parakeet and Granite Speech where available. Sortformer outputs speaker activity/intervals that must be aligned with transcript text as described in FR-D4. Do not assume overlapping activity can be represented as multiple speakers on each transcript token; test overlap cases and let users correct assignments. Because microphone and system streams are separate, diarization initially resolves only the remote side. Live diarization is not a V2 requirement.

### 8.4 Adaptive resource scheduling

- During recording: live preview uses an adaptive CPU-first schedule and only enables an accelerator when it is available and does not interfere with capture. Model size, quantization, concurrency, and VAD usage must adapt to the system's measured resources. On low-memory systems, use one shared model instance, smaller models, lower quantization, or disable live preview while keeping capture active.
- After recording: final transcription uses the best supported backend available on the current system, with CPU as the required fallback. Jobs run sequentially or with bounded concurrency based on measured resources; no discrete GPU, CUDA device, or fixed VRAM amount is required.
- Performance and memory targets must be measured across representative CPU-only, integrated-graphics, and discrete-GPU systems in M0 rather than tied to one baseline machine.
- Heavy jobs wait while recording is active (configurable) and can pause when the system is under load or on battery power.

### 8.5 Database schema (outline)

| Table | Key fields |
| --- | --- |
| meetings | id, title, notes, project\_id, started\_at, ended\_at, duration\_ms, active\_duration\_ms, status, starred, deleted\_at, app\_version |
| recording\_sources | meeting\_id, source (mic/system), device\_name, file\_path, sample\_rate, channels, size\_bytes, checksum |
| capture\_events | meeting\_id, time\_ms, type (pause, resume, device\_change, gap, error), detail |
| transcript\_versions | id, meeting\_id, kind (live, final, edited), engine, model, settings\_json, language, created\_at, is\_current |
| segments | id, version\_id, source, speaker\_id, start\_ms, end\_ms, text, original\_text, confidence, is\_edited |
| speakers | id, meeting\_id, label, display\_name, color, library\_speaker\_id, talk\_time\_ms |
| speaker\_library | id, name, embedding blob, created\_at (opt-in) |
| tags, meeting\_tags | id, name, color / meeting\_id, tag\_id |
| projects | id, name, color |
| markers | id, meeting\_id, time\_ms, note |
| jobs | id, meeting\_id, type, status, progress, error, attempts, created\_at |
| segments\_fts (FTS5) | text, speaker, title, notes, tags, with triggers keeping it in sync |
| settings | key, value |

The database stays rebuildable from per-meeting metadata and transcript JSON files on disk.

### 8.6 Suggested directory layout

```
<DataRoot>/
|-- database/meetings.db
|-- recordings/<meeting_id>/ (microphone.wav, system.wav, peaks, metadata.json)
|-- transcripts/<meeting_id>/ (versions as JSON, exports)
|-- models/ (whisper/, diarization/)
|-- trash/
`-- backups/
```

### 8.7 Engine research and alternatives

The provisional engine choice is based on the [transcribe.cpp repository](https://github.com/handy-computer/transcribe.cpp) and [transcribe-cpp crate docs](https://docs.rs/transcribe-cpp), but must be revalidated against the exact release and models selected for M0. Catalog size, model support, APIs, backend support, and licensing can change; do not treat a model-family count or an unpinned crate version as a stable product guarantee.

| Claim in the brief | Finding | Effect on this PRD |
| --- | --- | --- |
| transcribe.cpp runs multiple model families from GGUF on ggml | Verified for the checked repository; exact catalog and supported roles must be rechecked for the pinned release | Baseline candidate; validate catalog and models in M0 |
| It replaces whisper.cpp | Partly: it is a separate project, and Whisper is one family it runs | whisper.cpp dropped from the stack, Whisper models stay selectable |
| Rust bindings exist | Verified; exact crate version, native build requirements, and supported backends depend on the release and target | Pin and validate the selected version; retain the engine boundary |
| Native Silero VAD | Verified with a caveat: Silero VAD is loaded as its own model file and used through a VAD session, it is not built in without one | VAD model added to the model catalog |
| One pipeline, no ONNX | ASR, VAD, and diarization roles are available for supported models; exact model/API support varies | Prefer one runtime, but add another only if M0 justifies it |
| Streaming and batch models in one place | Streaming support and model concurrency behavior are engine- and version-specific | Verify the pinned API and resource behavior; see FR-T6a |
| Live pane with fixed 5-second chunks | Works as a fallback; native streaming APIs exist and avoid cutting words at chunk edges | FR-T5 prefers native streaming |
| Live model: Moonshine Streaming or parakeet-tdt-0.6b | Moonshine Streaming is listed with streaming; the Parakeet family lists streaming modes, but how well each specific variant streams is untested | M0 benchmark |
| Final pass re-transcribes VAD-bounded regions | Supported by the VAD session and batch run APIs; punctuation and number formatting are run options on supporting models | FR-T8 |
| Optional GPU acceleration | CPU is the required baseline; Vulkan/CUDA support and device selection are optional capabilities validated per system, with automatic CPU fallback | FR-T16, M0 benchmark |
| Sortformer later, on the microphone stream | Changed: the multi-person problem is on the system stream, the model supports 4 speakers, and diarization was chosen as a V2 feature | FR-D2, D3 |
| A silence gap over 1.5 seconds in the mic stream means a new speaker | Changed: a pause is not a speaker change; the microphone is already labeled You | Used for paragraphing only (FR-D5) |

Other facts from the sources: the engine requires 16 kHz mono input, and custom vocabulary works only on models that support it (FR-V7). Claims about specific language coverage were not verified and are in the open questions.

#### WhisperLiveKit evaluation

[WhisperLiveKit (WLK)](https://github.com/QuentinFuxa/WhisperLiveKit) is evaluated as a source of design and benchmark ideas, not as an adoption or porting decision. It is a Python speech-processing project with its own server and backend/dependency choices; bundling it as a sidecar would add packaging, lifecycle, local-IPC, update, and model-distribution work. Orca should not add that runtime unless M0 demonstrates a material capability or quality advantage that justifies the cost.

Useful ideas to evaluate or apply independently:

- Compare stable-text policies such as LocalAgreement with native streaming behavior. SimulStreaming/AlignAtt is model-dependent and must not be assumed to work with every engine.
- Preserve the distinction between provisional live hypotheses and finalized transcript segments; update or replace interim text instead of treating every hypothesis as permanent.
- Keep VAD-gated processing and benchmark it against the selected engine's native VAD path.
- Use Sortformer as a diarization candidate, but test overlapping speech and the mapping from speaker activity to transcript tokens; diarization output does not guarantee multi-speaker labels per token.
- Recheck current WLK and transcribe.cpp model catalogs during M0. WLK's current documentation marks its Diart backend deprecated; this does not establish that Orca's planned transcribe.cpp, Silero VAD, or Sortformer choices are deprecated.

Do not adopt WLK's FastAPI/WebSocket interfaces, browser UI, or full Python dependency stack as product requirements. If a Python sidecar is tested in a throwaway proof of concept, keep it local-only, use bounded IPC, and measure its startup, memory, packaging, and offline behavior. The final Orca interface should remain behind the engine boundary and must not expose an unauthenticated service to the network.

## 9. Performance and Quality Targets

### 9.1 Hardware-tier targets

| Metric | Target |
| --- | --- |
| Live preview latency | Under 5 seconds from speech to text; M0 records p50 and p95 latency |
| Final transcription speed | A usable CPU-only path is required; performance targets are measured by hardware tier and model preset in M0 rather than requiring a GPU |
| Diarization speed | At least 3x real-time on CPU |
| Capture dropouts | 0 during a 2-hour recording with live preview enabled |
| Global search | Under 200 ms for 1,000 meetings |
| Folder migration | Resumable, verified, with progress for libraries over 50 GB |

### 9.2 Quality targets

- Diarization: correct speaker count in at least 80 percent of test meetings with 2 to 4 remote speakers, measured against a small internal test set.
- Final transcript accuracy: measured as word error rate on a fixed internal sample set to compare models and prevent regressions.

These targets are starting hypotheses and should be validated in the spikes before they become hard acceptance criteria. M0 also measures peak memory, CPU use, model startup time, processing backlog over long sessions, and capture dropouts while both audio sources are recorded. Live ASR must meet the latency target without an unbounded queue or degrading capture; final-pass real-time factor alone is not a sufficient measure of live usability. Benchmark a CPU-only Windows baseline, with integrated and discrete graphics as optional tiers. Verify offline processing after models have been installed.

## 10. Acceptance Criteria

| ID | Criterion |
| --- | --- |
| V2-01 | Live preview text appears during recording and can be copied (all, last N minutes, selection) without interrupting capture |
| V2-02 | A final transcript is generated automatically after stop and appears in its own tab, separate from the live draft |
| V2-03 | Remote speakers are separated into at least two distinct labels in a multi-speaker test meeting |
| V2-04 | Speakers can be renamed, merged and reassigned, and changes persist and update search results |
| V2-05 | Data folder can be changed with migration, verified by checksum, with no data loss |
| V2-06 | Global search returns correct snippets and opens the meeting at the matching timestamp |
| V2-07 | Library can be filtered by date, tag, project, status and speaker, and sorted by at least five fields |
| V2-08 | Meetings carry user metadata (title, tags, project, notes, markers) and automatic metadata (devices, models, language, duration) |
| V2-09 | Transcript edits are non-destructive, with revert and version history |
| V2-10 | Clicking a segment plays the corresponding audio, and the playing segment is highlighted |
| V2-11 | Export works for TXT, Markdown, JSON, SRT and VTT |
| V2-12 | A simulated crash during recording yields a recoverable recording on next launch |
| V2-13 | Unplugging the microphone during a recording does not stop the recording, and the gap is logged |
| V2-14 | All V1 acceptance criteria (AC-01 to AC-15) still pass, including microphone use in Meet and Teams |
| V2-15 | No network access is required for recording, transcription, diarization or search |

### Essential end-to-end test

1. Join a Google Meet call with at least two remote participants.
2. Start recording, add a title and a tag, and drop a marker during the call.
3. Watch the live preview and copy the last 2 minutes of text.
4. Unplug and replug a headset mid-call and confirm recording continues.
5. Stop the recording, then confirm the final-transcript job starts automatically.
6. Open the meeting: check the Final Transcript tab, the distinct remote speakers and the synchronized audio.
7. Rename Remote 1 and Remote 2, correct a misheard word, and confirm the edit is versioned.
8. Search for a phrase from the meeting in the global search, and jump to the right moment.
9. Change the data folder, migrate, and confirm everything still opens.
10. Export as Markdown, SRT and JSON. Repeat with Microsoft Teams.

## 11. Milestones

| Milestone | Scope | Outcome |
| --- | --- | --- |
| M0: Spikes | Compare transcribe.cpp as the baseline with selected streaming policies/models and, only where useful, alternative runtimes such as WLK. On representative Windows CPU-only hardware (plus optional integrated/discrete graphics), measure live p50/p95 latency, accuracy, peak memory, CPU use, startup, backlog growth, final-pass speed, diarization including overlap cases, VAD behavior, language coverage, offline operation, and capture dropouts. Record exact engine/model versions, licenses, and packaging implications. | Evidence-based engine/model decision, streaming policy, adaptive presets, and hardware-tier targets; no sidecar commitment without measured justification |
| M1: Foundation | New storage layer, schema, migrations, V1 data migration, configurable data folder, typed Tauri API | Stable data backbone |
| M2: Capture hardening | Crash-safe writers, hot-swap, markers, level meters, disk guard, hotkeys, tray | Reliable recording |
| M3: Transcription pipeline | Job queue, model manager, final transcription with VAD, versions, retry/resume | Final transcripts |
| M4: Live preview | Rolling live ASR, Live Draft panel, copy actions, load-shedding behavior | Instant preview |
| M5: Diarization | Diarization job, speaker panel, rename/merge/reassign, speaker library (opt-in) | Labeled speakers |
| M6: Search and library | FTS5 index, global and in-transcript search, filters, sorting, grouping, tags, projects, trash | Findable meetings |
| M7: Viewer and editor | Audio-synced playback, waveform, editing, find and replace, custom vocabulary | Correctable transcripts |
| M8: UI redesign | Design system, navigation, themes, onboarding, accessibility, empty/error states | Polished experience |
| M9: Export and hardening | All export formats, backup/import, storage dashboard, performance tuning, end-to-end tests | V2 release candidate |

M0 and M1 should come first. M2 to M4 can overlap with the UI work in M8 once the API boundary is stable.

## 12. Risks and Mitigations

| Risk | Impact | Mitigation |
| --- | --- | --- |
| Limited system resources | Live preview and meeting apps compete for CPU, memory, storage, and optional accelerator resources | Hardware-aware presets, CPU-only mode, bounded concurrency, smaller models, graceful preview degradation, and early benchmarks across hardware tiers |
| transcribe.cpp APIs, catalog, and backend support evolve | API or model-format changes break the build, or an assumed model/backend is unavailable on Windows | Validate the exact release and model in M0, pin crate/model versions, keep the engine behind the asr-engine boundary, and retain a tested fallback |
| A Python ASR sidecar adds deployment and lifecycle complexity | Larger and harder-to-update installation, local-service exposure, or offline/runtime failures | Do not adopt WLK as a runtime by default; require measured M0 benefits before a sidecar decision, and validate packaging, IPC, security, and offline operation in a separate PoC |
| Optional Windows accelerator support varies by machine | Inconsistent acceleration or slow final transcription | Treat CPU as required, detect capabilities at runtime, use only validated optional backends, and benchmark CPU-only, integrated-graphics, and discrete-GPU tiers in M0 |
| Sortformer supports 4 speakers | Wrong or merged labels in larger meetings | Warn in the UI, manual correction tools, compare alternative diarization models in M0 |
| Diarization accuracy with overlapping or similar voices | Wrong speaker labels | Manual correction tools, expected-speaker count hint, re-run option, clear Auto-detected labeling |
| Live and final transcripts differ noticeably | User confusion | Clear Draft labeling, final transcript as the default view after processing |
| Engine concurrency limits serialize or reject work while a stream is active | Live preview or final jobs stall or fail | Verify the pinned engine behavior, bound queues, schedule work without blocking capture, and test cancellation and resource release |
| Language coverage differs by model | Poor transcripts outside the supported languages | Language question in section 13, per-model language labels in the catalog |
| Data folder migration failure | Data loss | Copy-verify-confirm flow, resumable, never auto-delete the source |
| Schema changes break V1 data | Lost recordings | Pre-migration backup, tested migration path, rebuild-from-disk tool |
| Scope size | Delayed release | Milestone ordering, stretch goals (saved searches, typo tolerance, retention rules, speaker library) cut first |

## 13. Open Questions

1. Which languages must Orca support in V2: English only, or others (for example Hindi or mixed-language speech)? This decides which current streaming and final-transcription models are eligible for M0.
2. Is the Sortformer 4-speaker limit acceptable for your meetings, or should larger meetings use a different, slower diarization model?
3. Which optional Windows accelerator backends should be enabled after CPU-only behavior is validated? M0 decides per hardware tier; no GPU backend is required for core functionality.
4. Is the cross-meeting speaker library worth keeping in V2 if it needs an extra embedding model, or should it move to V2.1?
5. Should audio compression (FLAC) be offered as a default storage option to reduce disk use?
6. Is an installer plus auto-update in scope for V2, or only a portable build?

## 14. Deferred to Later Versions

Local AI features (summaries, action items, chat over meetings), calendar integration, automatic meeting detection, macOS and Linux releases, cloud sync, collaboration, and per-application audio capture.
