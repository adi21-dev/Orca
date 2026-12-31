use crate::storage::Database;
use crate::storage_settings::StorageManager;
use crate::transcription::audio_inputs::AudioInputs;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub(crate) async fn export_meeting_audio(
    app: tauri::AppHandle,
    meeting_id: String,
    mixed: bool,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(folder) = app
            .dialog()
            .file()
            .set_title("Choose audio export folder")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        run(&app, &meeting_id, mixed, &folder.into_path()?)
            .map(|path| Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error: anyhow::Error| format!("Unable to export audio: {error:#}"))
}

fn run(app: &tauri::AppHandle, meeting_id: &str, mixed: bool, folder: &Path) -> Result<PathBuf> {
    let storage = app.state::<StorageManager>();
    let _guard = storage.begin_recording()?;
    let paths = storage.paths()?;
    let db = Database::open(&paths.data_root)?;
    ensure!(
        db.meeting_summaries()?
            .iter()
            .any(|meeting| meeting.meeting_id == meeting_id && meeting.status != "recording"),
        "Meeting is unavailable or still recording"
    );
    let root = paths.recordings.canonicalize()?;
    let meeting_root = crate::storage::meeting_recording_paths_at(&root, meeting_id)?
        .directory
        .canonicalize()?;
    ensure!(
        meeting_root.starts_with(&root),
        "Recording directory is outside storage"
    );
    let saved = db
        .get_recording_source_paths(meeting_id)?
        .into_iter()
        .filter(|(source, _)| matches!(source.as_str(), "microphone" | "system"))
        .filter_map(|(source, path)| {
            path.canonicalize()
                .ok()
                .filter(|p| {
                    p.starts_with(&root)
                        && p.is_file()
                        && p.extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| {
                                ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("flac")
                            })
                })
                .map(|p| (source, p))
        })
        .collect();
    let inputs = AudioInputs::discover(&root, meeting_id, &saved)?;
    inputs.verified_native_identity(|| Ok(()))?;

    let output = folder
        .canonicalize()?
        .join(format!("Orca-audio-{}", uuid::Uuid::new_v4().simple()));
    ensure!(
        !output.starts_with(&root),
        "Choose a folder outside recordings storage"
    );
    fs::create_dir(&output)?;
    let result = if mixed {
        mix(&inputs, &output)
    } else {
        copy_originals(&inputs, &output)
    };
    if let Err(error) = result {
        // This directory was created exclusively for this export.
        for entry in fs::read_dir(&output).into_iter().flatten().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        let _ = fs::remove_dir(&output);
        return Err(error);
    }
    Ok(output)
}

fn copy_originals(inputs: &AudioInputs, output: &Path) -> Result<()> {
    let mut count = 0;
    for (_, source) in inputs.native_files() {
        let mut input = fs::File::open(source)?;
        let name = source.file_name().context("Missing original filename")?;
        let mut dest = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output.join(name))?;
        std::io::copy(&mut input, &mut dest)?;
        count += 1;
    }
    for (source, path) in inputs.playback_inputs() {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("audio");
        let mut input = fs::File::open(&path)?;
        let mut dest = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output.join(format!("{source}-saved.{extension}")))?;
        std::io::copy(&mut input, &mut dest)?;
        count += 1;
    }
    ensure!(count > 0, "No audio sources are available");
    Ok(())
}

fn mix(inputs: &AudioInputs, output: &Path) -> Result<()> {
    let mut mic = inputs.prepare("microphone", output, || Ok(()))?;
    let mut system = inputs.prepare("system", output, || Ok(()))?;
    let mic_len = mic.as_ref().map_or(0, |source| source.len());
    let system_len = system.as_ref().map_or(0, |source| source.len());
    let total = mic_len.max(system_len);
    ensure!(total > 0, "No audio sources are available");
    ensure!(
        total <= (u32::MAX as usize - 64) / 2,
        "Mixed audio exceeds the WAV size limit"
    );
    let mut writer = hound::WavWriter::create(
        output.join("mixed.wav"),
        hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    const BLOCK: usize = 16_000;
    for start in (0..total).step_by(BLOCK) {
        let end = (start + BLOCK).min(total);
        let a = if start < mic_len {
            mic.as_mut().unwrap().read(start, end.min(mic_len))?
        } else {
            Vec::new()
        };
        let b = if start < system_len {
            system.as_mut().unwrap().read(start, end.min(system_len))?
        } else {
            Vec::new()
        };
        for index in 0..end - start {
            let sample = match (a.get(index), b.get(index)) {
                (Some(a), Some(b)) => (a + b) * 0.5,
                (Some(sample), None) | (None, Some(sample)) => *sample,
                (None, None) => 0.0,
            };
            writer.write_sample((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16)?;
        }
    }
    writer.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn mixes_sources_with_unequal_lengths_and_preserves_inputs() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("orca-audio-{}", uuid::Uuid::new_v4().simple()));
        let meeting = root.join("m");
        fs::create_dir_all(&meeting)?;
        let output = root.join("out");
        fs::create_dir(&output)?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut sources = HashMap::new();
        for (source, count, value) in [
            ("microphone", 32_000, 16384i16),
            ("system", 16_000, -16384i16),
        ] {
            let path = meeting.join(format!("{source}.wav"));
            let mut writer = hound::WavWriter::create(&path, spec)?;
            for _ in 0..count {
                writer.write_sample(value)?;
            }
            writer.finalize()?;
            sources.insert(source.to_string(), path);
        }
        let inputs = AudioInputs::discover(&root, "m", &sources)?;
        copy_originals(&inputs, &output)?;
        mix(&inputs, &output)?;
        assert_eq!(
            fs::read(output.join("microphone-saved.wav"))?,
            fs::read(&sources["microphone"])?
        );
        let mut wav = hound::WavReader::open(output.join("mixed.wav"))?;
        assert_eq!(wav.duration(), 32_000);
        let samples = wav.samples::<i16>().collect::<hound::Result<Vec<_>>>()?;
        assert_eq!(samples[100], 0);
        assert!((samples[20_000] - 16_384).abs() <= 1);
        drop(wav);
        for directory in [&output, &meeting] {
            for entry in fs::read_dir(directory)? {
                fs::remove_file(entry?.path())?;
            }
            fs::remove_dir(directory)?;
        }
        fs::remove_dir(root)?;
        Ok(())
    }
}
