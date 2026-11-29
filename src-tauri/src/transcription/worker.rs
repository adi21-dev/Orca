use crate::models::{AudioMessage, TranscriptEvent};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tauri::Emitter;
use transcribe_cpp::{Model, RunOptions};

const MODEL_PATH: &str = "models/whisper-base.en-Q5_K_M.gguf";

pub(crate) fn spawn(
    app: tauri::AppHandle,
    rx: mpsc::Receiver<AudioMessage>,
    paused: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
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
            while paused.load(Ordering::SeqCst) && running.load(Ordering::SeqCst) {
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

                                if let Err(e) = app.emit("transcript", event) {
                                    eprintln!("[Worker] Failed to emit transcript: {:?}", e);
                                }
                            }
                        }
                        Err(e) => eprintln!("[Worker] Transcription error: {:?}", e),
                    }
                }
                AudioMessage::Stop => {
                    println!("[Worker] Stop signal received.");
                    break;
                }
            }
        }

        println!("[Worker] Transcription thread stopped.");
    })
}
