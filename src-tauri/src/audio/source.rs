use super::events::CaptureEventLog;
use super::native::{NativeFormat, NativeWavWriter};
use super::{RESAMPLE_CHUNK, TARGET_SAMPLE_RATE, TRANSCRIBE_CHUNK, duration_ms_for_samples};
use crate::models::{AudioMessage, StreamState};
use anyhow::{Context, Result};
use hound::WavWriter;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::fs::File;
use std::io::BufWriter;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, SampleType, WaveFormat,
};

const FOLLOW_DEFAULT: &str = "@default";
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
const PACKET_GRACE: Duration = Duration::from_millis(150);
const GAP_TOLERANCE: Duration = Duration::from_millis(25);
static SILENCE: [u8; 32768] = [0; 32768];

pub(super) struct Endpoint {
    pub(super) client: AudioClient,
    pub(super) capture: AudioCaptureClient,
    pub(super) id: String,
}

impl Endpoint {
    pub(super) fn read(
        &self,
        align: usize,
        buffer: &mut Vec<u8>,
    ) -> Result<Option<wasapi::BufferInfo>> {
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
pub(super) struct SourceTimeline {
    pub(super) base: Duration,
    pub(super) frames: u64,
}

impl SourceTimeline {
    pub(super) fn end(&self, rate: u32) -> Duration {
        self.base + Duration::from_secs_f64(self.frames as f64 / f64::from(rate))
    }

    pub(super) fn gap_frames(&self, target: Duration, rate: u32) -> u64 {
        (target.saturating_sub(self.end(rate)).as_secs_f64() * f64::from(rate)).round() as u64
    }

    pub(super) fn change_rate(&mut self, old_rate: u32) {
        self.base = self.end(old_rate);
        self.frames = 0;
    }
}

// WASAPI packet timestamps use the Windows performance counter in 100 ns units.
pub(super) fn performance_time() -> Option<Duration> {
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

pub(super) fn packet_position(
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

pub(super) fn process_samples(
    buf: &[u8],
    fmt: &WaveFormat,
    state: &mut StreamState,
    resampler: &mut SincFixedIn<f32>,
    writer: &mut WavWriter<BufWriter<File>>,
    tx: &mpsc::SyncSender<AudioMessage>,
    transcription_failed: &AtomicBool,
) -> Result<()> {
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
            transcription_failed,
        );

        state.time_ms += duration_ms_for_samples(TRANSCRIBE_CHUNK, TARGET_SAMPLE_RATE as u32);
    }

    Ok(())
}

pub(super) fn flush_stream(
    state: &mut StreamState,
    resampler: &mut SincFixedIn<f32>,
    writer: &mut WavWriter<BufWriter<File>>,
    tx: &mpsc::SyncSender<AudioMessage>,
    transcription_failed: &AtomicBool,
) -> Result<()> {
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
            transcription_failed,
        );
    }

    Ok(())
}

pub(super) struct OpenedDevice {
    pub(super) endpoint: Endpoint,
    pub(super) fmt: WaveFormat,
    pub(super) align: usize,
    pub(super) resampler: SincFixedIn<f32>,
}

/// Friendly endpoint name for display; `fallback` is used only if Windows cannot report one.
pub(super) fn display_name(
    enumerator: &DeviceEnumerator,
    device_id: &str,
    dir: Direction,
    fallback: &str,
) -> String {
    let device = if device_id == FOLLOW_DEFAULT {
        enumerator.get_default_device(dir)
    } else {
        enumerator.get_device(device_id)
    };
    device
        .and_then(|device| device.get_friendlyname())
        .unwrap_or_else(|_| fallback.to_string())
}

pub(super) fn open_endpoint(
    enumerator: &DeviceEnumerator,
    device_id: &str,
    dir: Direction,
) -> Result<OpenedDevice> {
    let device = if device_id == FOLLOW_DEFAULT {
        enumerator.get_default_device(dir)?
    } else {
        enumerator.get_device(device_id)?
    };

    tracing::debug!(direction = ?dir, "audio device initialized");

    let mut client = device.get_iaudioclient()?;

    let format = client.get_mixformat()?;

    let (def_time, _) = client.get_device_period()?;

    let mode = wasapi::StreamMode::PollingShared {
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

    Ok(OpenedDevice {
        endpoint: Endpoint {
            client,
            capture: capture_client,
            id: device.get_id()?,
        },
        fmt: format,
        align: block_align,
        resampler,
    })
}

// A pinned device is retried by ID. Only a source following Windows defaults
// may replace a working endpoint. Failed default queries keep the current one.
fn probe_due(selection: &str, connected: bool, last: Option<Instant>, now: Instant) -> bool {
    (!connected || selection == FOLLOW_DEFAULT)
        && last.is_none_or(|then| now.duration_since(then) >= RETRY_INTERVAL)
}

fn needs_replacement(current: Option<&str>, default: Option<&str>) -> bool {
    current.is_none() || default.is_some_and(|id| Some(id) != current)
}

/// True when a reopen after pause or sleep reattaches the same device, which is not a change.
fn is_quiet_resume(suspended: Option<&str>, reopened: &str) -> bool {
    suspended == Some(reopened)
}

/// Timing shared by every source during one capture-loop iteration.
#[derive(Clone, Copy)]
pub(super) struct Clock {
    pub(super) now: Instant,
    pub(super) active_elapsed: Duration,
    pub(super) counter: Option<Duration>,
}

/// One capture stream (microphone or system loopback) and its derived 16 kHz output.
pub(super) struct CaptureSource {
    selection: String,
    direction: Direction,
    endpoint: Option<Endpoint>,
    fmt: WaveFormat,
    align: usize,
    resampler: SincFixedIn<f32>,
    native: NativeWavWriter,
    writer: WavWriter<BufWriter<File>>,
    state: StreamState,
    timeline: SourceTimeline,
    probe: Option<Instant>,
    /// Device ID released by a deliberate pause or sleep, so its reopen is not reported as a loss.
    suspended_id: Option<String>,
    packet: Vec<u8>,
}

impl CaptureSource {
    pub(super) fn new(
        selection: String,
        direction: Direction,
        device: OpenedDevice,
        writer: WavWriter<BufWriter<File>>,
        native: NativeWavWriter,
        source_name: &'static str,
        speaker_name: &'static str,
    ) -> Self {
        Self {
            selection,
            direction,
            endpoint: Some(device.endpoint),
            fmt: device.fmt,
            align: device.align,
            resampler: device.resampler,
            native,
            writer,
            state: StreamState {
                accum: Vec::with_capacity(2048),
                transcribe_buf: Vec::with_capacity(TRANSCRIBE_CHUNK),
                time_ms: 0,
                source_name,
                speaker_name,
                level_peak: 0.0,
            },
            timeline: SourceTimeline::default(),
            probe: None,
            suspended_id: None,
            packet: Vec::new(),
        }
    }

    pub(super) fn start(&mut self, events: &mut CaptureEventLog) {
        let source = self.state.source_name;
        let Some(device) = self.endpoint.as_ref() else {
            return;
        };
        match device.client.start_stream() {
            Ok(()) => events.log(Duration::ZERO, "device_started", source, &device.id),
            Err(error) => {
                tracing::warn!(%error, source, "initial audio start failed; retrying");
                self.endpoint = None;
            }
        }
    }

    pub(super) fn stop_device(&mut self) {
        if let Some(device) = self.endpoint.take() {
            let _ = device.client.stop_stream();
            self.suspended_id = Some(device.id);
        }
    }

    pub(super) fn reset_probe(&mut self) {
        self.probe = None;
    }

    pub(super) fn level_peak(&self) -> f32 {
        self.state.level_peak
    }

    pub(super) fn reset_level(&mut self) {
        self.state.level_peak = 0.0;
    }

    /// Frames written to the 16 kHz WAV so far.
    pub(super) fn written_frames(&self) -> u32 {
        self.writer.duration()
    }

    /// End of this source's captured timeline, in active recording time.
    pub(super) fn end(&self) -> Duration {
        self.timeline.end(self.fmt.get_samplespersec())
    }

    pub(super) fn checkpoint_wav(&mut self) -> Result<()> {
        let name = self.state.source_name;
        self.writer
            .flush()
            .with_context(|| format!("failed to checkpoint {name} WAV"))
    }

    pub(super) fn checkpoint_native(&mut self) -> Result<()> {
        let name = self.state.source_name;
        self.native
            .checkpoint()
            .with_context(|| format!("failed to checkpoint native {name} WAV"))
    }

    /// Writes silence until the timeline reaches `target`, keeping the WAV aligned with wall-clock time.
    pub(super) fn pad(
        &mut self,
        target: Duration,
        tx: &mpsc::SyncSender<AudioMessage>,
        failed: &AtomicBool,
    ) -> Result<()> {
        let mut remaining = self
            .timeline
            .gap_frames(target, self.fmt.get_samplespersec());
        let batch = SILENCE.len() / self.align;
        anyhow::ensure!(batch > 0, "audio frame exceeds silence buffer");
        while remaining > 0 {
            let frames = remaining.min(batch as u64);
            let bytes = &SILENCE[..frames as usize * self.align];
            self.native.write_frames(bytes)?;
            process_samples(
                bytes,
                &self.fmt,
                &mut self.state,
                &mut self.resampler,
                &mut self.writer,
                tx,
                failed,
            )?;
            self.timeline.frames += frames;
            remaining -= frames;
        }
        Ok(())
    }

    /// Reads one device packet, or pads silence when the device yields none or fails.
    pub(super) fn drain(
        &mut self,
        clock: Clock,
        app: &AppHandle,
        events: &mut CaptureEventLog,
        tx: &mpsc::SyncSender<AudioMessage>,
        failed: &AtomicBool,
    ) -> Result<()> {
        let source = self.state.source_name;
        let align = self.align;
        let read = self
            .endpoint
            .as_ref()
            .map(|device| device.read(align, &mut self.packet));
        let info = match read {
            Some(Ok(info)) => info,
            Some(Err(error)) => {
                tracing::warn!(%error, source, "audio device unavailable");
                if let Some(device) = self.endpoint.take() {
                    let _ = device.client.stop_stream();
                    events.log(clock.active_elapsed, "device_lost", source, &device.id);
                }
                self.probe = Some(clock.now);
                let _ = app.emit(
                    "recording-device-notice",
                    format!(
                        "{source} audio disconnected. Orca is recording silence for that source while it reconnects."
                    ),
                );
                None
            }
            None => None,
        };
        let Some(info) = info else {
            // Loopback can deliver no packets while the output is quiet.
            let target = clock.active_elapsed.saturating_sub(PACKET_GRACE);
            return self.pad(target, tx, failed);
        };

        let rate = self.fmt.get_samplespersec();
        if let Some(position) = packet_position(&info, clock.active_elapsed, clock.counter)
            && position.saturating_sub(self.timeline.end(rate)) >= GAP_TOLERANCE
        {
            let gap_start = self.timeline.end(rate);
            events.log(
                gap_start,
                "audio_gap",
                source,
                &format!("{} ms", (position - gap_start).as_millis()),
            );
            self.pad(position, tx, failed)?;
        }
        self.native.write_frames(&self.packet)?;
        process_samples(
            &self.packet,
            &self.fmt,
            &mut self.state,
            &mut self.resampler,
            &mut self.writer,
            tx,
            failed,
        )?;
        self.timeline.frames += (self.packet.len() / self.align) as u64;
        Ok(())
    }

    /// Replaces a lost device, or switches to the new default when following it.
    pub(super) fn reconnect(
        &mut self,
        enumerator: &DeviceEnumerator,
        app: &AppHandle,
        events: &mut CaptureEventLog,
        clock: Clock,
        tx: &mpsc::SyncSender<AudioMessage>,
        failed: &AtomicBool,
    ) -> Result<()> {
        if !probe_due(
            &self.selection,
            self.endpoint.is_some(),
            self.probe,
            clock.now,
        ) {
            return Ok(());
        }
        self.probe = Some(clock.now);
        let current = self.endpoint.as_ref().map(|device| device.id.as_str());
        let default = current.and_then(|_| {
            enumerator
                .get_default_device(self.direction)
                .and_then(|device| device.get_id())
                .ok()
        });
        if !needs_replacement(current, default.as_deref()) {
            return Ok(());
        }
        let default_changed = current.is_some();
        let Ok(replacement) = open_endpoint(enumerator, &self.selection, self.direction) else {
            return Ok(());
        };
        let Ok(native_format) = NativeFormat::from_wave(&replacement.fmt) else {
            return Ok(());
        };
        if replacement.endpoint.client.start_stream().is_err() {
            return Ok(());
        }

        let source = self.state.source_name;
        if let Some(old) = self.endpoint.take() {
            let _ = old.client.stop_stream();
        }
        // A reopen of the device released by a pause or sleep is not a loss or a switch.
        let quiet = is_quiet_resume(self.suspended_id.as_deref(), &replacement.endpoint.id);
        let old_rate = self.fmt.get_samplespersec();
        if old_rate != replacement.fmt.get_samplespersec() {
            // Drain the old-rate input before changing the resampler.
            let remaining = (RESAMPLE_CHUNK - self.state.accum.len()) % RESAMPLE_CHUNK;
            if remaining > 0 {
                let boundary = self.timeline.end(old_rate)
                    + Duration::from_secs_f64(remaining as f64 / f64::from(old_rate));
                self.pad(boundary, tx, failed)?;
            }
            self.timeline.change_rate(old_rate);
            self.resampler = replacement.resampler;
        }
        self.native.change_format(native_format)?;
        let detail =
            serde_json::json!({"device_id": replacement.endpoint.id, "format": native_format});
        self.fmt = replacement.fmt;
        self.align = replacement.align;
        self.suspended_id = None;
        if quiet {
            self.endpoint = Some(replacement.endpoint);
            return Ok(());
        }
        events.log(
            clock.active_elapsed,
            if default_changed {
                "default_changed"
            } else {
                "device_reconnected"
            },
            source,
            &detail.to_string(),
        );
        if default_changed || self.timeline.frames > 0 || !self.timeline.base.is_zero() {
            let _ = app.emit(
                "recording-device-notice",
                format!("{source} audio device connected."),
            );
        }
        self.endpoint = Some(replacement.endpoint);
        Ok(())
    }

    pub(super) fn flush(
        &mut self,
        tx: &mpsc::SyncSender<AudioMessage>,
        failed: &AtomicBool,
    ) -> Result<()> {
        flush_stream(
            &mut self.state,
            &mut self.resampler,
            &mut self.writer,
            tx,
            failed,
        )
    }

    /// Closes both outputs and reports each result so the caller can handle them separately.
    pub(super) fn finalize(self) -> (hound::Result<()>, Result<()>) {
        (self.writer.finalize(), self.native.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceTimeline, decode_and_downmix, enqueue_live_chunk, packet_position};
    use crate::models::AudioMessage;
    use rubato::{
        Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };
    use wasapi::SampleType;

    #[test]
    fn device_loss_and_default_changes_obey_per_source_retry_policy() {
        use super::{FOLLOW_DEFAULT, RETRY_INTERVAL, needs_replacement, probe_due};
        use std::time::{Duration, Instant};
        let last = Instant::now();
        let due = last + RETRY_INTERVAL;
        assert!(!probe_due("headset", true, None, due));
        assert!(!probe_due(
            "headset",
            false,
            Some(last),
            due - Duration::from_millis(1)
        ));
        assert!(probe_due("headset", false, Some(last), due));
        assert!(probe_due(FOLLOW_DEFAULT, true, Some(last), due));
        assert!(probe_due("headset", false, None, last));
        assert!(needs_replacement(None, None));
        assert!(!needs_replacement(Some("speaker"), None));
        assert!(!needs_replacement(Some("speaker"), Some("speaker")));
        assert!(needs_replacement(Some("speaker"), Some("bluetooth")));
    }

    #[test]
    fn reopening_the_suspended_device_is_not_reported_as_a_change() {
        use super::is_quiet_resume;
        assert!(is_quiet_resume(Some("mic-a"), "mic-a"));
        assert!(!is_quiet_resume(Some("mic-a"), "mic-b"));
        assert!(!is_quiet_resume(None, "mic-a"));
    }

    #[test]
    fn source_timeline_fills_gaps_across_rate_changes() {
        use std::time::Duration;
        let mut timeline = SourceTimeline {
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
            packet_position(&info, Duration::from_secs(2), Some(Duration::from_secs(10))),
            Some(Duration::from_millis(1900)),
        );
        let invalid = wasapi::BufferInfo::new(4, 0, 99_000_000);
        assert_eq!(
            packet_position(
                &invalid,
                Duration::from_secs(2),
                Some(Duration::from_secs(10))
            ),
            None
        );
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
}
