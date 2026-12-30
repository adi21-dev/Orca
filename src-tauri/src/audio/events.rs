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
    use super::SignalWarnings;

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
