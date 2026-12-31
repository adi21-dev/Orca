use crate::models::ModelInfoDto;
use crate::storage::{Database, validate_model_path};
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

/// What a model file can do. `verified` is true only when the file was loaded and
/// its roles and limits were read from the model itself.
#[derive(Clone, Debug, PartialEq)]
struct ModelFacts {
    roles: Vec<String>,
    max_speakers: Option<u32>,
    languages: Vec<String>,
    supports_streaming: bool,
    verified: bool,
}

/// Probe results keyed by path, reused while the file's length and mtime are unchanged.
#[derive(Clone)]
struct CachedFacts {
    stamp: (u64, Option<std::time::SystemTime>),
    facts: ModelFacts,
}

static PROBE_CACHE: std::sync::Mutex<BTreeMap<PathBuf, CachedFacts>> =
    std::sync::Mutex::new(BTreeMap::new());

fn model_facts(path: &Path, file_name: &str) -> ModelFacts {
    let stamp = fs::metadata(path)
        .ok()
        .map(|meta| (meta.len(), meta.modified().ok()));
    if let Some(stamp) = stamp
        && let Ok(cache) = PROBE_CACHE.lock()
        && let Some(cached) = cache.get(path)
        && cached.stamp == stamp
    {
        return cached.facts.clone();
    }
    match probe_model(path) {
        Ok(facts) => {
            if let Some(stamp) = stamp
                && let Ok(mut cache) = PROBE_CACHE.lock()
            {
                cache.insert(
                    path.to_path_buf(),
                    CachedFacts {
                        stamp,
                        facts: facts.clone(),
                    },
                );
            }
            facts
        }
        Err(error) => {
            tracing::warn!(%error, file = file_name, "unable to read model capabilities");
            fallback_facts(file_name)
        }
    }
}

fn probe_model(path: &Path) -> Result<ModelFacts> {
    let options = transcribe_cpp::ModelOptions {
        backend: transcribe_cpp::Backend::Cpu,
        ..transcribe_cpp::ModelOptions::default()
    };
    let model = transcribe_cpp::Model::load_with(path, &options)?;
    let served = model.roles();
    let known = [
        (transcribe_cpp::Role::Asr, "asr"),
        (transcribe_cpp::Role::Diarize, "diarize"),
        (transcribe_cpp::Role::LangId, "langid"),
        (transcribe_cpp::Role::Vad, "vad"),
        (transcribe_cpp::Role::Turn, "turn"),
    ];
    let roles: Vec<String> = known
        .iter()
        .filter(|(role, _)| served.contains(*role))
        .map(|(_, name)| (*name).to_string())
        .collect();
    anyhow::ensure!(!roles.is_empty(), "model reports no known roles");

    let max_speakers = if served.contains(transcribe_cpp::Role::Diarize) {
        model
            .diarize_info()
            .ok()
            .and_then(|info| u32::try_from(info.max_speakers).ok())
            .filter(|count| *count > 0)
    } else {
        None
    };
    let (languages, supports_streaming) = if served.contains(transcribe_cpp::Role::Asr) {
        let capabilities = model.capabilities()?;
        (capabilities.languages, capabilities.supports_streaming)
    } else {
        (Vec::new(), false)
    };
    Ok(ModelFacts {
        roles,
        max_speakers,
        languages,
        supports_streaming,
        verified: true,
    })
}

/// Filename guess used only when the file cannot be loaded. It never sets a speaker limit.
fn fallback_facts(file_name: &str) -> ModelFacts {
    let lower = file_name.to_ascii_lowercase();
    let role =
        if lower.contains("sortformer") || lower.contains("diariz") || lower.contains("pyannote") {
            "diarize"
        } else if lower.contains("silero") || lower.contains("vad") {
            "vad"
        } else if lower.contains("lang-id") || lower.contains("voxlingua") {
            "langid"
        } else {
            "asr"
        };
    ModelFacts {
        roles: vec![role.to_string()],
        max_speakers: None,
        languages: Vec::new(),
        supports_streaming: false,
        verified: false,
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

    // Discover local user-supplied GGUF models in <models_root>. Nothing is bundled.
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
            let facts = model_facts(&path, &file_name);
            catalog.insert(
                id.clone(),
                ResolvedModel {
                    info: model_info(id, file_name, size_bytes, facts),
                    path,
                },
            );
        }
    }

    Ok(catalog)
}

fn model_info(id: String, file_name: String, size_bytes: u64, facts: ModelFacts) -> ModelInfoDto {
    ModelInfoDto {
        id,
        name: friendly_model_name(&file_name),
        file_name,
        size_bytes,
        roles: facts.roles,
        max_speakers: facts.max_speakers,
        capabilities_verified: facts.verified,
        languages: facts.languages,
        supports_streaming: facts.supports_streaming,
    }
}

pub(crate) fn list_models(app: &tauri::AppHandle) -> Result<Vec<ModelInfoDto>> {
    let catalog = scan_models_internal(app)?;
    let mut models: Vec<ModelInfoDto> = catalog.into_values().map(|m| m.info).collect();
    models.sort_by_key(|model| model.name.to_lowercase());
    Ok(models)
}

const MAX_MODEL_ID_LEN: usize = 256;

pub(crate) fn resolve_model_by_id(app: &tauri::AppHandle, model_id: &str) -> Result<ResolvedModel> {
    if model_id.is_empty()
        || model_id.len() > MAX_MODEL_ID_LEN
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

/// Deletes a model file from the models folder. Refuses while a recording or a job that
/// uses the model is active, and clears default roles that point at it.
pub(crate) fn delete_model(app: &tauri::AppHandle, model_id: &str) -> Result<()> {
    let storage = app.state::<StorageManager>();
    let _lease = storage.begin_recording()?;
    let paths = storage.paths()?;
    let database = Database::open(&paths.data_root)?;
    anyhow::ensure!(
        !database.has_active_recording()?,
        "Stop the active recording before deleting a model"
    );
    let resolved = resolve_model_by_id(app, model_id)?;
    anyhow::ensure!(
        !database.model_referenced_by_active_jobs(model_id)?,
        "Model is used by a queued or running job"
    );
    let models_dir = paths
        .models
        .canonicalize()
        .context("models folder unavailable")?;
    let target = resolved.path.canonicalize()?;
    anyhow::ensure!(
        target.parent() == Some(models_dir.as_path()) && is_model_file_name(&target),
        "model is outside the models folder"
    );
    fs::remove_file(&target)?;
    database.clear_default_models_for(model_id)?;
    Ok(())
}

pub(crate) fn is_model_file_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
}

#[cfg(test)]
mod tests {
    use super::{fallback_facts, friendly_model_name, model_facts};

    #[test]
    fn filename_fallback_is_unverified_and_sets_no_speaker_limit() {
        let facts = fallback_facts("sortformer-v2-Q8_0.gguf");
        assert_eq!(facts.roles, vec!["diarize".to_string()]);
        assert_eq!(facts.max_speakers, None);
        assert!(!facts.verified);
        assert_eq!(
            fallback_facts("whisper-base.en-Q5_K_M.gguf").roles,
            vec!["asr"]
        );
        assert_eq!(
            friendly_model_name("whisper-large-v3_turbo.gguf"),
            "whisper-large-v3 turbo"
        );
    }

    #[test]
    fn unloadable_file_falls_back_to_unverified_facts() -> anyhow::Result<()> {
        let folder = std::env::temp_dir().join(format!("orca-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder)?;
        let path = folder.join("sortformer-broken.gguf");
        std::fs::write(&path, b"not a gguf model")?;
        let facts = model_facts(&path, "sortformer-broken.gguf");
        assert!(!facts.verified);
        assert_eq!(facts.max_speakers, None);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }
}
