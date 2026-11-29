use crate::commands::update_meeting_status;
use crate::models::{AudioMessage, MeetingMetadata, StreamState, TranscriptEvent};
use anyhow::{Context, Result};
use directories::ProjectDirs;
use hound::{SampleFormat, WavSpec, WavWriter};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tauri::Emitter;
use transcribe_cpp::{Model, RunOptions};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};

const TARGET_SAMPLE_RATE: f64 = 16000.0;
const RESAMPLE_CHUNK: usize = 1024;
const TRANSCRIBE_CHUNK: usize = 16000 * 5;
const MODEL_PATH: &str = "models/whisper-base.en-Q5_K_M.gguf";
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

    let proj_dirs = ProjectDirs::from("com", "orca", "LocalMeetingRecorder")
        .context("Failed to get application directories")?;

    let recordings_dir = proj_dirs.data_dir().join("recordings").join(&meeting_id);

    std::fs::create_dir_all(&recordings_dir)?;

    let mic_path = recordings_dir.join("microphone.wav");
    let sys_path = recordings_dir.join("system.wav");

    let metadata_path = recordings_dir.join("recording_metadata.json");

    let start_time_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as u64;

    let metadata = MeetingMetadata {
        meeting_id: meeting_id.clone(),
        title: "Untitled Meeting".to_string(),
        start_time_ms,
        duration_ms: 0,
        mic_device: mic_id.clone(),
        sys_device: sys_id.clone(),
        status: "recording".to_string(),
    };

    std::fs::write(&metadata_path, serde_json::to_string_pretty(&metadata)?)?;

    // --------------------------------------------------
    // 2. INITIALIZE COM AND DEVICES
    // --------------------------------------------------

    initialize_mta().ok().context("Failed to initialize COM")?;

    println!("[Recorder] COM initialized.");

    let enumerator = DeviceEnumerator::new()?;

    let setup_device = |device_id: &str, dir: Direction| -> Result<_> {
        let device = enumerator.get_device(device_id)?;

        println!(
            "[Recorder] Device ({:?}): {:?}",
            dir,
            device.get_friendlyname()?
        );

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

    let transcribe_app = app.clone();
    let worker_paused = paused.clone();
    let worker_running = running.clone();

    let transcribe_thread = thread::spawn(move || {
        println!("[Worker] Loading Whisper model...");

        let model = match Model::load(MODEL_PATH) {
            Ok(model) => model,
            Err(e) => {
                eprintln!("[Worker] Failed to load Whisper model: {:?}", e);
                return;
            }
        };

        println!("[Worker] Whisper model loaded.");

        let mut session = match model.session() {
            Ok(session) => session,
            Err(e) => {
                eprintln!("[Worker] Failed to create model session: {:?}", e);
                return;
            }
        };

        let options = RunOptions::default();

        loop {
            // Do not process queued transcription while paused.
            while worker_paused.load(Ordering::SeqCst) && worker_running.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(50));
            }

            let message = match rx.recv() {
                Ok(message) => message,
                Err(_) => break,
            };

            match message {
                AudioMessage::Chunk {
                    source,
                    speaker,
                    time_ms,
                    samples,
                } => {
                    if samples.is_empty() {
                        continue;
                    }

                    let sum_sq: f32 = samples.iter().map(|x| x * x).sum();

                    let rms = (sum_sq / samples.len() as f32).sqrt();

                    println!(
                        "[Worker] Received {}s chunk from {}. RMS: {:.4}",
                        time_ms / 1000,
                        source,
                        rms
                    );

                    if rms < 0.001 {
                        println!("[Worker] Skipping silent chunk.");
                        continue;
                    }

                    println!("[Worker] Running Whisper inference...");

                    match session.run(&samples, &options) {
                        Ok(result) => {
                            let text = result.text.replace('\n', " ").trim().to_string();

                            if !text.is_empty() && text != "[BLANK_AUDIO]" && text != "(silence)" {
                                println!("[Worker] {} ({}): {}", speaker, source, text);

                                let event = TranscriptEvent {
                                    time_ms,
                                    source: source.to_string(),
                                    speaker: speaker.to_string(),
                                    text,
                                };

                                if let Err(e) = transcribe_app.emit("transcript", event) {
                                    eprintln!("[Worker] Failed to emit transcript: {:?}", e);
                                }
                            }
                        }

                        Err(e) => {
                            eprintln!("[Worker] Transcription error: {:?}", e);
                        }
                    }
                }

                AudioMessage::Stop => {
                    println!("[Worker] Stop signal received.");
                    break;
                }
            }
        }

        println!("[Worker] Transcription thread stopped.");
    });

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

        let bits = fmt.get_validbitspersample();
        let sample_type = fmt.get_subformat()?;
        let channels = fmt.get_nchannels() as usize;

        if channels == 0 {
            anyhow::bail!("Invalid channel count");
        }

        // Convert to float and downmix to mono.

        match (bits, sample_type) {
            (32, SampleType::Float) => {
                let samples: Vec<f32> = buf
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_ne_bytes(*b))
                    .collect();

                for chunk in samples.chunks(channels) {
                    let mono = chunk.iter().sum::<f32>() / chunk.len() as f32;

                    state.accum.push(mono);
                }
            }

            (16, SampleType::Int) => {
                let samples: Vec<f32> = buf
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_ne_bytes(*b) as f32 / 32768.0)
                    .collect();

                for chunk in samples.chunks(channels) {
                    let mono = chunk.iter().sum::<f32>() / chunk.len() as f32;

                    state.accum.push(mono);
                }
            }

            (32, SampleType::Int) => {
                let samples: Vec<f32> = buf
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| i32::from_ne_bytes(*b) as f32 / 2147483648.0)
                    .collect();

                for chunk in samples.chunks(channels) {
                    let mono = chunk.iter().sum::<f32>() / chunk.len() as f32;

                    state.accum.push(mono);
                }
            }

            _ => {
                anyhow::bail!("Unsupported audio format: {} bits, {:?}", bits, sample_type);
            }
        }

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

            state.time_ms += 5000;
        }

        Ok(())
    };

    // --------------------------------------------------
    // 7. START AUDIO STREAMS
    // --------------------------------------------------

    println!("[Recorder] Starting audio streams...");

    mic_client.start_stream()?;
    sys_client.start_stream()?;

    println!("[Recorder] Recording started.");

    // --------------------------------------------------
    // 8. CAPTURE LOOP
    // --------------------------------------------------

    let capture_result: Result<()> = (|| {
        while running.load(Ordering::SeqCst) {
            // Pause capture and time advancement.
            if paused.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(50));
                continue;
            }

            // Microphone capture.

            if let Ok(Some(frames)) = mic_capture.get_next_packet_size()
                && frames > 0
            {
                let mut buf = vec![0u8; frames as usize * mic_align];

                if let Ok((frames_read, _)) = mic_capture.read_from_device(&mut buf) {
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

            if let Ok(Some(frames)) = sys_capture.get_next_packet_size()
                && frames > 0
            {
                let mut buf = vec![0u8; frames as usize * sys_align];

                if let Ok((frames_read, _)) = sys_capture.read_from_device(&mut buf) {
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

    println!("[Recorder] Stopping audio streams...");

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

    println!("[Recorder] Finalizing WAV files...");

    let mic_finalize_result = mic_writer.finalize();
    let sys_finalize_result = sys_writer.finalize();

    // --------------------------------------------------
    // 12. STOP TRANSCRIPTION THREAD
    // --------------------------------------------------

    let _ = tx.send(AudioMessage::Stop);

    println!("[Recorder] Waiting for transcription worker...");

    let worker_result = transcribe_thread
        .join()
        .map_err(|_| anyhow::anyhow!("Transcription thread panicked"));

    // --------------------------------------------------
    // 13. CHECK CLEANUP RESULTS
    // --------------------------------------------------

    capture_result?;
    mic_flush_result?;
    sys_flush_result?;

    mic_finalize_result?;
    sys_finalize_result?;

    worker_result?;

    // --------------------------------------------------
    // 14. UPDATE MEETING METADATA
    // --------------------------------------------------

    let duration_ms = mic_state.time_ms.max(sys_state.time_ms);

    update_meeting_status(&meeting_id, "completed", Some(duration_ms));

    println!("[Recorder] Recording completed.");

    Ok(())
}

// --------------------------------------------------
