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
        tracing::info!("loading Whisper model");

        let model = match Model::load(MODEL_PATH) {
            Ok(model) => model,
            Err(e) => {
                tracing::error!(error = ?e, "failed to load Whisper model");
                return;
            }
        };

        tracing::info!("Whisper model loaded");

        let mut session = match model.session() {
            Ok(session) => session,
            Err(e) => {
                tracing::error!(error = ?e, "failed to create model session");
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

                    tracing::debug!(
                        duration_seconds = time_ms / 1000,
                        source,
                        rms,
                        "audio chunk received"
                    );

                    if rms < 0.001 {
                        tracing::debug!("skipping silent audio chunk");
                        continue;
                    }

                    tracing::debug!("running Whisper inference");

                    match session.run(&samples, &options) {
                        Ok(result) => {
                            let text = result.text.replace('\n', " ").trim().to_string();

                            if !text.is_empty() && text != "[BLANK_AUDIO]" && text != "(silence)" {
                                tracing::debug!(speaker, source, "transcript event produced");

                                let event = TranscriptEvent {
                                    time_ms,
                                    source: source.to_string(),
                                    speaker: speaker.to_string(),
                                    text,
                                };

                                if let Err(e) = app.emit("transcript", event) {
                                    tracing::error!(error = ?e, "failed to emit transcript event");
                                }
                            }
                        }
                        Err(e) => tracing::error!(error = ?e, "transcription failed"),
                    }
                }
                AudioMessage::Stop => {
                    tracing::debug!("transcription stop signal received");
                    break;
                }
            }
        }

        tracing::info!("transcription thread stopped");
    })
}
