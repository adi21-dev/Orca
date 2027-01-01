import { createStore, type StoreApi } from "zustand/vanilla";
import type {
  AudioDevice,
  MeetingSummaryDto,
  RetranscriptionProgressDto,
  SearchHitDto,
  TranscriptDetailDto,
  TranscriptEvent,
} from "../api/recorder";

export type ActiveView = "studio" | "library" | "search" | "settings";
export type SettingsPage = "General" | "Recording" | "Transcription" | "Storage and privacy" | "Export" | "Appearance" | "Advanced";
export type TranscriptTab = "live" | "final";
export type SpeakerEdit = { source: string; name: string };

export interface RecordingState {
  isRecording: boolean;
  isPaused: boolean;
  isBusy: boolean;
  previewWarning: boolean;
  levels: [number, number];
  markerNote: string;
  markerBusy: boolean;
  isLoadingDevices: boolean;
  deviceError: string | null;
  micDevices: AudioDevice[];
  sysDevices: AudioDevice[];
  selectedMic: string;
  selectedSys: string;
  /** Incremented when the backend reports a stop; used to detect failures during start. */
  failureCount: number;
}

export interface MeetingsState {
  meetings: MeetingSummaryDto[];
  selectedMeetingId: string | null;
  pendingSearchHit: SearchHitDto | null;
  waveformSearchHit: SearchHitDto | null;
  editingTitle: boolean;
  titleDraft: string;
  savingTitle: boolean;
  isRetranscribeOpen: boolean;
  retranscribeProgress: RetranscriptionProgressDto | null;
}

export type TranscriptEdit = { segmentId: number; before: string; after: string | null };
export type EditHistory = { undo: TranscriptEdit[][]; redo: TranscriptEdit[][] };

export interface TranscriptState {
  editHistory: Record<string, EditHistory>;
  transcripts: TranscriptEvent[];
  transcriptDetail: TranscriptDetailDto | null;
  transcriptTab: TranscriptTab | null;
  editingSegment: number | null;
  segmentDraft: string;
  segmentSaving: boolean;
  speakerEdit: SpeakerEdit | null;
  speakerDraft: string;
  speakerSaving: boolean;
  /** Start times of every in-transcript find match, shown as waveform markers. */
  findMatchTimes: { source: string; ms: number }[];
}

export interface UiState {
  activeView: ActiveView;
  settingsPage: SettingsPage;
  error: string | null;
  notice: string | null;
  /** Meeting to open from the recovery notice; cleared whenever the notice changes. */
  recoveredMeetingId: string | null;
  /** Whether a transcription (ASR) model is installed; null until the first check completes. */
  hasTranscriptionModel: boolean | null;
}

export interface AppStores {
  recording: StoreApi<RecordingState>;
  meetings: StoreApi<MeetingsState>;
  transcript: StoreApi<TranscriptState>;
  ui: StoreApi<UiState>;
}

/** Each <App /> instance gets its own stores so separate renders (and tests) do not share state. */
export function createAppStores(): AppStores {
  return {
    recording: createStore<RecordingState>()(() => ({
      isRecording: false,
      isPaused: false,
      isBusy: false,
      previewWarning: false,
      levels: [0, 0],
      markerNote: "",
      markerBusy: false,
      isLoadingDevices: true,
      deviceError: null,
      micDevices: [],
      sysDevices: [],
      selectedMic: "",
      selectedSys: "",
      failureCount: 0,
    })),
    meetings: createStore<MeetingsState>()(() => ({
      meetings: [],
      selectedMeetingId: null,
      pendingSearchHit: null,
      waveformSearchHit: null,
      editingTitle: false,
      titleDraft: "",
      savingTitle: false,
      isRetranscribeOpen: false,
      retranscribeProgress: null,
    })),
    transcript: createStore<TranscriptState>()(() => ({
      editHistory: {},
      transcripts: [],
      transcriptDetail: null,
      transcriptTab: null,
      editingSegment: null,
      segmentDraft: "",
      segmentSaving: false,
      speakerEdit: null,
      speakerDraft: "",
      speakerSaving: false,
      findMatchTimes: [],
    })),
    ui: createStore<UiState>()(() => ({
      activeView: "studio",
      settingsPage: "General",
      error: null,
      notice: null,
      recoveredMeetingId: null,
      hasTranscriptionModel: null,
    })),
  };
}
