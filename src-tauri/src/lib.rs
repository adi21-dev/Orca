
use anyhow::{Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::Emitter;
use transcribe_cpp::{Model, RunOptions};
use wasapi::{
    initialize_mta, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat,
};

// --------------------------------------------------
// CONFIGURATION
// --------------------------------------------------

const TARGET_SAMPLE_RATE: f64 = 16000.0;
const RESAMPLE_CHUNK: usize = 1024;
const TRANSCRIBE_CHUNK: usize = 16000 * 5;

const MODEL_PATH: &str = "models/whisper-base.en-Q5_K_M.gguf";

// --------------------------------------------------
// FRONTEND EVENT
// --------------------------------------------------

#[derive(Clone, Serialize)]
struct TranscriptEvent {
    time_ms: u64,
    source: String,
    speaker: String,
    text: String,
}

// --------------------------------------------------
// APPLICATION STATE
// --------------------------------------------------

struct RecorderState {
    is_running: Arc<AtomicBool>,
}

// --------------------------------------------------
// AUDIO MESSAGE
// --------------------------------------------------

enum AudioMessage {
    Chunk {
        source: &'static str,
        speaker: &'static str,
        time_ms: u64,
        samples: Vec<f32>,
    },
    Stop,
}

// --------------------------------------------------
// STREAM STATE
// --------------------------------------------------

struct StreamState {
    accum: Vec<f32>,
    transcribe_buf: Vec<f32>,
    time_ms: u64,
    source_name: &'static str,
    speaker_name: &'static str,
}

// --------------------------------------------------
// START RECORDING COMMAND
// --------------------------------------------------

#[tauri::command]
fn start_recording(
    app: tauri::AppHandle,
    state: tauri::State<'_, Mutex<RecorderState>>,
) -> std::result::Result<String, String> {

    let is_running = {
        let mut state = state.lock().map_err(|e| e.to_string())?;

        if state.is_running.load(Ordering::SeqCst) {
            return Ok("Already recording".to_string());
        }

        let running = Arc::new(AtomicBool::new(true));
        state.is_running = running.clone();

        running
    };

    let task_running = is_running.clone();

    thread::spawn(move || {
        println!("[Recorder] Starting audio pipeline...");

        if let Err(e) = run_pipeline(app, task_running.clone()) {
            eprintln!("[Recorder] Pipeline error: {:#}", e);
        }

        // Always reset recording state when the pipeline exits.
        task_running.store(false, Ordering::SeqCst);

        println!("[Recorder] Pipeline stopped.");
    });

    Ok("Recording started".to_string())
}

// --------------------------------------------------
// STOP RECORDING COMMAND
// --------------------------------------------------

#[tauri::command]
fn stop_recording(
    state: tauri::State<'_, Mutex<RecorderState>>,
) -> std::result::Result<String, String> {

    let state = state.lock().map_err(|e| e.to_string())?;

    if !state.is_running.load(Ordering::SeqCst) {
        return Ok("Not recording".to_string());
    }

    state.is_running.store(false, Ordering::SeqCst);

    Ok("Stopping recording...".to_string())
}

// --------------------------------------------------
// MAIN AUDIO PIPELINE
// --------------------------------------------------

fn run_pipeline(
    app: tauri::AppHandle,
    running: Arc<AtomicBool>,
) -> Result<()> {

    // Initialize COM for WASAPI.
    initialize_mta()
        .ok()
        .context("Failed to initialize COM")?;

    println!("[Recorder] COM initialized.");

    let enumerator = DeviceEnumerator::new()?;

    // --------------------------------------------------
    // DEVICE INITIALIZATION
    // --------------------------------------------------

    let setup_device = |dir: Direction| -> Result<_> {

        let device = enumerator.get_default_device(dir)?;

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

        // Capture mode is used for both microphone and
        // render-device loopback capture.
        client.initialize_client(
            &format,
            Direction::Capture,
            mode,
            None,
        )?;

        let capture_client = client.get_audiocaptureclient()?;

        let block_align = format.get_blockalign() as usize;

        let device_rate = format.get_samplespersec() as f64;

        if device_rate <= 0.0 {
            anyhow::bail!("Invalid audio sample rate");
        }

        // --------------------------------------------------
        // RESAMPLER
        // --------------------------------------------------

        let resample_ratio = TARGET_SAMPLE_RATE / device_rate;

        let params = SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };

        let resampler = SincFixedIn::<f32>::new(
            resample_ratio,
            2.0,
            params,
            RESAMPLE_CHUNK,
            1,
        )?;

        Ok((
            client,
            capture_client,
            format,
            block_align,
            resampler,
        ))
    };

    // Microphone.
    let (
        mut mic_client,
        mic_capture,
        mic_fmt,
        mic_align,
        mut mic_resampler,
    ) = setup_device(Direction::Capture)?;

    // System audio loopback.
    let (
        mut sys_client,
        sys_capture,
        sys_fmt,
        sys_align,
        mut sys_resampler,
    ) = setup_device(Direction::Render)?;

    // --------------------------------------------------
    // WAV FILES
    // --------------------------------------------------

    let wav_spec = WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };

    let mut mic_writer =
        WavWriter::create("mic_16k.wav", wav_spec)?;

    let mut sys_writer =
        WavWriter::create("sys_16k.wav", wav_spec)?;

    // --------------------------------------------------
    // TRANSCRIPTION CHANNEL
    // --------------------------------------------------

    let (tx, rx) = mpsc::channel::<AudioMessage>();

    let transcribe_app = app.clone();

    let transcribe_thread = thread::spawn(move || {

        println!("[Worker] Loading Whisper model...");

        let model = match Model::load(MODEL_PATH) {
            Ok(model) => model,
            Err(e) => {
                eprintln!(
                    "[Worker] Failed to load Whisper model: {:?}",
                    e
                );
                return;
            }
        };

        println!("[Worker] Whisper model loaded.");

        let mut session = match model.session() {
            Ok(session) => session,
            Err(e) => {
                eprintln!(
                    "[Worker] Failed to create model session: {:?}",
                    e
                );
                return;
            }
        };

        let options = RunOptions::default();

        while let Ok(message) = rx.recv() {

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

                    // Calculate RMS to detect silence.
                    let sum_sq: f32 = samples
                        .iter()
                        .map(|x| x * x)
                        .sum();

                    let rms =
                        (sum_sq / samples.len() as f32).sqrt();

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

                            let text = result
                                .text
                                .replace('\n', " ")
                                .trim()
                                .to_string();

                            if !text.is_empty()
                                && text != "[BLANK_AUDIO]"
                                && text != "(silence)"
                            {

                                println!(
                                    "[Worker] {} ({}): {}",
                                    speaker,
                                    source,
                                    text
                                );

                                // Send transcript to Tauri frontend.
                                let event = TranscriptEvent {
                                    time_ms,
                                    source: source.to_string(),
                                    speaker: speaker.to_string(),
                                    text,
                                };

                                if let Err(e) =
                                    transcribe_app.emit("transcript", event)
                                {
                                    eprintln!(
                                        "[Worker] Failed to emit transcript: {:?}",
                                        e
                                    );
                                }
                            }
                        }

                        Err(e) => {
                            eprintln!(
                                "[Worker] Transcription error: {:?}",
                                e
                            );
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
    // STREAM STATES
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
    // AUDIO PROCESSING FUNCTION
    // --------------------------------------------------

    let process =
        |buf: &[u8],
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

        // --------------------------------------------------
        // 1. CONVERT TO FLOAT AND DOWNMIX TO MONO
        // --------------------------------------------------

        match (bits, sample_type) {

            // 32-bit floating point.
            (32, SampleType::Float) => {

                let samples: Vec<f32> = buf
                    .chunks_exact(4)
                    .map(|b| {
                        f32::from_ne_bytes([b[0], b[1], b[2], b[3]])
                    })
                    .collect();

                for chunk in samples.chunks(channels) {

                    let mono = chunk.iter().sum::<f32>()
                        / chunk.len() as f32;

                    state.accum.push(mono);
                }
            }

            // 16-bit PCM.
            (16, SampleType::Int) => {

                let samples: Vec<f32> = buf
                    .chunks_exact(2)
                    .map(|b| {
                        i16::from_ne_bytes([b[0], b[1]]) as f32
                            / 32768.0
                    })
                    .collect();

                for chunk in samples.chunks(channels) {

                    let mono = chunk.iter().sum::<f32>()
                        / chunk.len() as f32;

                    state.accum.push(mono);
                }
            }

            // 32-bit PCM.
            (32, SampleType::Int) => {

                let samples: Vec<f32> = buf
                    .chunks_exact(4)
                    .map(|b| {
                        i32::from_ne_bytes([b[0], b[1], b[2], b[3]])
                            as f32
                            / 2147483648.0
                    })
                    .collect();

                for chunk in samples.chunks(channels) {

                    let mono = chunk.iter().sum::<f32>()
                        / chunk.len() as f32;

                    state.accum.push(mono);
                }
            }

            _ => {
                anyhow::bail!(
                    "Unsupported audio format: {} bits, {:?}",
                    bits,
                    sample_type
                );
            }
        }

        // --------------------------------------------------
        // 2. RESAMPLE TO 16 kHz
        // --------------------------------------------------

        while state.accum.len() >= RESAMPLE_CHUNK {

            let input_chunk: Vec<f32> =
                state.accum.drain(..RESAMPLE_CHUNK).collect();

            let waves_out =
                resampler.process(&[input_chunk], None)?;

            for &sample in &waves_out[0] {

                let clamped = sample.clamp(-1.0, 1.0);

                // Write 16-bit PCM WAV.
                writer.write_sample(
                    (clamped * 32767.0) as i16
                )?;

                // Keep float samples for Whisper.
                state.transcribe_buf.push(clamped);
            }
        }

        // --------------------------------------------------
        // 3. SEND 5-SECOND CHUNKS TO TRANSCRIPTION THREAD
        // --------------------------------------------------

        while state.transcribe_buf.len() >= TRANSCRIBE_CHUNK {

            let chunk_samples: Vec<f32> = state
                .transcribe_buf
                .drain(..TRANSCRIBE_CHUNK)
                .collect();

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
    // START AUDIO STREAMS
    // --------------------------------------------------

    println!("[Recorder] Starting audio streams...");

    mic_client.start_stream()?;
    sys_client.start_stream()?;

    println!("[Recorder] Recording started.");

    // --------------------------------------------------
    // CAPTURE LOOP
    // --------------------------------------------------

    let capture_result: Result<()> = (|| {

        while running.load(Ordering::SeqCst) {

            // ----------------------------------------------
            // MICROPHONE CAPTURE
            // ----------------------------------------------

            if let Ok(Some(frames)) =
                mic_capture.get_next_packet_size()
            {
                if frames > 0 {

                    let mut buf =
                        vec![0u8; frames as usize * mic_align];

                    if let Ok((frames_read, _)) =
                        mic_capture.read_from_device(&mut buf)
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
            }

            // ----------------------------------------------
            // SYSTEM AUDIO CAPTURE
            // ----------------------------------------------

            if let Ok(Some(frames)) =
                sys_capture.get_next_packet_size()
            {
                if frames > 0 {

                    let mut buf =
                        vec![0u8; frames as usize * sys_align];

                    if let Ok((frames_read, _)) =
                        sys_capture.read_from_device(&mut buf)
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
            }

            // Prevent busy waiting.
            thread::sleep(Duration::from_millis(5));
        }

        Ok(())
    })();

    // --------------------------------------------------
    // STOP AUDIO STREAMS
    // --------------------------------------------------

    println!("[Recorder] Stopping audio streams...");

    let _ = mic_client.stop_stream();
    let _ = sys_client.stop_stream();

    // --------------------------------------------------
    // FLUSH REMAINING AUDIO
    // --------------------------------------------------

    let flush_stream =
        |state: &mut StreamState,
         resampler: &mut SincFixedIn<f32>,
         writer: &mut WavWriter<_>,
         tx: &mpsc::Sender<AudioMessage>|
         -> Result<()> {

        // Pad incomplete resampler input.
        if !state.accum.is_empty() {

            state.accum.resize(RESAMPLE_CHUNK, 0.0);

            let input_chunk: Vec<f32> =
                state.accum.drain(..).collect();

            let waves_out =
                resampler.process(&[input_chunk], None)?;

            for &sample in &waves_out[0] {

                let clamped = sample.clamp(-1.0, 1.0);

                writer.write_sample(
                    (clamped * 32767.0) as i16
                )?;

                state.transcribe_buf.push(clamped);
            }
        }

        // Send remaining transcription samples.
        if !state.transcribe_buf.is_empty() {

            let chunk_samples: Vec<f32> =
                state.transcribe_buf.drain(..).collect();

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

    let mic_flush_result = flush_stream(
        &mut mic_state,
        &mut mic_resampler,
        &mut mic_writer,
        &tx,
    );

    let sys_flush_result = flush_stream(
        &mut sys_state,
        &mut sys_resampler,
        &mut sys_writer,
        &tx,
    );

    // --------------------------------------------------
    // FINALIZE WAV FILES
    // --------------------------------------------------

    println!("[Recorder] Finalizing WAV files...");

    let mic_finalize_result = mic_writer.finalize();

    let sys_finalize_result = sys_writer.finalize();

    // --------------------------------------------------
    // STOP TRANSCRIPTION THREAD
    // --------------------------------------------------

    let _ = tx.send(AudioMessage::Stop);

    println!("[Recorder] Waiting for transcription worker...");

    let worker_result = transcribe_thread
        .join()
        .map_err(|_| anyhow::anyhow!("Transcription thread panicked"));

    // --------------------------------------------------
    // CHECK CLEANUP RESULTS
    // --------------------------------------------------

    capture_result?;
    mic_flush_result?;
    sys_flush_result?;

    mic_finalize_result?;
    sys_finalize_result?;

    worker_result?;

    println!("[Recorder] Recording completed.");

    Ok(())
}

// --------------------------------------------------
// TAURI APPLICATION ENTRY POINT
// --------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {

    tauri::Builder::default()

        .manage(Mutex::new(RecorderState {
            is_running: Arc::new(AtomicBool::new(false)),
        }))

        .invoke_handler(
            tauri::generate_handler![
                start_recording,
                stop_recording
            ]
        )

        .run(tauri::generate_context!())

        .expect("error while running Tauri application");
}
