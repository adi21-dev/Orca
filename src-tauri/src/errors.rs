use serde::Serialize;

#[derive(Debug, Clone, Copy)]
pub(crate) enum ErrorCode {
    AudioDevices,
    Recording,
}

impl ErrorCode {
    fn as_str(self) -> &'static str {
        match self {
            Self::AudioDevices => "audio_devices",
            Self::Recording => "recording",
        }
    }

    fn user_message(self) -> &'static str {
        match self {
            Self::AudioDevices => "Unable to access audio devices.",
            Self::Recording => "Unable to complete the recording.",
        }
    }
}

#[derive(Debug, Serialize)]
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
    use super::{CommandError, ErrorCode};

    #[test]
    fn maps_error_to_stable_user_safe_response() {
        let error = CommandError::from_error(
            ErrorCode::Recording,
            "test_operation",
            "private technical detail",
        );

        assert_eq!(error.code, "recording");
        assert_eq!(error.message, "Unable to complete the recording.");
    }
}
