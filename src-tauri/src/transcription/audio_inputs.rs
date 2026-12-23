use crate::{audio::codec, storage::meeting_recording_paths_at};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Inventory {
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    source: String,
    file: String,
    size_bytes: u64,
    sha256: String,
}

pub(super) struct AudioInputs {
    native: BTreeMap<String, Vec<(PathBuf, Part)>>,
    saved: HashMap<String, PathBuf>,
}

pub(super) fn inventory_exists(root: &Path, id: &str) -> Result<bool> {
    Ok(meeting_recording_paths_at(root, id)?
        .directory
        .join("native_inventory.json")
        .try_exists()?)
}

impl AudioInputs {
    pub(super) fn playback_inputs(&self) -> HashMap<String, PathBuf> {
        self.saved
            .iter()
            .filter(|(source, _)| !self.native.contains_key(*source))
            .map(|(source, path)| (source.clone(), path.clone()))
            .collect()
    }

    pub(super) fn provenance(&self) -> serde_json::Value {
        let mut result = serde_json::Map::new();
        for source in ["microphone", "system"] {
            if let Some(parts) = self.native.get(source) {
                result.insert(
                    source.into(),
                    serde_json::json!({
                        "kind": "native_wav",
                        "parts": parts.iter().map(|(_, part)| &part.sha256).collect::<Vec<_>>(),
                    }),
                );
            } else if self.saved.get(source).is_some_and(|path| path.is_file()) {
                result.insert(source.into(), serde_json::json!({"kind": "saved_playback"}));
            }
        }
        result.into()
    }

    pub(super) fn discover(
        root: &Path,
        id: &str,
        saved: &HashMap<String, PathBuf>,
    ) -> Result<Self> {
        let meeting = meeting_recording_paths_at(root, id)?;
        let inventory_path = meeting.directory.join("native_inventory.json");
        let mut native = BTreeMap::new();
        match fs::symlink_metadata(&inventory_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(meta) => {
                anyhow::ensure!(
                    meta.is_file() && meta.len() <= 4 * 1024 * 1024,
                    "invalid native WAV inventory"
                );
                let directory = meeting.directory.canonicalize()?;
                anyhow::ensure!(
                    directory.starts_with(root.canonicalize()?),
                    "native WAV directory is outside recordings storage"
                );
                let manifest: Inventory = serde_json::from_slice(&fs::read(inventory_path)?)
                    .context("invalid native WAV inventory")?;
                let mut ordered = BTreeMap::new();
                for part in manifest.parts {
                    let base = match part.source.as_str() {
                        "microphone" => &meeting.microphone_native,
                        "system" => &meeting.system_native,
                        _ => anyhow::bail!("invalid native WAV source"),
                    };
                    let stem = base
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .context("invalid native WAV basename")?;
                    let number = part_number(&part.file, stem)?;
                    let path = directory.join(&part.file);
                    let source = part.source.clone();
                    anyhow::ensure!(
                        ordered.insert((source, number), (path, part)).is_none(),
                        "duplicate native WAV part"
                    );
                }
                for ((source, number), entry) in ordered {
                    let parts: &mut Vec<_> = native.entry(source).or_default();
                    anyhow::ensure!(number == parts.len(), "missing native WAV part");
                    parts.push(entry);
                }
            }
        }
        Ok(Self {
            native,
            saved: saved.clone(),
        })
    }

    pub(super) fn verified_native_identity(
        &self,
        check_cancelled: impl Fn() -> Result<()>,
    ) -> Result<BTreeMap<&str, Vec<&str>>> {
        let mut digests = BTreeMap::new();
        for (source, parts) in &self.native {
            let mut hashes = Vec::new();
            for (path, part) in parts {
                check_cancelled()?;
                let meta = fs::symlink_metadata(path).with_context(|| {
                    format!("native WAV part is unavailable: {}", path.display())
                })?;
                anyhow::ensure!(
                    meta.is_file()
                        && meta.len() == part.size_bytes
                        && codec::sha256_file_with_check(path, &check_cancelled)?
                            .eq_ignore_ascii_case(&part.sha256),
                    "native WAV part failed verification: {}",
                    path.display()
                );
                hashes.push(part.sha256.as_str());
            }
            digests.insert(source.as_str(), hashes);
        }
        Ok(digests)
    }

    pub(super) fn load(
        &self,
        source: &str,
        check_cancelled: impl Fn() -> Result<()>,
    ) -> Result<Option<Vec<f32>>> {
        if let Some(parts) = self.native.get(source) {
            let paths: Vec<_> = parts.iter().map(|(path, _)| path.clone()).collect();
            return codec::load_native_parts_16k(&paths, check_cancelled).map(Some);
        }
        self.saved
            .get(source)
            .filter(|path| path.is_file())
            .map(|path| codec::load_audio_pcm_16k(path))
            .transpose()
    }
}

fn part_number(file: &str, stem: &str) -> Result<usize> {
    let suffix = file
        .strip_prefix(stem)
        .and_then(|value| value.strip_suffix(".wav"))
        .context("invalid native WAV part name")?;
    if suffix.is_empty() {
        return Ok(0);
    }
    let part = suffix
        .strip_prefix("-part-")
        .context("invalid native WAV part suffix")?;
    let number: usize = part.parse().context("invalid native WAV part number")?;
    anyhow::ensure!(
        number > 0 && part == format!("{number:04}"),
        "invalid native WAV part number"
    );
    Ok(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_exact_numbered_part_names() -> anyhow::Result<()> {
        assert_eq!(super::part_number("mic-native.wav", "mic-native")?, 0);
        assert_eq!(
            super::part_number("mic-native-part-0001.wav", "mic-native")?,
            1
        );
        assert_eq!(
            super::part_number("mic-native-part-10000.wav", "mic-native")?,
            10_000
        );
        assert!(super::part_number("mic-native-part-0000.wav", "mic-native").is_err());
        assert!(super::part_number("mic-native-part-0001.wav:other.wav", "mic-native").is_err());
        assert!(super::part_number("../mic-native.wav", "mic-native").is_err());
        Ok(())
    }

    #[test]
    fn selects_verified_originals_and_rejects_a_changed_part() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("orca-native-inputs-{}", uuid::Uuid::new_v4()));
        let meeting = meeting_recording_paths_at(&root, "meeting")?;
        fs::create_dir_all(&meeting.directory)?;
        let original = meeting.microphone_native;
        let second = original.with_file_name("microphone-meeting-native-part-0001.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        for (path, sample) in [(&original, 16_384_i16), (&second, -16_384_i16)] {
            let mut writer = hound::WavWriter::create(path, spec)?;
            writer.write_sample(sample)?;
            writer.finalize()?;
        }
        let describe = |path: &Path| -> Result<_> {
            Ok(serde_json::json!({
                "source": "microphone", "file": path.file_name().and_then(|name| name.to_str()),
                "size_bytes": path.metadata()?.len(), "sha256": codec::sha256_file(path)?,
            }))
        };
        fs::write(
            meeting.directory.join("native_inventory.json"),
            serde_json::to_vec(
                &serde_json::json!({"parts":[describe(&second)?, describe(&original)?]}),
            )?,
        )?;
        let saved = HashMap::from([("microphone".into(), meeting.microphone)]);
        let inputs = AudioInputs::discover(&root, "meeting", &saved)?;
        assert!(inputs.playback_inputs().is_empty());
        assert!(inputs.verified_native_identity(|| Ok(())).is_ok());
        assert_eq!(inputs.load("microphone", || Ok(()))?, Some(vec![0.5, -0.5]));
        assert_eq!(inputs.load("system", || Ok(()))?, None);
        fs::write(second, b"changed part")?;
        assert!(inputs.verified_native_identity(|| Ok(())).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
