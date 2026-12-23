use std::path::Path;
use transcribe_cpp::{Backend, Model, ModelOptions, Role, RunOptions, Session};

pub(super) use transcribe_cpp::CancelToken;

pub(super) struct SpeechModel(Model);

impl SpeechModel {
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

    pub(super) fn session(&self, cancel: Option<&CancelToken>) -> anyhow::Result<SpeechSession> {
        let mut session = self.0.session()?;
        if let Some(cancel) = cancel {
            session.set_cancel_token(cancel);
        }
        Ok(SpeechSession(session))
    }
}

pub(super) trait Recognize {
    fn recognize(&mut self, pcm: &[f32]) -> anyhow::Result<String>;
}

pub(super) struct SpeechSession(Session);

impl Recognize for SpeechSession {
    fn recognize(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
        Ok(self.0.run(pcm, &RunOptions::default())?.text)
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
        for offset in (0..source.len()).step_by(VAD_WINDOW) {
            let samples = source.read(offset, (offset + VAD_WINDOW).min(source.len()))?;
            let result = session.run(&samples, &transcribe_cpp::VadOptions::default())?;
            let mut regions = Vec::new();
            let mut end_of_previous = 0;
            for region in result.segments {
                let start = usize::try_from(region.start_sample)?.max(end_of_previous);
                let end = usize::try_from(region.end_sample)?.min(samples.len());
                if end <= start {
                    continue;
                }
                split_region(&samples, start, end, max_samples, &mut regions);
                end_of_previous = end;
            }
            plan.extend(
                regions
                    .into_iter()
                    .map(|[start, end]| [offset + start, offset + end]),
            );
        }
    }
    Ok(plans)
}

fn split_region(
    samples: &[f32],
    mut start: usize,
    end: usize,
    limit: usize,
    plan: &mut Vec<[usize; 2]>,
) {
    const WINDOW: usize = 320;
    while end - start > limit {
        let last = start + limit;
        let first = last.saturating_sub(16_000).max(start + limit / 2);
        let boundary = (first..=last)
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
            .unwrap_or(last);
        plan.push([start, boundary]);
        start = boundary;
    }
    plan.push([start, end]);
}

#[cfg(test)]
mod tests {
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
