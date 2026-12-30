//! Splits a continuous 16 kHz stream into speech utterances.
//!
//! The segmenter is pure: it only consumes samples and reports what happened. Audio is
//! classified in 30 ms frames by RMS against an adaptive noise floor. Utterances start after
//! 90 ms of speech (with up to 300 ms of pre-roll) and end after 600 ms of silence, or are cut
//! at the quietest frame of the last 2 s once they reach 15 s.

use std::collections::VecDeque;

pub(crate) const SAMPLE_RATE: u64 = 16_000;
const FRAME_SAMPLES: usize = 480;
const START_FRAMES: usize = 3;
const PREROLL_FRAMES: usize = 10;
const END_FRAMES: usize = 20;
const MAX_UTTERANCE_FRAMES: usize = 500;
const CUT_WINDOW_FRAMES: usize = 66;
const MIN_RMS: f32 = 0.003;
const SPEECH_TO_FLOOR_RATIO: f32 = 3.0;
const FLOOR_ADAPT: f32 = 0.1;

/// Output of [`Segmenter::push`] and [`Segmenter::finish`], in stream order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    /// A new utterance begins at `start_sample` (absolute, from the first pushed sample).
    Start { start_sample: u64 },
    /// Audio that belongs to the current utterance, in order and without gaps.
    Audio(Vec<f32>),
    /// The current utterance ends before `end_sample` (exclusive).
    End { end_sample: u64 },
}

#[derive(Debug, Clone)]
struct Frame {
    start: u64,
    samples: Vec<f32>,
    rms: f32,
    speech: bool,
}

impl Frame {
    fn end(&self) -> u64 {
        self.start + self.samples.len() as u64
    }
}

#[derive(Debug, Default)]
struct Active {
    /// Frames not yet emitted; the last `CUT_WINDOW_FRAMES` stay here once the utterance is long.
    held: VecDeque<Frame>,
    /// Frames since the utterance started, including emitted ones.
    length: usize,
    silence_run: usize,
    last_speech_end: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Segmenter {
    pending: Vec<f32>,
    /// Absolute index of the first sample of `pending`.
    pending_start: u64,
    floor: f32,
    preroll: VecDeque<Frame>,
    speech_run: usize,
    active: Option<Active>,
}

impl Segmenter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Consumes `samples` and returns the events they produce.
    pub(crate) fn push(&mut self, samples: &[f32]) -> Vec<Event> {
        let mut out = Vec::new();
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= FRAME_SAMPLES {
            let rest = self.pending.split_off(FRAME_SAMPLES);
            let frame_samples = std::mem::replace(&mut self.pending, rest);
            let frame = self.classify(frame_samples);
            self.process_frame(frame, &mut out);
        }
        out
    }

    /// Ends any open utterance, emitting all audio it still holds.
    pub(crate) fn finish(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        if self.active.is_some() {
            let rest = std::mem::take(&mut self.pending);
            if !rest.is_empty() {
                out.push(Event::Audio(rest));
            }
            self.end_utterance(&mut out);
        }
        self.pending.clear();
        out
    }

    fn classify(&mut self, samples: Vec<f32>) -> Frame {
        let start = self.pending_start;
        self.pending_start += samples.len() as u64;
        let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
        let speech = rms >= MIN_RMS && rms > self.floor * SPEECH_TO_FLOOR_RATIO;
        if !speech {
            self.floor += FLOOR_ADAPT * (rms - self.floor);
        }
        Frame {
            start,
            samples,
            rms,
            speech,
        }
    }

    fn process_frame(&mut self, frame: Frame, out: &mut Vec<Event>) {
        if self.active.is_none() {
            self.process_idle_frame(frame, out);
        } else {
            self.process_active_frame(frame, out);
        }
    }

    fn process_idle_frame(&mut self, frame: Frame, out: &mut Vec<Event>) {
        self.speech_run = if frame.speech { self.speech_run + 1 } else { 0 };
        self.preroll.push_back(frame);
        while self.preroll.len() > PREROLL_FRAMES {
            self.preroll.pop_front();
        }
        if self.speech_run < START_FRAMES {
            return;
        }
        let Some(first) = self.preroll.front() else {
            return;
        };
        out.push(Event::Start {
            start_sample: first.start,
        });
        let last_speech_end = self
            .preroll
            .iter()
            .rev()
            .find(|frame| frame.speech)
            .map_or(first.start, Frame::end);
        let length = self.preroll.len();
        self.active = Some(Active {
            held: std::mem::take(&mut self.preroll),
            length,
            silence_run: 0,
            last_speech_end,
        });
        self.speech_run = 0;
        self.emit_due(out);
    }

    fn process_active_frame(&mut self, frame: Frame, out: &mut Vec<Event>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        active.length += 1;
        if frame.speech {
            active.silence_run = 0;
            active.last_speech_end = frame.end();
        } else {
            active.silence_run += 1;
        }
        active.held.push_back(frame);

        if active.silence_run >= END_FRAMES {
            self.end_utterance(out);
            return;
        }
        if active.length >= MAX_UTTERANCE_FRAMES {
            self.cut_utterance(out);
            return;
        }
        self.emit_due(out);
    }

    /// Emits the held frames that are no longer needed for a possible cut.
    fn emit_due(&mut self, out: &mut Vec<Event>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let keep = CUT_WINDOW_FRAMES.min(
            active
                .length
                .saturating_sub(MAX_UTTERANCE_FRAMES - CUT_WINDOW_FRAMES),
        );
        let due = active.held.len().saturating_sub(keep);
        if due > 0 {
            let samples = take_samples(&mut active.held, due);
            out.push(Event::Audio(samples));
        }
    }

    fn end_utterance(&mut self, out: &mut Vec<Event>) {
        let Some(mut active) = self.active.take() else {
            return;
        };
        let held = active.held.len();
        let samples = take_samples(&mut active.held, held);
        if !samples.is_empty() {
            out.push(Event::Audio(samples));
        }
        out.push(Event::End {
            end_sample: active.last_speech_end,
        });
        self.preroll.clear();
        self.speech_run = 0;
    }

    /// Ends the utterance at its quietest held frame and starts a new one from there.
    fn cut_utterance(&mut self, out: &mut Vec<Event>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let quietest = active
            .held
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.rms.total_cmp(&b.rms))
            .map_or(0, |(index, _)| index);
        let boundary = active.held[quietest].start;
        let before = take_samples(&mut active.held, quietest);
        if !before.is_empty() {
            out.push(Event::Audio(before));
        }
        out.push(Event::End {
            end_sample: boundary,
        });

        let tail: VecDeque<Frame> = std::mem::take(&mut active.held);
        let mut next = Active {
            length: tail.len(),
            silence_run: 0,
            last_speech_end: boundary,
            held: VecDeque::new(),
        };
        for frame in &tail {
            if frame.speech {
                next.silence_run = 0;
                next.last_speech_end = frame.end();
            } else {
                next.silence_run += 1;
            }
        }
        out.push(Event::Start {
            start_sample: boundary,
        });
        out.push(Event::Audio(
            tail.iter()
                .flat_map(|f| f.samples.iter().copied())
                .collect(),
        ));
        self.active = Some(next);
    }
}

fn take_samples(frames: &mut VecDeque<Frame>, count: usize) -> Vec<f32> {
    frames
        .drain(..count)
        .flat_map(|frame| frame.samples)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Event, SAMPLE_RATE, Segmenter};

    fn tone(seconds: f32) -> Vec<f32> {
        let count = (seconds * SAMPLE_RATE as f32) as usize;
        (0..count)
            .map(|i| 0.2 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16_000.0).sin())
            .collect()
    }

    fn silence(seconds: f32) -> Vec<f32> {
        vec![0.0; (seconds * SAMPLE_RATE as f32) as usize]
    }

    /// Runs the segmenter over `pcm` in `chunk`-sized pushes and collects everything.
    fn run(pcm: &[f32], chunk: usize) -> Vec<Event> {
        let mut segmenter = Segmenter::new();
        let mut events = Vec::new();
        for piece in pcm.chunks(chunk) {
            events.extend(segmenter.push(piece));
        }
        events.extend(segmenter.finish());
        events
    }

    /// Returns `(start, end, audio)` for every utterance.
    fn utterances(events: &[Event]) -> Vec<(u64, u64, Vec<f32>)> {
        let mut result = Vec::new();
        let mut current: Option<(u64, Vec<f32>)> = None;
        for event in events {
            match event {
                Event::Start { start_sample } => current = Some((*start_sample, Vec::new())),
                Event::Audio(samples) => {
                    if let Some((_, audio)) = current.as_mut() {
                        audio.extend_from_slice(samples);
                    }
                }
                Event::End { end_sample } => {
                    if let Some((start, audio)) = current.take() {
                        result.push((start, *end_sample, audio));
                    }
                }
            }
        }
        result
    }

    #[test]
    fn splits_two_words_separated_by_silence() {
        let mut pcm = tone(0.5);
        pcm.extend(silence(1.0));
        pcm.extend(tone(0.5));
        pcm.extend(silence(1.0));

        let found = utterances(&run(&pcm, 4_000));

        assert_eq!(found.len(), 2);
        let (first_start, first_end, _) = &found[0];
        let (second_start, second_end, _) = &found[1];
        assert!(*first_start <= 8_000, "pre-roll starts near the first word");
        assert!((8_000..=8_800).contains(first_end));
        assert!(
            (19_200..=24_000).contains(second_start),
            "pre-roll is at most 300 ms"
        );
        assert!((32_000..=32_800).contains(second_end));
    }

    #[test]
    fn pure_silence_yields_no_events() {
        assert!(run(&silence(5.0), 4_000).is_empty());
    }

    #[test]
    fn cuts_long_speech_at_a_quiet_point_without_losing_samples() {
        let mut pcm = tone(13.5);
        pcm.extend(silence(0.3));
        pcm.extend(tone(10.0));

        let events = run(&pcm, 4_000);
        let found = utterances(&events);

        assert!(found.len() >= 2, "a 23 s speech run must be split");
        let (first_start, first_end, _) = found[0];
        assert_eq!(first_start, 0);
        assert!(
            (13 * 16_000..=15 * 16_000).contains(&first_end),
            "cut lands in the last 2 s before the 15 s limit, got {first_end}"
        );
        assert!(
            found
                .iter()
                .all(|(start, end, _)| end - start <= 15 * 16_000)
        );
        assert_eq!(
            found[1].0, first_end,
            "the next utterance starts where the cut was"
        );
        for (start, _, audio) in &found {
            let begin = *start as usize;
            assert_eq!(audio.as_slice(), &pcm[begin..begin + audio.len()]);
        }
        let last = found
            .last()
            .map_or(0, |(start, _, audio)| start + audio.len() as u64);
        assert_eq!(
            last,
            pcm.len() as u64,
            "the final utterance reaches the end of speech"
        );
    }

    #[test]
    fn audio_matches_input_regardless_of_chunk_size() {
        let mut pcm = silence(0.2);
        pcm.extend(tone(0.4));
        pcm.extend(silence(1.0));
        let found = utterances(&run(&pcm, 333));
        assert_eq!(found.len(), 1);
        let (start, _, audio) = &found[0];
        let begin = *start as usize;
        assert_eq!(audio.as_slice(), &pcm[begin..begin + audio.len()]);
        assert!(audio.len() >= 6_400, "the whole word is delivered");
    }

    #[test]
    fn finish_closes_an_open_utterance() {
        let mut segmenter = Segmenter::new();
        let mut events = segmenter.push(&tone(1.0));
        events.extend(segmenter.finish());
        let found = utterances(&events);
        assert_eq!(found.len(), 1);
        assert!(found[0].1 >= 15_000);
    }
}
