use anyhow::{Context, Result};
use claxon::FlacReader;
use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::config;
use flacenc::error::Verify;
use flacenc::source::MemSource;
use hound::{SampleFormat, WavReader};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub(crate) const TARGET_SAMPLE_RATE_HZ: u32 = 16_000;

#[derive(Debug, Clone)]
pub(crate) struct CompressedAudioInfo {
    pub(crate) codec: &'static str,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) sample_rate: u32,
    #[allow(dead_code)]
    pub(crate) channels: u16,
    pub(crate) original_size_bytes: u64,
    pub(crate) compressed_size_bytes: u64,
    pub(crate) checksum: String,
}

/// Detect unfinished or truncated files written by the recording pipeline.
pub(crate) fn wav_needs_recovery(path: &Path) -> Result<bool> {
    if !riff_length_matches(path)? {
        return Ok(true);
    }
    let reader = WavReader::open(path)?;
    Ok(reader.duration() == 0)
}

fn riff_length_matches(path: &Path) -> Result<bool> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    anyhow::ensure!(
        &header[..4] == b"RIFF" && &header[8..] == b"WAVE",
        "invalid WAV header"
    );
    let declared = u32::from_le_bytes(header[4..8].try_into()?) as u64 + 8;
    Ok(len == declared)
}

/// Recover a copy of an unfinished PCM or IEEE float WAV with a stale data chunk length.
pub(crate) fn recover_interrupted_wav(source: &Path, destination: &Path) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut input = File::open(source)?;
    let len = input.metadata()?.len();
    anyhow::ensure!(
        len >= 44 && len <= u32::MAX as u64,
        "unsupported WAV length"
    );
    let mut header = [0u8; 12];
    input.read_exact(&mut header)?;
    anyhow::ensure!(
        &header[..4] == b"RIFF" && &header[8..] == b"WAVE",
        "invalid WAV header"
    );
    let mut offset = 12u64;
    let mut block_align = None;
    let (data_offset, data_size_offset) = loop {
        anyhow::ensure!(offset + 8 <= len, "missing WAV data chunk");
        input.seek(SeekFrom::Start(offset))?;
        let mut chunk = [0u8; 8];
        input.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes(chunk[4..8].try_into()?) as u64;
        if &chunk[..4] == b"data" {
            break (offset + 8, offset + 4);
        }
        anyhow::ensure!(offset + 8 + size <= len, "invalid WAV chunk");
        if &chunk[..4] == b"fmt " {
            anyhow::ensure!(size >= 16, "invalid WAV format");
            let mut fmt = [0u8; 16];
            input.read_exact(&mut fmt)?;
            let format = u16::from_le_bytes([fmt[0], fmt[1]]);
            if format == 0xfffe {
                anyhow::ensure!(size >= 40, "invalid extensible WAV format");
                let mut extension = [0u8; 24];
                input.read_exact(&mut extension)?;
                let subtype = u32::from_le_bytes(extension[8..12].try_into()?);
                anyhow::ensure!(
                    (subtype == 1 || subtype == 3)
                        && extension[12..24]
                            == [0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71],
                    "unsupported extensible WAV encoding"
                );
            } else {
                anyhow::ensure!(format == 1 || format == 3, "unsupported WAV encoding");
            }
            block_align = Some(u16::from_le_bytes([fmt[12], fmt[13]]) as u64);
        }
        offset += 8 + size + (size & 1);
    };
    let align = block_align
        .filter(|v| *v > 0)
        .context("invalid WAV block alignment")?;
    let data_len = (len - data_offset) / align * align;
    anyhow::ensure!(
        data_len > 0 && data_offset + data_len >= 8,
        "no recoverable audio"
    );
    // A crash during a previous repair must not block the next attempt.
    let tmp = destination.with_extension(format!("wav.{}.tmp", uuid::Uuid::new_v4()));
    anyhow::ensure!(!destination.exists(), "recovery file already exists");
    let mut output = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| -> Result<()> {
        input.seek(SeekFrom::Start(0))?;
        std::io::copy(&mut input.take(data_offset + data_len), &mut output)?;
        output.seek(SeekFrom::Start(4))?;
        output.write_all(&((data_offset + data_len - 8) as u32).to_le_bytes())?;
        output.seek(SeekFrom::Start(data_size_offset))?;
        output.write_all(&(data_len as u32).to_le_bytes())?;
        output.sync_all()?;
        drop(output);
        let reader = WavReader::open(&tmp)?;
        anyhow::ensure!(reader.duration() > 0, "recovered WAV is empty");
        fs::rename(&tmp, destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Computes the hex-encoded SHA-256 checksum of a file on disk.
pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    sha256_file_with_check(path, || Ok(()))
}

pub(crate) fn sha256_file_with_check(
    path: &Path,
    check: impl Fn() -> Result<()>,
) -> Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("failed to open {} for hashing", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check()?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Encodes a WAV file into a verified FLAC file atomically.
/// Leaves the source WAV intact so the caller can decide when to remove it.
pub(crate) fn compress_wav_to_flac(
    wav_path: &Path,
    flac_path: &Path,
) -> Result<CompressedAudioInfo> {
    let original_size_bytes = fs::metadata(wav_path)
        .with_context(|| format!("failed to stat {}", wav_path.display()))?
        .len();

    let mut reader = WavReader::open(wav_path)
        .with_context(|| format!("failed to open WAV {}", wav_path.display()))?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    let sample_rate = spec.sample_rate;
    if channels == 0 || sample_rate == 0 {
        anyhow::bail!("invalid WAV format: channels={channels}, sample_rate={sample_rate}");
    }

    let bits_per_sample: usize = 16;
    let samples_i32: Vec<i32> = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.map(i32::from))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 24) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| (v >> 8).clamp(i16::MIN as i32, i16::MAX as i32)))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 32) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| (v >> 16).clamp(i16::MIN as i32, i16::MAX as i32)))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .map(|s| s.map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i32))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (fmt, bits) => {
            anyhow::bail!("unsupported WAV format for FLAC compression: {fmt:?} {bits}-bit")
        }
    };

    if samples_i32.is_empty() {
        anyhow::bail!("cannot compress an empty WAV file");
    }

    let encoder_config = config::Encoder::default()
        .into_verified()
        .map_err(|(_, err)| anyhow::anyhow!("invalid FLAC encoder config: {err:?}"))?;

    let source = MemSource::from_samples(
        &samples_i32,
        channels,
        bits_per_sample,
        sample_rate as usize,
    );
    let flac_stream =
        flacenc::encode_with_fixed_block_size(&encoder_config, source, encoder_config.block_size)
            .map_err(|err| anyhow::anyhow!("FLAC encoding failed: {err:?}"))?;

    let mut sink = ByteSink::new();
    flac_stream
        .write(&mut sink)
        .map_err(|err| anyhow::anyhow!("failed to serialize FLAC stream: {err:?}"))?;

    let parent = flac_path
        .parent()
        .context("FLAC output path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let tmp_path = flac_path.with_file_name(format!(
        "{}.tmp",
        flac_path
            .file_name()
            .context("FLAC output path has no file name")?
            .to_string_lossy()
    ));

    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)
        .with_context(|| format!("failed to create temporary FLAC {}", tmp_path.display()))?;
    out.write_all(sink.as_slice())?;
    out.sync_all()?;
    drop(out);

    // Verify the encoded FLAC can be opened and its sample count matches.
    let verify_reader = FlacReader::open(&tmp_path)
        .with_context(|| format!("FLAC verification failed for {}", tmp_path.display()))?;
    let expected_frames = (samples_i32.len() / channels) as u64;
    if let Some(actual_frames) = verify_reader.streaminfo().samples
        && actual_frames != expected_frames
    {
        let _ = fs::remove_file(&tmp_path);
        anyhow::bail!("FLAC frame count mismatch: expected {expected_frames}, got {actual_frames}");
    }
    drop(verify_reader);

    let checksum = sha256_file(&tmp_path)?;
    let compressed_size_bytes = fs::metadata(&tmp_path)?.len();

    if flac_path.exists() {
        fs::remove_file(flac_path)?;
    }
    fs::rename(&tmp_path, flac_path)?;

    Ok(CompressedAudioInfo {
        codec: "flac",
        sample_rate,
        channels: spec.channels,
        original_size_bytes,
        compressed_size_bytes,
        checksum,
    })
}

/// Loads a `.flac` or `.wav` file and returns 16 kHz mono `f32` samples in `[-1.0, 1.0]`.
pub(crate) fn load_audio_pcm_16k(path: &Path) -> Result<Vec<f32>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let (mono, sample_rate) = match ext.as_str() {
        "flac" => load_flac_mono(path)?,
        "wav" => load_wav_mono(path)?,
        other => anyhow::bail!(
            "unsupported audio file extension '{other}' for {}",
            path.display()
        ),
    };

    if sample_rate == TARGET_SAMPLE_RATE_HZ || mono.is_empty() {
        return Ok(mono);
    }

    resample_to_16k(&mono, sample_rate)
}

fn load_flac_mono(path: &Path) -> Result<(Vec<f32>, u32)> {
    let mut reader = FlacReader::open(path)
        .with_context(|| format!("failed to open FLAC {}", path.display()))?;
    let info = reader.streaminfo();
    let channels = info.channels as usize;
    let sample_rate = info.sample_rate;
    let bits = info.bits_per_sample;
    if channels == 0 || sample_rate == 0 || bits == 0 || bits > 32 {
        anyhow::bail!("invalid FLAC stream info in {}", path.display());
    }
    let scale = (1u64 << (bits - 1)) as f32;

    let mut mono = Vec::with_capacity(info.samples.unwrap_or(0) as usize);
    let mut frame_sum = 0.0f32;
    let mut ch_idx = 0usize;

    for sample in reader.samples() {
        let s = sample
            .with_context(|| format!("failed to decode FLAC sample in {}", path.display()))?;
        frame_sum += (s as f32) / scale;
        ch_idx += 1;
        if ch_idx == channels {
            mono.push((frame_sum / channels as f32).clamp(-1.0, 1.0));
            frame_sum = 0.0;
            ch_idx = 0;
        }
    }

    Ok((mono, sample_rate))
}

fn load_wav_mono(path: &Path) -> Result<(Vec<f32>, u32)> {
    let mut reader =
        WavReader::open(path).with_context(|| format!("failed to open WAV {}", path.display()))?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    let sample_rate = spec.sample_rate;
    if channels == 0 || sample_rate == 0 {
        anyhow::bail!("invalid WAV spec in {}", path.display());
    }

    let raw: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .map(|s| s.map(|v| v.clamp(-1.0, 1.0)))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.0))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 24) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| (v as f32 / 8_388_608.0).clamp(-1.0, 1.0)))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 32) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| v as f32 / 2_147_483_648.0))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (fmt, bits) => anyhow::bail!("unsupported WAV format: {fmt:?} {bits}-bit"),
    };

    let mono = raw
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect();
    Ok((mono, sample_rate))
}

fn resample_to_16k(input: &[f32], source_rate: u32) -> Result<Vec<f32>> {
    const CHUNK: usize = 1024;
    let ratio = f64::from(TARGET_SAMPLE_RATE_HZ) / f64::from(source_rate);
    let params = SincInterpolationParameters {
        sinc_len: 256,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let mut resampler = SincFixedIn::<f32>::new(ratio, 2.0, params, CHUNK, 1)?;
    let mut output = Vec::with_capacity((input.len() as f64 * ratio) as usize + CHUNK);

    for chunk in input.chunks(CHUNK) {
        let mut buf = chunk.to_vec();
        if buf.len() < CHUNK {
            buf.resize(CHUNK, 0.0);
        }
        let processed = resampler.process(&[buf], None)?;
        output.extend_from_slice(&processed[0]);
    }
    Ok(output)
}

struct NativePcm(f32);

impl hound::Sample for NativePcm {
    fn read<R: Read>(
        reader: &mut R,
        format: SampleFormat,
        bytes: u16,
        _valid_bits: u16,
    ) -> hound::Result<Self> {
        // WAVEFORMATEXTENSIBLE puts valid integer bits at the high end of the container.
        let bits = bytes * 8;
        let raw = <i32 as hound::Sample>::read(reader, format, bytes, bits)?;
        Ok(Self(raw as f32 / 2_f32.powi(i32::from(bits) - 1)))
    }

    fn write<W: Write>(self, _: &mut W, _: u16) -> hound::Result<()> {
        Err(hound::Error::Unsupported)
    }

    fn write_padded<W: Write>(self, _: &mut W, _: u16, _: u16) -> hound::Result<()> {
        Err(hound::Error::Unsupported)
    }

    fn as_i16(self) -> i16 {
        (self.0 * 32_768.0) as i16
    }
}

#[cfg(test)]
pub(crate) fn load_native_parts_16k(
    paths: &[PathBuf],
    check: impl Fn() -> Result<()>,
) -> Result<Vec<f32>> {
    let mut pcm = Vec::new();
    stream_audio_16k(paths, check, |block| {
        pcm.extend_from_slice(block);
        Ok(())
    })?;
    Ok(pcm)
}

const STREAM_BLOCK: usize = 1024;

struct PcmStream<F> {
    sink: F,
    input: Vec<f32>,
    state: Option<rubato::FftFixedIn<f32>>,
    delay: usize,
    rate: u32,
    frames: usize,
    written: usize,
    previous_samples: f64,
}

impl<F: FnMut(&[f32]) -> Result<()>> PcmStream<F> {
    fn change_rate(&mut self, rate: u32) -> Result<()> {
        anyhow::ensure!(
            (4_000..=768_000).contains(&rate),
            "unsupported audio sample rate"
        );
        if self.rate == rate {
            return Ok(());
        }
        self.flush()?;
        self.rate = rate;
        self.frames = 0;
        self.state = if rate == TARGET_SAMPLE_RATE_HZ {
            None
        } else {
            Some(rubato::FftFixedIn::new(
                rate as usize,
                TARGET_SAMPLE_RATE_HZ as usize,
                STREAM_BLOCK,
                2,
                1,
            )?)
        };
        self.delay = self.state.as_ref().map_or(0, Resampler::output_delay);
        Ok(())
    }

    fn target(&self) -> f64 {
        self.previous_samples
            + self.frames as f64 * f64::from(TARGET_SAMPLE_RATE_HZ) / f64::from(self.rate.max(1))
    }

    fn block(&mut self) -> Result<()> {
        if let Some(state) = &mut self.state {
            self.input.resize(STREAM_BLOCK, 0.0);
            let channels = state.process(&[self.input.as_slice()], None)?;
            let samples = &channels[0];
            let drop_count = self.delay.min(samples.len());
            self.delay -= drop_count;
            let count = (self.target().round() as usize)
                .saturating_sub(self.written)
                .min(samples.len() - drop_count);
            (self.sink)(&samples[drop_count..drop_count + count])?;
            self.written += count;
        } else {
            (self.sink)(&self.input)?;
            self.written += self.input.len();
        }
        self.input.clear();
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let target = self.target();
        while self.written < target.round() as usize {
            self.block()?;
        }
        self.input.clear();
        self.previous_samples = target;
        Ok(())
    }

    fn push(&mut self, sample: f32) -> Result<()> {
        self.frames += 1;
        self.input.push(sample);
        if self.input.len() == STREAM_BLOCK {
            self.block()?;
        }
        Ok(())
    }
}

/// Decode and resample incrementally. File rotations at the same rate share filter state.
pub(crate) fn stream_audio_16k(
    paths: &[PathBuf],
    check: impl Fn() -> Result<()>,
    sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<()> {
    let mut stream = PcmStream {
        sink,
        input: Vec::with_capacity(STREAM_BLOCK),
        state: None,
        delay: 0,
        rate: 0,
        frames: 0,
        written: 0,
        previous_samples: 0.0,
    };
    for path in paths {
        check()?;
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
        {
            let mut reader = FlacReader::open(path)?;
            let info = reader.streaminfo();
            anyhow::ensure!(
                info.channels > 0 && (1..=32).contains(&info.bits_per_sample),
                "invalid FLAC format"
            );
            stream.change_rate(info.sample_rate)?;
            let scale = 2_f64.powi(info.bits_per_sample as i32 - 1);
            let mut samples = reader.samples();
            while let Some(first) = samples.next() {
                if stream.frames.is_multiple_of(STREAM_BLOCK) {
                    check()?;
                }
                let mut total = f64::from(first?);
                for _ in 1..info.channels {
                    total += f64::from(samples.next().context("incomplete FLAC frame")??);
                }
                stream.push((total / scale / f64::from(info.channels)).clamp(-1.0, 1.0) as f32)?;
            }
            continue;
        }
        anyhow::ensure!(
            riff_length_matches(path)?,
            "native WAV has an incomplete RIFF length: {}",
            path.display()
        );
        let mut reader = WavReader::open(path)
            .with_context(|| format!("opening native WAV {}", path.display()))?;
        let spec = reader.spec();
        anyhow::ensure!(
            spec.channels > 0 && (4_000..=768_000).contains(&spec.sample_rate),
            "invalid native WAV format"
        );
        stream.change_rate(spec.sample_rate)?;
        let mut reader_samples: Box<dyn Iterator<Item = hound::Result<f32>> + '_> =
            match spec.sample_format {
                SampleFormat::Float => Box::new(reader.samples::<f32>()),
                SampleFormat::Int => Box::new(
                    reader
                        .samples::<NativePcm>()
                        .map(|sample| sample.map(|v| v.0)),
                ),
            };
        while let Some(first) = reader_samples.next() {
            if stream.frames.is_multiple_of(STREAM_BLOCK) {
                check()?;
            }
            let mut sum = first?;
            for _ in 1..spec.channels {
                sum += reader_samples
                    .next()
                    .context("incomplete native audio frame")??;
            }
            let value = sum / f32::from(spec.channels);
            anyhow::ensure!(value.is_finite(), "non-finite native WAV sample");
            let value = value.clamp(-1.0, 1.0);
            stream.push(value)?;
        }
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::{compress_wav_to_flac, load_audio_pcm_16k};
    use hound::{SampleFormat, WavSpec, WavWriter};
    use std::f32::consts::PI;

    #[test]
    fn recovers_unfinished_wav_without_changing_original() {
        use std::io::{Seek, SeekFrom, Write};
        let dir = std::env::temp_dir().join(format!("orca-recovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("directory");
        let source = dir.join("original.wav");
        let output = dir.join("recovered.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&source, spec).expect("writer");
        writer.write_sample(1234i16).expect("sample");
        writer.finalize().expect("finalize");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .expect("open");
        file.seek(SeekFrom::Start(40)).expect("seek");
        file.write_all(&0u32.to_le_bytes()).expect("stale header");
        drop(file);
        let original = std::fs::read(&source).expect("read");
        // An orphan from an interrupted earlier repair must not block retry.
        std::fs::write(output.with_extension("wav.tmp"), b"partial").expect("orphan");
        super::recover_interrupted_wav(&source, &output).expect("recover");
        assert_eq!(std::fs::read(&source).expect("read"), original);
        let samples: Vec<i16> = hound::WavReader::open(&output)
            .expect("open recovered")
            .samples::<i16>()
            .map(|v| v.expect("sample"))
            .collect();
        assert_eq!(samples, vec![1234]);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn detects_and_recovers_audio_appended_after_a_checkpoint() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("orca-checkpoint-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("directory");
        let source = dir.join("source.wav");
        let output = dir.join("recovered.wav");
        let spec = WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&source, spec).expect("writer");
        writer.write_sample(100i16).expect("sample");
        writer.finalize().expect("checkpoint");
        assert!(!super::wav_needs_recovery(&source).expect("valid"));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&source)
            .expect("open")
            .write_all(&200i16.to_le_bytes())
            .expect("append");
        assert!(super::wav_needs_recovery(&source).expect("stale"));
        super::recover_interrupted_wav(&source, &output).expect("recover");
        let samples = hound::WavReader::open(output)
            .expect("reader")
            .samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .expect("samples");
        assert_eq!(samples, vec![100, 200]);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn compresses_wav_to_flac_losslessly_and_reduces_size() {
        let dir = std::env::temp_dir().join(format!("orca-flac-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let wav_path = dir.join("sample.wav");
        let flac_path = dir.join("sample.flac");

        let spec = WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&wav_path, spec).expect("wav writer");
        let expected_samples: Vec<i16> = (0..32_000)
            .map(|i| ((2.0 * PI * 440.0 * i as f32 / 16_000.0).sin() * 12_000.0) as i16)
            .collect();
        for &s in &expected_samples {
            writer.write_sample(s).expect("write sample");
        }
        writer.finalize().expect("finalize wav");

        let info = compress_wav_to_flac(&wav_path, &flac_path).expect("compress flac");
        assert_eq!(info.codec, "flac");
        assert_eq!(info.sample_rate, 16_000);
        assert!(info.compressed_size_bytes < info.original_size_bytes);
        assert!(!info.checksum.is_empty());
        assert!(flac_path.is_file());

        let decoded_flac = load_audio_pcm_16k(&flac_path).expect("load flac");
        let decoded_wav = load_audio_pcm_16k(&wav_path).expect("load wav");
        assert_eq!(decoded_flac.len(), decoded_wav.len());
        for (a, b) in decoded_flac.iter().zip(decoded_wav.iter()) {
            assert!((a - b).abs() < 1e-5);
        }

        std::fs::remove_dir_all(dir).expect("cleanup");
    }
}
