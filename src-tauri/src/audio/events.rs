use std::io::Write;
use std::path::Path;
use std::time::Duration;

pub(super) struct CaptureEventLog {
    file: std::fs::File,
}

impl CaptureEventLog {
    pub(super) fn create(directory: &Path) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(directory.join("capture_events.jsonl"))?;
        Ok(Self { file })
    }

    pub(super) fn log(&mut self, time: Duration, kind: &str, source: &str, detail: &str) {
        let entry = serde_json::json!({"time_ms": time.as_millis() as u64, "type": kind, "source": source, "detail": detail});
        if let Err(error) = writeln!(self.file, "{entry}") {
            tracing::warn!(%error, "unable to write capture event");
        }
    }
}

// Rows in the shape stored in the `capture_events` table: (time_ms, type, detail).
pub(super) fn read_logged_events(directory: &Path) -> std::io::Result<Vec<(i64, String, String)>> {
    let text = std::fs::read_to_string(directory.join("capture_events.jsonl"))?;
    Ok(text.lines().filter_map(parse_line).collect())
}

fn parse_line(line: &str) -> Option<(i64, String, String)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let time_ms = i64::try_from(value.get("time_ms")?.as_u64()?).ok()?;
    let kind = value.get("type")?.as_str()?.to_owned();
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    Some((time_ms, kind, join_detail(text("source"), text("detail"))))
}

fn join_detail(source: &str, detail: &str) -> String {
    match (source.is_empty(), detail.is_empty()) {
        (true, _) => detail.to_owned(),
        (false, true) => source.to_owned(),
        (false, false) => format!("{source}: {detail}"),
    }
}

#[derive(Default)]
pub(super) struct SignalWarnings {
    system_quiet_ms: u64,
    mic_high_ms: u64,
    system_high_ms: u64,
    system_quiet_reported: bool,
    mic_high_reported: bool,
    system_high_reported: bool,
}

impl SignalWarnings {
    pub(super) fn observe(
        &mut self,
        microphone: f32,
        system: f32,
        elapsed_ms: u64,
    ) -> Vec<&'static str> {
        self.system_quiet_ms = if system < 0.0001 {
            self.system_quiet_ms.saturating_add(elapsed_ms)
        } else {
            0
        };
        self.mic_high_ms = if microphone >= 0.999 {
            self.mic_high_ms.saturating_add(elapsed_ms)
        } else {
            0
        };
        self.system_high_ms = if system >= 0.999 {
            self.system_high_ms.saturating_add(elapsed_ms)
        } else {
            0
        };
        let mut warnings = Vec::new();
        if self.system_quiet_ms >= 30_000 && !self.system_quiet_reported {
            self.system_quiet_reported = true;
            warnings.push("system_quiet");
        }
        if self.mic_high_ms >= 500 && !self.mic_high_reported {
            self.mic_high_reported = true;
            warnings.push("microphone_high");
        }
        if self.system_high_ms >= 500 && !self.system_high_reported {
            self.system_high_reported = true;
            warnings.push("system_high");
        }
        warnings
    }

    pub(super) fn pause(&mut self) {
        self.system_quiet_ms = 0;
        self.mic_high_ms = 0;
        self.system_high_ms = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{SignalWarnings, parse_line};

    #[test]
    fn parses_logged_events_for_the_capture_table() {
        assert_eq!(
            parse_line(
                r#"{"time_ms":1500,"type":"audio_gap","source":"microphone","detail":"120 ms"}"#
            ),
            Some((1500, "audio_gap".into(), "microphone: 120 ms".into()))
        );
        assert_eq!(
            parse_line(r#"{"time_ms":2000,"type":"paused","source":"","detail":""}"#),
            Some((2000, "paused".into(), String::new()))
        );
        assert_eq!(parse_line("not json"), None);
    }

    #[test]
    fn signal_warnings_require_sustained_levels_and_exclude_paused_time() {
        let mut monitor = SignalWarnings::default();
        assert!(monitor.observe(0.5, 0.0, 29_000).is_empty());
        monitor.pause();
        assert!(monitor.observe(0.5, 0.0, 29_000).is_empty());
        assert_eq!(monitor.observe(0.5, 0.0, 1_000), vec!["system_quiet"]);
        assert!(monitor.observe(1.0, 0.5, 250).is_empty());
        assert_eq!(monitor.observe(1.0, 0.5, 250), vec!["microphone_high"]);
        assert!(monitor.observe(1.0, 0.5, 500).is_empty());
    }
}
