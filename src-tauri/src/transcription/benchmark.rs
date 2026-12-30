use super::engine::SpeechModel;
use super::options::TranscriptionSettings;
use super::retranscribe::transcribe_chunk;
use crate::audio::codec::{load_audio_pcm_16k, sha256_file};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: PathBuf,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    model: Input,
    model_license: String,
    audio: Input,
    provenance: String,
    language: String,
    reference: Option<String>,
    #[serde(default)]
    preset: super::options::Preset,
}

impl Input {
    fn verified_path(&self, directory: &Path) -> Result<PathBuf> {
        let path = directory.join(&self.path);
        anyhow::ensure!(
            sha256_file(&path)?.eq_ignore_ascii_case(&self.sha256),
            "input checksum mismatch for {}",
            path.display()
        );
        Ok(path)
    }
}

pub(crate) fn run(manifest: &Path) -> Result<String> {
    let inputs: Manifest =
        serde_json::from_slice(&std::fs::read(manifest)?).context("invalid benchmark manifest")?;
    anyhow::ensure!(
        [&inputs.provenance, &inputs.model_license, &inputs.language]
            .iter()
            .all(|value| !value.trim().is_empty()),
        "audio provenance, model license and reference language are required"
    );
    let directory = manifest.parent().context("manifest needs a directory")?;
    let audio = inputs.audio.verified_path(directory)?;
    let weights = inputs.model.verified_path(directory)?;
    let start = Instant::now();
    let pcm = load_audio_pcm_16k(&audio)?;
    anyhow::ensure!(!pcm.is_empty(), "audio is empty");
    let preparation = start.elapsed();
    let start = Instant::now();
    let model = SpeechModel::load(&weights, true)?;
    let settings = TranscriptionSettings {
        preset: inputs.preset,
        ..Default::default()
    };
    let chunk_samples = settings.preset.final_seconds() * 16_000;
    let mut session = model.session(None, &settings)?;
    let load = start.elapsed();
    let cpu_before = process_cpu_seconds();
    let start = Instant::now();
    let mut text = Vec::new();
    for (index, chunk) in pcm.chunks(chunk_samples).enumerate() {
        let offset_ms = (index * chunk_samples * 1000 / 16_000) as u64;
        if let Some(chunk) = transcribe_chunk(&mut session, chunk, offset_ms)? {
            text.push(chunk.text);
        }
    }
    let inference = start.elapsed();
    let inference_cpu_seconds = cpu_before
        .zip(process_cpu_seconds())
        .map(|(before, after)| (after - before).max(0.0));
    let audio_seconds = pcm.len() as f64 / 16_000.0;
    let hypothesis = text.join(" ");
    Ok(serde_json::to_string_pretty(&json!({
        "engine": "transcribe-cpp 0.6.0",
        "backend": model.backend(),
        "preset": settings.preset,
        "chunk_samples": chunk_samples,
        "available_logical_cpus": std::thread::available_parallelism().ok().map(usize::from),
        "model_sha256": inputs.model.sha256,
        "model_license": inputs.model_license,
        "audio_sha256": inputs.audio.sha256,
        "provenance": inputs.provenance,
        "reference_language": inputs.language,
        "audio_seconds": audio_seconds,
        "preparation_seconds": preparation.as_secs_f64(),
        "model_load_seconds": load.as_secs_f64(),
        "inference_seconds": inference.as_secs_f64(),
        "inference_cpu_seconds": inference_cpu_seconds,
        "real_time_factor": inference.as_secs_f64() / audio_seconds,
        "peak_working_set_bytes": peak_working_set(),
        "nonempty_regions": text.len(),
        "word_error_rate": inputs.reference.as_deref().and_then(|reference| word_error_rate(reference, &hypothesis)),
    }))?)
}

pub(super) fn word_error_rate(reference: &str, hypothesis: &str) -> Option<f64> {
    let reference = reference.to_lowercase();
    let hypothesis = hypothesis.to_lowercase();
    let reference: Vec<_> = reference.split_whitespace().collect();
    let hypothesis: Vec<_> = hypothesis.split_whitespace().collect();
    if reference.is_empty() {
        return None;
    }
    let mut distances: Vec<_> = (0..=hypothesis.len()).collect();
    for (row, word) in reference.iter().enumerate() {
        let mut diagonal = distances[0];
        distances[0] = row + 1;
        for (column, recognized) in hypothesis.iter().enumerate() {
            let above = distances[column + 1];
            distances[column + 1] = (above + 1)
                .min(distances[column] + 1)
                .min(diagonal + usize::from(word != recognized));
            diagonal = above;
        }
    }
    Some(distances[hypothesis.len()] as f64 / reference.len() as f64)
}

#[cfg(windows)]
fn process_cpu_seconds() -> Option<f64> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // The pseudo-handle is valid for the lifetime of the current process.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    (ok != 0).then(|| (ticks(kernel) + ticks(user)) as f64 / 10_000_000.0)
}

#[cfg(not(windows))]
fn process_cpu_seconds() -> Option<f64> {
    None
}

#[cfg(windows)]
fn peak_working_set() -> Option<usize> {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    counters.cb = std::mem::size_of_val(&counters) as u32;
    // The pseudo-handle belongs to this process. The buffer is sized for the requested structure.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    (ok != 0).then_some(counters.PeakWorkingSetSize)
}

#[cfg(not(windows))]
fn peak_working_set() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn scores_substitutions_insertions_and_deletions() {
        assert_eq!(super::word_error_rate("one two", "ONE two"), Some(0.0));
        assert_eq!(super::word_error_rate("one two", "one three"), Some(0.5));
        assert_eq!(super::word_error_rate("one two", "one"), Some(0.5));
        assert_eq!(
            super::word_error_rate("one two", "one two three"),
            Some(0.5)
        );
        assert_eq!(super::word_error_rate("", "unexpected"), None);
    }
}
