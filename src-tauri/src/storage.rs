use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tauri::Manager;

pub(crate) const MODEL_RESOURCE: &str = "models/whisper-base.en-Q5_K_M.gguf";

pub(crate) const MIN_FREE_SPACE_BYTES: u64 = 100 * 1024 * 1024;

pub(crate) struct MeetingRecordingPaths {
    pub(crate) directory: PathBuf,
    pub(crate) microphone: PathBuf,
    pub(crate) system: PathBuf,
}

pub(crate) fn meeting_recording_paths(data_dir: &Path, meeting_id: &str) -> MeetingRecordingPaths {
    let directory = data_dir.join("recordings").join(meeting_id);
    MeetingRecordingPaths {
        microphone: directory.join(format!("microphone-{meeting_id}.wav")),
        system: directory.join(format!("system-{meeting_id}.wav")),
        directory,
    }
}

pub(crate) fn resolve_model_path(app: &tauri::AppHandle) -> Result<PathBuf> {
    let path = app
        .path()
        .resolve(MODEL_RESOURCE, tauri::path::BaseDirectory::Resource)
        .context("failed to resolve Whisper model resource")?;
    validate_model_path(&path)?;
    Ok(path)
}

pub(crate) fn validate_model_path(path: &Path) -> Result<()> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| anyhow::anyhow!("model file unavailable: {error}"))?;
    if !metadata.is_file() || metadata.len() == 0 {
        anyhow::bail!("model file is empty or not a regular file");
    }
    Ok(())
}

pub(crate) fn has_sufficient_space(available_bytes: u64) -> bool {
    available_bytes >= MIN_FREE_SPACE_BYTES
}

#[cfg(windows)]
pub(crate) fn available_space(path: &Path) -> std::io::Result<u64> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(available)
    }
}

#[cfg(not(windows))]
pub(crate) fn available_space(_path: &Path) -> std::io::Result<u64> {
    Ok(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{MIN_FREE_SPACE_BYTES, has_sufficient_space, meeting_recording_paths};
    use std::path::Path;

    #[test]
    fn meeting_paths_are_scoped_and_meeting_specific() {
        let paths = meeting_recording_paths(Path::new("C:\\data"), "meeting-123");
        assert_eq!(
            paths.directory,
            Path::new("C:\\data\\recordings\\meeting-123")
        );
        assert_eq!(
            paths.microphone,
            paths.directory.join("microphone-meeting-123.wav")
        );
        assert_eq!(paths.system, paths.directory.join("system-meeting-123.wav"));
    }

    #[test]
    fn free_space_check_requires_recording_reserve() {
        assert!(has_sufficient_space(MIN_FREE_SPACE_BYTES));
        assert!(!has_sufficient_space(MIN_FREE_SPACE_BYTES - 1));
    }
}
