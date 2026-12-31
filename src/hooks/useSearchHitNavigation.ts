import { useEffect, type RefObject } from "react";
import type { RecordingPlayerHandle } from "../RecordingPlayer";
import { useAppContext, useMeetingsState, useTranscriptState } from "../state/AppStoresContext";

/** After opening a meeting from a search result, seek the player and scroll to the matching segment. */
export function useSearchHitNavigation(playerRef: RefObject<RecordingPlayerHandle | null>) {
  const { stores } = useAppContext();
  const selectedMeetingId = useMeetingsState((s) => s.selectedMeetingId);
  const pendingSearchHit = useMeetingsState((s) => s.pendingSearchHit);
  const detail = useTranscriptState((s) => s.transcriptDetail);

  useEffect(() => {
    if (
      !pendingSearchHit ||
      pendingSearchHit.meeting_id !== selectedMeetingId ||
      detail?.meeting_id !== pendingSearchHit.meeting_id
    ) {
      return;
    }

    const { source: hitSource, start_ms: startMs } = pendingSearchHit;
    // Marker hits carry no source; seek the audio source the transcript was recorded from.
    const source = hitSource ?? primarySource(detail.segments);
    if (startMs !== null && (source === "microphone" || source === "system")) {
      playerRef.current?.seek(source, startMs);
    }
    stores.meetings.setState({ pendingSearchHit: null });
  }, [pendingSearchHit, selectedMeetingId, detail, playerRef, stores]);
}

function primarySource(segments: { source: string }[]): "microphone" | "system" | null {
  if (segments.some((segment) => segment.source === "microphone")) return "microphone";
  if (segments.some((segment) => segment.source === "system")) return "system";
  return null;
}
