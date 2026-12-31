//! Local log file with a size cap, so support diagnostics survive restarts.
//!
//! Only tracing events are written here. Callers must not log transcript text,
//! audio content, or secrets.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

pub(crate) const LOG_FILE_NAME: &str = "orca.log";
const ROTATED_FILE_NAME: &str = "orca.log.1";
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

struct RotatingFile {
    dir: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
}

impl RotatingFile {
    fn open(dir: &Path, max_bytes: u64) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = open_append(&dir.join(LOG_FILE_NAME))?;
        let written = file.metadata()?.len();
        Ok(Self {
            dir: dir.to_path_buf(),
            file,
            written,
            max_bytes,
        })
    }

    /// Keeps one previous file as `orca.log.1`, so the log stays under about twice the cap.
    fn rotate_if_needed(&mut self, incoming: usize) -> io::Result<()> {
        let incoming = incoming as u64;
        if self.written == 0 || self.written.saturating_add(incoming) <= self.max_bytes {
            return Ok(());
        }
        let current = self.dir.join(LOG_FILE_NAME);
        let rotated = self.dir.join(ROTATED_FILE_NAME);
        self.file.flush()?;
        let _ = fs::remove_file(&rotated);
        fs::rename(&current, &rotated)?;
        self.file = open_append(&current)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.rotate_if_needed(buf.len())?;
        let written = self.file.write(buf)?;
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn open_append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

#[derive(Clone)]
pub(crate) struct LogFileWriter(Arc<Mutex<RotatingFile>>);

pub(crate) struct LogFileGuard<'a>(MutexGuard<'a, RotatingFile>);

impl Write for LogFileGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl<'a> MakeWriter<'a> for LogFileWriter {
    type Writer = LogFileGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        // A panic while logging must not silence the rest of the log.
        LogFileGuard(
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

/// Logs to stderr and, when the log folder is available, to a size-capped file.
/// Falls back to stderr only if the file cannot be opened.
pub(crate) fn init(log_dir: Option<&Path>) {
    let file_layer = log_dir
        .and_then(|dir| RotatingFile::open(dir, MAX_LOG_BYTES).ok())
        .map(|file| {
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(LogFileWriter(Arc::new(Mutex::new(file))))
        });
    let _ = tracing_subscriber::registry()
        .with(LevelFilter::INFO)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .with(file_layer)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> PathBuf {
        std::env::temp_dir().join(format!("orca-log-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn rotates_once_the_cap_is_reached() {
        let dir = test_dir();
        let mut log = RotatingFile::open(&dir, 16).expect("open log");
        log.write_all(b"0123456789").expect("first write");
        log.write_all(b"abcdefghij").expect("second write rotates");

        assert_eq!(
            fs::read(dir.join(ROTATED_FILE_NAME)).expect("rotated"),
            b"0123456789"
        );
        assert_eq!(
            fs::read(dir.join(LOG_FILE_NAME)).expect("current"),
            b"abcdefghij"
        );
        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn reopening_counts_existing_bytes_towards_the_cap() {
        let dir = test_dir();
        {
            let mut log = RotatingFile::open(&dir, 16).expect("open log");
            log.write_all(b"0123456789").expect("write");
        }
        let mut reopened = RotatingFile::open(&dir, 16).expect("reopen log");
        reopened
            .write_all(b"abcdefghij")
            .expect("write after reopen");

        assert!(dir.join(ROTATED_FILE_NAME).is_file());
        fs::remove_dir_all(dir).expect("cleanup");
    }
}
