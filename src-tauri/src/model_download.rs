use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};
use tauri::{Emitter, Manager};

const CATALOG_JSON: &str = include_str!("../model-catalog.json");
const HTTP_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_STEP_BYTES: u64 = 1024 * 1024;

static CATALOG: OnceLock<Result<Vec<Artifact>, String>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ModelRole {
    Asr,
    Live,
    Vad,
    Diarization,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Artifact {
    id: String,
    name: String,
    role: ModelRole,
    family: String,
    languages: Vec<String>,
    streaming: bool,
    max_speakers: Option<u32>,
    license: String,
    license_url: String,
    size: u64,
    sha256: String,
    url: String,
    file_name: String,
    description: String,
}

pub(crate) fn catalog() -> Result<&'static [Artifact]> {
    CATALOG
        .get_or_init(|| parse_catalog(CATALOG_JSON).map_err(|error| format!("{error:#}")))
        .as_ref()
        .map(Vec::as_slice)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

pub(crate) const MAX_MODEL_ID_LEN: usize = 64;

/// Rejects ids that could not be catalog entries before they reach the catalog lookup.
pub(crate) fn validate_model_id(id: &str) -> Result<()> {
    anyhow::ensure!(
        !id.is_empty()
            && id.len() <= MAX_MODEL_ID_LEN
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "invalid model identifier"
    );
    Ok(())
}

fn find_artifact<'a>(artifacts: &'a [Artifact], id: &str) -> Result<&'a Artifact> {
    validate_model_id(id)?;
    artifacts
        .iter()
        .find(|artifact| artifact.id == id)
        .context("unknown catalog model")
}

/// The only way a download request may name a model: ids must be catalog entries.
pub(crate) fn download_artifact(id: &str) -> Result<&'static Artifact> {
    find_artifact(catalog()?, id)
}

fn parse_catalog(json: &str) -> Result<Vec<Artifact>> {
    let artifacts: Vec<Artifact> = serde_json::from_str(json).context("parsing model catalog")?;
    let mut ids = HashSet::new();
    let mut file_names = HashSet::new();
    for artifact in &artifacts {
        anyhow::ensure!(
            ids.insert(artifact.id.as_str()),
            "duplicate catalog id '{}'",
            artifact.id
        );
        anyhow::ensure!(
            file_names.insert(artifact.file_name.as_str()),
            "duplicate catalog file name '{}'",
            artifact.file_name
        );
        anyhow::ensure!(
            artifact.file_name.ends_with(".gguf") && !artifact.file_name.contains(['/', '\\']),
            "catalog file name '{}' must be a plain .gguf name",
            artifact.file_name
        );
        anyhow::ensure!(
            artifact.sha256.len() == 64
                && artifact
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "catalog SHA-256 for '{}' must be 64 lowercase hex characters",
            artifact.id
        );
        anyhow::ensure!(
            artifact.url.starts_with("https://"),
            "catalog URL for '{}' must use HTTPS",
            artifact.id
        );
        anyhow::ensure!(
            artifact.size > 0,
            "catalog size for '{}' must be positive",
            artifact.id
        );
    }
    Ok(artifacts)
}

pub(crate) fn check_managed_digest(path: &Path, digest: &str) -> Result<()> {
    let Some(name) = path.file_name() else {
        return Ok(());
    };
    if let Some(artifact) = catalog()?
        .iter()
        .find(|artifact| name == artifact.file_name.as_str())
    {
        anyhow::ensure!(
            digest == artifact.sha256,
            "Managed model '{}' failed verification. Move the damaged file out of the models folder and download it again.",
            artifact.name
        );
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct DigestCache {
    size: u64,
    modified_ms: u128,
    sha256: String,
}

/// Returns the SHA-256 of a model file, reusing `<model>.sha256.json` while its size and mtime are unchanged.
pub(crate) fn model_sha256(path: &Path) -> Result<String> {
    model_sha256_with(path, crate::audio::codec::sha256_file)
}

fn model_sha256_with(path: &Path, hash: impl Fn(&Path) -> Result<String>) -> Result<String> {
    let metadata = fs::metadata(path)
        .with_context(|| format!("failed to read {} metadata", path.display()))?;
    let stamp = DigestCache {
        size: metadata.len(),
        modified_ms: metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .context("model modification time is before the Unix epoch")?
            .as_millis(),
        sha256: String::new(),
    };
    let cache_path = path
        .file_name()
        .map(|name| path.with_file_name(format!("{}.sha256.json", name.to_string_lossy())));
    if let Some(cached) = cache_path.as_deref().and_then(read_digest_cache) {
        if cached.size == stamp.size && cached.modified_ms == stamp.modified_ms {
            return Ok(cached.sha256);
        }
    }
    let sha256 = hash(path)?;
    if let Some(cache_path) = cache_path {
        // A cache that cannot be written only costs a rehash next time.
        let _ = write_digest_cache(
            &cache_path,
            &DigestCache {
                sha256: sha256.clone(),
                ..stamp
            },
        );
    }
    Ok(sha256)
}

fn read_digest_cache(path: &Path) -> Option<DigestCache> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_digest_cache(path: &Path, cache: &DigestCache) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec(cache)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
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
pub(crate) fn downloadable_models() -> Result<&'static [Artifact], String> {
    catalog().map_err(|error| format!("{error:#}"))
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
    let artifact = download_artifact(&id).map_err(|error| format!("{error:#}"))?;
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
                    id: artifact.id.as_str(),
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

fn https_agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(5)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(Duration::from_secs(45)))
            .build(),
    )
}

fn install(
    artifact: &Artifact,
    root: &Path,
    paused: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<bool> {
    anyhow::ensure!(
        artifact.url.starts_with("https://"),
        "model downloads must use HTTPS"
    );
    install_with(&https_agent(), artifact, root, paused, progress)
}

fn install_with(
    agent: &ureq::Agent,
    artifact: &Artifact,
    root: &Path,
    paused: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<bool> {
    use fs2::FileExt;
    let destination = root.join(&artifact.file_name);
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
        if !transfer(agent, artifact, &partial, offset, paused, &progress)? {
            return Ok(false);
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

/// Streams the bytes after `offset` into `partial`. Returns `Ok(false)` when paused,
/// leaving the partial file in place for a later resume.
fn transfer(
    agent: &ureq::Agent,
    artifact: &Artifact,
    partial: &Path,
    offset: u64,
    paused: &AtomicBool,
    progress: &impl Fn(u64),
) -> Result<bool> {
    let mut request = agent.get(artifact.url.as_str());
    if offset > 0 {
        request = request.header("Range", format!("bytes={offset}-"));
    }
    let mut response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(416)) if offset > 0 => {
            fs::remove_file(partial)?;
            anyhow::bail!("the server declined the saved range. Retry to start a fresh download");
        }
        Err(error) => {
            return Err(anyhow::Error::from(error).context("download interrupted. Retry to resume"));
        }
    };

    // A 200 answer ignores the Range header, so the body starts at byte zero.
    let resuming = offset > 0 && response.status().as_u16() == 206;
    if resuming {
        let expected = format!("bytes {offset}-");
        let range_matches = response
            .headers()
            .get("content-range")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with(&expected));
        anyhow::ensure!(
            range_matches,
            "the server returned a different byte range than requested. Retry to start a fresh download"
        );
    }
    let mut file = if resuming {
        OpenOptions::new().append(true).open(partial)?
    } else {
        File::create(partial)?
    };
    let mut downloaded = if resuming { offset } else { 0 };
    let mut reported = downloaded;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(artifact.size.saturating_add(1))
        .reader();
    let mut buffer = vec![0u8; HTTP_CHUNK_BYTES];
    loop {
        if paused.load(Ordering::Acquire) {
            return Ok(false);
        }
        let read = reader
            .read(&mut buffer)
            .context("download interrupted. Retry to resume")?;
        if read == 0 {
            break;
        }
        downloaded += read as u64;
        if downloaded > artifact.size {
            drop(file);
            fs::remove_file(partial)?;
            anyhow::bail!("server sent more bytes than the catalog allows");
        }
        file.write_all(&buffer[..read])?;
        if downloaded - reported >= PROGRESS_STEP_BYTES {
            progress(downloaded);
            reported = downloaded;
        }
    }
    file.sync_all()?;
    anyhow::ensure!(
        downloaded == artifact.size,
        "download ended at {downloaded} of {} bytes. Retry to resume",
        artifact.size
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread::JoinHandle,
    };

    fn catalog_model(id: &str) -> Result<&'static Artifact> {
        catalog()?
            .iter()
            .find(|artifact| artifact.id == id)
            .context("catalog entry missing")
    }

    fn temp_folder(name: &str) -> Result<std::path::PathBuf> {
        let folder = std::env::temp_dir().join(format!("orca-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&folder)?;
        Ok(folder)
    }

    fn sha_of(bytes: &[u8]) -> Result<String> {
        let folder = temp_folder("sha")?;
        let path = folder.join("probe.bin");
        fs::write(&path, bytes)?;
        let digest = crate::audio::codec::sha256_file(&path)?;
        fs::remove_dir_all(folder)?;
        Ok(digest)
    }

    fn fixture_artifact(url: String, payload: &[u8], sha256: String) -> Artifact {
        Artifact {
            id: "test-model".into(),
            name: "Test model".into(),
            role: ModelRole::Asr,
            family: "test".into(),
            languages: vec!["en".into()],
            streaming: false,
            max_speakers: None,
            license: "MIT".into(),
            license_url: "https://example.com/licence".into(),
            size: payload.len() as u64,
            sha256,
            url,
            file_name: "test-model.gguf".into(),
            description: "fixture".into(),
        }
    }

    fn payload(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    /// Serves one HTTP response on localhost and returns the Range header it received.
    fn serve(body: Vec<u8>, honour_range: bool) -> Result<(String, JoinHandle<Option<String>>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/model.gguf", listener.local_addr()?);
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().ok()?;
            let mut reader = BufReader::new(stream.try_clone().ok()?);
            let mut range = None;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).ok()?;
                if line.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.trim().eq_ignore_ascii_case("range")
                {
                    range = Some(value.trim().to_string());
                }
            }
            let start = range
                .as_deref()
                .filter(|_| honour_range)
                .and_then(|value| value.strip_prefix("bytes="))
                .and_then(|value| value.strip_suffix('-'))
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            let mut head = if start > 0 {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\n",
                    body.len() - 1,
                    body.len()
                )
            } else {
                "HTTP/1.1 200 OK\r\n".to_string()
            };
            head.push_str(&format!(
                "Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len() - start
            ));
            stream.write_all(head.as_bytes()).ok()?;
            stream.write_all(&body[start..]).ok();
            range
        });
        Ok((url, handle))
    }

    #[test]
    fn download_command_rejects_unknown_model_ids() -> Result<()> {
        let unknown = download_artifact("unknown-model")
            .err()
            .context("unknown model id was accepted")?;
        assert_eq!(format!("{unknown:#}"), "unknown catalog model");
        let malformed = download_artifact("../whisper-base-en-q5")
            .err()
            .context("malformed model id was accepted")?;
        assert_eq!(format!("{malformed:#}"), "invalid model identifier");
        Ok(())
    }

    #[test]
    fn download_ids_must_be_short_plain_catalog_tokens() -> Result<()> {
        assert!(find_artifact(catalog()?, "unknown-model").is_err());
        assert!(find_artifact(catalog()?, "../whisper-base-en-q5").is_err());
        assert!(find_artifact(catalog()?, "whisper-base-en-q5\n").is_err());
        assert!(validate_model_id("").is_err());
        assert!(validate_model_id("../etc/passwd").is_err());
        assert!(validate_model_id("a\\b").is_err());
        assert!(validate_model_id(&"a".repeat(MAX_MODEL_ID_LEN + 1)).is_err());
        assert!(validate_model_id("whisper-base-en-q5").is_ok());
        Ok(())
    }

    #[test]
    fn catalog_pins_the_expected_models() -> Result<()> {
        let sortformer = catalog_model("sortformer-4spk-v2.1-q8")?;
        assert_eq!(sortformer.role, ModelRole::Diarization);
        assert_eq!(sortformer.max_speakers, Some(4));
        assert_eq!(catalog_model("silero-vad-v6.2")?.role, ModelRole::Vad);
        assert_eq!(catalog_model("whisper-base-en-q5")?.role, ModelRole::Asr);
        Ok(())
    }

    #[test]
    fn catalog_rejects_duplicate_ids_bad_digests_and_plain_http() -> Result<()> {
        let mutate = |edit: &dyn Fn(&mut Vec<serde_json::Value>)| -> Result<String> {
            let mut entries: Vec<serde_json::Value> = serde_json::from_str(CATALOG_JSON)?;
            edit(&mut entries);
            Ok(serde_json::to_string(&entries)?)
        };
        let duplicate = mutate(&|entries| {
            let id = entries[0]["id"].clone();
            entries[1]["id"] = id;
        })?;
        assert!(parse_catalog(&duplicate).is_err());
        let bad_digest = mutate(&|entries| entries[0]["sha256"] = "not-a-hash".into())?;
        assert!(parse_catalog(&bad_digest).is_err());
        let plain_http = mutate(&|entries| {
            entries[0]["url"] = "http://example.com/model.gguf".into();
        })?;
        assert!(parse_catalog(&plain_http).is_err());
        Ok(())
    }

    #[test]
    fn install_refuses_plain_http_before_any_request() -> Result<()> {
        let folder = temp_folder("http-refusal")?;
        let artifact =
            fixture_artifact("http://127.0.0.1:1/model.gguf".into(), b"x", sha_of(b"x")?);
        let error = install(&artifact, &folder, &AtomicBool::new(false), |_| {})
            .expect_err("plain HTTP must be refused");
        assert!(error.to_string().contains("HTTPS"));
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn downloads_fresh_model_and_publishes_verified_bytes() -> Result<()> {
        let body = payload(300_000);
        let (url, server) = serve(body.clone(), true)?;
        let folder = temp_folder("fresh")?;
        let artifact = fixture_artifact(url, &body, sha_of(&body)?);
        let agent = ureq::Agent::new_with_defaults();
        assert!(install_with(
            &agent,
            &artifact,
            &folder,
            &AtomicBool::new(false),
            |_| {}
        )?);
        assert_eq!(fs::read(folder.join(&artifact.file_name))?, body);
        assert!(
            !folder
                .join(format!(".{}.partial", artifact.file_name))
                .exists()
        );
        assert_eq!(server.join().ok().flatten(), None);
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn resumes_partial_download_with_range_request() -> Result<()> {
        let body = payload(300_000);
        let (url, server) = serve(body.clone(), true)?;
        let folder = temp_folder("resume")?;
        let artifact = fixture_artifact(url, &body, sha_of(&body)?);
        let half = body.len() / 2;
        fs::write(
            folder.join(format!(".{}.partial", artifact.file_name)),
            &body[..half],
        )?;
        let agent = ureq::Agent::new_with_defaults();
        assert!(install_with(
            &agent,
            &artifact,
            &folder,
            &AtomicBool::new(false),
            |_| {}
        )?);
        assert_eq!(fs::read(folder.join(&artifact.file_name))?, body);
        assert_eq!(server.join().ok().flatten(), Some(format!("bytes={half}-")));
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn restarts_from_zero_when_server_ignores_range() -> Result<()> {
        let body = payload(300_000);
        let (url, server) = serve(body.clone(), false)?;
        let folder = temp_folder("no-range")?;
        let artifact = fixture_artifact(url, &body, sha_of(&body)?);
        let half = body.len() / 2;
        fs::write(
            folder.join(format!(".{}.partial", artifact.file_name)),
            &body[..half],
        )?;
        let agent = ureq::Agent::new_with_defaults();
        assert!(install_with(
            &agent,
            &artifact,
            &folder,
            &AtomicBool::new(false),
            |_| {}
        )?);
        assert_eq!(fs::read(folder.join(&artifact.file_name))?, body);
        assert!(server.join().ok().flatten().is_some());
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn rejects_checksum_mismatch_without_publishing() -> Result<()> {
        let served = payload(100_000);
        let (url, _server) = serve(served.clone(), true)?;
        let folder = temp_folder("mismatch")?;
        let expected = payload(100_001);
        let artifact = fixture_artifact(url, &served, sha_of(&expected)?);
        let agent = ureq::Agent::new_with_defaults();
        let error = install_with(&agent, &artifact, &folder, &AtomicBool::new(false), |_| {})
            .expect_err("wrong digest must fail");
        assert!(error.to_string().contains("SHA-256"));
        assert!(!folder.join(&artifact.file_name).exists());
        assert!(
            !folder
                .join(format!(".{}.partial", artifact.file_name))
                .exists()
        );
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn pause_keeps_partial_bytes_for_resume() -> Result<()> {
        let body = payload(3 * 1024 * 1024);
        let (url, _server) = serve(body.clone(), true)?;
        let folder = temp_folder("pause")?;
        let artifact = fixture_artifact(url, &body, sha_of(&body)?);
        let paused = AtomicBool::new(false);
        let agent = ureq::Agent::new_with_defaults();
        let finished = install_with(&agent, &artifact, &folder, &paused, |downloaded| {
            if downloaded >= 1024 * 1024 {
                paused.store(true, Ordering::Release);
            }
        })?;
        assert!(!finished);
        assert!(!folder.join(&artifact.file_name).exists());
        let kept = fs::metadata(folder.join(format!(".{}.partial", artifact.file_name)))?.len();
        assert!(kept > 0 && kept < artifact.size);
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn refuses_to_publish_a_complete_partial_with_wrong_hash() -> Result<()> {
        let model = catalog_model("silero-vad-v6.2")?;
        let folder = temp_folder("wrong-model")?;
        let partial = folder.join(format!(".{}.partial", model.file_name));
        File::create(&partial)?.set_len(model.size)?;
        let error = install(model, &folder, &AtomicBool::new(false), |_| {})
            .expect_err("the transfer must validate the pinned digest");
        assert!(error.to_string().contains("SHA-256"));
        assert!(!folder.join(&model.file_name).exists());
        assert!(!partial.exists());
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    #[ignore = "downloads the pinned Silero model from Hugging Face"]
    fn downloads_and_resumes_pinned_silero() -> Result<()> {
        let model = catalog_model("silero-vad-v6.2")?;
        let folder = temp_folder("silero")?;
        let paused = AtomicBool::new(true);
        assert!(!install(model, &folder, &paused, |_| {})?);
        paused.store(false, Ordering::Release);
        assert!(install(model, &folder, &paused, |_| {})?);
        let installed = folder.join(&model.file_name);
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

    #[test]
    fn model_sha256_rehashes_only_when_size_or_mtime_changes() -> Result<()> {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("digest-cache-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&folder)?;
        let path = folder.join("model.bin");
        fs::write(&path, b"first")?;
        let calls = std::cell::Cell::new(0);
        let counting = |path: &Path| {
            calls.set(calls.get() + 1);
            crate::audio::codec::sha256_file(path)
        };

        let first = model_sha256_with(&path, counting)?;
        assert_eq!(first, sha_of(b"first")?);
        assert_eq!(model_sha256_with(&path, counting)?, first);
        assert_eq!(
            calls.get(),
            1,
            "unchanged size and mtime must reuse the cache"
        );

        let modified = fs::metadata(&path)?.modified()? + Duration::from_secs(60);
        OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_modified(modified)?;
        assert_eq!(model_sha256_with(&path, counting)?, first);
        assert_eq!(calls.get(), 2, "a changed mtime must rehash");

        fs::write(&path, b"second")?;
        assert_eq!(model_sha256_with(&path, counting)?, sha_of(b"second")?);
        assert_eq!(calls.get(), 3, "a changed size must rehash");
        fs::remove_dir_all(folder)?;
        Ok(())
    }
}
