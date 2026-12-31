mod capture;
pub(crate) mod codec;
mod events;
pub(crate) mod export;
mod finalize;
mod native;
mod source;
pub(crate) mod waveform;

use crate::meetings;
use crate::models::AudioMessage;
use crate::storage::{Database, MIB, available_space, meeting_recording_paths_at};
use crate::storage_settings::StorageManager;
use crate::transcription;
use anyhow::{Context, Result};
use capture::{CaptureContext, CaptureProgress, run_capture};
use events::CaptureEventLog;
use finalize::{compress_recordings, mark_interrupted_wavs};
use hound::{SampleFormat, WavSpec, WavWriter};
use source::{CaptureSource, open_endpoint};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use wasapi::{DeviceEnumerator, Direction, initialize_mta};

const TARGET_SAMPLE_RATE: f64 = 16000.0;
const RESAMPLE_CHUNK: usize = 1024;
const TRANSCRIBE_CHUNK: usize = 16000 / 4;
// At most 20 seconds of 250 ms chunks waiting for the live workers across both sources.
const LIVE_QUEUE_CHUNKS: usize = 80;
const SLEEP_GAP_THRESHOLD: Duration = Duration::from_secs(2);

// Windows can report a full volume between free-space polls, including on flush.
pub(crate) fn disk_full(error: &anyhow::Error) -> bool {
    fn full(io: &std::io::Error) -> bool {
        io.kind() == std::io::ErrorKind::StorageFull || matches!(io.raw_os_error(), Some(39 | 112))
    }
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(full)
            || matches!(cause.downcast_ref::<hound::Error>(), Some(hound::Error::IoError(io)) if full(io))
    })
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

#[allow(dead_code)]
pub(crate) fn duration_ms_for_samples(samples: usize, sample_rate: u32) -> u64 {
    ((samples as u128 * 1000) / sample_rate as u128) as u64
}

// MAIN AUDIO PIPELINE
// --------------------------------------------------

/// Resolves the friendly names of the selected endpoints so metadata never shows raw IDs or "@default".
fn device_display_names(mic_id: &str, sys_id: &str) -> (String, String) {
    let _ = initialize_mta();
    let Ok(enumerator) = DeviceEnumerator::new() else {
        return ("Microphone".to_string(), "System audio".to_string());
    };
    (
        source::display_name(&enumerator, mic_id, Direction::Capture, "Microphone"),
        source::display_name(&enumerator, sys_id, Direction::Render, "System audio"),
    )
}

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

    let (mic_name, sys_name) = device_display_names(&mic_id, &sys_id);
    meetings::initialize(&storage_paths, &meeting_id, &mic_name, &sys_name)?;
    let mic_path = recording_paths.microphone.clone();
    let sys_path = recording_paths.system.clone();
    let mic_flac_path = recording_paths.microphone_flac.clone();
    let sys_flac_path = recording_paths.system_flac.clone();

    let live_version_id = match Database::open(&storage_paths.data_root) {
        Ok(db) => {
            let model_name = crate::storage::resolve_live_model_path(&app)
                .ok()
                .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
            match db.create_transcript_version(
                &meeting_id,
                "live",
                "live_capture",
                model_name.as_deref(),
                model_name.as_deref(),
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
    let mic_device = open_endpoint(&enumerator, &mic_id, Direction::Capture)?;
    let sys_device = open_endpoint(&enumerator, &sys_id, Direction::Render)?;

    // --------------------------------------------------
    // 3. WAV FILES
    // --------------------------------------------------

    let wav_spec = WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };

    let mic_writer = WavWriter::create(&mic_path, wav_spec)?;
    let sys_writer = WavWriter::create(&sys_path, wav_spec)?;
    // Keep the device-format streams independently from the 16 kHz derived files.
    let mic_native_format = native::NativeFormat::from_wave(&mic_device.fmt)?;
    let sys_native_format = native::NativeFormat::from_wave(&sys_device.fmt)?;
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
    let mic_native =
        native::NativeWavWriter::create(&recording_paths.microphone_native, mic_native_format)?;
    let sys_native =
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
        transcription_failed.clone(),
        transcription_finished.clone(),
    );

    // --------------------------------------------------
    // 5. CAPTURE
    // --------------------------------------------------

    let mut mic = CaptureSource::new(
        mic_id,
        Direction::Capture,
        mic_device,
        mic_writer,
        mic_native,
        "microphone",
        "You",
    );
    let mut sys = CaptureSource::new(
        sys_id,
        Direction::Render,
        sys_device,
        sys_writer,
        sys_native,
        "system",
        "Remote",
    );

    let captured_ms = app
        .state::<crate::state::RecorderState>()
        .captured_ms
        .clone();
    let mut event_log = CaptureEventLog::create(&recording_paths.directory)?;
    let started = Instant::now();
    mic.start(&mut event_log);
    sys.start(&mut event_log);

    let (heartbeat_tx, heartbeat_rx) = mpsc::sync_channel(1);
    let heartbeat_paths = storage_paths.clone();
    let heartbeat_id = meeting_id.clone();
    thread::spawn(move || {
        while let Ok(active_ms) = heartbeat_rx.recv() {
            meetings::heartbeat(&heartbeat_paths, &heartbeat_id, active_ms);
        }
    });

    let ctx = CaptureContext {
        app: &app,
        enumerator: &enumerator,
        running: &running,
        paused: &paused,
        recording_dir: &recording_paths.directory,
        warning_bytes,
        stop_bytes,
        tx: &tx,
        transcription_failed: &transcription_failed,
        heartbeat_tx: &heartbeat_tx,
        captured_ms: &captured_ms,
    };
    let mut progress = CaptureProgress {
        started,
        active_elapsed: Duration::ZERO,
        low_disk: false,
        preview_warning_sent: false,
    };
    let capture_result = run_capture(&ctx, &mut event_log, &mut mic, &mut sys, &mut progress);

    // --------------------------------------------------
    // 6. STOP AUDIO STREAMS
    // --------------------------------------------------

    tracing::info!("audio streams stopping");

    mic.stop_device();
    sys.stop_device();
    let capture_elapsed = started.elapsed();
    event_log.log(progress.active_elapsed, "stopped", "", "");
    let alignment_result = if capture_result.is_ok() && !progress.low_disk {
        let end = mic.end().max(sys.end());
        mic.pad(end, &tx, &transcription_failed)
            .and_then(|()| sys.pad(end, &tx, &transcription_failed))
    } else {
        Ok(())
    };
    drop(heartbeat_tx);

    // --------------------------------------------------
    // 7. FLUSH REMAINING AUDIO
    // --------------------------------------------------

    let mic_flush_result = mic.flush(&tx, &transcription_failed);
    let sys_flush_result = sys.flush(&tx, &transcription_failed);

    // --------------------------------------------------
    // 8. FINALIZE WAV FILES
    // --------------------------------------------------

    tracing::debug!("finalizing WAV files");

    // Include the final partial transcription chunk in the recorded duration.
    let duration_ms = duration_ms_for_samples(
        mic.written_frames().max(sys.written_frames()) as usize,
        TARGET_SAMPLE_RATE as u32,
    );
    let (mic_finalize_result, mic_native_result) = mic.finalize();
    let (sys_finalize_result, sys_native_result) = sys.finalize();

    if let Err(error) = &mic_finalize_result {
        tracing::error!(path = %mic_path.display(), error = %error, "microphone WAV finalization failed; partial file preserved");
    }
    if let Err(error) = &sys_finalize_result {
        tracing::error!(path = %sys_path.display(), error = %error, "system WAV finalization failed; partial file preserved");
    }

    // --------------------------------------------------
    // 9. STOP TRANSCRIPTION THREAD
    // --------------------------------------------------

    let _ = tx.try_send(AudioMessage::Stop);
    drop(tx);

    tracing::debug!("waiting for transcription worker");

    let shutdown_deadline = Instant::now() + Duration::from_secs(5);
    while !transcription_finished.load(Ordering::SeqCst) && Instant::now() < shutdown_deadline {
        thread::sleep(Duration::from_millis(10));
    }

    // Live workers get three seconds to drain before their supervisors terminate them.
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
    // 10. CHECK CLEANUP RESULTS
    // --------------------------------------------------

    // Stored before the early returns so interrupted recordings keep their explanation.
    if let Err(error) = persist_capture_events(
        &storage_paths.data_root,
        &meeting_id,
        &recording_paths.directory,
    ) {
        tracing::warn!(%error, "unable to store capture events");
    }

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

    if progress.low_disk {
        mark_interrupted_wavs(
            &storage_paths.data_root,
            &meeting_id,
            [
                ("microphone", mic_path.as_path()),
                ("system", sys_path.as_path()),
            ],
        );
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
    if transcription_failed.load(Ordering::SeqCst) && !progress.preview_warning_sent {
        let _ = app.emit("live-transcription-incomplete", ());
    }

    // --------------------------------------------------
    // 11. COMPRESS RECORDINGS TO FLAC & UPDATE METADATA
    // --------------------------------------------------

    compress_recordings(
        &storage_paths.data_root,
        &meeting_id,
        &recording_paths.directory,
        stop_bytes,
        [
            ("microphone", mic_path.as_path(), mic_flac_path.as_path()),
            ("system", sys_path.as_path(), sys_flac_path.as_path()),
        ],
    )?;

    if let Err(error) =
        native::write_inventory(&recording_paths, progress.active_elapsed, capture_elapsed)
    {
        tracing::warn!(%error, "unable to write native recording inventory");
    }
    meetings::update_status(&storage_paths, &meeting_id, "completed", Some(duration_ms));

    tracing::info!("recording completed");

    Ok(())
}

fn persist_capture_events(
    data_root: &std::path::Path,
    meeting_id: &str,
    directory: &std::path::Path,
) -> anyhow::Result<()> {
    let events = events::read_logged_events(directory)?;
    Database::open(data_root)?.replace_capture_events(meeting_id, &events)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{duration_ms_for_samples, sleep_gap_detected};

    #[test]
    fn detects_full_volume_during_native_and_derived_writes() {
        for code in [39, 112] {
            let io = std::io::Error::from_raw_os_error(code);
            assert!(super::disk_full(
                &anyhow::Error::new(io).context("native WAV")
            ));
            let wav = hound::Error::IoError(std::io::Error::from_raw_os_error(code));
            assert!(super::disk_full(
                &anyhow::Error::new(wav).context("derived WAV")
            ));
        }
        assert!(!super::disk_full(
            &std::io::Error::from_raw_os_error(5).into()
        ));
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
    fn calculates_duration_without_float_rounding() {
        assert_eq!(duration_ms_for_samples(16_000, 16_000), 1000);
        assert_eq!(duration_ms_for_samples(8_000, 16_000), 500);
        assert_eq!(
            duration_ms_for_samples(16_000 * 60 * 60 * 4 + 12_000, 16_000),
            14_400_750
        );
    }
}
