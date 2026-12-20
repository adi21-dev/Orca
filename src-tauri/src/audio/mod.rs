pub(crate) mod codec;

use crate::meetings;
use crate::models::{AudioMessage, StreamState};
use crate::storage::{
    Database, MIN_FREE_SPACE_BYTES, available_space, has_sufficient_space,
    meeting_recording_paths_at,
};
use crate::storage_settings::StorageManager;
use crate::transcription;
use anyhow::{Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tauri::Manager;
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};

const TARGET_SAMPLE_RATE: f64 = 16000.0;
const RESAMPLE_CHUNK: usize = 1024;
const TRANSCRIBE_CHUNK: usize = 16000 * 5;
const SLEEP_GAP_THRESHOLD: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub(crate) struct LowDiskStop;
impl std::fmt::Display for LowDiskStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recording stopped because disk space is low")
    }
}
impl std::error::Error for LowDiskStop {}

#[derive(Debug)]
pub(crate) struct SleepInterrupted;
impl std::fmt::Display for SleepInterrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recording stopped after a system sleep or prolonged interruption")
    }
}
impl std::error::Error for SleepInterrupted {}

fn sleep_gap_detected(last_tick: std::time::Instant, now: std::time::Instant) -> bool {
    now.duration_since(last_tick) >= SLEEP_GAP_THRESHOLD
}

fn decode_and_downmix(
    buf: &[u8],
    bits: u16,
    sample_type: SampleType,
    channels: usize,
) -> Result<Vec<f32>> {
    if channels == 0 {
        anyhow::bail!("Invalid channel count");
    }

    let mono = match (bits, sample_type) {
        (32, SampleType::Float) => buf
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_ne_bytes(*b))
            .collect::<Vec<_>>(),
        (16, SampleType::Int) => buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_ne_bytes(*b) as f32 / 32768.0)
            .collect::<Vec<_>>(),
        (32, SampleType::Int) => buf
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| i32::from_ne_bytes(*b) as f32 / 2147483648.0)
            .collect::<Vec<_>>(),
        _ => anyhow::bail!("Unsupported audio format: {} bits, {:?}", bits, sample_type),
    };

    Ok(mono
        .chunks(channels)
        .map(|chunk| chunk.iter().sum::<f32>() / chunk.len() as f32)
        .collect())
}

#[allow(dead_code)]
pub(crate) fn duration_ms_for_samples(samples: usize, sample_rate: u32) -> u64 {
    ((samples as u128 * 1000) / sample_rate as u128) as u64
}

// MAIN AUDIO PIPELINE
// --------------------------------------------------

pub(crate) fn run_pipeline(
    app: tauri::AppHandle,
    meeting_id: String,
    mic_id: String,
    sys_id: String,
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) -> Result<()> {
    // --------------------------------------------------
    // 1. STORAGE DIRECTORY
    // --------------------------------------------------

    let storage_paths = app.state::<StorageManager>().paths()?;
    if !storage_paths.data_root.is_dir() {
        anyhow::bail!("configured data directory is unavailable");
    }
    let recording_paths = meeting_recording_paths_at(&storage_paths.recordings, &meeting_id)?;
    std::fs::create_dir_all(&recording_paths.directory)?;
    // Hold a cross-process lease until capture and finalization have finished.
    let _recording_lease = meetings::acquire_recording_lease(&recording_paths.directory)?;
    let free_space = available_space(&recording_paths.directory)?;
    if !has_sufficient_space(free_space) {
        anyhow::bail!(
            "insufficient storage: {free_space} bytes available, {MIN_FREE_SPACE_BYTES} required"
        );
    }

    meetings::initialize(&storage_paths, &meeting_id, &mic_id, &sys_id)?;
    let mic_path = recording_paths.microphone;
    let sys_path = recording_paths.system;
    let mic_flac_path = recording_paths.microphone_flac;
    let sys_flac_path = recording_paths.system_flac;

    let live_version_id = match Database::open(&storage_paths.data_root) {
        Ok(db) => {
            let model_name = std::path::Path::new(crate::storage::MODEL_RESOURCE)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| crate::storage::MODEL_RESOURCE.to_string());
            match db.create_transcript_version(
                &meeting_id,
                "live",
                "live_capture",
                Some(&model_name),
                Some(&model_name),
                None,
                None,
                None,
                "{}",
            ) {
                Ok(version_id) => {
                    let _ = db.set_active_version_if_unset(&meeting_id, version_id);
                    Some(version_id)
                }
                Err(error) => {
                    tracing::warn!(error = %error, "failed to create live transcript version");
                    None
                }
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "failed to open database for live transcript version");
            None
        }
    };

    // --------------------------------------------------
    // 2. INITIALIZE COM AND DEVICES
    // --------------------------------------------------

    initialize_mta().ok().context("Failed to initialize COM")?;

    tracing::debug!("COM initialized");

    let enumerator = DeviceEnumerator::new()?;

    let setup_device = |device_id: &str, dir: Direction| -> Result<_> {
        let device = enumerator.get_device(device_id)?;

        tracing::debug!(direction = ?dir, "audio device initialized");

        let mut client = device.get_iaudioclient()?;

        let format = client.get_mixformat()?;

        let (def_time, _) = client.get_device_period()?;

        let mode = StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: def_time,
        };

        client.initialize_client(&format, Direction::Capture, mode, None)?;

        let capture_client = client.get_audiocaptureclient()?;

        let block_align = format.get_blockalign() as usize;

        let device_rate = format.get_samplespersec() as f64;

        if device_rate <= 0.0 {
            anyhow::bail!("Invalid audio sample rate");
        }

        let resample_ratio = TARGET_SAMPLE_RATE / device_rate;

        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = SincFixedIn::<f32>::new(resample_ratio, 2.0, params, RESAMPLE_CHUNK, 1)?;

        Ok((client, capture_client, format, block_align, resampler))
    };

    // Microphone.
    let (mic_client, mic_capture, mic_fmt, mic_align, mut mic_resampler) =
        setup_device(&mic_id, Direction::Capture)?;

    // System audio loopback.
    let (sys_client, sys_capture, sys_fmt, sys_align, mut sys_resampler) =
        setup_device(&sys_id, Direction::Render)?;

    // --------------------------------------------------
    // 3. WAV FILES
    // --------------------------------------------------

    let wav_spec = WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };

    let mut mic_writer = WavWriter::create(&mic_path, wav_spec)?;

    let mut sys_writer = WavWriter::create(&sys_path, wav_spec)?;

    // --------------------------------------------------
    // 4. TRANSCRIPTION CHANNEL
    // --------------------------------------------------

    let (tx, rx) = mpsc::channel::<AudioMessage>();

    let transcription_failed = Arc::new(AtomicBool::new(false));
    let transcription_finished = Arc::new(AtomicBool::new(false));
    let transcribe_thread = transcription::spawn(
        app,
        meeting_id.clone(),
        storage_paths.data_root.clone(),
        live_version_id,
        rx,
        paused.clone(),
        running.clone(),
        transcription_failed.clone(),
        transcription_finished.clone(),
    );

    // --------------------------------------------------
    // 5. STREAM STATES
    // --------------------------------------------------

    let mut mic_state = StreamState {
        accum: Vec::with_capacity(2048),
        transcribe_buf: Vec::with_capacity(TRANSCRIBE_CHUNK),
        time_ms: 0,
        source_name: "microphone",
        speaker_name: "You",
    };

    let mut sys_state = StreamState {
        accum: Vec::with_capacity(2048),
        transcribe_buf: Vec::with_capacity(TRANSCRIBE_CHUNK),
        time_ms: 0,
        source_name: "system",
        speaker_name: "Remote",
    };

    // --------------------------------------------------
    // 6. AUDIO PROCESSING
    // --------------------------------------------------

    let process = |buf: &[u8],
                   fmt: &WaveFormat,
                   state: &mut StreamState,
                   resampler: &mut SincFixedIn<f32>,
                   writer: &mut WavWriter<_>,
                   tx: &mpsc::Sender<AudioMessage>|
     -> Result<()> {
        if buf.is_empty() {
            return Ok(());
        }

        let samples = decode_and_downmix(
            buf,
            fmt.get_validbitspersample(),
            fmt.get_subformat()?,
            fmt.get_nchannels() as usize,
        )?;
        state.accum.extend(samples);

        // Resample to 16 kHz.

        while state.accum.len() >= RESAMPLE_CHUNK {
            let input_chunk: Vec<f32> = state.accum.drain(..RESAMPLE_CHUNK).collect();

            let waves_out = resampler.process(&[input_chunk], None)?;

            for &sample in &waves_out[0] {
                let clamped = sample.clamp(-1.0, 1.0);

                writer.write_sample((clamped * 32767.0) as i16)?;

                state.transcribe_buf.push(clamped);
            }
        }

        // Send 5-second chunks to transcription.

        while state.transcribe_buf.len() >= TRANSCRIBE_CHUNK {
            let chunk_samples: Vec<f32> = state.transcribe_buf.drain(..TRANSCRIBE_CHUNK).collect();

            tx.send(AudioMessage::Chunk {
                source: state.source_name,
                speaker: state.speaker_name,
                time_ms: state.time_ms,
                samples: chunk_samples,
            })
            .context("Transcription worker disconnected")?;

            state.time_ms += duration_ms_for_samples(TRANSCRIBE_CHUNK, TARGET_SAMPLE_RATE as u32);
        }

        Ok(())
    };

    // --------------------------------------------------
    // 7. START AUDIO STREAMS
    // --------------------------------------------------

    tracing::info!("audio streams starting");

    mic_client.start_stream()?;
    sys_client.start_stream()?;

    tracing::info!("recording started");

    // --------------------------------------------------
    // 8. CAPTURE LOOP
    // --------------------------------------------------

    let mut low_disk = false;
    let capture_result: Result<()> = (|| {
        let mut last_tick = std::time::Instant::now();
        let mut last_heartbeat = std::time::Instant::now();
        while running.load(Ordering::SeqCst) {
            let now = std::time::Instant::now();
            if now.duration_since(last_heartbeat) >= Duration::from_secs(5) {
                match available_space(&recording_paths.directory) {
                    Ok(bytes) if !has_sufficient_space(bytes) => {
                        low_disk = true;
                        break;
                    }
                    Err(error) => tracing::warn!(%error, "unable to check recording disk space"),
                    _ => {}
                }
                // Checkpoint headers and buffered audio before advertising the heartbeat.
                mic_writer
                    .flush()
                    .context("failed to checkpoint microphone WAV")?;
                sys_writer
                    .flush()
                    .context("failed to checkpoint system WAV")?;
                meetings::heartbeat(&storage_paths, &meeting_id);
                last_heartbeat = now;
            }
            if sleep_gap_detected(last_tick, now) {
                return Err(SleepInterrupted.into());
            }
            last_tick = now;
            // Pause capture and time advancement.
            if paused.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(50));
                continue;
            }

            // Microphone capture.

            if let Some(frames) = mic_capture
                .get_next_packet_size()
                .context("microphone device unavailable during recording")?
                && frames > 0
            {
                let mut buf = vec![0u8; frames as usize * mic_align];

                let (frames_read, _) = mic_capture
                    .read_from_device(&mut buf)
                    .context("microphone capture failed during recording")?;
                {
                    let valid_bytes = (frames_read as usize)
                        .saturating_mul(mic_align)
                        .min(buf.len());

                    if valid_bytes > 0 {
                        process(
                            &buf[..valid_bytes],
                            &mic_fmt,
                            &mut mic_state,
                            &mut mic_resampler,
                            &mut mic_writer,
                            &tx,
                        )?;
                    }
                }
            }

            // System audio capture.

            if let Some(frames) = sys_capture
                .get_next_packet_size()
                .context("system audio device unavailable during recording")?
                && frames > 0
            {
                let mut buf = vec![0u8; frames as usize * sys_align];

                let (frames_read, _) = sys_capture
                    .read_from_device(&mut buf)
                    .context("system audio capture failed during recording")?;
                {
                    let valid_bytes = (frames_read as usize)
                        .saturating_mul(sys_align)
                        .min(buf.len());

                    if valid_bytes > 0 {
                        process(
                            &buf[..valid_bytes],
                            &sys_fmt,
                            &mut sys_state,
                            &mut sys_resampler,
                            &mut sys_writer,
                            &tx,
                        )?;
                    }
                }
            }

            thread::sleep(Duration::from_millis(5));
        }

        Ok(())
    })();

    // --------------------------------------------------
    // 9. STOP AUDIO STREAMS
    // --------------------------------------------------

    tracing::info!("audio streams stopping");

    let _ = mic_client.stop_stream();
    let _ = sys_client.stop_stream();

    // --------------------------------------------------
    // 10. FLUSH REMAINING AUDIO
    // --------------------------------------------------

    let flush_stream = |state: &mut StreamState,
                        resampler: &mut SincFixedIn<f32>,
                        writer: &mut WavWriter<_>,
                        tx: &mpsc::Sender<AudioMessage>|
     -> Result<()> {
        if !state.accum.is_empty() {
            state.accum.resize(RESAMPLE_CHUNK, 0.0);

            let input_chunk = mem::take(&mut state.accum);

            let waves_out = resampler.process(&[input_chunk], None)?;

            for &sample in &waves_out[0] {
                let clamped = sample.clamp(-1.0, 1.0);

                writer.write_sample((clamped * 32767.0) as i16)?;

                state.transcribe_buf.push(clamped);
            }
        }

        // Send remaining transcription samples.

        if !state.transcribe_buf.is_empty() {
            let chunk_samples = mem::take(&mut state.transcribe_buf);

            tx.send(AudioMessage::Chunk {
                source: state.source_name,
                speaker: state.speaker_name,
                time_ms: state.time_ms,
                samples: chunk_samples,
            })
            .context("Failed to send final audio chunk")?;
        }

        Ok(())
    };

    let mic_flush_result = flush_stream(&mut mic_state, &mut mic_resampler, &mut mic_writer, &tx);

    let sys_flush_result = flush_stream(&mut sys_state, &mut sys_resampler, &mut sys_writer, &tx);

    // --------------------------------------------------
    // 11. FINALIZE WAV FILES
    // --------------------------------------------------

    tracing::debug!("finalizing WAV files");

    // Include the final partial transcription chunk in the recorded duration.
    let duration_ms = duration_ms_for_samples(
        mic_writer.duration().max(sys_writer.duration()) as usize,
        TARGET_SAMPLE_RATE as u32,
    );
    let mic_finalize_result = mic_writer.finalize();
    let sys_finalize_result = sys_writer.finalize();

    if let Err(error) = &mic_finalize_result {
        tracing::error!(path = %mic_path.display(), error = %error, "microphone WAV finalization failed; partial file preserved");
    }
    if let Err(error) = &sys_finalize_result {
        tracing::error!(path = %sys_path.display(), error = %error, "system WAV finalization failed; partial file preserved");
    }

    // --------------------------------------------------
    // 12. STOP TRANSCRIPTION THREAD
    // --------------------------------------------------

    let _ = tx.send(AudioMessage::Stop);

    tracing::debug!("waiting for transcription worker");

    let shutdown_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !transcription_finished.load(Ordering::SeqCst)
        && std::time::Instant::now() < shutdown_deadline
    {
        thread::sleep(Duration::from_millis(10));
    }

    // The worker checks cancellation between inference jobs; bounded waiting avoids blocking forever.
    let worker_result = if transcription_finished.load(Ordering::SeqCst) {
        transcribe_thread.join().map_err(|_| {
            tracing::error!("transcription thread panicked; partial WAV files preserved");
            anyhow::anyhow!("Transcription thread panicked")
        })
    } else {
        tracing::warn!("transcription worker shutdown timed out; partial WAV files preserved");
        Err(anyhow::anyhow!("Transcription worker shutdown timed out"))
    };

    // --------------------------------------------------
    // 13. CHECK CLEANUP RESULTS
    // --------------------------------------------------

    if capture_result
        .as_ref()
        .err()
        .is_some_and(|error| error.downcast_ref::<SleepInterrupted>().is_some())
    {
        meetings::update_status(
            &storage_paths,
            &meeting_id,
            "interrupted",
            Some(duration_ms),
        );
        return Err(SleepInterrupted.into());
    }
    capture_result?;
    mic_flush_result?;
    sys_flush_result?;

    mic_finalize_result.map_err(|error| {
        tracing::error!(error = %error, "microphone WAV finalization failed");
        error
    })?;
    sys_finalize_result.map_err(|error| {
        tracing::error!(error = %error, "system WAV finalization failed");
        error
    })?;

    if low_disk {
        if let Ok(db) = Database::open(&storage_paths.data_root) {
            for (source, path) in [("microphone", &mic_path), ("system", &sys_path)] {
                if let Ok(metadata) = std::fs::metadata(path) {
                    let _ = db.finalize_recording_source(
                        &meeting_id,
                        source,
                        path,
                        "wav",
                        metadata.len(),
                        Some(metadata.len()),
                        None,
                    );
                }
            }
        }
        meetings::update_status(
            &storage_paths,
            &meeting_id,
            "interrupted",
            Some(duration_ms),
        );
        return Err(LowDiskStop.into());
    }

    worker_result?;

    if transcription_failed.load(Ordering::SeqCst) {
        anyhow::bail!("Transcription failed; partial recordings were preserved");
    }

    // --------------------------------------------------
    // 14. COMPRESS RECORDINGS TO FLAC & UPDATE METADATA
    // --------------------------------------------------

    if let Ok(db) = Database::open(&storage_paths.data_root) {
        for (source, wav_path, flac_path) in [
            ("microphone", &mic_path, &mic_flac_path),
            ("system", &sys_path, &sys_flac_path),
        ] {
            if !wav_path.is_file() {
                continue;
            }
            match codec::compress_wav_to_flac(wav_path, flac_path) {
                Ok(info) => {
                    if let Err(error) = db.finalize_recording_source(
                        &meeting_id,
                        source,
                        flac_path,
                        info.codec,
                        info.compressed_size_bytes,
                        Some(info.original_size_bytes),
                        Some(&info.checksum),
                    ) {
                        tracing::error!(
                            error = %error,
                            source,
                            "failed to update compressed recording source in database; keeping WAV"
                        );
                    } else if let Err(error) = std::fs::remove_file(wav_path) {
                        tracing::warn!(
                            error = %error,
                            path = %wav_path.display(),
                            "failed to remove temporary WAV after verified FLAC compression"
                        );
                    } else {
                        tracing::info!(
                            source,
                            original_bytes = info.original_size_bytes,
                            compressed_bytes = info.compressed_size_bytes,
                            "recording compressed to FLAC"
                        );
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        source,
                        "FLAC compression failed; keeping original WAV"
                    );
                    let wav_size = std::fs::metadata(wav_path).map(|m| m.len()).unwrap_or(0);
                    let checksum = codec::sha256_file(wav_path).ok();
                    let _ = db.finalize_recording_source(
                        &meeting_id,
                        source,
                        wav_path,
                        "wav",
                        wav_size,
                        Some(wav_size),
                        checksum.as_deref(),
                    );
                }
            }
        }
    } else {
        tracing::warn!("failed to open database for post-recording compression update");
    }

    meetings::update_status(&storage_paths, &meeting_id, "completed", Some(duration_ms));

    tracing::info!("recording completed");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{decode_and_downmix, duration_ms_for_samples, sleep_gap_detected};
    use rubato::{
        Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };
    use wasapi::SampleType;

    #[test]
    fn detects_a_sleep_gap_without_platform_clock_dependencies() {
        let now = std::time::Instant::now();
        assert!(!sleep_gap_detected(
            now,
            now + std::time::Duration::from_millis(1)
        ));
        assert!(sleep_gap_detected(
            now,
            now + std::time::Duration::from_secs(2)
        ));
    }

    #[test]
    fn converts_and_downmixes_integer_samples() {
        let mut bytes = Vec::new();
        for sample in [32767i16, -32768i16, 0, 16384] {
            bytes.extend_from_slice(&sample.to_ne_bytes());
        }
        let result = match decode_and_downmix(&bytes, 16, SampleType::Int, 2) {
            Ok(samples) => samples,
            Err(error) => panic!("valid 16-bit stereo samples should decode: {error}"),
        };
        assert_eq!(result.len(), 2);
        assert!((result[0] + 0.000015).abs() < 0.0001);
        assert!((result[1] - 0.25).abs() < 0.0001);
    }

    #[test]
    fn resamples_signal_with_production_configuration() {
        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let mut resampler = match SincFixedIn::<f32>::new(16_000.0 / 48_000.0, 2.0, params, 1024, 1)
        {
            Ok(resampler) => resampler,
            Err(error) => panic!("production resampler configuration should be valid: {error}"),
        };
        let input = vec![
            (0..1024)
                .map(|index| (index as f32 / 1024.0).sin())
                .collect::<Vec<_>>(),
        ];

        let output = match resampler.process(&input, None) {
            Ok(output) => output,
            Err(error) => panic!("deterministic resampling should succeed: {error}"),
        };

        assert_eq!(output.len(), 1);
        assert_eq!(output[0].len(), 298);
        assert!(output[0].iter().any(|sample| sample.abs() > 0.01));
    }

    #[test]
    fn calculates_duration_without_float_rounding() {
        assert_eq!(duration_ms_for_samples(16_000, 16_000), 1000);
        assert_eq!(duration_ms_for_samples(8_000, 16_000), 500);
        assert_eq!(
            duration_ms_for_samples(16_000 * 60 * 60 * 4 + 12_000, 16_000),
            14_400_750
        );
    }
}

// --------------------------------------------------
