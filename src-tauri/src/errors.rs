use serde::Serialize;
use ts_rs::TS;

pub(crate) const AUTOMATIC_RETRY: bool = true;
pub(crate) const MAX_SAFE_RETRIES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryOperation {
    ModelLoading,
    WorkerStartup,
    #[allow(dead_code)]
    WavFinalization,
    #[allow(dead_code)]
    ThreadPanic,
}

pub(crate) fn should_retry(operation: RetryOperation, attempt: usize) -> bool {
    AUTOMATIC_RETRY
        && matches!(
            operation,
            RetryOperation::ModelLoading | RetryOperation::WorkerStartup
        )
        && attempt < MAX_SAFE_RETRIES
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ErrorCode {
    AudioDevices,
    Recording,
    #[allow(dead_code)]
    ModelMissing,
    #[allow(dead_code)]
    ModelCorrupt,
    #[allow(dead_code)]
    ModelIncompatible,
    #[allow(dead_code)]
    InsufficientStorage,
    #[allow(dead_code)]
    Storage,
}

impl ErrorCode {
    fn as_str(self) -> &'static str {
        match self {
            Self::AudioDevices => "audio_devices",
            Self::Recording => "recording",
            Self::ModelMissing => "model_missing",
            Self::ModelCorrupt => "model_corrupt",
            Self::ModelIncompatible => "model_incompatible",
            Self::InsufficientStorage => "insufficient_storage",
            Self::Storage => "storage",
        }
    }

    fn user_message(self) -> &'static str {
        match self {
            Self::AudioDevices => "Unable to access audio devices.",
            Self::Recording => "Unable to complete the recording.",
            Self::ModelMissing => {
                "The Whisper model is missing. Reinstall the application or add the model resource."
            }
            Self::ModelCorrupt => "The Whisper model is corrupt or unreadable.",
            Self::ModelIncompatible => "The Whisper model is incompatible with this application.",
            Self::InsufficientStorage => "Not enough free storage is available for recording.",
            Self::Storage => "Unable to access application storage.",
        }
    }
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/BackendError.ts")]
pub(crate) struct CommandError {
    pub(crate) code: String,
    pub(crate) message: String,
}

impl CommandError {
    pub(crate) fn from_error(
        code: ErrorCode,
        operation: &'static str,
        error: impl std::fmt::Display,
    ) -> Self {
        tracing::error!(target: "orca", operation, error = %error, "operation failed");
        Self {
            code: code.as_str().to_string(),
            message: code.user_message().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandError, ErrorCode, RetryOperation, should_retry};

    #[allow(dead_code)]
    #[test]
    fn retries_only_bounded_startup_failures() {
        assert!(should_retry(RetryOperation::ModelLoading, 0));
        assert!(should_retry(RetryOperation::WorkerStartup, 1));
        assert!(!should_retry(RetryOperation::ModelLoading, 2));
        assert!(!should_retry(RetryOperation::WavFinalization, 0));
        assert!(!should_retry(RetryOperation::ThreadPanic, 0));
    }

    #[test]
    fn maps_error_to_stable_user_safe_response() {
        let error = CommandError::from_error(
            ErrorCode::Recording,
            "test_operation",
            "private technical detail",
        );

        assert_eq!(error.code, "recording");
        assert_eq!(error.message, "Unable to complete the recording.");
        assert!(!error.message.contains("private technical detail"));
    }
}
