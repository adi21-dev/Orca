//! Support diagnostics for the Settings screen.
//!
//! Paths under the Windows user profile are shown as `~` so copied diagnostics
//! do not expose the account name. Folder opening only accepts fixed names,
//! so the frontend never supplies a path.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use ts_rs::TS;

use crate::errors::{CommandError, ErrorCode};
use crate::logging::LOG_FILE_NAME;
use crate::storage_settings::StorageManager;

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/api/bindings/AppDiagnosticsDto.ts")]
pub(crate) struct AppDiagnosticsDto {
    pub(crate) app_version: String,
    pub(crate) os: String,
    pub(crate) arch: String,
    pub(crate) data_folder: String,
    pub(crate) log_folder: String,
    pub(crate) log_file_bytes: u32,
}

pub(crate) fn redact_user_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        return Path::new("~").join(rest).display().to_string();
    }
    path.display().to_string()
}

fn home_dir() -> Option<PathBuf> {
    directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

fn log_folder(app: &AppHandle) -> Result<PathBuf, CommandError> {
    app.path()
        .app_log_dir()
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "app_log_dir", error))
}

#[tauri::command]
pub(crate) fn get_app_diagnostics(
    app: AppHandle,
    storage: tauri::State<'_, StorageManager>,
) -> Result<AppDiagnosticsDto, CommandError> {
    let paths = storage.paths().map_err(|error| {
        CommandError::from_error(ErrorCode::Storage, "get_app_diagnostics", error)
    })?;
    let log_dir = log_folder(&app)?;
    let home = home_dir();
    let log_file_bytes = fs::metadata(log_dir.join(LOG_FILE_NAME))
        .map(|meta| u32::try_from(meta.len()).unwrap_or(u32::MAX))
        .unwrap_or(0);
    Ok(AppDiagnosticsDto {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        data_folder: redact_user_path(&paths.data_root, home.as_deref()),
        log_folder: redact_user_path(&log_dir, home.as_deref()),
        log_file_bytes,
    })
}

#[tauri::command]
pub(crate) fn open_app_folder(
    app: AppHandle,
    storage: tauri::State<'_, StorageManager>,
    folder: String,
) -> Result<(), CommandError> {
    let path = match folder.as_str() {
        "logs" => log_folder(&app)?,
        "data" => {
            storage
                .paths()
                .map_err(|error| {
                    CommandError::from_error(ErrorCode::Storage, "open_app_folder", error)
                })?
                .data_root
        }
        _ => {
            return Err(CommandError::from_error(
                ErrorCode::Storage,
                "open_app_folder",
                format!("unknown folder: {folder}"),
            ));
        }
    };
    fs::create_dir_all(&path)
        .and_then(|()| open_in_file_manager(&path))
        .map_err(|error| CommandError::from_error(ErrorCode::Storage, "open_app_folder", error))
}

fn open_in_file_manager(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::redact_user_path;
    use std::path::Path;

    #[test]
    fn replaces_the_home_prefix_only() {
        let home = Path::new(r"C:\Users\Alice");
        assert_eq!(
            redact_user_path(Path::new(r"C:\Users\Alice\AppData\Orca\logs"), Some(home)),
            r"~\AppData\Orca\logs"
        );
        assert_eq!(
            redact_user_path(Path::new(r"D:\Orca\data"), Some(home)),
            r"D:\Orca\data"
        );
        assert_eq!(
            redact_user_path(Path::new(r"C:\Users\Alice2\x"), None),
            r"C:\Users\Alice2\x"
        );
    }
}
