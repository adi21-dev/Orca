use super::engine::{Recognize, SpeechModel, SpeechSession};
use super::options::TranscriptionSettings;
use super::segmenter::{Event, SAMPLE_RATE, Segmenter};
use crate::models::{AudioMessage, NewSegment, TranscriptEvent, TranscriptPartialEvent};
use crate::storage::Database;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tauri::Emitter;
use transcribe_cpp::{Stream, StreamText};

/// Chunks arriving further than this from the expected timeline (for example after a pause)
/// start a new timeline, so sample counts never drift from wall-clock time.
const MAX_TIMELINE_GAP_MS: u64 = 100;

#[derive(Debug, Clone, PartialEq)]
enum LaneEvent {
    Start { start_ms: u64 },
    Audio(Vec<f32>),
    End { end_ms: u64 },
}

struct LaneChunk {
    speaker: &'static str,
    time_ms: u64,
    samples: Vec<f32>,
}

/// Maps segmenter sample indices onto the recording's millisecond clock.
struct Timeline {
    segmenter: Segmenter,
    anchor_ms: u64,
    pushed_samples: u64,
}

impl Timeline {
    fn new(anchor_ms: u64) -> Self {
        Self {
            segmenter: Segmenter::new(),
            anchor_ms,
            pushed_samples: 0,
        }
    }

    fn push(&mut self, time_ms: u64, samples: &[f32]) -> Vec<LaneEvent> {
        let mut events = Vec::new();
        if self.expected_ms().abs_diff(time_ms) > MAX_TIMELINE_GAP_MS {
            events = self.finish();
            *self = Self::new(time_ms);
        }
        let segmenter_events = self.segmenter.push(samples);
        self.pushed_samples += samples.len() as u64;
        events.extend(self.convert(segmenter_events));
        events
    }

    fn finish(&mut self) -> Vec<LaneEvent> {
        let segmenter_events = self.segmenter.finish();
        self.convert(segmenter_events)
    }

    fn expected_ms(&self) -> u64 {
        self.sample_ms(self.pushed_samples)
    }

    fn sample_ms(&self, sample: u64) -> u64 {
        self.anchor_ms + sample * 1000 / SAMPLE_RATE
    }

    fn convert(&self, events: Vec<Event>) -> Vec<LaneEvent> {
        events
            .into_iter()
            .map(|event| match event {
                Event::Start { start_sample } => LaneEvent::Start {
                    start_ms: self.sample_ms(start_sample),
                },
                Event::Audio(samples) => LaneEvent::Audio(samples),
                Event::End { end_sample } => LaneEvent::End {
                    end_ms: self.sample_ms(end_sample),
                },
            })
            .collect()
    }
}

/// Pulls ordered utterance events from a lane's chunk channel.
struct Feed {
    rx: mpsc::Receiver<LaneChunk>,
    timeline: Option<Timeline>,
    pending: VecDeque<LaneEvent>,
    closed: bool,
    speaker: &'static str,
}

impl Feed {
    fn new(rx: mpsc::Receiver<LaneChunk>) -> Self {
        Self {
            rx,
            timeline: None,
            pending: VecDeque::new(),
            closed: false,
            speaker: "",
        }
    }

    fn next_event(&mut self) -> Option<LaneEvent> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
            if self.closed {
                return None;
            }
            match self.rx.recv() {
                Ok(chunk) => {
                    self.speaker = chunk.speaker;
                    let timeline = self
                        .timeline
                        .get_or_insert_with(|| Timeline::new(chunk.time_ms));
                    let events = timeline.push(chunk.time_ms, &chunk.samples);
                    self.pending.extend(events);
                }
                Err(mpsc::RecvError) => {
                    self.closed = true;
                    if let Some(timeline) = self.timeline.as_mut() {
                        let events = timeline.finish();
                        self.pending.extend(events);
                    }
                }
            }
        }
    }
}

/// Returns the text to show and store, or `None` for empty output and non-speech markers.
pub(crate) fn clean_text(raw: &str) -> Option<String> {
    let text = raw.replace('\n', " ").trim().to_string();
    (!text.is_empty() && text != "[BLANK_AUDIO]" && text != "(silence)").then_some(text)
}

/// Finishes an open stream and returns its final text, or `None` if the stream failed.
fn finish_stream(stream: Option<Stream<'_>>) -> Option<String> {
    let mut stream = stream?;
    if let Err(error) = stream.finalize() {
        tracing::warn!(error = ?error, "stream finalize failed; falling back to batch recognition");
        return None;
    }
    Some(stream.text().display())
}

/// Consumes events until the utterance ends. Streams partial text when the model supports it and
/// falls back to one batch recognition over the buffered audio if streaming fails.
/// Returns `None` when the feed closes before the utterance ends.
fn transcribe_utterance(
    session: &mut SpeechSession,
    streaming: bool,
    feed: &mut Feed,
    on_partial: &mut dyn FnMut(&StreamText),
) -> anyhow::Result<Option<(u64, String)>> {
    let mut pcm = Vec::new();
    let (end_ms, streamed) = {
        let mut stream = if streaming {
            match session.begin_stream() {
                Ok(stream) => Some(stream),
                Err(error) => {
                    tracing::warn!(error = ?error, "failed to start stream; using batch recognition");
                    None
                }
            }
        } else {
            None
        };
        loop {
            match feed.next_event() {
                Some(LaneEvent::Audio(samples)) => {
                    pcm.extend_from_slice(&samples);
                    let mut feed_error = None;
                    if let Some(active) = stream.as_mut() {
                        match active.feed(&samples) {
                            Ok(_) => on_partial(&active.text()),
                            Err(error) => feed_error = Some(error),
                        }
                    }
                    if let Some(error) = feed_error {
                        tracing::warn!(error = ?error, "stream feed failed; falling back to batch recognition");
                        stream = None;
                    }
                }
                Some(LaneEvent::End { end_ms }) => break (end_ms, finish_stream(stream)),
                Some(LaneEvent::Start { .. }) => {}
                None => return Ok(None),
            }
        }
    };

    let text = match streamed {
        Some(text) => text,
        None if pcm.is_empty() => String::new(),
        None => session.recognize(&pcm)?.text,
    };
    Ok(Some((end_ms, text)))
}

struct LaneContext {
    app: tauri::AppHandle,
    meeting_id: String,
    data_root: PathBuf,
    live_version_id: Option<i64>,
    failed: Arc<AtomicBool>,
}

fn load_speech(app: &tauri::AppHandle, data_root: &Path) -> Option<(SpeechModel, SpeechSession)> {
    let model_path = match crate::storage::resolve_live_model_path(app) {
        Ok(path) => path,
        Err(error) => {
            tracing::error!(error = %error, "failed to resolve live transcription model");
            return None;
        }
    };

    let model = (0..=crate::errors::MAX_SAFE_RETRIES).find_map(|attempt| {
        match SpeechModel::load(&model_path, false) {
            Ok(model) => Some(model),
            Err(error)
                if crate::errors::should_retry(crate::errors::RetryOperation::ModelLoading, attempt) =>
            {
                tracing::warn!(attempt = attempt + 1, error = ?error, "retrying Whisper model load");
                thread::sleep(Duration::from_millis(100));
                None
            }
            Err(error) => {
                tracing::error!(error = ?error, "failed to load Whisper model");
                None
            }
        }
    })?;
    tracing::info!("Whisper model loaded");

    let settings = Database::open(data_root)
        .ok()
        .and_then(|database| database.transcription_settings().ok())
        .unwrap_or_default();
    let session = create_session(&model, &settings)?;
    Some((model, session))
}

fn create_session(model: &SpeechModel, settings: &TranscriptionSettings) -> Option<SpeechSession> {
    (0..=crate::errors::MAX_SAFE_RETRIES).find_map(|attempt| match model.session(None, settings) {
        Ok(session) => Some(session),
        Err(error)
            if crate::errors::should_retry(crate::errors::RetryOperation::WorkerStartup, attempt) =>
        {
            tracing::warn!(attempt = attempt + 1, error = ?error, "retrying transcription worker startup");
            thread::sleep(Duration::from_millis(100));
            None
        }
        Err(error) => {
            tracing::error!(error = ?error, "failed to create model session");
            None
        }
    })
}

fn emit_partial(app: &tauri::AppHandle, source: &str, start_ms: u64, text: &StreamText) {
    let event = TranscriptPartialEvent {
        start_ms,
        source: source.to_string(),
        committed: text.committed.clone(),
        tentative: text.tentative.clone(),
    };
    if let Err(error) = app.emit("transcript-partial", event) {
        tracing::warn!(error = ?error, "failed to emit partial transcript");
    }
}

fn publish_utterance(
    ctx: &LaneContext,
    database: Option<&Database>,
    source: &'static str,
    speaker: &'static str,
    (start_ms, end_ms): (u64, u64),
    raw_text: &str,
) {
    let Some(text) = clean_text(raw_text) else {
        return;
    };
    tracing::debug!(speaker, source, "transcript event produced");

    if let (Some(database), Some(version_id)) = (database, ctx.live_version_id) {
        let segment = NewSegment {
            source: source.to_string(),
            speaker_label: speaker.to_string(),
            start_ms,
            end_ms,
            text: text.clone(),
            words_json: None,
        };
        if let Err(error) = database.insert_segment(&ctx.meeting_id, version_id, &segment) {
            tracing::warn!(error = %error, "failed to persist live transcript segment");
        }
    }

    let event = TranscriptEvent {
        time_ms: start_ms,
        end_ms,
        source: source.to_string(),
        speaker: speaker.to_string(),
        text,
    };
    if let Err(error) = ctx.app.emit("transcript", event) {
        tracing::error!(error = ?error, "failed to emit transcript event");
    }
}

/// Transcribes one audio source. Each lane owns its model so sources never block each other.
fn run_lane(ctx: &LaneContext, source: &'static str, rx: mpsc::Receiver<LaneChunk>) {
    let Some((model, mut session)) = load_speech(&ctx.app, &ctx.data_root) else {
        ctx.failed.store(true, Ordering::SeqCst);
        return;
    };
    let streaming = model.supports_streaming();
    let database = Database::open(&ctx.data_root)
        .inspect_err(|error| {
            tracing::warn!(error = %error, "failed to open database for live transcript persistence");
        })
        .ok();
    let mut feed = Feed::new(rx);

    while let Some(LaneEvent::Start { start_ms }) = next_start(&mut feed) {
        let speaker = feed.speaker;
        let mut on_partial = |text: &StreamText| emit_partial(&ctx.app, source, start_ms, text);
        match transcribe_utterance(&mut session, streaming, &mut feed, &mut on_partial) {
            Ok(Some((end_ms, raw_text))) => publish_utterance(
                ctx,
                database.as_ref(),
                source,
                speaker,
                (start_ms, end_ms),
                &raw_text,
            ),
            Ok(None) => break,
            Err(error) => {
                tracing::error!(error = ?error, "live transcription failed; recording continues");
                ctx.failed.store(true, Ordering::SeqCst);
            }
        }
    }
}

/// Skips stray events so each utterance starts at a `Start`.
fn next_start(feed: &mut Feed) -> Option<LaneEvent> {
    std::iter::from_fn(|| feed.next_event()).find(|event| matches!(event, LaneEvent::Start { .. }))
}

// Eight 250 ms blocks per source. A slow model must never stall the other source
// or accumulate a meeting's worth of queued PCM. Timeline resets at dropped gaps.
const LANE_CAPACITY: usize = 8;

struct Lane {
    sender: mpsc::SyncSender<LaneChunk>,
    handle: thread::JoinHandle<()>,
    warned: bool,
}

impl Lane {
    fn offer(&mut self, chunk: LaneChunk, failed: &AtomicBool) -> bool {
        match self.sender.try_send(chunk) {
            Ok(()) => false,
            Err(error) => {
                failed.store(true, Ordering::Release);
                let warn = matches!(error, mpsc::TrySendError::Full(_)) && !self.warned;
                self.warned |= warn;
                warn
            }
        }
    }
}

fn spawn_lane(ctx: Arc<LaneContext>, source: &'static str) -> Lane {
    let (sender, rx) = mpsc::sync_channel(LANE_CAPACITY);
    let handle = thread::spawn(move || run_lane(&ctx, source, rx));
    Lane {
        sender,
        handle,
        warned: false,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn(
    app: tauri::AppHandle,
    meeting_id: String,
    data_root: PathBuf,
    live_version_id: Option<i64>,
    rx: mpsc::Receiver<AudioMessage>,
    paused: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let ctx = Arc::new(LaneContext {
            app,
            meeting_id,
            data_root,
            live_version_id,
            failed,
        });
        let mut lanes: HashMap<&'static str, Lane> = HashMap::new();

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
                    let lane = lanes
                        .entry(source)
                        .or_insert_with(|| spawn_lane(ctx.clone(), source));
                    if lane.offer(
                        LaneChunk {
                            speaker,
                            time_ms,
                            samples,
                        },
                        &ctx.failed,
                    ) {
                        let _ = ctx.app.emit("recording-device-notice", format!(
                            "Live preview lagging on {source}. Skipping preview audio to keep recording."
                        ));
                    }
                }
                AudioMessage::Stop => {
                    tracing::debug!("transcription stop signal received");
                    break;
                }
            }
        }

        let handles: Vec<_> = lanes.into_values().map(|lane| lane.handle).collect();
        for handle in handles {
            if handle.join().is_err() {
                ctx.failed.store(true, Ordering::Release);
                tracing::error!("live transcription lane panicked");
            }
        }
        finished.store(true, Ordering::SeqCst);
        tracing::info!("transcription thread stopped");
    })
}

#[cfg(test)]
mod tests {
    use super::{Feed, LaneChunk, LaneEvent, Timeline, clean_text};
    use std::sync::mpsc;

    fn chunk(time_ms: u64, samples: usize, value: f32) -> LaneChunk {
        LaneChunk {
            speaker: "You",
            time_ms,
            samples: vec![value; samples],
        }
    }

    #[test]
    fn slow_lane_sheds_load_warns_once_and_resumes() {
        let (sender, rx) = mpsc::sync_channel(super::LANE_CAPACITY);
        let mut lane = super::Lane {
            sender,
            handle: std::thread::spawn(|| {}),
            warned: false,
        };
        let failed = std::sync::atomic::AtomicBool::new(false);
        for i in 0..super::LANE_CAPACITY {
            assert!(!lane.offer(chunk(i as u64 * 250, 4000, 0.2), &failed));
        }
        assert!(!failed.load(std::sync::atomic::Ordering::Acquire));
        assert!(lane.offer(chunk(2000, 4000, 0.2), &failed));
        assert!(failed.load(std::sync::atomic::Ordering::Acquire));
        assert!(!lane.offer(chunk(2250, 4000, 0.2), &failed));
        assert_eq!(rx.try_iter().count(), super::LANE_CAPACITY);
        assert!(!lane.offer(chunk(2500, 4000, 0.2), &failed));
        assert_eq!(rx.try_recv().unwrap().time_ms, 2500);
        drop(rx);
        failed.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(!lane.offer(chunk(2750, 4000, 0.2), &failed));
        assert!(failed.load(std::sync::atomic::Ordering::Acquire));
        lane.handle.join().unwrap();
    }

    fn drain(feed: &mut Feed) -> Vec<LaneEvent> {
        std::iter::from_fn(|| feed.next_event()).collect()
    }

    #[test]
    fn cleans_empty_and_non_speech_markers() {
        assert_eq!(clean_text("  hello\nthere "), Some("hello there".into()));
        assert_eq!(clean_text("   "), None);
        assert_eq!(clean_text("[BLANK_AUDIO]"), None);
        assert_eq!(clean_text("(silence)"), None);
    }

    #[test]
    fn maps_sample_indices_to_recording_milliseconds() {
        let mut timeline = Timeline::new(10_000);
        let silence = vec![0.0; 4_000];
        assert!(timeline.push(10_000, &silence).is_empty());
        assert_eq!(timeline.expected_ms(), 10_250);
        assert_eq!(timeline.sample_ms(16_000), 11_000);
    }

    #[test]
    fn restarts_timeline_after_a_gap() {
        let mut timeline = Timeline::new(0);
        let loud = vec![0.5; 16_000];
        timeline.push(0, &loud);
        let events = timeline.push(5_000, &loud);
        let markers: Vec<_> = events
            .iter()
            .filter(|event| !matches!(event, LaneEvent::Audio(_)))
            .collect();
        assert!(
            markers.iter().any(
                |event| matches!(event, LaneEvent::End { end_ms } if (990..=1_000).contains(end_ms))
            ),
            "{markers:?}"
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, LaneEvent::Start { start_ms } if *start_ms >= 5_000))
        );
        assert_eq!(timeline.anchor_ms, 5_000);
    }

    #[test]
    fn feed_flushes_open_utterance_when_channel_closes() {
        let (tx, rx) = mpsc::channel();
        let mut feed = Feed::new(rx);
        tx.send(chunk(0, 16_000, 0.5)).expect("send loud chunk");
        drop(tx);
        let events = drain(&mut feed);
        assert!(matches!(events.first(), Some(LaneEvent::Start { .. })));
        assert!(matches!(events.last(), Some(LaneEvent::End { .. })));
        assert_eq!(feed.speaker, "You");
    }
}
