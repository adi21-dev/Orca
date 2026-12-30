//! Native WASAPI samples stored as interleaved WAVEFORMATEXTENSIBLE PCM/float.
use anyhow::{Context, Result};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use wasapi::{SampleType, WaveFormat};

const HEADER_BYTES: u32 = 68;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub(super) struct NativeFormat {
    channels: u16,
    pub(super) sample_rate: u32,
    container_bits: u16,
    valid_bits: u16,
    pub(super) block_align: u16,
    channel_mask: u32,
    is_float: bool,
}

impl NativeFormat {
    pub(super) fn from_wave(format: &WaveFormat) -> Result<Self> {
        let sample_type = format.get_subformat()?;
        let result = Self {
            channels: format.get_nchannels(),
            sample_rate: format.get_samplespersec(),
            container_bits: format.get_bitspersample(),
            valid_bits: format.get_validbitspersample(),
            block_align: u16::try_from(format.get_blockalign())?,
            channel_mask: format.get_dwchannelmask(),
            is_float: sample_type == SampleType::Float,
        };
        result.validate()?;
        Ok(result)
    }

    fn validate(self) -> Result<()> {
        anyhow::ensure!(
            self.channels > 0 && self.sample_rate > 0,
            "invalid native audio format"
        );
        anyhow::ensure!(
            matches!(self.container_bits, 16 | 24 | 32),
            "unsupported native sample container"
        );
        anyhow::ensure!(
            self.valid_bits > 0 && self.valid_bits <= self.container_bits,
            "invalid native sample precision"
        );
        anyhow::ensure!(
            !self.is_float || (self.container_bits == 32 && self.valid_bits == 32),
            "unsupported native float format"
        );
        anyhow::ensure!(
            u32::from(self.block_align)
                == u32::from(self.channels) * u32::from(self.container_bits / 8),
            "invalid native frame size"
        );
        self.sample_rate
            .checked_mul(u32::from(self.block_align))
            .context("native byte rate overflow")?;
        Ok(())
    }
}

pub(super) struct NativeWavWriter {
    file: BufWriter<File>,
    format: NativeFormat,
    data_bytes: u32,
    base_path: PathBuf,
    part: u32,
    max_data_bytes: u32,
}

impl NativeWavWriter {
    pub(super) fn create(path: &Path, format: NativeFormat) -> Result<Self> {
        Self::create_with_limit(path, format, u32::MAX - HEADER_BYTES)
    }

    fn create_with_limit(path: &Path, format: NativeFormat, max_data_bytes: u32) -> Result<Self> {
        format.validate()?;
        let max_data_bytes = max_data_bytes - max_data_bytes % u32::from(format.block_align);
        anyhow::ensure!(
            max_data_bytes >= u32::from(format.block_align)
                && max_data_bytes <= u32::MAX - HEADER_BYTES,
            "invalid native chunk size"
        );
        let file = File::options().write(true).create_new(true).open(path)?;
        let mut writer = Self {
            file: BufWriter::new(file),
            format,
            data_bytes: 0,
            base_path: path.to_path_buf(),
            part: 0,
            max_data_bytes,
        };
        let header = writer.header();
        writer.file.write_all(&header)?;
        Ok(writer)
    }

    fn header(&self) -> [u8; HEADER_BYTES as usize] {
        let mut header = [0_u8; HEADER_BYTES as usize];
        header[0..4].copy_from_slice(b"RIFF");
        header[4..8].copy_from_slice(&(HEADER_BYTES - 8 + self.data_bytes).to_le_bytes());
        header[8..12].copy_from_slice(b"WAVE");
        header[12..16].copy_from_slice(b"fmt ");
        header[16..20].copy_from_slice(&40_u32.to_le_bytes());
        header[20..22].copy_from_slice(&0xfffe_u16.to_le_bytes());
        header[22..24].copy_from_slice(&self.format.channels.to_le_bytes());
        header[24..28].copy_from_slice(&self.format.sample_rate.to_le_bytes());
        header[28..32].copy_from_slice(
            &(self.format.sample_rate * u32::from(self.format.block_align)).to_le_bytes(),
        );
        header[32..34].copy_from_slice(&self.format.block_align.to_le_bytes());
        header[34..36].copy_from_slice(&self.format.container_bits.to_le_bytes());
        header[36..38].copy_from_slice(&22_u16.to_le_bytes());
        header[38..40].copy_from_slice(&self.format.valid_bits.to_le_bytes());
        header[40..44].copy_from_slice(&self.format.channel_mask.to_le_bytes());
        let tag: u32 = if self.format.is_float { 3 } else { 1 };
        header[44..48].copy_from_slice(&tag.to_le_bytes());
        header[48..60].copy_from_slice(&[0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
        header[60..64].copy_from_slice(b"data");
        header[64..68].copy_from_slice(&self.data_bytes.to_le_bytes());
        header
    }

    pub(super) fn write_frames(&mut self, mut bytes: &[u8]) -> Result<()> {
        anyhow::ensure!(
            bytes.len() % usize::from(self.format.block_align) == 0,
            "incomplete native audio frame"
        );
        while !bytes.is_empty() {
            if self.data_bytes == self.max_data_bytes {
                self.rotate(self.format)?;
            }
            let count = bytes
                .len()
                .min((self.max_data_bytes - self.data_bytes) as usize);
            self.file.write_all(&bytes[..count])?;
            self.data_bytes += u32::try_from(count)?;
            bytes = &bytes[count..];
        }
        Ok(())
    }

    pub(super) fn change_format(&mut self, format: NativeFormat) -> Result<()> {
        if format != self.format {
            self.rotate(format)?;
        }
        Ok(())
    }

    fn rotate(&mut self, format: NativeFormat) -> Result<()> {
        self.checkpoint()?;
        self.file.get_ref().sync_all()?;
        let part = self
            .part
            .checked_add(1)
            .context("too many native WAV parts")?;
        let stem = self
            .base_path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("invalid native WAV name")?;
        let next = self
            .base_path
            .with_file_name(format!("{stem}-part-{part:04}.wav"));
        let file = File::options().write(true).create_new(true).open(next)?;
        self.file = BufWriter::new(file);
        self.part = part;
        self.data_bytes = 0;
        if self.format != format {
            self.format = format;
            let align = u32::from(format.block_align);
            self.max_data_bytes = (u32::MAX - HEADER_BYTES) / align * align;
        }
        let header = self.header();
        self.file.write_all(&header)?;
        Ok(())
    }

    pub(super) fn checkpoint(&mut self) -> Result<()> {
        self.file.flush()?;
        self.file.seek(SeekFrom::Start(0))?;
        let header = self.header();
        self.file.write_all(&header)?;
        self.file.flush()?;
        self.file.seek(SeekFrom::End(0))?;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        self.checkpoint()?;
        self.file.get_ref().sync_all()?;
        Ok(())
    }
}

pub(super) fn write_inventory(
    paths: &crate::storage::MeetingRecordingPaths,
    active: std::time::Duration,
    total: std::time::Duration,
) -> Result<()> {
    let mut parts = Vec::new();
    for entry in std::fs::read_dir(&paths.directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".wav") else {
            continue;
        };
        let source = [
            ("microphone", &paths.microphone_native),
            ("system", &paths.system_native),
        ]
        .into_iter()
        .find_map(|(source, base)| {
            let base = base.file_stem()?.to_str()?;
            (stem == base
                || stem
                    .strip_prefix(base)
                    .and_then(|part| part.strip_prefix("-part-"))
                    .is_some_and(|part| {
                        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                    }))
            .then_some(source)
        });
        if let Some(source) = source {
            parts.push((
                name.to_owned(),
                serde_json::json!({
                    "source": source, "file": name, "size_bytes": entry.metadata()?.len(),
                    "sha256": super::codec::sha256_file(&entry.path())?,
                }),
            ));
        }
    }
    parts.sort_by(|a, b| a.0.cmp(&b.0));
    let value = serde_json::json!({
        "app_version": env!("CARGO_PKG_VERSION"),
        "active_duration_ms": active.as_millis() as u64,
        "elapsed_duration_ms": total.as_millis() as u64,
        "parts": parts.into_iter().map(|(_, info)| info).collect::<Vec<_>>(),
    });
    let temporary = paths.directory.join("native_inventory.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&value)?)?;
    std::fs::rename(temporary, paths.directory.join("native_inventory.json"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{NativeFormat, NativeWavWriter};

    #[test]
    fn native_preparation_keeps_samples_across_rotations_and_rate_changes() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("orca-native-prep-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root)?;
        let first = root.join("first.wav");
        let combined = root.join("combined.wav");
        let format = NativeFormat {
            channels: 1,
            sample_rate: 48_000,
            container_bits: 32,
            valid_bits: 24,
            block_align: 4,
            channel_mask: 4,
            is_float: false,
        };
        let bytes: Vec<u8> = (0..3000)
            .flat_map(|i| (if i == 1536 { i32::MAX & !255 } else { 0 }).to_le_bytes())
            .collect();
        let mut whole = NativeWavWriter::create(&combined, format)?;
        whole.write_frames(&bytes)?;
        whole.finish()?;
        let mut split = NativeWavWriter::create_with_limit(&first, format, 1536 * 4)?;
        split.write_frames(&bytes)?;
        let new_format = NativeFormat {
            sample_rate: 16_000,
            ..format
        };
        split.change_format(new_format)?;
        split.write_frames(&(-(1_i32 << 30)).to_le_bytes())?;
        split.finish()?;
        let expected = super::super::codec::load_native_parts_16k(&[combined], || Ok(()))?;
        let actual = super::super::codec::load_native_parts_16k(
            &[
                first,
                root.join("first-part-0001.wav"),
                root.join("first-part-0002.wav"),
            ],
            || Ok(()),
        )?;
        assert_eq!(actual.len(), 1001);
        assert_eq!(&actual[..1000], expected);
        assert_eq!(actual[1000], -0.5);
        let peak = expected
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(i, _)| i);
        assert_eq!(peak, Some(512), "the impulse should keep its timestamp");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    #[ignore = "accelerated 4h15m WAV soak writes 490 MB"]
    fn four_hour_capture_rotates_and_checkpoints_without_frame_loss() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("orca-soak-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root)?;
        let format = NativeFormat {
            channels: 1,
            sample_rate: 16_000,
            container_bits: 16,
            valid_bits: 16,
            block_align: 2,
            channel_mask: 4,
            is_float: false,
        };
        // One part per hour, with one distinct sample at the start of every second.
        let mut writer =
            NativeWavWriter::create_with_limit(&root.join("soak.wav"), format, 3600 * 32000)?;
        let mut block = vec![0; 32_000];
        const SECONDS: u32 = 4 * 3600 + 15 * 60;
        for second in 0..SECONDS {
            block[..2].copy_from_slice(&(second as i16).to_le_bytes());
            writer.write_frames(&block)?;
            if second % 5 == 4 {
                writer.checkpoint()?;
            }
        }
        writer.finish()?;
        let mut elapsed = 0;
        for part in 0..5 {
            let filename = if part == 0 {
                "soak.wav".into()
            } else {
                format!("soak-part-{part:04}.wav")
            };
            let mut reader = hound::WavReader::open(root.join(filename))?;
            let seconds = (SECONDS - elapsed).min(3600);
            assert_eq!(reader.duration(), seconds * 16000);
            for offset in 0..seconds {
                reader.seek(offset * 16000)?;
                assert_eq!(
                    reader.samples::<i16>().next().unwrap()?,
                    (elapsed + offset) as i16
                );
            }
            elapsed += seconds;
        }
        assert_eq!(elapsed, SECONDS);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn rotates_native_wav_at_frame_boundaries_without_losing_samples() {
        let root = std::env::temp_dir().join(format!("orca-native-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("directory");
        let path = root.join("audio.wav");
        let format = NativeFormat {
            channels: 1,
            sample_rate: 48_000,
            container_bits: 16,
            valid_bits: 16,
            block_align: 2,
            channel_mask: 4,
            is_float: false,
        };
        let mut writer = NativeWavWriter::create_with_limit(&path, format, 4).expect("create");
        let bytes: Vec<u8> = [1_i16, 2, 3, 4, 5]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        writer.write_frames(&bytes).expect("write");
        writer.finish().expect("finish");
        let mut samples = Vec::new();
        for name in ["audio.wav", "audio-part-0001.wav", "audio-part-0002.wav"] {
            samples.extend(
                hound::WavReader::open(root.join(name))
                    .expect("WAV")
                    .samples::<i16>()
                    .collect::<Result<Vec<_>, _>>()
                    .expect("samples"),
            );
        }
        assert_eq!(samples, vec![1, 2, 3, 4, 5]);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn writes_native_stereo_float_samples_and_updates_header() {
        let path = std::env::temp_dir().join(format!("orca-native-{}.wav", uuid::Uuid::new_v4()));
        let format = NativeFormat {
            channels: 2,
            sample_rate: 48_000,
            container_bits: 32,
            valid_bits: 32,
            block_align: 8,
            channel_mask: 3,
            is_float: true,
        };
        let mut writer = NativeWavWriter::create(&path, format).expect("create");
        let bytes: Vec<u8> = [0.25_f32, -0.75, 0.5, 0.125]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        writer.write_frames(&bytes).expect("write");
        writer.checkpoint().expect("checkpoint");
        writer.finish().expect("finish");
        let file = std::fs::read(&path).expect("read");
        assert_eq!(&file[68..], bytes);
        assert_eq!(
            u32::from_le_bytes(file[40..44].try_into().expect("mask")),
            3
        );
        let mut reader = hound::WavReader::open(&path).expect("WAV");
        assert_eq!(reader.spec().sample_rate, 48_000);
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(
            reader
                .samples::<f32>()
                .collect::<Result<Vec<_>, _>>()
                .expect("samples"),
            vec![0.25, -0.75, 0.5, 0.125]
        );
        std::fs::remove_file(path).expect("cleanup");
    }

    #[test]
    fn interrupted_native_float_wav_is_recovered_without_modifying_original() {
        let root = std::env::temp_dir().join(format!("orca-native-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("directory");
        let original = root.join("original.wav");
        let recovered = root.join("recovered.wav");
        let format = NativeFormat {
            channels: 1,
            sample_rate: 48_000,
            container_bits: 32,
            valid_bits: 32,
            block_align: 4,
            channel_mask: 4,
            is_float: true,
        };
        let mut writer = NativeWavWriter::create(&original, format).expect("create");
        writer.write_frames(&0.25_f32.to_le_bytes()).expect("first");
        writer.checkpoint().expect("checkpoint");
        writer.write_frames(&0.5_f32.to_le_bytes()).expect("second");
        drop(writer);
        let before = std::fs::read(&original).expect("original");
        assert!(crate::audio::codec::wav_needs_recovery(&original).expect("inspect"));
        crate::audio::codec::recover_interrupted_wav(&original, &recovered).expect("recover");
        assert_eq!(std::fs::read(&original).expect("original"), before);
        let samples = hound::WavReader::open(recovered)
            .expect("reader")
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .expect("samples");
        assert_eq!(samples, vec![0.25, 0.5]);
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
