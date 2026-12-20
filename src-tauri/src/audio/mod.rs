pub(crate) mod codec;
mod native;

use crate::meetings;
use crate::models::{AudioMessage, StreamState};
use crate::storage::{Database, MIB, available_space, meeting_recording_paths_at};
use crate::storage_settings::StorageManager;
use crate::transcription;
use anyhow::{Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::io::Write;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use std::time::Instant;
use tauri::{Emitter, Manager};
use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode,
    WaveFormat, initialize_mta,
};

const TARGET_SAMPLE_RATE: f64 = 16000.0;
const RESAMPLE_CHUNK: usize = 1024;
const TRANSCRIBE_CHUNK: usize = 16000 * 5;
// At most 20 seconds of audio waiting for the live worker across both sources.
const LIVE_QUEUE_CHUNKS: usize = 4;
const SLEEP_GAP_THRESHOLD: Duration = Duration::from_secs(2);

#[derive(Default)]
struct SignalWarnings {
    system_quiet_ms: u64,
    mic_high_ms: u64,
    system_high_ms: u64,
    system_quiet_reported: bool,
    mic_high_reported: bool,
    system_high_reported: bool,
}

impl SignalWarnings {
    fn observe(&mut self, microphone: f32, system: f32, elapsed_ms: u64) -> Vec<&'static str> {
        self.system_quiet_ms = if system < 0.0001 {
            self.system_quiet_ms.saturating_add(elapsed_ms)
        } else {
            0
        };
        self.mic_high_ms = if microphone >= 0.999 {
            self.mic_high_ms.saturating_add(elapsed_ms)
        } else {
            0
        };
        self.system_high_ms = if system >= 0.999 {
            self.system_high_ms.saturating_add(elapsed_ms)
        } else {
            0
        };
        let mut warnings = Vec::new();
        if self.system_quiet_ms >= 30_000 && !self.system_quiet_reported {
            self.system_quiet_reported = true;
            warnings.push("system_quiet");
        }
        if self.mic_high_ms >= 500 && !self.mic_high_reported {
            self.mic_high_reported = true;
            warnings.push("microphone_high");
        }
        if self.system_high_ms >= 500 && !self.system_high_reported {
            self.system_high_reported = true;
            warnings.push("system_high");
        }
        warnings
    }

    fn pause(&mut self) {
        self.system_quiet_ms = 0;
        self.mic_high_ms = 0;
        self.system_high_ms = 0;
    }
}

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

const FOLLOW_DEFAULT: &str = "@default";
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
const PACKET_GRACE: Duration = Duration::from_millis(150);
const GAP_TOLERANCE: Duration = Duration::from_millis(25);

struct Endpoint {
    client: AudioClient,
    capture: AudioCaptureClient,
    id: String,
}

impl Endpoint {
    fn read(&self, align: usize, buffer: &mut Vec<u8>) -> Result<Option<wasapi::BufferInfo>> {
        let Some(frames) = self
            .capture
            .get_next_packet_size()?
            .filter(|frames| *frames > 0)
        else {
            return Ok(None);
        };
        buffer.resize(frames as usize * align, 0);
        let (frames, info) = self.capture.read_from_device(buffer)?;
        buffer.truncate(frames as usize * align);
        Ok((frames > 0).then_some(info))
    }
}

#[derive(Default)]
struct SourceTimeline {
    base: Duration,
    frames: u64,
}

impl SourceTimeline {
    fn end(&self, rate: u32) -> Duration {
        self.base + Duration::from_secs_f64(self.frames as f64 / f64::from(rate))
    }

    fn gap_frames(&self, target: Duration, rate: u32) -> u64 {
        (target.saturating_sub(self.end(rate)).as_secs_f64() * f64::from(rate)).round() as u64
    }

    fn change_rate(&mut self, old_rate: u32) {
        self.base = self.end(old_rate);
        self.frames = 0;
    }
}

// WASAPI packet timestamps use the Windows performance counter in 100 ns units.
fn performance_time() -> Option<Duration> {
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    let (mut ticks, mut frequency) = (0, 0);
    // Both calls write to valid local i64 values.
    let valid = unsafe {
        QueryPerformanceCounter(&mut ticks) != 0 && QueryPerformanceFrequency(&mut frequency) != 0
    };
    (valid && ticks >= 0 && frequency > 0)
        .then(|| Duration::from_secs_f64(ticks as f64 / frequency as f64))
}

fn packet_position(
    info: &wasapi::BufferInfo,
    elapsed: Duration,
    counter_now: Option<Duration>,
) -> Option<Duration> {
    if info.flags.timestamp_error || info.timestamp == 0 {
        return None;
    }
    let packet = Duration::from_nanos(info.timestamp.saturating_mul(100));
    let age = counter_now?.checked_sub(packet)?;
    // Ignore stale or invalid driver timestamps, including packets predating the active timeline.
    Some(elapsed.saturating_sub(age.min(elapsed)))
}

fn enqueue_live_chunk(
    tx: &mpsc::SyncSender<AudioMessage>,
    message: AudioMessage,
    incomplete: &AtomicBool,
) {
    if tx.try_send(message).is_err() {
        // Never wait for inference or let a disconnected worker interrupt capture.
        incomplete.store(true, Ordering::SeqCst);
    }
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
        (24, SampleType::Int) => buf
            .chunks_exact(3)
            .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0)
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
    let (warning_mib, stop_mib) = Database::open(&storage_paths.data_root)?.disk_guard_mib()?;
    let (warning_bytes, stop_bytes) = (warning_mib * MIB, stop_mib * MIB);
    if free_space < stop_bytes {
        anyhow::bail!("insufficient storage: {free_space} bytes available, {stop_bytes} required");
    }

    meetings::initialize(&storage_paths, &meeting_id, &mic_id, &sys_id)?;
    let mic_path = recording_paths.microphone.clone();
    let sys_path = recording_paths.system.clone();
    let mic_flac_path = recording_paths.microphone_flac.clone();
    let sys_flac_path = recording_paths.system_flac.clone();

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
        let device = if device_id == FOLLOW_DEFAULT {
            enumerator.get_default_device(dir)?
        } else {
            enumerator.get_device(device_id)?
        };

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

        Ok((
            Endpoint {
                client,
                capture: capture_client,
                id: device.get_id()?,
            },
            format,
            block_align,
            resampler,
        ))
    };

    let (mic_endpoint, mut mic_fmt, mut mic_align, mut mic_resampler) =
        setup_device(&mic_id, Direction::Capture)?;
    let (sys_endpoint, mut sys_fmt, mut sys_align, mut sys_resampler) =
        setup_device(&sys_id, Direction::Render)?;
    let mut mic_endpoint = Some(mic_endpoint);
    let mut sys_endpoint = Some(sys_endpoint);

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
    // Keep the device-format streams independently from the 16 kHz derived files.
    let mic_native_format = native::NativeFormat::from_wave(&mic_fmt)?;
    let sys_native_format = native::NativeFormat::from_wave(&sys_fmt)?;
    let manifest = serde_json::json!({
        "version": 1,
        "parts": "The first WAV uses base_file; later parts append -part-NNNN before .wav.",
        "microphone": {"base_file": recording_paths.microphone_native.file_name().context("missing native filename")?.to_string_lossy(), "format": mic_native_format},
        "system": {"base_file": recording_paths.system_native.file_name().context("missing native filename")?.to_string_lossy(), "format": sys_native_format}
    });
    std::fs::write(
        recording_paths.directory.join("native_audio.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    let mut mic_native =
        native::NativeWavWriter::create(&recording_paths.microphone_native, mic_native_format)?;
    let mut sys_native =
        native::NativeWavWriter::create(&recording_paths.system_native, sys_native_format)?;

    // --------------------------------------------------
    // 4. TRANSCRIPTION CHANNEL
    // --------------------------------------------------

    let (tx, rx) = mpsc::sync_channel::<AudioMessage>(LIVE_QUEUE_CHUNKS);

    let transcription_failed = Arc::new(AtomicBool::new(false));
    let transcription_finished = Arc::new(AtomicBool::new(false));
    let transcribe_thread = transcription::spawn(
        app.clone(),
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
        level_peak: 0.0,
    };

    let mut sys_state = StreamState {
        accum: Vec::with_capacity(2048),
        transcribe_buf: Vec::with_capacity(TRANSCRIBE_CHUNK),
        time_ms: 0,
        source_name: "system",
        speaker_name: "Remote",
        level_peak: 0.0,
    };

    // --------------------------------------------------
    // 6. AUDIO PROCESSING
    // --------------------------------------------------

    let process = |buf: &[u8],
                   fmt: &WaveFormat,
                   state: &mut StreamState,
                   resampler: &mut SincFixedIn<f32>,
                   writer: &mut WavWriter<_>,
                   tx: &mpsc::SyncSender<AudioMessage>|
     -> Result<()> {
        if buf.is_empty() {
            return Ok(());
        }

        let samples = decode_and_downmix(
            buf,
            fmt.get_bitspersample(),
            fmt.get_subformat()?,
            fmt.get_nchannels() as usize,
        )?;
        for sample in &samples {
            if sample.is_finite() {
                state.level_peak = state.level_peak.max(sample.abs().min(1.0));
            }
        }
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

            enqueue_live_chunk(
                tx,
                AudioMessage::Chunk {
                    source: state.source_name,
                    speaker: state.speaker_name,
                    time_ms: state.time_ms,
                    samples: chunk_samples,
                },
                &transcription_failed,
            );

            state.time_ms += duration_ms_for_samples(TRANSCRIBE_CHUNK, TARGET_SAMPLE_RATE as u32);
        }

        Ok(())
    };

    // --------------------------------------------------
    // 8. CAPTURE LOOP
    // --------------------------------------------------

    let mut low_disk = false;
    let mut disk_warning_sent = false;
    let mut preview_warning_sent = false;
    let captured_ms = app
        .state::<crate::state::RecorderState>()
        .captured_ms
        .clone();
    let mut event_log = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(recording_paths.directory.join("capture_events.jsonl"))?;
    let mut log_event = |time: Duration, kind: &str, source: &str, detail: &str| {
        let entry = serde_json::json!({"time_ms": time.as_millis() as u64, "type": kind, "source": source, "detail": detail});
        if let Err(error) = writeln!(event_log, "{entry}") {
            tracing::warn!(%error, "unable to write capture event");
        }
    };
    let mut mic_timeline = SourceTimeline::default();
    let mut sys_timeline = SourceTimeline::default();
    let mut mic_probe = None;
    let mut sys_probe = None;
    let mut packet = Vec::new();
    let silence = [0_u8; 32768];
    let started = Instant::now();
    for (endpoint, source) in [
        (&mut mic_endpoint, "microphone"),
        (&mut sys_endpoint, "system"),
    ] {
        if let Some(device) = endpoint.as_ref() {
            match device.client.start_stream() {
                Ok(()) => log_event(Duration::ZERO, "device_started", source, &device.id),
                Err(error) => {
                    tracing::warn!(%error, source, "initial audio start failed; retrying");
                    *endpoint = None;
                }
            }
        }
    }
    let mut excluded = Duration::ZERO;
    let mut pause_started: Option<Instant> = None;
    let mut active_elapsed = Duration::ZERO;
    let (heartbeat_tx, heartbeat_rx) = mpsc::sync_channel(1);
    let heartbeat_paths = storage_paths.clone();
    let heartbeat_id = meeting_id.clone();
    thread::spawn(move || {
        while heartbeat_rx.recv().is_ok() {
            meetings::heartbeat(&heartbeat_paths, &heartbeat_id);
        }
    });
    let pad = |target: Duration,
               timeline: &mut SourceTimeline,
               fmt: &WaveFormat,
               align: usize,
               native: &mut native::NativeWavWriter,
               state: &mut StreamState,
               resampler: &mut SincFixedIn<f32>,
               writer: &mut WavWriter<std::io::BufWriter<std::fs::File>>|
     -> Result<()> {
        let mut remaining = timeline.gap_frames(target, fmt.get_samplespersec());
        let batch = silence.len() / align;
        anyhow::ensure!(batch > 0, "audio frame exceeds silence buffer");
        while remaining > 0 {
            let frames = remaining.min(batch as u64);
            let bytes = &silence[..frames as usize * align];
            native.write_frames(bytes)?;
            process(bytes, fmt, state, resampler, writer, &tx)?;
            timeline.frames += frames;
            remaining -= frames;
        }
        Ok(())
    };
    let capture_result: Result<()> = (|| {
        let mut last_tick = std::time::Instant::now();
        let mut last_heartbeat = std::time::Instant::now();
        let mut last_level_update = std::time::Instant::now();
        let mut signal_warnings = SignalWarnings::default();
        let mut streams_paused = false;
        while running.load(Ordering::SeqCst) {
            if transcription_failed.load(Ordering::SeqCst) && !preview_warning_sent {
                let _ = app.emit("live-transcription-incomplete", ());
                preview_warning_sent = true;
            }
            let now = std::time::Instant::now();
            if now.duration_since(last_heartbeat) >= Duration::from_secs(5) {
                match available_space(&recording_paths.directory) {
                    Ok(bytes) if bytes < stop_bytes => {
                        low_disk = true;
                        break;
                    }
                    Ok(bytes) if bytes < warning_bytes && !disk_warning_sent => {
                        let _ = app.emit("recording-disk-warning", ());
                        disk_warning_sent = true;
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
                mic_native
                    .checkpoint()
                    .context("failed to checkpoint native microphone WAV")?;
                sys_native
                    .checkpoint()
                    .context("failed to checkpoint native system WAV")?;
                let _ = heartbeat_tx.try_send(());
                last_heartbeat = now;
            }
            let was_suspended = sleep_gap_detected(last_tick, now);
            if was_suspended {
                if pause_started.is_none() {
                    excluded += now.duration_since(last_tick);
                }
                log_event(
                    active_elapsed,
                    "sleep_or_stall",
                    "",
                    "Reopening audio devices",
                );
                let _ = app.emit(
                    "recording-device-notice",
                    "Orca is reconnecting audio devices after an interruption.",
                );
                for endpoint in [&mut mic_endpoint, &mut sys_endpoint] {
                    if let Some(device) = endpoint.take() {
                        let _ = device.client.stop_stream();
                    }
                }
            }
            last_tick = now;

            if paused.load(Ordering::SeqCst) {
                if !streams_paused {
                    for endpoint in [&mut mic_endpoint, &mut sys_endpoint] {
                        if let Some(device) = endpoint.take() {
                            let _ = device.client.stop_stream();
                        }
                    }
                    pause_started = Some(now);
                    log_event(active_elapsed, "paused", "", "");
                    mic_state.level_peak = 0.0;
                    sys_state.level_peak = 0.0;
                    signal_warnings.pause();
                    let _ = app.emit("recording-levels", (0.0_f32, 0.0_f32));
                    streams_paused = true;
                }
                thread::sleep(Duration::from_millis(50));
                continue;
            }

            if streams_paused {
                if let Some(pause_start) = pause_started.take() {
                    excluded += now.duration_since(pause_start);
                }
                mic_probe = None;
                sys_probe = None;
                log_event(active_elapsed, "resumed", "", "");
                streams_paused = false;
                last_level_update = now;
            }
            active_elapsed = now.duration_since(started).saturating_sub(excluded);
            let counter = performance_time();
            for (
                selection,
                direction,
                endpoint,
                fmt,
                align,
                resampler,
                native,
                state,
                writer,
                timeline,
                probe,
            ) in [
                (
                    &mic_id,
                    Direction::Capture,
                    &mut mic_endpoint,
                    &mut mic_fmt,
                    &mut mic_align,
                    &mut mic_resampler,
                    &mut mic_native,
                    &mut mic_state,
                    &mut mic_writer,
                    &mut mic_timeline,
                    &mut mic_probe,
                ),
                (
                    &sys_id,
                    Direction::Render,
                    &mut sys_endpoint,
                    &mut sys_fmt,
                    &mut sys_align,
                    &mut sys_resampler,
                    &mut sys_native,
                    &mut sys_state,
                    &mut sys_writer,
                    &mut sys_timeline,
                    &mut sys_probe,
                ),
            ] {
                let source = state.source_name;
                let follows_default = selection == FOLLOW_DEFAULT;
                if (endpoint.is_none() || follows_default)
                    && probe.is_none_or(|last| now.duration_since(last) >= RETRY_INTERVAL)
                {
                    *probe = Some(now);
                    let default_changed = follows_default
                        && endpoint.as_ref().is_some_and(|current| {
                            enumerator
                                .get_default_device(direction)
                                .and_then(|device| device.get_id())
                                .is_ok_and(|id| id != current.id)
                        });
                    if endpoint.is_none() || default_changed {
                        if let Ok((replacement, new_fmt, new_align, new_resampler)) =
                            setup_device(selection, direction)
                            && let Ok(native_format) = native::NativeFormat::from_wave(&new_fmt)
                            && replacement.client.start_stream().is_ok()
                        {
                            if let Some(old) = endpoint.take() {
                                let _ = old.client.stop_stream();
                            }
                            if fmt.get_samplespersec() != new_fmt.get_samplespersec() {
                                // Drain the old-rate input before changing the resampler.
                                let remaining =
                                    (RESAMPLE_CHUNK - state.accum.len()) % RESAMPLE_CHUNK;
                                if remaining > 0 {
                                    let boundary = timeline.end(fmt.get_samplespersec())
                                        + Duration::from_secs_f64(
                                            remaining as f64 / f64::from(fmt.get_samplespersec()),
                                        );
                                    pad(
                                        boundary, timeline, fmt, *align, native, state, resampler,
                                        writer,
                                    )?;
                                }
                                timeline.change_rate(fmt.get_samplespersec());
                                *resampler = new_resampler;
                            }
                            native.change_format(native_format)?;
                            *fmt = new_fmt;
                            *align = new_align;
                            let detail = serde_json::json!({"device_id": replacement.id, "format": native_format});
                            log_event(
                                active_elapsed,
                                if default_changed {
                                    "default_changed"
                                } else {
                                    "device_reconnected"
                                },
                                source,
                                &detail.to_string(),
                            );
                            if default_changed || timeline.frames > 0 || !timeline.base.is_zero() {
                                let _ = app.emit(
                                    "recording-device-notice",
                                    format!("{source} audio device connected."),
                                );
                            }
                            *endpoint = Some(replacement);
                        }
                    }
                }

                let info = match endpoint
                    .as_ref()
                    .map(|device| device.read(*align, &mut packet))
                {
                    Some(Ok(info)) => info,
                    Some(Err(error)) => {
                        tracing::warn!(%error, source, "audio device unavailable");
                        if let Some(device) = endpoint.take() {
                            let _ = device.client.stop_stream();
                            log_event(active_elapsed, "device_lost", source, &device.id);
                        }
                        *probe = Some(now);
                        let _ = app.emit("recording-device-notice", format!("{source} audio disconnected. Orca is recording silence for that source while it reconnects."));
                        None
                    }
                    None => None,
                };
                if let Some(info) = info {
                    let rate = fmt.get_samplespersec();
                    if let Some(position) = packet_position(&info, active_elapsed, counter)
                        && position.saturating_sub(timeline.end(rate)) >= GAP_TOLERANCE
                    {
                        let gap_start = timeline.end(rate);
                        log_event(
                            gap_start,
                            "audio_gap",
                            source,
                            &format!("{} ms", (position - gap_start).as_millis()),
                        );
                        pad(
                            position, timeline, fmt, *align, native, state, resampler, writer,
                        )?;
                    }
                    native.write_frames(&packet)?;
                    process(&packet, fmt, state, resampler, writer, &tx)?;
                    timeline.frames += (packet.len() / *align) as u64;
                } else {
                    // Loopback can deliver no packets while the output is quiet.
                    let target = active_elapsed.saturating_sub(PACKET_GRACE);
                    pad(
                        target, timeline, fmt, *align, native, state, resampler, writer,
                    )?;
                }
            }

            captured_ms.store(
                duration_ms_for_samples(
                    mic_writer.duration().max(sys_writer.duration()) as usize,
                    TARGET_SAMPLE_RATE as u32,
                ),
                Ordering::Relaxed,
            );

            if now.duration_since(last_level_update) >= Duration::from_millis(250) {
                let elapsed_ms = now
                    .duration_since(last_level_update)
                    .as_millis()
                    .min(u64::MAX as u128) as u64;
                for warning in
                    signal_warnings.observe(mic_state.level_peak, sys_state.level_peak, elapsed_ms)
                {
                    let _ = app.emit("recording-signal-warning", warning);
                }
                let _ = app.emit(
                    "recording-levels",
                    (mic_state.level_peak, sys_state.level_peak),
                );
                mic_state.level_peak = 0.0;
                sys_state.level_peak = 0.0;
                last_level_update = now;
            }

            thread::sleep(Duration::from_millis(5));
        }

        Ok(())
    })();

    // --------------------------------------------------
    // 9. STOP AUDIO STREAMS
    // --------------------------------------------------

    tracing::info!("audio streams stopping");

    for device in [mic_endpoint, sys_endpoint].into_iter().flatten() {
        let _ = device.client.stop_stream();
    }
    let capture_elapsed = started.elapsed();
    log_event(active_elapsed, "stopped", "", "");
    let alignment_result = (|| -> Result<()> {
        if capture_result.is_ok() && !low_disk {
            let end = mic_timeline
                .end(mic_fmt.get_samplespersec())
                .max(sys_timeline.end(sys_fmt.get_samplespersec()));
            pad(
                end,
                &mut mic_timeline,
                &mic_fmt,
                mic_align,
                &mut mic_native,
                &mut mic_state,
                &mut mic_resampler,
                &mut mic_writer,
            )?;
            pad(
                end,
                &mut sys_timeline,
                &sys_fmt,
                sys_align,
                &mut sys_native,
                &mut sys_state,
                &mut sys_resampler,
                &mut sys_writer,
            )?;
        }
        Ok(())
    })();
    drop(heartbeat_tx);

    // --------------------------------------------------
    // 10. FLUSH REMAINING AUDIO
    // --------------------------------------------------

    let flush_stream = |state: &mut StreamState,
                        resampler: &mut SincFixedIn<f32>,
                        writer: &mut WavWriter<_>,
                        tx: &mpsc::SyncSender<AudioMessage>|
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

            enqueue_live_chunk(
                tx,
                AudioMessage::Chunk {
                    source: state.source_name,
                    speaker: state.speaker_name,
                    time_ms: state.time_ms,
                    samples: chunk_samples,
                },
                &transcription_failed,
            );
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
    let mic_native_result = mic_native.finish();
    let sys_native_result = sys_native.finish();

    if let Err(error) = &mic_finalize_result {
        tracing::error!(path = %mic_path.display(), error = %error, "microphone WAV finalization failed; partial file preserved");
    }
    if let Err(error) = &sys_finalize_result {
        tracing::error!(path = %sys_path.display(), error = %error, "system WAV finalization failed; partial file preserved");
    }

    // --------------------------------------------------
    // 12. STOP TRANSCRIPTION THREAD
    // --------------------------------------------------

    let _ = tx.try_send(AudioMessage::Stop);
    drop(tx);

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
    alignment_result?;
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
    mic_native_result.context("native microphone WAV finalization failed")?;
    sys_native_result.context("native system WAV finalization failed")?;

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

    if let Err(error) = worker_result {
        tracing::warn!(%error, "live transcription did not stop cleanly; recording preserved");
        transcription_failed.store(true, Ordering::SeqCst);
    }
    if transcription_failed.load(Ordering::SeqCst) && !preview_warning_sent {
        let _ = app.emit("live-transcription-incomplete", ());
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
            let wav_size = std::fs::metadata(wav_path)?.len();
            let compression = if available_space(&recording_paths.directory)
                .is_ok_and(|free| free >= stop_bytes.saturating_add(wav_size))
            {
                codec::compress_wav_to_flac(wav_path, flac_path)
            } else {
                Err(anyhow::anyhow!(
                    "insufficient free space for a safe derived FLAC copy"
                ))
            };
            match compression {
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

    if let Err(error) = native::write_inventory(&recording_paths, active_elapsed, capture_elapsed) {
        tracing::warn!(%error, "unable to write native recording inventory");
    }
    meetings::update_status(&storage_paths, &meeting_id, "completed", Some(duration_ms));

    tracing::info!("recording completed");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        SignalWarnings, decode_and_downmix, duration_ms_for_samples, enqueue_live_chunk,
        sleep_gap_detected,
    };
    use crate::models::AudioMessage;
    use rubato::{
        Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };
    use wasapi::SampleType;

    #[test]
    fn source_timeline_fills_gaps_across_rate_changes() {
        use std::time::Duration;
        let mut timeline = super::SourceTimeline {
            frames: 48_000,
            ..Default::default()
        };
        let after_gap = Duration::from_millis(1250);
        let missing = timeline.gap_frames(after_gap, 48_000);
        assert_eq!(missing, 12_000);
        timeline.frames += missing;
        timeline.change_rate(48_000);
        timeline.frames += 4_410;
        assert_eq!(timeline.end(44_100), Duration::from_millis(1350));
        assert_eq!(timeline.gap_frames(after_gap, 44_100), 0);
    }

    #[test]
    fn packet_timestamps_are_mapped_to_active_recording_time() {
        use std::time::Duration;
        let info = wasapi::BufferInfo::new(0, 0, 99_000_000);
        assert_eq!(
            super::packet_position(&info, Duration::from_secs(2), Some(Duration::from_secs(10))),
            Some(Duration::from_millis(1900)),
        );
        let invalid = wasapi::BufferInfo::new(4, 0, 99_000_000);
        assert_eq!(
            super::packet_position(
                &invalid,
                Duration::from_secs(2),
                Some(Duration::from_secs(10))
            ),
            None
        );
    }

    #[test]
    fn signal_warnings_require_sustained_levels_and_exclude_paused_time() {
        let mut monitor = SignalWarnings::default();
        assert!(monitor.observe(0.5, 0.0, 29_000).is_empty());
        monitor.pause();
        assert!(monitor.observe(0.5, 0.0, 29_000).is_empty());
        assert_eq!(monitor.observe(0.5, 0.0, 1_000), vec!["system_quiet"]);
        assert!(monitor.observe(1.0, 0.5, 250).is_empty());
        assert_eq!(monitor.observe(1.0, 0.5, 250), vec!["microphone_high"]);
        assert!(monitor.observe(1.0, 0.5, 500).is_empty());
    }

    #[test]
    fn live_queue_never_blocks_capture_when_full_or_disconnected() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let incomplete = AtomicBool::new(false);
        enqueue_live_chunk(&tx, AudioMessage::Stop, &incomplete);
        assert!(!incomplete.load(Ordering::SeqCst));
        enqueue_live_chunk(&tx, AudioMessage::Stop, &incomplete);
        assert!(incomplete.load(Ordering::SeqCst));
        incomplete.store(false, Ordering::SeqCst);
        drop(rx);
        enqueue_live_chunk(&tx, AudioMessage::Stop, &incomplete);
        assert!(incomplete.load(Ordering::SeqCst));
    }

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
    fn decodes_packed_twenty_four_bit_pcm() {
        let bytes = [0xff, 0xff, 0x7f, 0x00, 0x00, 0x80];
        let result = decode_and_downmix(&bytes, 24, SampleType::Int, 1).expect("24-bit samples");
        assert!((result[0] - 1.0).abs() < 0.000001);
        assert_eq!(result[1], -1.0);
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
