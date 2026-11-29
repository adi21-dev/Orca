use crate::models::{AudioMessage, TranscriptEvent};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tauri::Emitter;
use transcribe_cpp::{Model, RunOptions};

pub(crate) fn spawn(
    app: tauri::AppHandle,
    rx: mpsc::Receiver<AudioMessage>,
    paused: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        tracing::info!("loading Whisper model");

        let model_path = match crate::storage::resolve_model_path(&app) {
            Ok(path) => path,
            Err(error) => {
                tracing::error!(error = %error, "failed to resolve Whisper model");
                failed.store(true, Ordering::SeqCst);
                running.store(false, Ordering::SeqCst);
                finished.store(true, Ordering::SeqCst);
                return;
            }
        };

        let model = (0..=crate::errors::MAX_SAFE_RETRIES)
            .find_map(|attempt| match Model::load(&model_path) {
                Ok(model) => Some(model),
                Err(error) if crate::errors::should_retry(crate::errors::RetryOperation::ModelLoading, attempt) => {
                    tracing::warn!(attempt = attempt + 1, error = ?error, "retrying Whisper model load");
                    thread::sleep(Duration::from_millis(100));
                    None
                }
                Err(error) => {
                    tracing::error!(error = ?error, "failed to load Whisper model");
                    None
                }
            });

        let Some(model) = model else {
            failed.store(true, Ordering::SeqCst);
            running.store(false, Ordering::SeqCst);
            finished.store(true, Ordering::SeqCst);
            return;
        };

        tracing::info!("Whisper model loaded");

        let mut session = match (0..=crate::errors::MAX_SAFE_RETRIES).find_map(|attempt| {
            match model.session() {
                    Ok(session) => Some(session),
                    Err(error)
                        if crate::errors::should_retry(
                            crate::errors::RetryOperation::WorkerStartup,
                            attempt,
                        ) =>
                    {
                        tracing::warn!(attempt = attempt + 1, error = ?error, "retrying transcription worker startup");
                        thread::sleep(Duration::from_millis(100));
                        None
                    }
                    Err(error) => {
                        tracing::error!(error = ?error, "failed to create model session");
                        None
                    }
            }
        }) {
            Some(session) => session,
            None => {
                    failed.store(true, Ordering::SeqCst);
                running.store(false, Ordering::SeqCst);
                finished.store(true, Ordering::SeqCst);
                return;
            }
        };

        let options = RunOptions::default();

        loop {
            while paused.load(Ordering::SeqCst) && running.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(50));
            }

            let message = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(message) => message,
                Err(mpsc::RecvTimeoutError::Timeout) if !running.load(Ordering::SeqCst) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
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
                        Err(e) => {
                            tracing::error!(error = ?e, "transcription failed; recording will be marked failed");
                            failed.store(true, Ordering::SeqCst);
                        }
                    }
                }
                AudioMessage::Stop => {
                    tracing::debug!("transcription stop signal received");
                    break;
                }
            }
        }

        finished.store(true, Ordering::SeqCst);
        tracing::info!("transcription thread stopped");
    })
}
