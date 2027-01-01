import { useAppContext, useRecordingState, useUiState } from "../state/AppStoresContext";
import { IconClose } from "./Icons";

export default function StatusBanners() {
  const { actions } = useAppContext();
  const previewWarning = useRecordingState((s) => s.previewWarning);
  const notice = useUiState((s) => s.notice);
  const recoveredMeetingId = useUiState((s) => s.recoveredMeetingId);
  const error = useUiState((s) => s.error);
  const hasModel = useUiState((s) => s.hasTranscriptionModel);
  const noModel = hasModel === false;

  return (
    <>
      {previewWarning && noModel && <div className="orca-banner orca-banner-info" role="status">
        No live model installed. Recording continues; you can re-transcribe the saved recording after installing a model.
      </div>}
      {previewWarning && !noModel && <div className="orca-banner orca-banner-error" role="status">
        Live transcription may be incomplete. You can re-transcribe the saved recording.
      </div>}
      {notice && (
        <div className="orca-banner orca-banner-info" role="status">
          <span>{notice}</span>
          {recoveredMeetingId && (
            <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.selectMeeting(recoveredMeetingId)}>
              Open meeting
            </button>
          )}
          <button
            type="button"
            className="orca-btn orca-btn-sm orca-btn-icon"
            onClick={() => actions.setNotice(null)}
            aria-label="Dismiss notice"
          >
            <IconClose size={14} />
          </button>
        </div>
      )}

      {error && (
        <div className="orca-banner orca-banner-error" role="alert">
          <span>{error}</span>
          {noModel && (
            <button type="button" className="orca-btn orca-btn-sm" onClick={() => actions.openModelSettings()}>
              Download model
            </button>
          )}
          <button
            type="button"
            className="orca-btn orca-btn-sm orca-btn-icon"
            onClick={() => actions.setError(null)}
            aria-label="Dismiss error"
          >
            <IconClose size={14} />
          </button>
        </div>
      )}
    </>
  );
}
