use super::options::{ModelSupport, TranscriptionSettings, run_options};
use serde::{Deserialize, Serialize};
use std::path::Path;
use transcribe_cpp::{Backend, Model, ModelOptions, Role, RunOptions, Session, TimestampKind};

pub(super) use transcribe_cpp::CancelToken;

pub(super) struct SpeechModel(Model);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct RecognizedWord {
    pub t0_ms: i64,
    pub t1_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Recognition {
    pub text: String,
    /// Detected language; `None` when a language hint was given.
    pub language: Option<String>,
    pub words: Vec<RecognizedWord>,
}

impl Recognition {
    /// Serialized words shifted by `offset_ms`, or `None` when the model gave no word timings.
    pub(super) fn words_json(&self, offset_ms: u64) -> Option<String> {
        if self.words.is_empty() {
            return None;
        }
        let offset = i64::try_from(offset_ms).unwrap_or(i64::MAX);
        let shifted: Vec<RecognizedWord> = self
            .words
            .iter()
            .map(|word| RecognizedWord {
                t0_ms: word.t0_ms.saturating_add(offset),
                t1_ms: word.t1_ms.saturating_add(offset),
                text: word.text.clone(),
            })
            .collect();
        serde_json::to_string(&shifted).ok()
    }
}

impl ModelSupport {
    fn from_model(model: &Model) -> anyhow::Result<Self> {
        let capabilities = model.capabilities()?;
        Ok(Self {
            pnc: model.supports(transcribe_cpp::Feature::Pnc),
            itn: model.supports(transcribe_cpp::Feature::Itn),
            vocabulary: model.supports(transcribe_cpp::Feature::Vocabulary),
            word_timestamps: matches!(
                capabilities.max_timestamp_kind,
                TimestampKind::Word | TimestampKind::Token
            ),
            languages: capabilities.languages,
        })
    }
}

impl SpeechModel {
    pub(super) fn supports_streaming(&self) -> bool {
        self.0
            .capabilities()
            .map(|capabilities| capabilities.supports_streaming)
            .unwrap_or(false)
    }

    pub(super) fn load(path: &Path, cpu_only: bool) -> anyhow::Result<Self> {
        let options = ModelOptions {
            backend: if cpu_only {
                Backend::Cpu
            } else {
                Backend::Auto
            },
            ..Default::default()
        };
        let model = match Model::load_with(path, &options) {
            Ok(model) => model,
            Err(error) if !cpu_only => {
                tracing::warn!(%error, "automatic backend could not load model, retrying on CPU");
                return Self::load(path, true);
            }
            Err(error) => return Err(error.into()),
        };
        anyhow::ensure!(
            model.roles().contains(Role::Asr),
            "model does not support recognition"
        );
        Ok(Self(model))
    }

    pub(super) fn backend(&self) -> String {
        self.0.backend()
    }

    pub(super) fn session(
        &self,
        cancel: Option<&CancelToken>,
        settings: &TranscriptionSettings,
    ) -> anyhow::Result<SpeechSession> {
        self.session_for(cancel, settings, false)
    }

    pub(super) fn session_for(
        &self,
        cancel: Option<&CancelToken>,
        settings: &TranscriptionSettings,
        live: bool,
    ) -> anyhow::Result<SpeechSession> {
        let logical = std::thread::available_parallelism().map_or(1, usize::from);
        let mut session = self.0.session_with(&transcribe_cpp::SessionOptions {
            n_threads: settings.preset.threads(logical, live),
            ..Default::default()
        })?;
        if let Some(cancel) = cancel {
            session.set_cancel_token(cancel);
        }
        let options = run_options(settings, &ModelSupport::from_model(&self.0)?);
        Ok(SpeechSession { session, options })
    }
}

pub(super) trait Recognize {
    fn recognize(&mut self, pcm: &[f32]) -> anyhow::Result<Recognition>;
}

pub(super) struct SpeechSession {
    session: Session,
    options: RunOptions,
}

impl SpeechSession {
    /// Begins an incremental stream. Only one stream can be active per model at a time.
    pub(super) fn begin_stream(&mut self) -> anyhow::Result<transcribe_cpp::Stream<'_>> {
        Ok(self
            .session
            .stream(&self.options, &transcribe_cpp::StreamOptions::default())?)
    }
}

impl Recognize for SpeechSession {
    fn recognize(&mut self, pcm: &[f32]) -> anyhow::Result<Recognition> {
        let transcript = self.session.run(pcm, &self.options)?;
        let words = transcript
            .words
            .into_iter()
            .map(|word| RecognizedWord {
                t0_ms: word.t0_ms,
                t1_ms: word.t1_ms,
                text: word.text,
            })
            .collect();
        Ok(Recognition {
            text: transcript.text,
            language: transcript.language,
            words,
        })
    }
}

pub(super) fn detect_speech(
    path: &Path,
    sources: [Option<&mut super::audio_inputs::PreparedAudio>; 2],
    cancel: &CancelToken,
    max_samples: usize,
) -> anyhow::Result<[Vec<[usize; 2]>; 2]> {
    let model = Model::load_with(
        path,
        &ModelOptions {
            backend: Backend::Cpu,
            ..Default::default()
        },
    )?;
    anyhow::ensure!(
        model.roles().contains(Role::Vad),
        "model does not support speech detection"
    );
    let mut plans = [Vec::new(), Vec::new()];
    for (source, plan) in sources.into_iter().zip(&mut plans) {
        let Some(source) = source else { continue };
        const VAD_WINDOW: usize = 120 * 16_000;
        let mut session = model.vad_session()?;
        session.set_cancel_token(cancel);
        let mut offset = 0;
        while offset < source.len() {
            let window_end = (offset + VAD_WINDOW).min(source.len());
            let window = source.read(offset, window_end)?;
            let cut = vad_window_cut(&window, window_end == source.len());
            let samples = &window[..cut];
            let result = session.run(samples, &transcribe_cpp::VadOptions::default())?;
            let mut regions = Vec::new();
            let mut end_of_previous = 0;
            for region in result.segments {
                let start = usize::try_from(region.start_sample)?.max(end_of_previous);
                let end = usize::try_from(region.end_sample)?.min(samples.len());
                if end <= start {
                    continue;
                }
                split_region(samples, start, end, max_samples, &mut regions);
                end_of_previous = end;
            }
            plan.extend(
                regions
                    .into_iter()
                    .map(|[start, end]| [offset + start, offset + end]),
            );
            offset += cut;
        }
    }
    Ok(plans)
}

/// Number of samples of `window` to analyze before the next VAD window starts. Non-final windows
/// end at the quietest frame of their last second so speech is not cut at a fixed boundary.
fn vad_window_cut(window: &[f32], is_final: bool) -> usize {
    const SEARCH_SAMPLES: usize = 16_000;
    if is_final || window.len() <= SEARCH_SAMPLES {
        return window.len();
    }
    let last = window.len() - 1;
    quietest_frame(window, window.len() - SEARCH_SAMPLES, last, window.len())
}

/// Start of the quietest 320-sample frame whose start lies in `first..=last`.
fn quietest_frame(samples: &[f32], first: usize, last: usize, end: usize) -> usize {
    const WINDOW: usize = 320;
    (first..=last)
        .step_by(WINDOW)
        .min_by(|a, b| {
            let energy = |offset| {
                samples[offset..offset + WINDOW.min(end - offset)]
                    .iter()
                    .map(|sample| sample * sample)
                    .sum::<f32>()
            };
            energy(*a).total_cmp(&energy(*b))
        })
        .unwrap_or(last)
}

fn split_region(
    samples: &[f32],
    mut start: usize,
    end: usize,
    limit: usize,
    plan: &mut Vec<[usize; 2]>,
) {
    while end - start > limit {
        let last = start + limit;
        let first = last.saturating_sub(16_000).max(start + limit / 2);
        let boundary = quietest_frame(samples, first, last, end);
        plan.push([start, boundary]);
        start = boundary;
    }
    plan.push([start, end]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn vad_window_cut_lands_in_quiet_tail_instead_of_window_edge() {
        let mut window = vec![1.0; 120 * 16_000];
        let quiet = window.len() - 8_000;
        window[quiet..quiet + 1_000].fill(0.0);
        let cut = super::vad_window_cut(&window, false);
        assert!((window.len() - 16_000..window.len()).contains(&cut));
        assert!((quiet..quiet + 1_000).contains(&cut));
        assert_eq!(super::vad_window_cut(&window, true), window.len());
    }

    #[test]
    fn splits_long_speech_at_a_quiet_point_without_gaps() {
        let mut pcm = vec![1.0; 130_000];
        pcm[40_000..41_000].fill(0.0);
        let mut plan = Vec::new();
        super::split_region(&pcm, 0, pcm.len(), 48_000, &mut plan);
        assert!((40_000..40_700).contains(&plan[0][1]));
        assert_eq!(plan.first().map(|range| range[0]), Some(0));
        assert_eq!(plan.last().map(|range| range[1]), Some(pcm.len()));
        assert!(
            plan.iter()
                .all(|[start, end]| end - start <= 48_000 && end > start)
        );
        assert!(plan.windows(2).all(|pair| pair[0][1] == pair[1][0]));
    }
}
