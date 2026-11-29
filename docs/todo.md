# Orca V2 Todo

High-level implementation areas from the [Product Requirements Document](./Product%20Requirements%20Document%20(PRD)%20v2.md).

## 1. Recording and capture

- [ ] Harden microphone and system-audio capture.
- [ ] Add level meters and device hot-swap support.
- [ ] Add crash recovery, disk protection, markers, hotkeys, tray controls, and recording warnings.

## 2. Transcription

- [ ] Add separate live-draft and final-transcript workflows.
- [ ] Add VAD, model management, background processing, progress tracking, retries, and transcript versions.

## 3. Speaker diarization

- [ ] Add local multi-speaker diarization for remote audio.
- [ ] Add speaker renaming, merging, reassignment, splitting, colors, notes, and statistics.
- [ ] Evaluate optional cross-meeting speaker-library support.

## 4. Meeting metadata

- [ ] Add titles, notes, tags, projects, participants, bookmarks, and starred meetings.
- [ ] Store device, model, language, recording-event, file, and processing metadata.

## 5. Search

- [ ] Add global and in-transcript SQLite FTS5 search.
- [ ] Add snippets, highlighting, filters, Boolean queries, and speaker/timestamp navigation.
- [ ] Add incremental index updates and index rebuilding.

## 6. Meeting library

- [ ] Add list/grid views, sorting, filtering, grouping, and status badges.
- [ ] Add projects, tags, bulk actions, Trash, restore, and permanent deletion.

## 7. Transcript viewer and editor

- [ ] Add synchronized audio playback and waveform visualization.
- [ ] Add speaker-aware transcript views, editing, undo/redo, find and replace, and custom vocabulary.
- [ ] Add transcript version history and restoration.

## 8. Export and backup

- [ ] Add TXT, Markdown, JSON, SRT, VTT, and DOCX export.
- [ ] Add audio export, batch export, portable backups, and backup import.

## 9. Storage and settings

- [ ] Add configurable storage locations and safe data migration.
- [ ] Add storage usage tools, retention rules, database repair, and rebuild-from-disk.
- [ ] Add organized settings for audio, recording, transcription, speakers, storage, appearance, export, privacy, and diagnostics.

## 10. UI and user experience

- [ ] Redesign the app around Record, Library, Search, Speakers, and Settings navigation.
- [ ] Add themes, accessibility, keyboard shortcuts, onboarding, responsive layouts, notifications, and a job queue screen.

## 11. Reliability, security, and testing

- [ ] Add persistent resumable jobs and data-integrity checks.
- [ ] Tighten Tauri permissions, content security policy, and file-path validation.
- [ ] Add automated unit, integration, performance, and end-to-end tests.

## 12. Technical foundation and product decisions

- [ ] Introduce modular Rust components and typed frontend/backend APIs.
- [ ] Benchmark transcription, diarization, VAD, language coverage, memory, and GPU backends.
- [ ] Decide language scope, GPU backend, model distribution, compression, DOCX, speaker library, installer, and auto-update scope.

## Suggested implementation order

1. Technology benchmarks and product decisions
2. Storage and database foundation
3. Capture hardening
4. Final transcription and job queue
5. Live transcription
6. Speaker diarization
7. Search and library
8. Transcript viewer and editor
9. UI redesign and settings
10. Export, backup, testing, and release hardening
