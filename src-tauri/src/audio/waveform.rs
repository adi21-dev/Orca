use super::{codec::stream_audio_16k, export::inputs_for_meeting};
use crate::storage_settings::StorageManager;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};
use tauri::Manager;

const BIN_LIMIT: usize = 768;

#[derive(Serialize, Deserialize)]
struct Peaks {
    duration_ms: u64,
    bucket_ms: f64,
    values: Vec<f32>,
}

fn measure(paths: &[PathBuf]) -> Result<Peaks> {
    let mut values = Vec::with_capacity(BIN_LIMIT);
    let mut width = 1600usize; // Start at 100 ms and merge bins as needed.
    let mut samples = 0usize;
    stream_audio_16k(
        paths,
        || Ok(()),
        |buffer| {
            for sample in buffer {
                if samples / width == BIN_LIMIT {
                    for index in 0..BIN_LIMIT / 2 {
                        values[index] = f32::max(values[2 * index], values[2 * index + 1]);
                    }
                    values.truncate(BIN_LIMIT / 2);
                    width *= 2;
                }
                let index = samples / width;
                let value = sample.abs().min(1.0);
                if index == values.len() {
                    values.push(value);
                } else {
                    values[index] = f32::max(values[index], value);
                }
                samples += 1;
            }
            Ok(())
        },
    )?;
    Ok(Peaks {
        duration_ms: (samples as u64).div_ceil(16),
        bucket_ms: width as f64 / 16.0,
        values,
    })
}

fn cached_peaks(
    cache: &Path,
    paths: &[PathBuf],
    verify: impl FnOnce() -> Result<()>,
) -> Result<Peaks> {
    let mut fingerprint = std::collections::hash_map::DefaultHasher::new();
    for path in paths {
        let metadata = fs::symlink_metadata(path)?;
        anyhow::ensure!(metadata.is_file(), "Waveform source is not a regular file");
        (path, metadata.len(), metadata.modified()?).hash(&mut fingerprint);
    }
    let file = cache.join(format!("{:016x}.json", fingerprint.finish()));
    if fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() < 65_536)
        && let Ok(bytes) = fs::read(&file)
        && let Ok(peaks) = serde_json::from_slice(&bytes)
    {
        return Ok(peaks);
    }
    verify()?;
    let peaks = measure(paths)?;
    let temporary = cache.join(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    if fs::write(&temporary, serde_json::to_vec(&peaks)?).is_ok() {
        let _ = crate::storage_settings::atomic_install_new(&temporary, &file);
    }
    let _ = fs::remove_file(temporary);
    Ok(peaks)
}

#[tauri::command]
pub(crate) async fn recording_waveforms(
    app: tauri::AppHandle,
    meeting_id: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<serde_json::Value> {
        let storage = app.state::<StorageManager>();
        let _guard = storage.begin_recording()?;
        let inputs = inputs_for_meeting(&storage.paths()?, &meeting_id)?;
        let saved = inputs.playback_inputs();
        let cache = app.path().app_cache_dir()?.join("waveform-peaks-v1");
        fs::create_dir_all(&cache)?;
        let mut result = serde_json::Map::new();
        let verified = std::cell::Cell::new(false);
        for source in ["microphone", "system"] {
            let paths = inputs
                .native_files()
                .filter(|(key, _)| *key == source)
                .map(|(_, path)| path.to_path_buf())
                .collect::<Vec<_>>();
            let peaks = if paths.is_empty() {
                saved
                    .get(source)
                    .map(|path| cached_peaks(&cache, std::slice::from_ref(path), || Ok(())))
            } else {
                Some(cached_peaks(&cache, &paths, || {
                    if !verified.get() {
                        inputs.verified_native_identity(|| Ok(()))?;
                        verified.set(true);
                    }
                    Ok(())
                }))
            };
            if let Some(peaks) = peaks {
                result.insert(source.to_string(), serde_json::to_value(peaks?)?);
            }
        }
        Ok(result.into())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_waveform_merges_bins_and_reuses_cache() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("orca-wave-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir(&root)?;
        let path = root.join("sample.wav");
        let mut audio = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for frame in 0..16_000 * 80 {
            audio.write_sample(if frame == 0 { i16::MIN } else { 0i16 })?;
        }
        audio.finalize()?;
        let files = [path];
        let peaks = cached_peaks(&root, &files, || Ok(()))?;
        assert_eq!(peaks.duration_ms, 80_000);
        assert_eq!(peaks.bucket_ms, 200.0);
        assert_eq!(peaks.values.len(), 400);
        assert_eq!(peaks.values[0], 1.0);
        let reused = cached_peaks(&root, &files, || anyhow::bail!("cache miss"))?;
        assert_eq!(peaks.values, reused.values);
        for entry in fs::read_dir(&root)? {
            fs::remove_file(entry?.path())?;
        }
        fs::remove_dir(root)?;
        Ok(())
    }
}
