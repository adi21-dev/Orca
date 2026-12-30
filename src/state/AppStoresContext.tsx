import { createContext, use, useState, type ReactNode } from "react";
import { useStore } from "zustand";
import { createActions, type AppActions } from "./actions";
import {
  createAppStores,
  type AppStores,
  type MeetingsState,
  type RecordingState,
  type TranscriptState,
  type UiState,
} from "./stores";

interface AppContextValue {
  stores: AppStores;
  actions: AppActions;
}

const AppContext = createContext<AppContextValue | null>(null);

export function AppStoresProvider({ children }: { children: ReactNode }) {
  const [value] = useState<AppContextValue>(() => {
    const stores = createAppStores();
    return { stores, actions: createActions(stores) };
  });
  return <AppContext value={value}>{children}</AppContext>;
}

export function useAppContext(): AppContextValue {
  const value = use(AppContext);
  if (!value) throw new Error("useAppContext must be used within AppStoresProvider");
  return value;
}

export function useRecordingState<T>(selector: (state: RecordingState) => T): T {
  return useStore(useAppContext().stores.recording, selector);
}

export function useMeetingsState<T>(selector: (state: MeetingsState) => T): T {
  return useStore(useAppContext().stores.meetings, selector);
}

export function useTranscriptState<T>(selector: (state: TranscriptState) => T): T {
  return useStore(useAppContext().stores.transcript, selector);
}

export function useUiState<T>(selector: (state: UiState) => T): T {
  return useStore(useAppContext().stores.ui, selector);
}
