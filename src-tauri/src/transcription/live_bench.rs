//! Optional local benchmark. Audio stays on disk and no transcript content is logged.
use super::{benchmark::word_error_rate, engine::SpeechModel, options::TranscriptionSettings};
use crate::audio::codec::{load_audio_pcm_16k, sha256_file};
use anyhow::{Result, ensure};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use transcribe_cpp::{Backend, Model, ModelOptions};

fn directory() -> PathBuf {
    std::env::var_os("ORCA_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/priority-bench"))
}

fn weights(id: &str) -> Result<PathBuf> {
    let catalog: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../model-catalog.json"))?;
    let item = catalog
        .iter()
        .find(|v| v["id"] == id)
        .expect("catalog model");
    let path = directory().join(item["file_name"].as_str().unwrap());
    ensure!(
        sha256_file(&path)? == item["sha256"],
        "model digest mismatch"
    );
    Ok(path)
}

#[test]
#[ignore = "requires local catalog models and synthetic English fixture"]
fn paced_streaming() -> Result<()> {
    let pcm = load_audio_pcm_16k(&directory().join("english.wav"))?;
    for (interval, cpu_only) in [(250, true), (500, true), (1000, true), (250, false)] {
        let path = weights("moonshine-streaming-tiny-q8")?;
        let start = Instant::now();
        let model = SpeechModel::load(&path, cpu_only)?;
        println!("cpu_only={cpu_only} backend={}", model.backend());
        ensure!(model.supports_streaming(), "native streaming unavailable");
        let mut session = model.session_for(None, &TranscriptionSettings::default(), true)?;
        let mut stream = session.begin_stream()?;
        let load = start.elapsed();
        let clock = Instant::now();
        let mut fed = 0;
        let mut first = None;
        let mut previous = String::new();
        let mut revisions = 0;
        let mut worst = Duration::ZERO;
        for chunk in pcm.chunks(16 * interval) {
            fed += chunk.len();
            let due = Duration::from_secs_f64(fed as f64 / 16000.0);
            std::thread::sleep(due.saturating_sub(clock.elapsed()));
            stream.feed(chunk)?;
            let text = stream.text().display();
            worst = worst.max(clock.elapsed().saturating_sub(due));
            if !text.trim().is_empty() {
                first.get_or_insert(clock.elapsed());
                if !text.starts_with(&previous) {
                    revisions += 1;
                }
                previous = text;
            }
        }
        stream.finalize()?;
        let text = stream.text().display();
        let wer = word_error_rate("Please review the meeting notes before Friday.", &text);
        println!(
            "feed={interval}ms load={load:?} first_partial={first:?} worst_delay={worst:?} revisions={revisions} finish={:?} WER={wer:?}",
            clock.elapsed()
        );
        ensure!(!text.trim().is_empty(), "empty output");
        ensure!(
            first.is_some_and(|time| time < Duration::from_secs(5)),
            "missed first partial target"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires local Silero, Sortformer and two synthetic voices"]
fn speech_and_overlap() -> Result<()> {
    let a = load_audio_pcm_16k(&directory().join("english.wav"))?;
    let b = load_audio_pcm_16k(&directory().join("second.wav"))?;
    let cpu = ModelOptions {
        backend: Backend::Cpu,
        ..Default::default()
    };
    let vad = Model::load_with(weights("silero-vad-v6.2")?, &cpu)?;
    let mut detector = vad.vad_session()?;
    let opts = transcribe_cpp::VadOptions::default();
    ensure!(
        detector.run(&vec![0.0; 48_000], &opts)?.segments.is_empty(),
        "speech in silence"
    );
    let start = Instant::now();
    let regions = detector.run(&a, &opts)?.segments;
    println!(
        "Silero speech regions={} time={:?}",
        regions.len(),
        start.elapsed()
    );
    ensure!(!regions.is_empty(), "missed speech");
    ensure!(
        a.len() >= 32000 && b.len() >= 32000,
        "fixtures must each be at least two seconds"
    );
    let model = Model::load_with(weights("sortformer-4spk-v2.1-q8")?, &cpu)?;
    let mut session = model.diarize_session()?;
    for overlap in [0, 16_000] {
        let mut pcm = vec![0.0; 8000];
        let mut truth = Vec::new();
        for _ in 0..3 {
            let base = pcm.len();
            pcm.extend_from_slice(&a);
            let offset = pcm.len() - overlap;
            pcm.resize(offset + b.len(), 0.0);
            for (x, y) in pcm[offset..].iter_mut().zip(&b) {
                *x = (*x + y).clamp(-1.0, 1.0);
            }
            truth.push((base, offset));
            pcm.extend(vec![0.0; 16000]);
        }
        let start = Instant::now();
        let mut stream = session.stream(&transcribe_cpp::DiarizeOptions::default())?;
        let turns = super::retranscribe::stream_diarization(
            &mut stream,
            pcm.len(),
            |s, e| Ok(pcm[s..e].to_vec()),
            || Ok(()),
            |_| Ok(()),
        )?;
        let active = |sample: usize| {
            let ms = (sample / 16) as i64;
            turns
                .iter()
                .filter(|t| t.t0_ms <= ms && t.t1_ms > ms)
                .map(|t| t.speaker_id)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let labels = turns
            .iter()
            .map(|t| t.speaker_id)
            .collect::<std::collections::BTreeSet<_>>();
        let separated = truth
            .iter()
            .filter(|(x, y)| {
                let first = active(x + 16000);
                let second = active(y + 24000);
                first.len() == 1 && second.len() == 1 && first != second
            })
            .count();
        let simultaneous = truth
            .iter()
            .filter(|(_, y)| active(y + 8000).len() > 1)
            .count();
        println!(
            "Sortformer overlap_samples={overlap} labels={labels:?} distinct_pairs={separated}/3 simultaneous_midpoints={simultaneous}/3 elapsed={:?}",
            start.elapsed()
        );
        ensure!(
            separated == 3 && labels.len() == 2,
            "two-voice separation failed"
        );
    }
    Ok(())
}
