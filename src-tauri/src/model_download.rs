use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Manager};

const CATALOG: &[Artifact] = &[
    Artifact {
        id: "whisper-base-en-q5",
        name: "Whisper Base English",
        role: "asr",
        license: "Apache-2.0",
        size: 63_709_472,
        sha256: "549e6e991588cd748dc6bf53b8fe47629dc08ed9038b8955270ee98fbc5e4c54",
        url: "https://huggingface.co/handy-computer/whisper-base.en-gguf/resolve/0dd374130837de419035c77d76440aad61ca135c/whisper-base.en-Q5_K_M.gguf",
        file_name: "whisper-base.en-Q5_K_M-549e6e99.gguf",
    },
    Artifact {
        id: "silero-vad-v6.2",
        name: "Silero VAD 6.2",
        role: "vad",
        license: "MIT",
        size: 1_241_056,
        sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
        url: "https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/resolve/a9b2d61c20ae4ddf3644edb34969e8185a485448/silero-vad-v6.2-F32.gguf",
        file_name: "silero-vad-v6.2-F32-0d871a80.gguf",
    },
];

pub(crate) fn check_managed_digest(path: &Path, digest: &str) -> Result<()> {
    if let Some(artifact) = CATALOG.iter().find(|artifact| {
        path.file_name()
            .is_some_and(|name| name == artifact.file_name)
    }) {
        anyhow::ensure!(
            digest == artifact.sha256,
            "Managed model '{}' failed verification. Move the damaged file out of the models folder and download it again.",
            artifact.name
        );
    }
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Artifact {
    id: &'static str,
    name: &'static str,
    role: &'static str,
    license: &'static str,
    size: u64,
    sha256: &'static str,
    url: &'static str,
    file_name: &'static str,
}

#[derive(Clone, Serialize)]
struct Progress<'a> {
    id: &'a str,
    downloaded: u64,
}

#[derive(Default, Clone)]
pub(crate) struct Downloads(Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>);

struct ActiveDownload {
    manager: Downloads,
    id: String,
    paused: Arc<AtomicBool>,
}

impl Drop for ActiveDownload {
    fn drop(&mut self) {
        if let Ok(mut jobs) = self.manager.0.lock() {
            jobs.remove(&self.id);
        }
    }
}

impl Downloads {
    fn start(&self, id: String) -> Result<ActiveDownload> {
        let mut jobs = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("download state unavailable"))?;
        anyhow::ensure!(!jobs.contains_key(&id), "this model is already downloading");
        let paused = Arc::new(AtomicBool::new(false));
        jobs.insert(id.clone(), paused.clone());
        Ok(ActiveDownload {
            manager: self.clone(),
            id,
            paused,
        })
    }
}

#[tauri::command]
pub(crate) fn downloadable_models() -> &'static [Artifact] {
    CATALOG
}

#[tauri::command]
pub(crate) fn pause_model_download(downloads: tauri::State<'_, Downloads>, id: String) -> bool {
    if let Ok(jobs) = downloads.0.lock()
        && let Some(paused) = jobs.get(&id)
    {
        paused.store(true, Ordering::Release);
        return true;
    }
    false
}

#[tauri::command]
pub(crate) async fn download_model(
    app: tauri::AppHandle,
    downloads: tauri::State<'_, Downloads>,
    id: String,
) -> Result<bool, String> {
    let artifact = CATALOG
        .iter()
        .find(|artifact| artifact.id == id)
        .ok_or("unknown catalog model")?;
    let active = downloads.start(id).map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || -> Result<bool> {
        let storage = app.state::<crate::storage_settings::StorageManager>();
        let _lease = storage.begin_recording()?;
        let models = storage.paths()?.models;
        fs::create_dir_all(&models)?;
        install(artifact, &models, &active.paused, |downloaded| {
            let _ = app.emit(
                "model-download-progress",
                Progress {
                    id: artifact.id,
                    downloaded,
                },
            );
        })
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| format!("{error:#}"))
}

fn checked_size(path: &Path) -> Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            anyhow::ensure!(info.is_file(), "model download path must be a regular file");
            Ok(Some(info.len()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn verify(path: &Path, artifact: &Artifact) -> Result<()> {
    anyhow::ensure!(
        checked_size(path)? == Some(artifact.size)
            && crate::audio::codec::sha256_file(path)? == artifact.sha256,
        "downloaded model size or SHA-256 did not match the catalog"
    );
    Ok(())
}

fn system_curl() -> Result<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 1024];
    // Windows writes at most the supplied number of UTF-16 code units.
    let size = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    anyhow::ensure!(
        size > 0 && size < buffer.len(),
        "Windows system folder unavailable"
    );
    let exe = PathBuf::from(String::from_utf16(&buffer[..size])?).join("curl.exe");
    anyhow::ensure!(
        exe.is_file(),
        "Windows curl.exe is unavailable. Import a local GGUF model from Installed Models."
    );
    Ok(exe)
}

fn install(
    artifact: &Artifact,
    root: &Path,
    paused: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<bool> {
    use fs2::FileExt;
    let destination = root.join(artifact.file_name);
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(root.join(format!(".{}.download.lock", artifact.id)))?;
    lock.try_lock_exclusive()
        .context("this model is downloading in another Orca window")?;
    if checked_size(&destination)?.is_some() {
        verify(&destination, artifact)?;
        return Ok(true);
    }
    if paused.load(Ordering::Acquire) {
        return Ok(false);
    }

    let partial = root.join(format!(".{}.partial", artifact.file_name));
    let mut offset = checked_size(&partial)?.unwrap_or(0);
    if offset > artifact.size {
        fs::remove_file(&partial)?;
        offset = 0;
    }
    if offset < artifact.size {
        let remaining = artifact.size - offset;
        let free = crate::storage::available_space(root)?;
        anyhow::ensure!(
            free >= remaining + crate::storage::MIN_FREE_SPACE_BYTES,
            "not enough space for the model in the configured models folder"
        );
        progress(offset);
        let mut command = Command::new(system_curl()?);
        command.args([
            "--disable",
            "--no-progress-meter",
            "--fail",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1024",
            "--speed-time",
            "45",
            "--max-filesize",
        ]);
        command.arg(remaining.to_string());
        if offset > 0 {
            command.args(["--continue-at", "-"]);
        }
        let mut child = command
            .arg("--output")
            .arg(&partial)
            .arg(artifact.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .context("starting Windows model downloader")?;
        let _job = match crate::transcription::attach_job(&child) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.context("isolating the model downloader"));
            }
        };
        let status = loop {
            if paused.load(Ordering::Acquire) {
                let _ = child.kill();
                child.wait()?;
                return Ok(false);
            }
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let downloaded = fs::metadata(&partial)
                .map(|info| info.len())
                .unwrap_or(offset);
            if downloaded > artifact.size {
                let _ = child.kill();
                child.wait()?;
                fs::remove_file(&partial)?;
                anyhow::bail!("server sent more bytes than the catalog allows");
            }
            progress(downloaded);
            std::thread::sleep(Duration::from_millis(250));
        };
        if !status.success() {
            if offset > 0 && matches!(status.code(), Some(33 | 63)) {
                fs::remove_file(&partial)?;
                anyhow::bail!(
                    "the server declined the saved range. Retry to start a fresh download"
                );
            }
            anyhow::bail!("download interrupted (curl status {status}). Retry to resume");
        }
    }
    if let Err(error) = verify(&partial, artifact) {
        fs::remove_file(&partial)?;
        return Err(error);
    }
    File::options().write(true).open(&partial)?.sync_all()?;
    crate::storage_settings::atomic_install_new(&partial, &destination)
        .context("publishing verified model without replacing existing files")?;
    progress(artifact.size);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_to_publish_a_complete_partial_with_wrong_hash() -> Result<()> {
        let model = &CATALOG[1];
        let folder =
            std::env::temp_dir().join(format!("orca-wrong-model-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&folder)?;
        let partial = folder.join(format!(".{}.partial", model.file_name));
        File::create(&partial)?.set_len(model.size)?;
        let error = install(model, &folder, &AtomicBool::new(false), |_| {})
            .expect_err("the transfer must validate the pinned digest");
        assert!(error.to_string().contains("SHA-256"));
        assert!(!folder.join(model.file_name).exists());
        assert!(!partial.exists());
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    #[ignore = "downloads the pinned Silero model from Hugging Face"]
    fn downloads_and_resumes_pinned_silero() -> Result<()> {
        let model = &CATALOG[1];
        let folder = std::env::temp_dir().join(format!("orca-silero-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&folder)?;
        let paused = AtomicBool::new(true);
        assert!(!install(model, &folder, &paused, |_| {})?);
        paused.store(false, Ordering::Release);
        assert!(install(model, &folder, &paused, |_| {})?);
        let installed = folder.join(model.file_name);
        let complete = fs::read(&installed)?;
        let partial = folder.join(format!(".{}.partial", model.file_name));
        let first_half = &complete[..complete.len() / 2];
        fs::write(&partial, first_half)?;
        fs::remove_file(&installed)?;
        let first_offset = std::cell::Cell::new(None);
        assert!(install(model, &folder, &paused, |offset| {
            if first_offset.get().is_none() {
                first_offset.set(Some(offset));
            }
        })?);
        assert_eq!(first_offset.get(), Some(first_half.len() as u64));
        assert_eq!(fs::read(&installed)?, complete);
        let inference = transcribe_cpp::Model::load(&installed)?;
        assert!(inference.roles().contains(transcribe_cpp::Role::Vad));
        let silence = vec![0.0; 16_000];
        let result = inference
            .vad_session()?
            .run(&silence, &Default::default())?;
        assert!(result.segments.is_empty());
        drop(inference);
        fs::remove_dir_all(folder)?;
        Ok(())
    }
}
