use crate::{audio::codec, storage::meeting_recording_paths_at};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{BufWriter, Read, Seek, SeekFrom, Write},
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

pub(crate) struct AudioInputs {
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
    pub(crate) fn playback_inputs(&self) -> HashMap<String, PathBuf> {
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

    pub(crate) fn discover(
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

    pub(crate) fn verified_native_identity(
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

    pub(crate) fn native_files(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.native.iter().flat_map(|(source, parts)| {
            parts
                .iter()
                .map(move |(path, _)| (source.as_str(), path.as_path()))
        })
    }

    pub(crate) fn prepare(
        &self,
        source: &str,
        scratch: &Path,
        check: impl Fn() -> Result<()>,
    ) -> Result<Option<PreparedAudio>> {
        let paths = if let Some(parts) = self.native.get(source) {
            parts
                .iter()
                .map(|(path, _)| path.clone())
                .collect::<Vec<_>>()
        } else if let Some(path) = self.saved.get(source).filter(|path| path.is_file()) {
            vec![path.clone()]
        } else {
            return Ok(None);
        };
        let path = scratch.join(format!(".orca-pcm-{}.tmp", uuid::Uuid::new_v4().simple()));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
            options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        }
        let file = options.open(&path)?;
        #[cfg(not(windows))]
        fs::remove_file(path)?;
        let mut writer = BufWriter::new(file);
        let mut frames = 0usize;
        let mut next_space_check = 0usize;
        let mut bytes = Vec::new();
        codec::stream_audio_16k(&paths, check, |block| {
            if frames >= next_space_check {
                anyhow::ensure!(
                    crate::storage::available_space(scratch)?
                        >= crate::storage::MIN_FREE_SPACE_BYTES + 4 * 1024 * 1024,
                    "Insufficient free space to prepare transcription audio. Free space in the data folder and retry."
                );
                next_space_check = frames + 256 * 1024;
            }
            bytes.clear();
            bytes.extend(block.iter().flat_map(|sample| sample.to_le_bytes()));
            writer.write_all(&bytes)?;
            frames += block.len();
            Ok(())
        })?;
        Ok(Some(PreparedAudio {
            file: writer.into_inner()?,
            frames,
        }))
    }
}

pub(crate) struct PreparedAudio {
    file: File,
    frames: usize,
}

impl PreparedAudio {
    pub(crate) fn len(&self) -> usize {
        self.frames
    }

    pub(crate) fn read(&mut self, start: usize, end: usize) -> Result<Vec<f32>> {
        anyhow::ensure!(
            start <= end && end <= self.frames,
            "speech range is outside prepared audio"
        );
        self.file.seek(SeekFrom::Start(
            u64::try_from(start)?
                .checked_mul(4)
                .context("audio offset overflow")?,
        ))?;
        let mut pcm = Vec::with_capacity(end - start);
        let mut buffer = [0u8; 16 * 1024];
        while pcm.len() < end - start {
            let count = (end - start - pcm.len()).min(buffer.len() / 4);
            self.file.read_exact(&mut buffer[..count * 4])?;
            pcm.extend(
                buffer[..count * 4]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|sample| f32::from_le_bytes(*sample)),
            );
        }
        Ok(pcm)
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
        let mut prepared = inputs
            .prepare("microphone", &root, || Ok(()))?
            .context("missing native spool")?;
        assert_eq!(prepared.read(0, 2)?, vec![0.5, -0.5]);
        assert_eq!(prepared.read(1, 2)?, vec![-0.5]);
        assert!(prepared.read(0, 3).is_err());
        drop(prepared);
        assert!(inputs.prepare("system", &root, || Ok(()))?.is_none());
        fs::write(second, b"changed part")?;
        assert!(inputs.verified_native_identity(|| Ok(())).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn reads_a_late_window_from_a_long_legacy_recording() -> Result<()> {
        let root = std::env::temp_dir().join(format!("orca-long-audio-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        let path = root.join("legacy.wav");
        let frames: usize = 12 * 60 * 16_000;
        let sample_bytes = u32::try_from(frames * 2)?;
        let mut file = File::create(&path)?;
        file.write_all(b"RIFF")?;
        file.write_all(&(sample_bytes + 36).to_le_bytes())?;
        file.write_all(b"WAVEfmt ")?;
        file.write_all(&16u32.to_le_bytes())?;
        for field in [1u16, 1] {
            file.write_all(&field.to_le_bytes())?;
        }
        for field in [16_000u32, 32_000] {
            file.write_all(&field.to_le_bytes())?;
        }
        for field in [2u16, 16] {
            file.write_all(&field.to_le_bytes())?;
        }
        file.write_all(b"data")?;
        file.write_all(&sample_bytes.to_le_bytes())?;
        file.set_len(u64::from(sample_bytes) + 44)?;
        file.seek(SeekFrom::End(-2))?;
        file.write_all(&16_384i16.to_le_bytes())?;
        drop(file);
        let inputs =
            AudioInputs::discover(&root, "legacy", &HashMap::from([("system".into(), path)]))?;
        let mut spool = inputs
            .prepare("system", &root, || Ok(()))?
            .context("missing spool")?;
        assert_eq!(spool.len(), frames);
        assert_eq!(spool.read(frames - 3, frames)?, vec![0.0, 0.0, 0.5]);
        assert_eq!(spool.read(0, 2)?, vec![0.0, 0.0]);
        drop(spool);
        assert_eq!(
            fs::read_dir(&root)?.count(),
            1,
            "prepared PCM must be removed on close"
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
