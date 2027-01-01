use super::retranscribe::{emit_progress, run_job};
use crate::models_catalog::ResolvedModel;
use crate::state::RecorderState;
use crate::storage::Database;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::Manager;
use transcribe_cpp::CancelToken;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

const WORKER_ARGUMENT: &str = "--orca-transcription-worker";
const CANCELLATION_GRACE: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
pub(super) struct WorkerRequest {
    pub data_root: PathBuf,
    pub recordings_root: PathBuf,
    pub job_id: i64,
    pub meeting_id: String,
    pub sources: HashMap<String, PathBuf>,
    pub asr: ResolvedModel,
    pub diarizer: Option<ResolvedModel>,
    pub vad: Option<ResolvedModel>,
    pub num_speakers: Option<u32>,
    #[serde(default)]
    pub language: Option<String>,
    pub model_revision: Option<super::retranscribe::ModelRevision>,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    request: WorkerRequest,
    result_path: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Outcome {
    version_id: Option<i64>,
    warning: Option<String>,
    error: Option<String>,
}

/// Windows closes this handle if the parent dies, terminating the child before
/// another application instance can reclaim its job.
pub(crate) struct KillOnDrop(HANDLE);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // SAFETY: this object owns the non-null handle returned by CreateJobObjectW.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(crate) fn attach_job(child: &Child) -> Result<KillOnDrop> {
    // SAFETY: null attributes and name request an unnamed job with default security.
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    anyhow::ensure!(
        !handle.is_null(),
        "unable to create worker job object: {}",
        std::io::Error::last_os_error()
    );
    let job = KillOnDrop(handle);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: limits has the documented layout and remains valid for the call.
    let configured = unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        )
    };
    anyhow::ensure!(
        configured != 0,
        "unable to configure worker job object: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: Child owns a live Windows process handle and job owns a live job handle.
    let assigned = unsafe { AssignProcessToJobObject(handle, child.as_raw_handle() as HANDLE) };
    anyhow::ensure!(
        assigned != 0,
        "unable to isolate transcription worker: {}",
        std::io::Error::last_os_error()
    );
    Ok(job)
}

pub(super) fn supervise(
    child: &mut Child,
    grace: Duration,
    mut poll: impl FnMut() -> Result<(bool, bool)>,
) -> Result<std::process::ExitStatus> {
    let mut cancelled_at: Option<Instant> = None;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let (cancelled, stop_immediately) = poll()?;
        if cancelled && cancelled_at.is_none() {
            cancelled_at = Some(Instant::now());
        }
        if stop_immediately || cancelled_at.is_some_and(|at| at.elapsed() >= grace) {
            let _ = child.kill();
            return Ok(child.wait()?);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(super) fn run_worker(
    app: &tauri::AppHandle,
    db: &Database,
    request: WorkerRequest,
    token: &CancelToken,
    stopping: &AtomicBool,
) -> Result<(Option<i64>, Option<String>)> {
    let job_id = request.job_id;
    let meeting_id = request.meeting_id.clone();
    let result_path = request
        .data_root
        .join("database")
        .join(format!("worker-{}.json", uuid::Uuid::new_v4()));
    let envelope = Envelope {
        request,
        result_path: result_path.clone(),
    };
    let mut child = Command::new(std::env::current_exe()?)
        .arg(WORKER_ARGUMENT)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()
        .context("unable to start isolated transcription worker")?;
    // The worker waits for its request on stdin. Do not send it until it is
    // assigned to the kill-on-close job, avoiding an orphan on parent exit.
    let job = match attach_job(&child) {
        Ok(job) => job,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let input = serde_json::to_vec(&envelope)?;
    let mut stdin = child.stdin.take().context("worker input unavailable")?;
    stdin.write_all(&input)?;
    drop(stdin);
    let mut last_progress: Option<(String, f64)> = None;
    let status = supervise(&mut child, CANCELLATION_GRACE, || {
        let (status, phase, progress) = db.job_status_progress(job_id)?;
        if last_progress
            .as_ref()
            .is_none_or(|last| last.0 != phase || last.1 != progress)
            && status == "running"
        {
            emit_progress(
                app,
                job_id,
                &meeting_id,
                &phase,
                progress as f32,
                None,
                None,
                None,
            );
            last_progress = Some((phase, progress));
        }
        // Capture takes priority over background inference. Preserve completed
        // checkpoints and resume after recording or a low-battery condition ends.
        if status == "running"
            && (app
                .state::<RecorderState>()
                .is_running
                .load(Ordering::SeqCst)
                || db.has_active_recording()?
                || super::retranscribe::low_battery())
        {
            db.interrupt_running_job(job_id)?;
        }
        Ok((
            token.is_cancelled() || db.job_cancellation_requested(job_id)?,
            stopping.load(Ordering::SeqCst),
        ))
    })?;
    drop(job);
    let output = std::fs::read(&result_path);
    let _ = std::fs::remove_file(&result_path);
    let _ = std::fs::remove_file(result_path.with_extension("tmp"));
    if let Ok(bytes) = output {
        let result: Outcome = serde_json::from_slice(&bytes).context("invalid worker result")?;
        if let Some(error) = result.error {
            anyhow::bail!("{error}");
        }
        return Ok((result.version_id, result.warning));
    }
    // The transaction may have committed immediately before the worker died.
    if db.job_status_progress(job_id)?.0 == "completed" {
        return Ok((None, None));
    }
    if token.is_cancelled() || db.job_cancellation_requested(job_id)? {
        anyhow::bail!("transcription cancelled");
    }
    anyhow::bail!("transcription worker exited without a result ({status})")
}

pub(super) fn worker_entry_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(super::worker::LIVE_ARGUMENT))
    {
        if let Err(error) = super::worker::live_main() {
            eprintln!("live inference failed: {error:#}");
            std::process::exit(1);
        }
        return true;
    }
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(WORKER_ARGUMENT)) {
        return false;
    }
    if let Err(error) = worker_main() {
        eprintln!("transcription worker failed: {error:#}");
    }
    true
}

fn worker_main() -> Result<()> {
    let mut input = Vec::new();
    std::io::stdin().take(1024 * 1024).read_to_end(&mut input)?;
    let envelope: Envelope = serde_json::from_slice(&input)?;
    let request = envelope.request;
    let token = CancelToken::new();
    let done = Arc::new(AtomicBool::new(false));
    let watched = done.clone();
    let watched_token = token.clone();
    let root = request.data_root.clone();
    let id = request.job_id;
    let watcher = std::thread::spawn(move || {
        let mut database = None;
        while !watched.load(Ordering::SeqCst) {
            if database.is_none() {
                database = Database::open(&root).ok();
            }
            if database
                .as_ref()
                .is_some_and(|db| db.job_cancellation_requested(id).unwrap_or(false))
            {
                watched_token.cancel();
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_job(
            &request.data_root,
            &request.recordings_root,
            request.job_id,
            &request.meeting_id,
            &request.sources,
            &request.asr,
            request.diarizer.as_ref(),
            request.vad.as_ref(),
            request.num_speakers,
            request.language.clone(),
            request.model_revision.as_ref(),
            &token,
        )
    }))
    .unwrap_or_else(|_| Err(anyhow::anyhow!("transcription worker panicked")));
    done.store(true, Ordering::SeqCst);
    let _ = watcher.join();
    let outcome = match result {
        Ok((version_id, warning)) => Outcome {
            version_id: Some(version_id),
            warning,
            error: None,
        },
        Err(error) => Outcome {
            version_id: None,
            warning: None,
            error: Some(format!("{error:#}")),
        },
    };
    let bytes = serde_json::to_vec(&outcome)?;
    let temporary = envelope.result_path.with_extension("tmp");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, &envelope.result_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_terminates_unresponsive_process_after_grace() {
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .expect("spawn");
        let _job = attach_job(&child).expect("assign job");
        let start = Instant::now();
        let status = supervise(&mut child, Duration::from_millis(150), || Ok((true, false)))
            .expect("supervise");
        assert!(!status.success());
        assert!(start.elapsed() >= Duration::from_millis(150));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn closing_job_object_terminates_stuck_worker() {
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .expect("spawn");
        let job = attach_job(&child).expect("assign job");
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().expect("wait").is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "child survived job close");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
