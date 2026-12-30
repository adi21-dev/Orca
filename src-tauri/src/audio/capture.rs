use super::events::{CaptureEventLog, SignalWarnings};
use super::source::{CaptureSource, Clock, performance_time};
use super::{TARGET_SAMPLE_RATE, duration_ms_for_samples, sleep_gap_detected};
use crate::models::AudioMessage;
use crate::storage::available_space;
use anyhow::Result;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

#[derive(Debug, PartialEq)]
enum DiskAction {
    Continue,
    Warn,
    Stop,
}

#[derive(Default)]
struct DiskGuard {
    warned: bool,
}

impl DiskGuard {
    fn check(&mut self, available: u64, warning: u64, stop: u64) -> DiskAction {
        if available < stop {
            return DiskAction::Stop;
        }
        let low = available < warning;
        let warn = low && !self.warned;
        self.warned = low;
        if warn {
            DiskAction::Warn
        } else {
            DiskAction::Continue
        }
    }
}

/// Shared handles and limits for the capture loop.
pub(super) struct CaptureContext<'a> {
    pub(super) app: &'a AppHandle,
    pub(super) enumerator: &'a wasapi::DeviceEnumerator,
    pub(super) running: &'a AtomicBool,
    pub(super) paused: &'a AtomicBool,
    pub(super) recording_dir: &'a Path,
    pub(super) warning_bytes: u64,
    pub(super) stop_bytes: u64,
    pub(super) tx: &'a mpsc::SyncSender<AudioMessage>,
    pub(super) transcription_failed: &'a AtomicBool,
    pub(super) heartbeat_tx: &'a mpsc::SyncSender<()>,
    pub(super) captured_ms: &'a AtomicU64,
}

/// Loop outcome kept outside the loop so cleanup can still run after an error.
pub(super) struct CaptureProgress {
    pub(super) started: Instant,
    pub(super) active_elapsed: Duration,
    pub(super) low_disk: bool,
    pub(super) preview_warning_sent: bool,
}

/// Polls both sources until stopped, handling pauses, sleep gaps, disk limits, and levels.
pub(super) fn run_capture(
    ctx: &CaptureContext<'_>,
    events: &mut CaptureEventLog,
    mic: &mut CaptureSource,
    sys: &mut CaptureSource,
    progress: &mut CaptureProgress,
) -> Result<()> {
    let started = progress.started;
    let mut excluded = Duration::ZERO;
    let mut pause_started: Option<Instant> = None;
    let mut disk = DiskGuard::default();
    let mut last_tick = Instant::now();
    let mut last_heartbeat = Instant::now();
    let mut last_level_update = Instant::now();
    let mut last_position = Instant::now();
    let mut signal_warnings = SignalWarnings::default();
    let mut streams_paused = false;

    while ctx.running.load(Ordering::SeqCst) {
        if ctx.transcription_failed.load(Ordering::SeqCst) && !progress.preview_warning_sent {
            let _ = ctx.app.emit("live-transcription-incomplete", ());
            progress.preview_warning_sent = true;
        }
        let now = Instant::now();
        if now.duration_since(last_heartbeat) >= Duration::from_secs(5) {
            match available_space(ctx.recording_dir) {
                Ok(bytes) => match disk.check(bytes, ctx.warning_bytes, ctx.stop_bytes) {
                    DiskAction::Stop => {
                        progress.low_disk = true;
                        events.log(
                            progress.active_elapsed,
                            "low_disk_stop",
                            "",
                            &bytes.to_string(),
                        );
                        break;
                    }
                    DiskAction::Warn => {
                        events.log(
                            progress.active_elapsed,
                            "low_disk_warning",
                            "",
                            &bytes.to_string(),
                        );
                        let _ = ctx.app.emit("recording-disk-warning", ());
                    }
                    DiskAction::Continue => {}
                },
                Err(error) => tracing::warn!(%error, "unable to check recording disk space"),
            }
            // Checkpoint headers and buffered audio before advertising the heartbeat.
            mic.checkpoint_wav()?;
            sys.checkpoint_wav()?;
            mic.checkpoint_native()?;
            sys.checkpoint_native()?;
            let _ = ctx.heartbeat_tx.try_send(());
            last_heartbeat = now;
        }

        if sleep_gap_detected(last_tick, now) {
            if pause_started.is_none() {
                excluded += now.duration_since(last_tick);
            }
            events.log(
                progress.active_elapsed,
                "sleep_or_stall",
                "",
                "Reopening audio devices",
            );
            let _ = ctx.app.emit(
                "recording-device-notice",
                "Orca is reconnecting audio devices after an interruption.",
            );
            mic.stop_device();
            sys.stop_device();
        }
        last_tick = now;

        if now.duration_since(last_position) >= Duration::from_millis(250) {
            last_position = now;
            let _ = ctx.app.emit(
                "recording-position",
                ctx.captured_ms.load(Ordering::Relaxed),
            );
        }
        if ctx.paused.load(Ordering::SeqCst) {
            if !streams_paused {
                mic.stop_device();
                sys.stop_device();
                pause_started = Some(now);
                events.log(progress.active_elapsed, "paused", "", "");
                mic.reset_level();
                sys.reset_level();
                signal_warnings.pause();
                let _ = ctx.app.emit("recording-levels", (0.0_f32, 0.0_f32));
                streams_paused = true;
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }

        if streams_paused {
            if let Some(pause_start) = pause_started.take() {
                excluded += now.duration_since(pause_start);
            }
            mic.reset_probe();
            sys.reset_probe();
            events.log(progress.active_elapsed, "resumed", "", "");
            streams_paused = false;
            last_level_update = now;
        }
        progress.active_elapsed = now.duration_since(started).saturating_sub(excluded);
        let clock = Clock {
            now,
            active_elapsed: progress.active_elapsed,
            counter: performance_time(),
        };

        for source in [&mut *mic, &mut *sys] {
            source.reconnect(
                ctx.enumerator,
                ctx.app,
                events,
                clock,
                ctx.tx,
                ctx.transcription_failed,
            )?;
            source.drain(clock, ctx.app, events, ctx.tx, ctx.transcription_failed)?;
        }

        ctx.captured_ms.store(
            duration_ms_for_samples(
                mic.written_frames().max(sys.written_frames()) as usize,
                TARGET_SAMPLE_RATE as u32,
            ),
            Ordering::Relaxed,
        );

        if now.duration_since(last_level_update) >= Duration::from_millis(250) {
            let elapsed_ms = now
                .duration_since(last_level_update)
                .as_millis()
                .min(u64::MAX as u128) as u64;
            for warning in signal_warnings.observe(mic.level_peak(), sys.level_peak(), elapsed_ms) {
                let _ = ctx.app.emit("recording-signal-warning", warning);
            }
            let _ = ctx
                .app
                .emit("recording-levels", (mic.level_peak(), sys.level_peak()));
            mic.reset_level();
            sys.reset_level();
            last_level_update = now;
        }

        thread::sleep(Duration::from_millis(5));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DiskAction::*, DiskGuard};

    #[test]
    fn warns_once_per_low_space_episode_and_stops_even_without_warning() {
        let mut disk = DiskGuard::default();
        for (bytes, expected) in [
            (500, Continue),
            (499, Warn),
            (100, Continue),
            (500, Continue),
            (200, Warn),
            (99, Stop),
            (0, Stop),
        ] {
            assert_eq!(disk.check(bytes, 500, 100), expected);
        }
        assert_eq!(DiskGuard::default().check(0, 500, 100), Stop);
    }
}
