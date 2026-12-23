use crate::models::ModelInfoDto;
use crate::storage::{MODEL_RESOURCE, validate_model_path};
use crate::storage_settings::StorageManager;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::Manager;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct ResolvedModel {
    pub(crate) info: ModelInfoDto,
    pub(crate) path: PathBuf,
}

fn infer_roles_and_limit(file_name: &str) -> (Vec<String>, Option<u32>) {
    let lower = file_name.to_ascii_lowercase();
    if lower.contains("sortformer") {
        (vec!["diarize".to_string()], Some(4))
    } else if lower.contains("diariz") || lower.contains("pyannote") {
        (vec!["diarize".to_string()], None)
    } else if lower.contains("silero") || lower.contains("vad") {
        (vec!["vad".to_string()], None)
    } else if lower.contains("lang-id") || lower.contains("voxlingua") {
        (vec!["langid".to_string()], None)
    } else {
        (vec!["asr".to_string()], None)
    }
}

fn friendly_model_name(file_name: &str) -> String {
    file_name
        .strip_suffix(".gguf")
        .unwrap_or(file_name)
        .replace('_', " ")
}

fn scan_models_internal(app: &tauri::AppHandle) -> Result<BTreeMap<String, ResolvedModel>> {
    let mut catalog = BTreeMap::new();
    let paths = app.state::<StorageManager>().paths()?;

    // 1. Discover bundled default model if present.
    if let Ok(bundled_path) = app
        .path()
        .resolve(MODEL_RESOURCE, tauri::path::BaseDirectory::Resource)
        && validate_model_path(&bundled_path).is_ok()
    {
        let file_name = bundled_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "whisper-base.en-Q5_K_M.gguf".to_string());
        let size_bytes = fs::metadata(&bundled_path).map(|m| m.len()).unwrap_or(0);
        let id = format!("bundled:{file_name}");
        let (roles, max_speakers) = infer_roles_and_limit(&file_name);
        catalog.insert(
            id.clone(),
            ResolvedModel {
                info: ModelInfoDto {
                    id,
                    name: friendly_model_name(&file_name),
                    file_name,
                    size_bytes,
                    is_bundled: true,
                    roles,
                    max_speakers,
                },
                path: bundled_path,
            },
        );
    }

    // 2. Discover local user-supplied GGUF models in <models_root>.
    if paths.models.is_dir() {
        for entry in fs::read_dir(&paths.models).with_context(|| {
            format!("failed to read models directory {}", paths.models.display())
        })? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_gguf = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"));
            if !is_gguf || validate_model_path(&path).is_err() {
                continue;
            }
            let file_name = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => continue,
            };
            let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let id = format!("local:{file_name}");
            let (roles, max_speakers) = infer_roles_and_limit(&file_name);
            catalog.insert(
                id.clone(),
                ResolvedModel {
                    info: ModelInfoDto {
                        id,
                        name: friendly_model_name(&file_name),
                        file_name,
                        size_bytes,
                        is_bundled: false,
                        roles,
                        max_speakers,
                    },
                    path,
                },
            );
        }
    }

    Ok(catalog)
}

pub(crate) fn list_models(app: &tauri::AppHandle) -> Result<Vec<ModelInfoDto>> {
    let catalog = scan_models_internal(app)?;
    let mut models: Vec<ModelInfoDto> = catalog.into_values().map(|m| m.info).collect();
    models.sort_by(|a, b| {
        a.is_bundled
            .cmp(&b.is_bundled)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(models)
}

pub(crate) fn resolve_model_by_id(app: &tauri::AppHandle, model_id: &str) -> Result<ResolvedModel> {
    if model_id.is_empty()
        || model_id.contains(['/', '\\'])
        || model_id.contains("..")
        || model_id.chars().any(char::is_control)
    {
        anyhow::bail!("invalid model identifier");
    }

    let mut catalog = scan_models_internal(app)?;
    let resolved = catalog
        .remove(model_id)
        .with_context(|| format!("model '{model_id}' not found in catalog"))?;

    validate_model_path(&resolved.path)?;
    Ok(resolved)
}

pub(crate) fn import_model(app: &tauri::AppHandle, source: &Path) -> Result<()> {
    anyhow::ensure!(
        is_model_file_name(source),
        "model must have a .gguf extension"
    );
    validate_model_path(source)?;
    let name = source.file_name().context("model filename missing")?;
    let storage = app.state::<StorageManager>();
    let _lease = storage.begin_recording()?;
    let paths = storage.paths()?;
    fs::create_dir_all(&paths.models)?;
    let destination = paths.models.join(name);
    anyhow::ensure!(!destination.exists(), "model already exists");
    let temporary = paths
        .models
        .join(format!(".import-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut input = fs::File::open(source)?;
        let mut magic = [0u8; 4];
        std::io::Read::read_exact(&mut input, &mut magic)?;
        anyhow::ensure!(&magic == b"GGUF", "file is not a GGUF model");
        std::io::Seek::rewind(&mut input)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        std::io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        drop(output);
        validate_model_path(&temporary)?;
        // Hard linking publishes only if the destination does not already exist.
        fs::hard_link(&temporary, &destination)?;
        Ok(())
    })();
    if let Err(error) = fs::remove_file(&temporary) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error, "unable to remove temporary model file");
        }
    }
    result
}

pub(crate) fn is_model_file_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
}

#[cfg(test)]
mod tests {
    use super::{friendly_model_name, infer_roles_and_limit};

    #[test]
    fn infers_asr_and_diarization_roles_from_filenames() {
        assert_eq!(
            infer_roles_and_limit("whisper-base.en-Q5_K_M.gguf"),
            (vec!["asr".to_string()], None)
        );
        assert_eq!(
            infer_roles_and_limit("sortformer-v2-Q8_0.gguf"),
            (vec!["diarize".to_string()], Some(4))
        );
        assert_eq!(
            friendly_model_name("whisper-large-v3_turbo.gguf"),
            "whisper-large-v3 turbo"
        );
    }
}
