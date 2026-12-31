use super::engine::{Recognize, SpeechModel, SpeechSession};
use super::options::TranscriptionSettings;
use super::segmenter::{Event, SAMPLE_RATE, Segmenter};
use crate::models::{AudioMessage, NewSegment, TranscriptEvent, TranscriptPartialEvent};
use crate::storage::Database;
use anyhow::{Context, Result};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tauri::Emitter;
use transcribe_cpp::{Stream, StreamText};

/// Chunks arriving further than this from the expected timeline (for example after a pause)
/// start a new timeline, so sample counts never drift from wall-clock time.
const MAX_TIMELINE_GAP_MS: u64 = 100;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
enum LaneEvent {
    Start { start_ms: u64 },
    Audio(Vec<f32>),
    End { end_ms: u64 },
}

struct LaneChunk {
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
        // Batch the segmenter's 30 ms frames from this capture block into a
        // single pipe write and decoder feed, preserving utterance boundaries.
        let mut out = Vec::new();
        for event in events {
            match event {
                Event::Start { start_sample } => out.push(LaneEvent::Start {
                    start_ms: self.sample_ms(start_sample),
                }),
                Event::Audio(samples) => match out.last_mut() {
                    Some(LaneEvent::Audio(previous)) => previous.extend(samples),
                    _ => out.push(LaneEvent::Audio(samples)),
                },
                Event::End { end_sample } => out.push(LaneEvent::End {
                    end_ms: self.sample_ms(end_sample),
                }),
            }
        }
        out
    }
}

/// Pulls ordered utterance events from a lane's chunk channel.
struct Feed {
    rx: mpsc::Receiver<LaneChunk>,
    timeline: Option<Timeline>,
    pending: VecDeque<LaneEvent>,
    closed: bool,
}

impl Feed {
    fn new(rx: mpsc::Receiver<LaneChunk>) -> Self {
        Self {
            rx,
            timeline: None,
            pending: VecDeque::new(),
            closed: false,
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
    next: &mut impl FnMut() -> Result<Option<LaneEvent>>,
    on_partial: &mut dyn FnMut(&StreamText),
) -> anyhow::Result<Option<(u64, String)>> {
    let mut pcm = Vec::new();
    let (end_ms, streamed) = {
        let mut stream = match session.begin_stream() {
            Ok(stream) => Some(stream),
            Err(error) => {
                tracing::warn!(error = ?error, "failed to start stream; using batch recognition");
                None
            }
        };
        loop {
            match next()? {
                Some(LaneEvent::Audio(samples)) => {
                    anyhow::ensure!(
                        pcm.len() + samples.len() <= 16 * SAMPLE_RATE as usize,
                        "live utterance exceeds limit"
                    );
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
    draining: AtomicBool,
}

fn load_speech(
    model_path: &Path,
    settings: &TranscriptionSettings,
) -> Option<(SpeechModel, SpeechSession)> {
    let model = (0..=crate::errors::MAX_SAFE_RETRIES).find_map(|attempt| {
        match SpeechModel::load(model_path, false) {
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
    let session = create_session(&model, settings)?;
    Some((model, session))
}

fn create_session(model: &SpeechModel, settings: &TranscriptionSettings) -> Option<SpeechSession> {
    (0..=crate::errors::MAX_SAFE_RETRIES).find_map(|attempt| match model.session_for(None, settings, true) {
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

pub(super) const LIVE_ARGUMENT: &str = "--orca-live-inference";

#[derive(serde::Serialize, serde::Deserialize)]
enum Reply {
    Partial {
        start_ms: u64,
        committed: String,
        tentative: String,
    },
    Final {
        start_ms: u64,
        end_ms: u64,
        text: String,
    },
    Failed,
}

fn send(out: &mut impl Write, message: &impl serde::Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    out.write_all(&bytes)?;
    Ok(())
}

// Bound each message before parsing. EOF closes the feed and releases the model.
fn receive<T: serde::de::DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
    use std::io::Read;
    let mut line = Vec::new();
    if input.take(1024 * 1024).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    anyhow::ensure!(line.last() == Some(&b'\n'), "invalid live worker frame");
    Ok(Some(serde_json::from_slice(&line)?))
}

// Batch-only models otherwise wait up to 15 seconds during continuous speech.
// Reserve part of the five-second preview budget for inference and IPC.
fn batch_utterance(
    mut start_ms: u64,
    mut next: impl FnMut() -> Result<Option<LaneEvent>>,
    mut recognize: impl FnMut(u64, u64, &[f32]) -> Result<()>,
) -> Result<()> {
    const WINDOW: usize = 3 * SAMPLE_RATE as usize;
    let mut pcm = Vec::with_capacity(WINDOW);
    loop {
        match next()? {
            Some(LaneEvent::Audio(samples)) => {
                pcm.extend(samples);
                while pcm.len() >= WINDOW {
                    let end_ms = start_ms + 3000;
                    recognize(start_ms, end_ms, &pcm[..WINDOW])?;
                    pcm.drain(..WINDOW);
                    start_ms = end_ms;
                }
            }
            Some(LaneEvent::End { end_ms }) => {
                if end_ms > start_ms && !pcm.is_empty() {
                    recognize(start_ms, end_ms, &pcm)?;
                }
                return Ok(());
            }
            _ => anyhow::bail!("unfinished batch utterance"),
        }
    }
}

pub(super) fn live_main() -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let (path, settings): (PathBuf, TranscriptionSettings) =
        receive(&mut input)?.context("no live settings")?;
    let (model, mut session) = load_speech(&path, &settings).context("cannot load live model")?;
    while let Some(event) = receive::<LaneEvent>(&mut input)? {
        let LaneEvent::Start { start_ms } = event else {
            continue;
        };
        if !model.supports_streaming() {
            batch_utterance(
                start_ms,
                || receive(&mut input),
                |start_ms, end_ms, pcm| match super::retranscribe::transcribe_chunk(
                    &mut session,
                    pcm,
                    start_ms,
                ) {
                    Ok(Some(chunk)) => send(
                        &mut output,
                        &Reply::Final {
                            start_ms,
                            end_ms,
                            text: chunk.text,
                        },
                    ),
                    Ok(None) => Ok(()),
                    Err(_) => send(&mut output, &Reply::Failed),
                },
            )?;
            continue;
        }
        let mut previous = String::new();
        let mut partial = |text: &StreamText| {
            let display = text.display();
            if display != previous {
                previous = display;
                let _ = send(
                    &mut output,
                    &Reply::Partial {
                        start_ms,
                        committed: text.committed.clone(),
                        tentative: text.tentative.clone(),
                    },
                );
            }
        };
        let result = transcribe_utterance(&mut session, &mut || receive(&mut input), &mut partial);
        match result {
            Ok(Some((end_ms, text))) => send(
                &mut output,
                &Reply::Final {
                    start_ms,
                    end_ms,
                    text,
                },
            )?,
            Ok(None) => anyhow::bail!("unfinished live utterance"),
            Err(_) => send(&mut output, &Reply::Failed)?,
        }
    }
    Ok(())
}

fn run_lane(
    ctx: &LaneContext,
    source: &'static str,
    speaker: &'static str,
    rx: mpsc::Receiver<LaneChunk>,
) -> Result<()> {
    let path = crate::storage::resolve_live_model_path(&ctx.app)?;
    let db = Database::open(&ctx.data_root).ok();
    let settings = db
        .as_ref()
        .and_then(|db| db.transcription_settings().ok())
        .unwrap_or_default();
    let mut child = Command::new(std::env::current_exe()?)
        .arg(LIVE_ARGUMENT)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()?;
    let _job = super::isolated::attach_job(&child).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    let mut input = child.stdin.take().context("missing worker stdin")?;
    let mut output = BufReader::new(child.stdout.take().context("missing worker stdout")?);
    send(&mut input, &(path, settings))?;
    // Neither pipe may block the supervisor. Closing stdin requests a clean
    // flush. Both sources share a deadline shorter than capture's five seconds.
    thread::scope(|scope| -> Result<()> {
        let writer = scope.spawn(move || -> Result<()> {
            let mut feed = Feed::new(rx);
            while let Some(event) = feed.next_event() {
                send(&mut input, &event)?;
            }
            Ok(())
        });
        let reader = scope.spawn(move || -> Result<()> {
            let mut partial_start = None;
            while let Some(reply) = receive::<Reply>(&mut output)? {
                if !matches!(&reply, Reply::Partial { .. })
                    && let Some(start_ms) = partial_start.take()
                {
                    ctx.app.emit(
                        "transcript-partial",
                        TranscriptPartialEvent {
                            start_ms,
                            source: source.into(),
                            committed: String::new(),
                            tentative: String::new(),
                        },
                    )?;
                }
                match reply {
                    Reply::Partial {
                        start_ms,
                        committed,
                        tentative,
                    } => {
                        partial_start = Some(start_ms);
                        ctx.app.emit(
                            "transcript-partial",
                            TranscriptPartialEvent {
                                start_ms,
                                source: source.into(),
                                committed,
                                tentative,
                            },
                        )?;
                    }
                    Reply::Final {
                        start_ms,
                        end_ms,
                        text,
                    } => publish_utterance(
                        ctx,
                        db.as_ref(),
                        source,
                        speaker,
                        (start_ms, end_ms),
                        &text,
                    ),
                    Reply::Failed => ctx.failed.store(true, Ordering::Release),
                }
            }
            Ok(())
        });
        let result = super::isolated::supervise(&mut child, Duration::from_secs(3), || {
            Ok((
                ctx.draining.load(Ordering::Acquire),
                reader.is_finished() && !writer.is_finished(),
            ))
        });
        if !result.as_ref().is_ok_and(|s| s.success()) {
            ctx.failed.store(true, Ordering::Release);
            let _ = child.kill();
            let _ = child.wait();
        }
        anyhow::ensure!(
            result?.success(),
            "live inference exited unexpectedly or timed out"
        );
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("live input panicked"))??;
        reader
            .join()
            .map_err(|_| anyhow::anyhow!("live output panicked"))??;
        Ok(())
    })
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

fn spawn_lane(ctx: Arc<LaneContext>, source: &'static str, speaker: &'static str) -> Lane {
    let (sender, rx) = mpsc::sync_channel(LANE_CAPACITY);
    let handle = thread::spawn(move || {
        if let Err(error) = run_lane(&ctx, source, speaker, rx) {
            let _ = ctx.app.emit(
                "transcript-partial",
                TranscriptPartialEvent {
                    start_ms: 0,
                    source: source.into(),
                    committed: String::new(),
                    tentative: String::new(),
                },
            );
            ctx.failed.store(true, Ordering::Release);
            tracing::warn!(%error,source,"live inference unavailable");
        }
    });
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
    failed: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        // Read once per recording; capture keeps draining audio either way.
        let live_preview = Database::open(&data_root)
            .and_then(|db| db.live_preview_enabled())
            .unwrap_or(true);
        if !live_preview {
            tracing::info!("live preview disabled; recording continues without draft text");
        }
        let ctx = Arc::new(LaneContext {
            app,
            meeting_id,
            data_root,
            live_version_id,
            failed,
            draining: AtomicBool::new(false),
        });
        let mut lanes: HashMap<&'static str, Lane> = HashMap::new();

        // Capture owns the sender. Drain through the final flush even after the
        // recording flag changes. No PCM arrives while capture is paused.
        while let Ok(message) = rx.recv() {
            match message {
                AudioMessage::Chunk {
                    source,
                    speaker,
                    time_ms,
                    samples,
                } => {
                    if samples.is_empty() || !live_preview {
                        continue;
                    }
                    let lane = lanes
                        .entry(source)
                        .or_insert_with(|| spawn_lane(ctx.clone(), source, speaker));
                    if lane.offer(LaneChunk { time_ms, samples }, &ctx.failed) {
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

        ctx.draining.store(true, Ordering::Release);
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
    fn continuous_batch_speech_emits_before_the_end_without_losing_samples() {
        let samples: Vec<_> = (0..104_000).map(|n| n as f32).collect();
        let mut events = samples
            .chunks(4000)
            .map(|part| LaneEvent::Audio(part.to_vec()))
            .chain([LaneEvent::End { end_ms: 7000 }]);
        let mut actual = Vec::new();
        let mut spans = Vec::new();
        super::batch_utterance(
            500,
            || Ok(events.next()),
            |start, end, pcm| {
                spans.push((start, end));
                actual.extend_from_slice(pcm);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(spans, [(500, 3500), (3500, 6500), (6500, 7000)]);
        assert_eq!(actual, samples);
    }

    #[test]
    fn streaming_coalesces_frames_without_merging_utterances() {
        let timeline = Timeline::new(0);
        let frames = timeline.convert(vec![
            super::Event::Audio(vec![1.0]),
            super::Event::Audio(vec![2.0]),
            super::Event::End { end_sample: 16 },
            super::Event::Start { start_sample: 32 },
            super::Event::Audio(vec![3.0]),
        ]);
        assert_eq!(
            frames,
            vec![
                LaneEvent::Audio(vec![1.0, 2.0]),
                LaneEvent::End { end_ms: 1 },
                LaneEvent::Start { start_ms: 2 },
                LaneEvent::Audio(vec![3.0])
            ]
        );
    }

    #[test]
    fn live_protocol_rejects_truncated_and_oversized_frames() {
        let event = LaneEvent::Audio(vec![0.5, -0.125]);
        let mut bytes = Vec::new();
        super::send(&mut bytes, &event).unwrap();
        let mut input = bytes.as_slice();
        assert_eq!(
            super::receive::<LaneEvent>(&mut input).unwrap(),
            Some(event)
        );
        assert!(super::receive::<LaneEvent>(&mut input).unwrap().is_none());
        bytes.pop();
        assert!(super::receive::<LaneEvent>(&mut bytes.as_slice()).is_err());
        bytes.resize(1024 * 1024, b' ');
        bytes.push(b'\n');
        assert!(super::receive::<LaneEvent>(&mut bytes.as_slice()).is_err());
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
    }
}
