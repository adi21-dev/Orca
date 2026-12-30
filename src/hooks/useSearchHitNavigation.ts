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

    const { source, start_ms: startMs } = pendingSearchHit;
    if (startMs !== null && (source === "microphone" || source === "system")) {
      playerRef.current?.seek(source, startMs);
      const segment = detail.segments.find(
        (item) => item.source === source && item.start_ms === startMs,
      );
      if (segment) {
        document
          .getElementById(`transcript-segment-${segment.id}`)
          ?.scrollIntoView?.({ block: "center" });
      }
    }
    stores.meetings.setState({ pendingSearchHit: null });
  }, [pendingSearchHit, selectedMeetingId, detail, playerRef, stores]);
}
