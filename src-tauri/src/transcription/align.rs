//! Word-level speaker assignment for system-audio transcripts.

use super::engine::RecognizedWord;
use std::collections::HashMap;
use transcribe_cpp::SpeakerSegment;

/// A word farther than this from every turn is left without a speaker.
pub(super) const NEAREST_TURN_MS: i64 = 1_000;
/// A silence longer than this starts a new group.
pub(super) const MAX_GAP_MS: i64 = 1_500;
/// A group never spans more than this many milliseconds.
pub(super) const MAX_GROUP_MS: i64 = 30_000;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct WordGroup {
    /// `None` when no diarization turn covers the words.
    pub speaker_id: Option<i32>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub words: Vec<RecognizedWord>,
}

impl WordGroup {
    pub(super) fn text(&self) -> String {
        self.words
            .iter()
            .map(|word| word.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Speaker for one word: largest overlap, else the nearest turn within [`NEAREST_TURN_MS`].
pub(super) fn speaker_for_word(word: &RecognizedWord, turns: &[SpeakerSegment]) -> Option<i32> {
    let mut overlap_by_speaker: HashMap<i32, i64> = HashMap::new();
    for turn in turns {
        let overlap = word.t1_ms.min(turn.t1_ms) - word.t0_ms.max(turn.t0_ms);
        if overlap > 0 {
            *overlap_by_speaker.entry(turn.speaker_id).or_insert(0) += overlap;
        }
    }
    if let Some((speaker_id, _)) = overlap_by_speaker
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
    {
        return Some(speaker_id);
    }

    turns
        .iter()
        .map(|turn| {
            let gap = (turn.t0_ms - word.t1_ms)
                .max(word.t0_ms - turn.t1_ms)
                .max(0);
            (gap, turn.speaker_id)
        })
        .filter(|(gap, _)| *gap <= NEAREST_TURN_MS)
        .min()
        .map(|(_, speaker_id)| speaker_id)
}

pub(super) fn group_words_by_speaker(
    words: &[RecognizedWord],
    turns: &[SpeakerSegment],
) -> Vec<WordGroup> {
    let mut groups: Vec<WordGroup> = Vec::new();
    for word in words {
        if word.text.trim().is_empty() {
            continue;
        }
        let speaker_id = speaker_for_word(word, turns);
        let starts_new_group = match groups.last() {
            None => true,
            Some(current) => {
                let gap = word.t0_ms - current.end_ms;
                let length = word.t1_ms.max(current.end_ms) - current.start_ms;
                current.speaker_id != speaker_id || gap > MAX_GAP_MS || length > MAX_GROUP_MS
            }
        };
        if starts_new_group {
            groups.push(WordGroup {
                speaker_id,
                start_ms: word.t0_ms,
                end_ms: word.t1_ms,
                words: Vec::new(),
            });
        }
        if let Some(current) = groups.last_mut() {
            current.end_ms = current.end_ms.max(word.t1_ms);
            current.words.push(word.clone());
        }
    }
    groups
}

/// Label used for a speaker in the transcript, matching window-level labels.
pub(super) fn speaker_label(speaker_id: Option<i32>) -> String {
    match speaker_id {
        Some(id) => format!("Remote {id}"),
        None => "Remote".to_string(),
    }
}

/// Merges two lists sorted by `key`; on equal keys, items from `first` come first.
pub(super) fn merge_by_start<T>(first: Vec<T>, second: Vec<T>, key: impl Fn(&T) -> i64) -> Vec<T> {
    let mut merged = Vec::with_capacity(first.len() + second.len());
    let mut first = first.into_iter().peekable();
    let mut second = second.into_iter().peekable();
    loop {
        let take_first = match (first.peek(), second.peek()) {
            (Some(a), Some(b)) => key(a) <= key(b),
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let next = if take_first {
            first.next()
        } else {
            second.next()
        };
        merged.extend(next);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(t0_ms: i64, t1_ms: i64, text: &str) -> RecognizedWord {
        RecognizedWord {
            t0_ms,
            t1_ms,
            text: text.to_string(),
        }
    }

    fn turn(speaker_id: i32, t0_ms: i64, t1_ms: i64) -> SpeakerSegment {
        SpeakerSegment {
            speaker_id,
            t0_ms,
            t1_ms,
            p: 1.0,
        }
    }

    #[test]
    fn speaker_change_mid_window_splits_into_two_groups() {
        let turns = [turn(1, 0, 2_000), turn(2, 2_000, 4_000)];
        let words = [
            word(0, 500, "hello"),
            word(600, 1_000, "there"),
            word(2_100, 2_600, "hi"),
            word(2_700, 3_200, "back"),
        ];
        let groups = group_words_by_speaker(&words, &turns);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].speaker_id, Some(1));
        assert_eq!(groups[0].text(), "hello there");
        assert_eq!((groups[0].start_ms, groups[0].end_ms), (0, 1_000));
        assert_eq!(groups[1].speaker_id, Some(2));
        assert_eq!(groups[1].text(), "hi back");
        assert_eq!((groups[1].start_ms, groups[1].end_ms), (2_100, 3_200));
    }

    #[test]
    fn word_takes_speaker_with_largest_overlap() {
        let turns = [turn(1, 0, 900), turn(2, 900, 2_000)];
        assert_eq!(speaker_for_word(&word(800, 1_500, "x"), &turns), Some(2));
        assert_eq!(speaker_for_word(&word(100, 300, "x"), &turns), Some(1));
    }

    #[test]
    fn word_outside_turns_uses_nearest_turn_within_one_second() {
        let turns = [turn(3, 5_000, 6_000)];
        assert_eq!(speaker_for_word(&word(3_500, 4_000, "x"), &turns), Some(3));
        assert_eq!(speaker_for_word(&word(2_000, 3_000, "x"), &turns), None);
    }

    #[test]
    fn no_turns_yields_one_unknown_group() {
        let words = [word(0, 400, "a"), word(500, 900, "b")];
        let groups = group_words_by_speaker(&words, &[]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].speaker_id, None);
        assert_eq!(groups[0].text(), "a b");
        assert_eq!(speaker_label(None), "Remote");
        assert_eq!(speaker_label(Some(2)), "Remote 2");
    }

    #[test]
    fn no_words_yields_no_groups() {
        assert!(group_words_by_speaker(&[], &[turn(1, 0, 1_000)]).is_empty());
    }

    #[test]
    fn long_silence_splits_group() {
        let turns = [turn(1, 0, 10_000)];
        let words = [word(0, 500, "a"), word(2_100, 2_500, "b")];
        let groups = group_words_by_speaker(&words, &turns);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn group_is_capped_at_thirty_seconds() {
        let turns = [turn(1, 0, 100_000)];
        let words: Vec<RecognizedWord> = (0..8)
            .map(|i| word(i * 5_000, i * 5_000 + 4_000, "w"))
            .collect();
        let groups = group_words_by_speaker(&words, &turns);
        assert!(groups.len() > 1);
        assert!(groups.iter().all(|g| g.end_ms - g.start_ms <= MAX_GROUP_MS));
        let total: usize = groups.iter().map(|g| g.words.len()).sum();
        assert_eq!(total, words.len());
    }

    #[test]
    fn blank_words_are_skipped() {
        let turns = [turn(1, 0, 1_000)];
        let words = [word(0, 100, "  "), word(200, 400, "ok")];
        let groups = group_words_by_speaker(&words, &turns);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].text(), "ok");
    }

    #[test]
    fn merge_keeps_order_and_prefers_first_on_ties() {
        let first = vec![(0, "mic0"), (1_000, "mic1"), (2_000, "mic2")];
        let second = vec![(0, "sys0"), (1_500, "sys1")];
        let merged = merge_by_start(first, second, |item| item.0);
        let labels: Vec<&str> = merged.iter().map(|item| item.1).collect();
        assert_eq!(labels, ["mic0", "sys0", "mic1", "sys1", "mic2"]);
    }
}
