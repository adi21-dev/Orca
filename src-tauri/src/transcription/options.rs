use anyhow::{Context, Result, ensure};
use transcribe_cpp::{Itn, Pnc, RunOptions, TimestampKind};

pub(crate) const MAX_VOCABULARY_ITEMS: usize = 200;
pub(crate) const MAX_VOCABULARY_ITEM_CHARS: usize = 64;
const MAX_LANGUAGE_CHARS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Preset {
    Fast,
    #[default]
    Balanced,
    Accurate,
}

impl Preset {
    // Bound each independent source and leave CPU time for the recorder.
    pub(super) fn threads(self, logical: usize, live: bool) -> i32 {
        let budget = logical.saturating_sub(1).max(1);
        let cap = match self {
            Self::Fast => 6,
            Self::Balanced => 4,
            Self::Accurate => 6,
        };
        let total = budget.min(cap);
        if live {
            (total / 2).max(1) as i32
        } else {
            total as i32
        }
    }

    pub(super) fn final_seconds(self) -> usize {
        match self {
            Self::Fast => 10,
            Self::Balanced => 20,
            Self::Accurate => 30,
        }
    }
}

/// User-facing transcription options. `language` is the already-resolved hint
/// (meeting language, else the global setting); `None` means automatic.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TranscriptionSettings {
    #[serde(default)]
    pub preset: Preset,
    pub punctuation: bool,
    pub language: Option<String>,
    pub vocabulary: Vec<String>,
}

impl Default for TranscriptionSettings {
    fn default() -> Self {
        Self {
            preset: Preset::default(),
            punctuation: true,
            language: None,
            vocabulary: Vec::new(),
        }
    }
}

/// What a loaded model can honor. Options it cannot honor are left at defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ModelSupport {
    pub pnc: bool,
    pub itn: bool,
    pub vocabulary: bool,
    pub word_timestamps: bool,
    pub languages: Vec<String>,
}

pub(crate) fn validate_vocabulary(items: Vec<String>) -> Result<Vec<String>> {
    let items: Vec<String> = items
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    ensure!(
        items.len() <= MAX_VOCABULARY_ITEMS,
        "vocabulary can contain at most {MAX_VOCABULARY_ITEMS} terms"
    );
    ensure!(
        items
            .iter()
            .all(|item| item.chars().count() <= MAX_VOCABULARY_ITEM_CHARS),
        "each vocabulary term can be at most {MAX_VOCABULARY_ITEM_CHARS} characters"
    );
    Ok(items)
}

pub(crate) fn validate_language(language: Option<String>) -> Result<Option<String>> {
    let Some(language) = language.map(|value| value.trim().to_string()) else {
        return Ok(None);
    };
    if language.is_empty() {
        return Ok(None);
    }
    ensure!(
        language.chars().count() <= MAX_LANGUAGE_CHARS
            && language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-'),
        "language code is not valid"
    );
    Ok(Some(language))
}

/// Parses the stored `custom_vocabulary` setting (a JSON array of strings).
pub(crate) fn vocabulary_from_json(raw: Option<&str>) -> Result<Vec<String>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let items: Vec<String> =
        serde_json::from_str(raw).context("custom vocabulary is not a JSON array of strings")?;
    validate_vocabulary(items)
}

/// Maps user settings onto `RunOptions`, setting only what the model supports.
pub(crate) fn run_options(settings: &TranscriptionSettings, support: &ModelSupport) -> RunOptions {
    let mut options = RunOptions::default();
    if support.pnc {
        options.pnc = if settings.punctuation {
            Pnc::On
        } else {
            Pnc::Off
        };
    }
    if support.itn {
        options.itn = Itn::On;
    }
    options.language = settings
        .language
        .as_ref()
        .filter(|language| support.languages.contains(language))
        .cloned();
    if support.vocabulary && !settings.vocabulary.is_empty() {
        options.vocabulary = settings.vocabulary.clone();
    }
    if support.word_timestamps {
        options.timestamps = TimestampKind::Word;
    }
    options
}

/// The options that affect output, for the checkpoint identity hash.
pub(crate) fn identity_json(settings: &TranscriptionSettings) -> serde_json::Value {
    serde_json::json!({
        "preset": settings.preset,
        "punctuation": settings.punctuation,
        "language": settings.language,
        "vocabulary": settings.vocabulary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_support() -> ModelSupport {
        ModelSupport {
            pnc: true,
            itn: true,
            vocabulary: true,
            word_timestamps: true,
            languages: vec!["en".into(), "de".into()],
        }
    }

    #[test]
    fn vocabulary_trims_drops_blanks_and_enforces_limits() {
        let items = validate_vocabulary(vec![" Orca ".into(), "  ".into(), "Tauri".into()])
            .expect("valid vocabulary");
        assert_eq!(items, ["Orca", "Tauri"]);
        assert!(validate_vocabulary(vec!["x".repeat(65)]).is_err());
        assert!(validate_vocabulary(vec!["x".repeat(64)]).is_ok());
        assert!(validate_vocabulary(vec!["a".into(); 201]).is_err());
        assert!(validate_vocabulary(vec!["a".into(); 200]).is_ok());
    }

    #[test]
    fn vocabulary_json_must_be_an_array_of_strings() {
        assert_eq!(
            vocabulary_from_json(None).expect("none"),
            Vec::<String>::new()
        );
        assert_eq!(
            vocabulary_from_json(Some(r#"["Orca"]"#)).expect("array"),
            ["Orca"]
        );
        assert!(vocabulary_from_json(Some(r#"{"Orca":1}"#)).is_err());
        assert!(vocabulary_from_json(Some("[1]")).is_err());
    }

    #[test]
    fn language_is_trimmed_and_rejects_unsafe_codes() {
        assert_eq!(
            validate_language(Some(" de ".into())).expect("de"),
            Some("de".into())
        );
        assert_eq!(validate_language(Some("  ".into())).expect("blank"), None);
        assert!(validate_language(Some("en;DROP".into())).is_err());
    }

    #[test]
    fn options_follow_model_support_and_settings() {
        let settings = TranscriptionSettings {
            preset: Preset::default(),
            punctuation: false,
            language: Some("de".into()),
            vocabulary: vec!["Orca".into()],
        };
        let options = run_options(&settings, &full_support());
        assert_eq!(options.pnc, Pnc::Off);
        assert_eq!(options.itn, Itn::On);
        assert_eq!(options.language.as_deref(), Some("de"));
        assert_eq!(options.vocabulary, ["Orca"]);
        assert_eq!(options.timestamps, TimestampKind::Word);
    }

    #[test]
    fn unsupported_options_stay_at_defaults() {
        let settings = TranscriptionSettings {
            preset: Preset::default(),
            punctuation: false,
            language: Some("fr".into()),
            vocabulary: vec!["Orca".into()],
        };
        let options = run_options(&settings, &ModelSupport::default());
        assert_eq!(options.pnc, Pnc::Default);
        assert_eq!(options.itn, Itn::Default);
        assert_eq!(options.language, None);
        assert!(options.vocabulary.is_empty());
        assert_eq!(options.timestamps, TimestampKind::Auto);
    }

    #[test]
    fn resource_caps_scale_down_on_small_cpus() {
        for (profile, cap, seconds) in [
            (Preset::Fast, 6, 10),
            (Preset::Balanced, 4, 20),
            (Preset::Accurate, 6, 30),
        ] {
            assert_eq!(profile.threads(1, true), 1);
            assert_eq!(profile.threads(2, false), 1);
            assert_eq!(profile.threads(16, true), cap / 2);
            assert_eq!(profile.threads(16, false), cap);
            assert_eq!(profile.final_seconds(), seconds);
        }
    }

    #[test]
    fn identity_changes_with_each_output_affecting_option() {
        let base = TranscriptionSettings::default();
        let changed = [
            TranscriptionSettings {
                preset: Preset::Accurate,
                ..base.clone()
            },
            TranscriptionSettings {
                punctuation: false,
                ..base.clone()
            },
            TranscriptionSettings {
                language: Some("en".into()),
                ..base.clone()
            },
            TranscriptionSettings {
                vocabulary: vec!["Orca".into()],
                ..base.clone()
            },
        ];
        for settings in changed {
            assert_ne!(identity_json(&base), identity_json(&settings));
        }
    }
}
