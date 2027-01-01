use super::align::{group_words_by_speaker, merge_by_start, speaker_label};
use super::engine::{CancelToken, Recognize, RecognizedWord, SpeechModel};
use super::options::{identity_json, validate_language};
use crate::audio::codec;
use crate::models::{
    DiarizeRequestDto, NewSegment, RetranscribeRequestDto, RetranscriptionProgressDto,
};
use crate::models_catalog;
use crate::storage::{Database, JobChunkCheckpoint, VersionSegment};
use crate::storage_settings::StorageManager;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Emitter, Manager};
use transcribe_cpp::{Backend, DiarizeOptions, Model, ModelOptions, Role, SpeakerSegment};

const SAMPLE_RATE: usize = 16_000;
const SILENCE_RMS_THRESHOLD: f32 = 0.001;

fn lease_file(data_root: &std::path::Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(data_root.join("database"))?;
    Ok(std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_root.join("database").join("processing.lock"))?)
}

pub(crate) fn recover_abandoned(data_root: &std::path::Path, db: &Database) -> Result<()> {
    use fs2::FileExt;
    let file = lease_file(data_root)?;
    match file.try_lock_exclusive() {
        Ok(()) => {
            db.recover_abandoned_jobs()?;
        }
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[derive(Clone, Default)]
pub(crate) struct RetranscriptionManager {
    tokens: Arc<Mutex<HashMap<i64, CancelToken>>>,
    stopping: Arc<AtomicBool>,
}

impl RetranscriptionManager {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn register(&self, job_id: i64, token: CancelToken) -> bool {
        if let Ok(mut guard) = self.tokens.lock() {
            if self.stopping.load(Ordering::SeqCst) {
                return false;
            }
            guard.insert(job_id, token);
            true
        } else {
            false
        }
    }

    pub(crate) fn cancel(&self, job_id: i64) -> bool {
        let Ok(guard) = self.tokens.lock() else {
            return false;
        };
        if let Some(token) = guard.get(&job_id) {
            token.cancel();
            true
        } else {
            false
        }
    }

    pub(crate) fn interrupt_all(&self, db: &Database) -> Result<()> {
        self.stopping.store(true, Ordering::SeqCst);
        let guard = self
            .tokens
            .lock()
            .map_err(|_| anyhow::anyhow!("job manager unavailable"))?;
        for (job_id, token) in guard.iter() {
            token.cancel();
            db.interrupt_running_job(*job_id)?;
        }
        Ok(())
    }

    pub(crate) fn remove(&self, job_id: i64) {
        if let Ok(mut guard) = self.tokens.lock() {
            guard.remove(&job_id);
        }
    }
}

/// Missing fields denote a request queued before model revisions were pinned.
#[derive(serde::Serialize, serde::Deserialize)]
struct QueuedRequest {
    #[serde(flatten)]
    selection: RetranscribeRequestDto,
    #[serde(default)]
    model_revision: Option<ModelRevision>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct ModelRevision {
    pub(super) asr: String,
    pub(super) diarizer: Option<String>,
    #[serde(default)]
    pub(super) vad: Option<String>,
}

impl ModelRevision {
    fn read(
        asr: &models_catalog::ResolvedModel,
        diarizer: Option<&models_catalog::ResolvedModel>,
        vad: Option<&models_catalog::ResolvedModel>,
    ) -> Result<Self> {
        let digest = |model: &models_catalog::ResolvedModel| -> Result<String> {
            let hash = crate::model_download::model_sha256(&model.path)?;
            crate::model_download::check_managed_digest(&model.path, &hash)?;
            Ok(hash)
        };
        Ok(Self {
            asr: digest(asr)?,
            vad: vad.map(digest).transpose()?,
            diarizer: diarizer.map(digest).transpose()?,
        })
    }

    fn verify(
        &self,
        asr: &models_catalog::ResolvedModel,
        diarizer: Option<&models_catalog::ResolvedModel>,
        vad: Option<&models_catalog::ResolvedModel>,
    ) -> Result<()> {
        let actual = Self::read(asr, diarizer, vad)?;
        anyhow::ensure!(
            self.asr == actual.asr && self.diarizer == actual.diarizer && self.vad == actual.vad,
            "The selected model revision changed. Restore the original model or start a new transcription."
        );
        Ok(())
    }
}

fn pin_request(app: &tauri::AppHandle, selection: RetranscribeRequestDto) -> Result<String> {
    let asr = models_catalog::resolve_model_by_id(app, &selection.asr_model_id)?;
    let diarizer = selection
        .diarization_model_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .map(|id| models_catalog::resolve_model_by_id(app, id))
        .transpose()?;
    let vad = selection
        .vad_model_id
        .as_deref()
        .map(|id| models_catalog::resolve_model_by_id(app, id))
        .transpose()?;
    let model_revision = Some(ModelRevision::read(&asr, diarizer.as_ref(), vad.as_ref())?);
    Ok(serde_json::to_string(&QueuedRequest {
        selection,
        model_revision,
    })?)
}

pub(crate) fn start_library_batch(
    app: tauri::AppHandle,
    ids: Vec<String>,
    model: String,
) -> Result<(usize, usize)> {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<_> = ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect();
    anyhow::ensure!(!ids.is_empty(), "Select at least one meeting");
    let storage = app.state::<StorageManager>();
    let _guard = storage.begin_recording()?;
    let paths = storage.paths()?;
    let db = Database::open(&paths.data_root)?;
    let pinned = pin_request(
        &app,
        RetranscribeRequestDto {
            meeting_id: ids[0].clone(),
            asr_model_id: model,
            diarization_model_id: None,
            vad_model_id: db.default_vad_model()?,
            num_speakers: None,
            language: None,
        },
    )?;
    let mut request: QueuedRequest = serde_json::from_str(&pinned)?;
    let mut requests = Vec::new();
    for id in &ids {
        let sources = db.get_recording_source_paths(id)?;
        if !sources.values().any(|path| path.is_file())
            && !super::audio_inputs::inventory_exists(&paths.recordings, id).unwrap_or(false)
        {
            continue;
        }
        request.selection.meeting_id.clone_from(id);
        requests.push((id.clone(), serde_json::to_string(&request)?));
    }
    let queued = db.enqueue_library_batch(&requests)?;
    for (meeting, id) in &queued {
        emit_progress(&app, *id, meeting, "queued", 0.0, None, None, None);
    }
    Ok((queued.len(), ids.len() - queued.len()))
}

pub(crate) fn start(
    app: tauri::AppHandle,
    _manager: RetranscriptionManager,
    mut request: RetranscribeRequestDto,
) -> Result<i64> {
    let storage = app.state::<StorageManager>();
    let _guard = storage.begin_recording()?;
    let paths = storage.paths()?;
    let db = Database::open(&paths.data_root)?;
    let sources = db.get_recording_source_paths(&request.meeting_id)?;
    anyhow::ensure!(
        sources.values().any(|path| path.is_file())
            || super::audio_inputs::inventory_exists(&paths.recordings, &request.meeting_id)?,
        "no recording audio files found for this meeting"
    );
    request.language = validate_language(request.language)?;
    let meeting_id = request.meeting_id.clone();
    let job_id = db.enqueue_job(&meeting_id, &pin_request(&app, request)?)?;
    emit_progress(&app, job_id, &meeting_id, "queued", 0.0, None, None, None);
    Ok(job_id)
}

fn should_defer_for_power(ac_status: u8, battery_percent: u8) -> bool {
    ac_status == 0 && battery_percent <= 20
}

pub(super) fn low_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: status points to writable storage of the expected Windows structure.
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    ok != 0 && should_defer_for_power(status.ACLineStatus, status.BatteryLifePercent)
}

fn idle_plugged_block_reason(ac_status: u8, idle_ms: Option<u32>) -> Option<&'static str> {
    if ac_status != 1 {
        Some("waiting_for_power")
    } else if idle_ms.is_none_or(|elapsed| elapsed < 5 * 60 * 1000) {
        Some("waiting_for_idle")
    } else {
        None
    }
}

fn idle_plugged_status() -> Option<&'static str> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut power = SYSTEM_POWER_STATUS::default();
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: both Windows APIs receive initialized, correctly sized output structures.
    let (power_ok, input_ok, ticks) = unsafe {
        (
            GetSystemPowerStatus(&mut power),
            GetLastInputInfo(&mut input),
            GetTickCount64(),
        )
    };
    idle_plugged_block_reason(
        if power_ok == 0 {
            255
        } else {
            power.ACLineStatus
        },
        if input_ok == 0 {
            None
        } else {
            Some((ticks as u32).wrapping_sub(input.dwTime))
        },
    )
}

/// A single scheduler per application, with a cross-process lease per data root.
pub(crate) fn spawn_scheduler(app: tauri::AppHandle, manager: RetranscriptionManager) {
    std::thread::spawn(move || {
        while !manager.stopping.load(Ordering::SeqCst) {
            if let Err(error) = scheduler_step(&app, &manager) {
                tracing::warn!(%error, "transcription queue scheduler failed");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

fn scheduler_step(app: &tauri::AppHandle, manager: &RetranscriptionManager) -> Result<()> {
    use fs2::FileExt;
    let storage = app.state::<StorageManager>();
    // Do not add inference load while capture or its finalization is active.
    if storage.has_active_recordings() {
        return Ok(());
    }
    let _guard = storage.begin_recording()?;
    let paths = storage.paths()?;
    let lease = lease_file(&paths.data_root)?;
    match lease.try_lock_exclusive() {
        Ok(()) => {}
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    }
    let db = Database::open(&paths.data_root)?;
    if db.has_active_recording()? {
        return Ok(());
    }
    if let Some(meeting_id) = db.pending_automatic_meeting()? {
        let preferred_model = db.default_final_model()?;
        let vad = db.default_vad_model()?;
        let models = models_catalog::list_models(app)?;
        let vad_available = vad.as_ref().is_none_or(|id| {
            models
                .iter()
                .any(|model| &model.id == id && model.roles.iter().any(|role| role == "vad"))
        });
        if vad_available
            && let Some(model) = models.into_iter().find(|model| {
                model.roles.iter().any(|role| role == "asr")
                    && preferred_model.as_ref().is_none_or(|id| &model.id == id)
            })
        {
            let request = RetranscribeRequestDto {
                meeting_id: meeting_id.clone(),
                asr_model_id: model.id,
                diarization_model_id: None,
                vad_model_id: vad,
                num_speakers: None,
                language: None,
            };
            match pin_request(app, request) {
                Ok(request) => {
                    if let Some(id) = db.enqueue_automatic_job(&meeting_id, &request)? {
                        emit_progress(app, id, &meeting_id, "queued", 0.0, None, None, None);
                    }
                }
                Err(error) => tracing::warn!(%error, "automatic transcription model unavailable"),
            }
        }
    }
    if db.auto_diarize()?
        && let Some(diarizer_id) = db.default_diarization_model()?
        && let Some(meeting_id) = db.pending_automatic_diarization()?
    {
        let available = models_catalog::resolve_model_by_id(app, &diarizer_id)
            .is_ok_and(|model| model.info.roles.iter().any(|role| role == "diarize"));
        if available {
            let request = DiarizeRequestDto {
                meeting_id: meeting_id.clone(),
                diarization_model_id: diarizer_id,
                num_speakers: db.meeting_diarization(&meeting_id)?.1,
            };
            if let Some(id) =
                db.enqueue_diarize_job(&meeting_id, &serde_json::to_string(&request)?)?
            {
                emit_progress(app, id, &meeting_id, "queued", 0.0, None, None, None);
            }
        }
    }
    db.recover_queue()?;
    if low_battery() {
        db.set_queued_phase("waiting_for_power")?;
        return Ok(());
    }
    if db.idle_plugged_scheduling()?
        && let Some(reason) = idle_plugged_status()
    {
        db.set_queued_phase(reason)?;
        return Ok(());
    }
    db.set_queued_phase("queued")?;
    if manager.stopping.load(Ordering::SeqCst) {
        return Ok(());
    }
    let Some((job_id, meeting_id, request_json)) = db.claim_queued_job()? else {
        return Ok(());
    };
    let token = CancelToken::new();
    if !manager.register(job_id, token.clone()) {
        db.interrupt_running_job(job_id)?;
        return Ok(());
    }
    let result = (|| -> Result<(Option<i64>, Option<String>)> {
        if db.job_type(job_id)? == "diarize" {
            let request: DiarizeRequestDto = serde_json::from_str(&request_json)?;
            anyhow::ensure!(request.meeting_id == meeting_id, "job meeting mismatch");
            let sources = db.get_recording_source_paths(&meeting_id)?;
            let diarizer = models_catalog::resolve_model_by_id(app, &request.diarization_model_id)
                .context("Speaker model is unavailable. Restore the selected model, then retry.")?;
            let (version_id, warning) = run_diarize_job(
                &paths.data_root,
                &paths.recordings,
                job_id,
                &meeting_id,
                &sources,
                &diarizer,
                request.num_speakers,
                &token,
            )?;
            return Ok((Some(version_id), warning));
        }
        let QueuedRequest {
            selection: request,
            model_revision,
        } = serde_json::from_str(&request_json)?;
        anyhow::ensure!(request.meeting_id == meeting_id, "job meeting mismatch");
        let sources = db.get_recording_source_paths(&meeting_id)?;
        let asr = models_catalog::resolve_model_by_id(app, &request.asr_model_id)
            .context("Transcription model is unavailable. Restore or install the selected model, then retry; to use another model, start a new transcription.")?;
        let diarizer = request
            .diarization_model_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(|id| models_catalog::resolve_model_by_id(app, id))
            .transpose().context("Speaker model is unavailable. Restore the selected model, then retry; to use another model, start a new transcription.")?;
        let vad = request
            .vad_model_id
            .as_deref()
            .map(|id| models_catalog::resolve_model_by_id(app, id))
            .transpose()
            .context(
                "Speech detection model unavailable. Restore it or start a new transcription.",
            )?;
        let work = super::isolated::WorkerRequest {
            data_root: paths.data_root.clone(),
            recordings_root: paths.recordings.clone(),
            job_id,
            meeting_id: meeting_id.clone(),
            sources,
            asr,
            diarizer,
            vad,
            num_speakers: request.num_speakers,
            language: request.language.clone(),
            model_revision,
        };
        super::isolated::run_worker(app, &db, work, &token, &manager.stopping)
    })();
    match result {
        Ok((version_id, warning)) => emit_progress(
            app,
            job_id,
            &meeting_id,
            "completed",
            1.0,
            version_id,
            warning,
            None,
        ),
        Err(error) => {
            let current_status = db
                .job_status_progress(job_id)
                .map(|value| value.0)
                .unwrap_or_default();
            if current_status == "pausing" {
                db.finish_job_pause(job_id)?;
                emit_progress(app, job_id, &meeting_id, "paused", 0.0, None, None, None);
            } else if current_status == "interrupted" {
                emit_progress(app, job_id, &meeting_id, "deferred", 0.0, None, None, None);
            } else {
                let cancelled =
                    token.is_cancelled() || db.job_cancellation_requested(job_id).unwrap_or(false);
                let (phase, status) = if cancelled {
                    ("cancelled", "cancelled")
                } else {
                    ("failed", "failed")
                };
                let message = error.to_string();
                if let Err(update_error) = db.finish_job_error(job_id, status, &message) {
                    tracing::error!(%update_error, job_id, "failed to persist job failure");
                }
                emit_progress(
                    app,
                    job_id,
                    &meeting_id,
                    phase,
                    0.0,
                    None,
                    None,
                    Some(message),
                );
            }
        }
    }
    manager.remove(job_id);
    drop(lease);
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DiarizationCheckpoint {
    #[serde(default)]
    speech_regions: Option<[Vec<[usize; 2]>; 2]>,
    turns: Vec<(i32, i64, i64)>,
    detected_speakers: Option<u32>,
    warnings: Vec<String>,
}

fn recording_identity(
    sources: &HashMap<String, std::path::PathBuf>,
    asr: &models_catalog::ResolvedModel,
    diarizer: Option<&models_catalog::ResolvedModel>,
    speakers: Option<u32>,
) -> Result<String> {
    let hash_source = |name: &str| -> Result<Option<String>> {
        sources
            .get(name)
            .filter(|path| path.is_file())
            .map(|path| codec::sha256_file(path))
            .transpose()
    };
    Ok(serde_json::json!({
        "schema": 1, "sample_rate": SAMPLE_RATE,
        "microphone": hash_source("microphone")?, "system": hash_source("system")?,
        "asr": crate::model_download::model_sha256(&asr.path)?,
        "diarizer": diarizer.map(|model| crate::model_download::model_sha256(&model.path)).transpose()?,
        "requested_speakers": speakers,
    })
    .to_string())
}

#[allow(clippy::too_many_arguments)]
fn checkpointed_chunk(
    db: &Database,
    job_id: i64,
    saved_chunks: &mut HashMap<(String, usize), JobChunkCheckpoint>,
    source: &str,
    idx: usize,
    start_ms: u64,
    end_ms: u64,
    speaker_label: String,
    transcribe: impl FnOnce() -> Result<Option<ChunkTranscript>>,
) -> Result<JobChunkCheckpoint> {
    if let Some(saved) = saved_chunks.remove(&(source.to_string(), idx)) {
        anyhow::ensure!(
            saved.start_ms == start_ms && saved.end_ms == end_ms,
            "checkpoint timing does not match recording"
        );
        return Ok(saved);
    }
    let transcript = transcribe()?;
    let saved = JobChunkCheckpoint {
        source: source.to_string(),
        chunk_index: idx,
        start_ms,
        end_ms,
        speaker_label,
        text: transcript.as_ref().map(|t| t.text.clone()),
        words_json: transcript.and_then(|t| t.words_json),
    };
    db.save_job_checkpoint(job_id, &saved)?;
    Ok(saved)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_job(
    data_root: &std::path::Path,
    recordings_root: &std::path::Path,
    job_id: i64,
    meeting_id: &str,
    source_paths: &HashMap<String, std::path::PathBuf>,
    asr_model_resolved: &models_catalog::ResolvedModel,
    diarizer_model_resolved: Option<&models_catalog::ResolvedModel>,
    vad_model: Option<&models_catalog::ResolvedModel>,
    num_speakers: Option<u32>,
    language: Option<String>,
    model_revision: Option<&ModelRevision>,
    cancel_token: &CancelToken,
) -> Result<(i64, Option<String>)> {
    let mut warnings: Vec<String> = Vec::new();
    let db = Database::open(data_root)?;
    let mut settings = db.transcription_settings()?;
    let chunk_samples = settings.preset.final_seconds() * SAMPLE_RATE;
    if let Some(language) = language.or(db.meeting_language(meeting_id)?) {
        settings.language = Some(language);
    }

    check_cancelled(cancel_token)?;
    db.update_job_phase(job_id, "checking_inputs", 0.01)?;
    if let Some(revision) = model_revision {
        revision.verify(asr_model_resolved, diarizer_model_resolved, vad_model)?;
    }

    let check = || check_cancelled(cancel_token);
    let discover =
        || super::audio_inputs::AudioInputs::discover(recordings_root, meeting_id, source_paths);
    let audio = discover()?;
    let current_identity = |audio: &super::audio_inputs::AudioInputs| -> Result<String> {
        let mut base = recording_identity(
            &audio.playback_inputs(),
            asr_model_resolved,
            diarizer_model_resolved,
            num_speakers,
        )?;
        let native = audio.verified_native_identity(check)?;
        if !native.is_empty() {
            base =
                serde_json::json!({"base":base,"native_preparation":1,"parts":native}).to_string();
        }
        let base = serde_json::json!({
            "base": base,
            "stream_preparation": 1,
            "chunk_samples": chunk_samples,
            "transcription": identity_json(&settings),
        })
        .to_string();
        match vad_model {
            None => Ok(base),
            Some(model) => Ok(serde_json::json!({
                "base": base, "vad_sha256": crate::model_download::model_sha256(&model.path)?,
                "speech_plan_version": 1,
            })
            .to_string()),
        }
    };
    let identity = current_identity(&audio)?;
    let mut saved_metadata = db.checkpoint_metadata(job_id)?;
    if let Some((saved_identity, _)) = &saved_metadata {
        if saved_identity != &identity {
            db.discard_stale_checkpoints(job_id, saved_identity)?;
            saved_metadata = None;
        }
    }
    check_cancelled(cancel_token)?;
    db.update_job_phase(job_id, "decoding_audio", 0.05)?;

    let scratch = data_root.join("database");
    let mut mic_pcm = audio.prepare("microphone", &scratch, check)?;
    let mut sys_pcm = audio.prepare("system", &scratch, check)?;
    anyhow::ensure!(
        mic_pcm.is_some() || sys_pcm.is_some(),
        "Recording audio is unavailable. Reconnect its storage drive or restore the audio, then retry."
    );

    check_cancelled(cancel_token)?;

    // Run diarization on system audio when requested (>1 or Auto) and a diarizer model is selected.
    let mut speaker_turns: Vec<SpeakerSegment> = Vec::new();
    let mut detected_speakers: Option<u32> = None;

    let speech_regions;
    if let Some((_, serialized)) = saved_metadata {
        let saved: DiarizationCheckpoint = serde_json::from_str(&serialized)?;
        speaker_turns = saved
            .turns
            .into_iter()
            .map(|(speaker_id, t0_ms, t1_ms)| SpeakerSegment {
                speaker_id,
                t0_ms,
                t1_ms,
                p: 1.0,
            })
            .collect();
        detected_speakers = saved.detected_speakers;
        warnings = saved.warnings;
        speech_regions = saved.speech_regions;
    } else {
        if let Some(sys_audio) = sys_pcm.as_mut() {
            if num_speakers == Some(1) {
                detected_speakers = Some(1);
            } else if let Some(diarizer_resolved) = diarizer_model_resolved {
                if let Some((turns, count)) = diarize_remote(
                    &db,
                    job_id,
                    sys_audio,
                    diarizer_resolved,
                    num_speakers,
                    cancel_token,
                    &mut warnings,
                )? {
                    speaker_turns = turns;
                    detected_speakers = Some(count);
                }
            } else {
                warnings.push(
                    "No diarization model selected. Remote audio was labeled as 'Remote'. Add a diarization .gguf model (e.g. Sortformer) to your models folder to separate multiple remote speakers."
                        .to_string(),
                );
            }
        }
        check_cancelled(cancel_token)?;
        speech_regions = if let Some(model) = vad_model {
            db.update_job_phase(job_id, "detecting_speech", 0.25)?;
            Some(super::engine::detect_speech(
                &model.path,
                [mic_pcm.as_mut(), sys_pcm.as_mut()],
                cancel_token,
                chunk_samples,
            )?)
        } else {
            None
        };
        let saved = DiarizationCheckpoint {
            speech_regions: speech_regions.clone(),
            turns: speaker_turns
                .iter()
                .map(|turn| (turn.speaker_id, turn.t0_ms, turn.t1_ms))
                .collect(),
            detected_speakers,
            warnings: warnings.clone(),
        };
        db.save_checkpoint_metadata(job_id, &identity, &serde_json::to_string(&saved)?)?;
    }

    check_cancelled(cancel_token)?;
    db.update_job_phase(job_id, "loading_model", 0.30)?;

    let asr_model = SpeechModel::load(&asr_model_resolved.path, false).with_context(|| {
        format!(
            "failed to load ASR model {}",
            asr_model_resolved.info.file_name
        )
    })?;
    let mut session = asr_model.session(Some(cancel_token), &settings)?;
    let backend = asr_model.backend();

    let plans = speech_regions.unwrap_or_else(|| {
        [mic_pcm.as_mut(), sys_pcm.as_mut()].map(|audio| {
            let len = audio.map_or(0, |audio| audio.len());
            (0..len)
                .step_by(chunk_samples)
                .map(|start| [start, (start + chunk_samples).min(len)])
                .collect()
        })
    });
    let total_chunks = plans.iter().map(Vec::len).sum::<usize>().max(1);
    let mut completed_chunks = 0usize;
    let mut segments: Vec<NewSegment> = Vec::new();
    let mut saved_chunks: HashMap<(String, usize), JobChunkCheckpoint> = db
        .job_checkpoints(job_id)?
        .into_iter()
        .map(|chunk| ((chunk.source.clone(), chunk.chunk_index), chunk))
        .collect();
    let mut detected_language: Option<String> = None;

    for ((source, audio), plan) in [
        ("microphone", mic_pcm.as_mut()),
        ("system", sys_pcm.as_mut()),
    ]
    .into_iter()
    .zip(plans)
    {
        let Some(audio) = audio else {
            anyhow::ensure!(plan.is_empty(), "speech plan requires missing source audio");
            continue;
        };
        for (idx, [start, end]) in plan.into_iter().enumerate() {
            check_cancelled(cancel_token)?;
            anyhow::ensure!(
                end >= start && end - start <= chunk_samples,
                "speech region exceeds the supported length"
            );
            let start_ms = start as u64 * 1000 / SAMPLE_RATE as u64;
            let end_ms = end as u64 * 1000 / SAMPLE_RATE as u64;
            let speaker_label = if source == "microphone" {
                "You".to_string()
            } else if num_speakers == Some(1) {
                "Remote 1".to_string()
            } else if !speaker_turns.is_empty() {
                assign_speaker_for_window(start_ms, end_ms, &speaker_turns)
            } else {
                "Remote".to_string()
            };
            let checkpoint = checkpointed_chunk(
                &db,
                job_id,
                &mut saved_chunks,
                source,
                idx,
                start_ms,
                end_ms,
                speaker_label,
                || {
                    let chunk = audio.read(start, end)?;
                    let transcript = if vad_model.is_some() {
                        recognize_text(&mut session, &chunk, start_ms)?
                    } else {
                        transcribe_chunk(&mut session, &chunk, start_ms)?
                    };
                    check_cancelled(cancel_token)?;
                    if let Some(language) = transcript.as_ref().and_then(|t| t.language.as_ref()) {
                        detected_language.get_or_insert_with(|| language.clone());
                    }
                    Ok(transcript)
                },
            )?;
            if let Some(text) = checkpoint.text {
                segments.push(NewSegment {
                    source: checkpoint.source,
                    speaker_label: checkpoint.speaker_label,
                    start_ms,
                    end_ms,
                    text,
                    words_json: checkpoint.words_json,
                });
            }
            completed_chunks += 1;
            let progress = 0.35 + (completed_chunks as f32 / total_chunks as f32) * 0.55;
            db.update_job_phase(job_id, "transcribing", progress)?;
        }
    }
    anyhow::ensure!(
        saved_chunks.is_empty(),
        "checkpoint contains audio chunks not present in the recording"
    );

    let (mic_segments, sys_segments): (Vec<NewSegment>, Vec<NewSegment>) = segments
        .into_iter()
        .partition(|segment| segment.source == "microphone");
    let sys_segments = if num_speakers == Some(1) {
        sys_segments
    } else {
        sys_segments
            .into_iter()
            .flat_map(|segment| split_by_speaker(segment, &speaker_turns))
            .collect()
    };
    let segments = merge_by_start(mic_segments, sys_segments, |s| s.start_ms as i64);

    check_cancelled(cancel_token)?;
    anyhow::ensure!(
        current_identity(&discover()?)? == identity,
        "Recording or model changed during processing; start a new job"
    );
    if let Some(revision) = model_revision {
        revision.verify(asr_model_resolved, diarizer_model_resolved, vad_model)?;
    }
    db.update_job_phase(job_id, "saving", 0.95)?;
    let settings_json = serde_json::json!({
        "backend": backend,
        "preset": settings.preset,
        "chunk_samples": chunk_samples,
        "engine": "transcribe-cpp 0.6.0",
        "audio_sample_rate_hz": SAMPLE_RATE,
        "audio_inputs": audio.provenance(),
        "vad_model_id": vad_model.map(|model| model.info.id.as_str()),
        "asr_model_id": asr_model_resolved.info.id,
        "diarization_model_id": diarizer_model_resolved.map(|m| m.info.id.as_str()),
        "requested_speakers": num_speakers,
        "detected_speakers": detected_speakers,
        "speaker_analysis": { "expected_speakers": num_speakers, "turns": speaker_turns.iter().map(|turn| (turn.speaker_id,turn.t0_ms,turn.t1_ms)).collect::<Vec<_>>() },
    })
    .to_string();

    drop(db);
    let mut db = Database::open(data_root)?;
    let version_id = db.save_retranscription_result(
        meeting_id,
        job_id,
        &asr_model_resolved.info.id,
        &asr_model_resolved.info.name,
        diarizer_model_resolved.map(|m| m.info.id.as_str()),
        num_speakers,
        detected_speakers,
        &settings_json,
        detected_language.or(settings.language.clone()).as_deref(),
        &segments,
    )?;

    let combined_warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join(" "))
    };
    Ok((version_id, combined_warning))
}

/// Loads a diarization model on the automatic backend, retrying on CPU when that fails.
fn load_diarizer(path: &std::path::Path) -> Result<Model> {
    let options = ModelOptions {
        backend: Backend::Auto,
        ..Default::default()
    };
    match Model::load_with(path, &options) {
        Ok(model) => Ok(model),
        Err(error) => {
            tracing::warn!(%error, "automatic backend could not load diarizer, retrying on CPU");
            let cpu = ModelOptions {
                backend: Backend::Cpu,
                ..Default::default()
            };
            Model::load_with(path, &cpu).map_err(Into::into)
        }
    }
}

/// Runs the diarizer over system audio. Returns `None`, with a warning, when the model cannot diarize.
#[allow(clippy::too_many_arguments)]
fn diarize_remote(
    db: &Database,
    job_id: i64,
    sys_audio: &mut super::audio_inputs::PreparedAudio,
    diarizer_resolved: &models_catalog::ResolvedModel,
    num_speakers: Option<u32>,
    cancel_token: &CancelToken,
    warnings: &mut Vec<String>,
) -> Result<Option<(Vec<SpeakerSegment>, u32)>> {
    db.update_job_phase(job_id, "diarizing", 0.15)?;

    let d_model = load_diarizer(&diarizer_resolved.path).with_context(|| {
        format!(
            "failed to load diarization model {}",
            diarizer_resolved.info.file_name
        )
    })?;
    if !d_model.roles().contains(Role::Diarize) {
        warnings.push(format!(
            "Selected diarization model '{}' does not support speaker diarization; using source labels.",
            diarizer_resolved.info.name
        ));
        return Ok(None);
    }
    if let (Some(requested), Ok(info)) = (num_speakers, d_model.diarize_info())
        && info.max_speakers > 0
        && requested > info.max_speakers as u32
    {
        warnings.push(format!(
            "Requested {requested} speakers, but '{}' supports up to {} speakers.",
            diarizer_resolved.info.name, info.max_speakers
        ));
    }

    let mut d_session = d_model.diarize_session()?;
    d_session.set_cancel_token(cancel_token);
    let total_samples = sys_audio.len();
    let streaming = d_model
        .diarize_info()
        .is_ok_and(|info| info.supports_streaming);
    let raw_turns = if streaming {
        let mut stream = d_session.stream(&DiarizeOptions::default())?;
        stream_diarization(
            &mut stream,
            total_samples,
            |start, end| sys_audio.read(start, end),
            || check_cancelled(cancel_token),
            |fraction| db.update_job_phase(job_id, "diarizing", 0.15 + 0.10 * fraction),
        )?
    } else {
        anyhow::ensure!(
            total_samples <= MAX_BATCH_DIARIZATION_SAMPLES,
            "This diarization model does not support streaming and is limited to 10 minutes of audio. Choose a streaming diarization model to process this recording."
        );
        d_session.run(
            &sys_audio.read(0, total_samples)?,
            &DiarizeOptions::default(),
        )?
    };
    check_cancelled(cancel_token)?;
    Ok(Some(reconcile_speaker_count(raw_turns, num_speakers)))
}

/// Re-identifies remote speakers in the active transcript without running speech recognition.
#[allow(clippy::too_many_arguments)]
fn run_diarize_job(
    data_root: &std::path::Path,
    recordings_root: &std::path::Path,
    job_id: i64,
    meeting_id: &str,
    source_paths: &HashMap<String, std::path::PathBuf>,
    diarizer: &models_catalog::ResolvedModel,
    num_speakers: Option<u32>,
    cancel_token: &CancelToken,
) -> Result<(i64, Option<String>)> {
    let mut db = Database::open(data_root)?;
    let check = || check_cancelled(cancel_token);
    check()?;
    let audio =
        super::audio_inputs::AudioInputs::discover(recordings_root, meeting_id, source_paths)?;
    let inventory = audio.verified_native_identity(check)?;
    let saved = audio.playback_inputs();
    let system_digest = saved
        .get("system")
        .filter(|path| path.is_file())
        .map(|path| codec::sha256_file_with_check(path, check))
        .transpose()?;
    let identity = serde_json::json!({
        "standalone_diarization": 1,
        "system": system_digest,
        "native_system": inventory.get("system"),
        "model": crate::model_download::model_sha256(&diarizer.path)?,
        "expected": num_speakers,
    })
    .to_string();
    let checkpoint = match db.checkpoint_metadata(job_id)? {
        Some((key, data)) if key == identity => {
            Some(serde_json::from_str::<DiarizationCheckpoint>(&data)?)
        }
        Some((key, _)) => {
            db.discard_stale_checkpoints(job_id, &key)?;
            None
        }
        None => None,
    };
    let summary = if let Some(summary) = checkpoint {
        summary
    } else {
        let mut warnings = Vec::new();
        db.update_job_phase(job_id, "decoding_audio", 0.05)?;
        let mut sys_pcm = audio.prepare("system", &data_root.join("database"), check)?
            .context("System audio is unavailable. Reconnect its storage drive or restore the audio, then retry.")?;
        let (turns, detected) = if num_speakers == Some(1) {
            (
                vec![SpeakerSegment {
                    speaker_id: 1,
                    t0_ms: 0,
                    t1_ms: (sys_pcm.len() * 1000 / SAMPLE_RATE) as i64,
                    p: 1.0,
                }],
                1,
            )
        } else {
            diarize_remote(
                &db,
                job_id,
                &mut sys_pcm,
                diarizer,
                num_speakers,
                cancel_token,
                &mut warnings,
            )?
            .context("The selected model does not support speaker diarization.")?
        };
        anyhow::ensure!(
            !turns.is_empty(),
            "No remote speech was detected to identify speakers in."
        );
        check()?;
        let summary = DiarizationCheckpoint {
            speech_regions: None,
            turns: turns
                .iter()
                .map(|turn| (turn.speaker_id, turn.t0_ms, turn.t1_ms))
                .collect(),
            detected_speakers: Some(detected),
            warnings,
        };
        db.save_checkpoint_metadata(job_id, &identity, &serde_json::to_string(&summary)?)?;
        summary
    };
    let turns: Vec<_> = summary
        .turns
        .iter()
        .map(|&(speaker_id, t0_ms, t1_ms)| SpeakerSegment {
            speaker_id,
            t0_ms,
            t1_ms,
            p: 1.0,
        })
        .collect();
    anyhow::ensure!(
        !turns.is_empty(),
        "No remote speech was detected to identify speakers in."
    );

    check_cancelled(cancel_token)?;
    db.update_job_phase(job_id, "saving", 0.95)?;
    let previous_turns: Vec<SpeakerSegment> = db
        .active_speaker_turns(meeting_id)?
        .into_iter()
        .map(|(speaker_id, t0_ms, t1_ms)| SpeakerSegment {
            speaker_id,
            t0_ms,
            t1_ms,
            p: 1.0,
        })
        .collect();
    let relabeled: Vec<NewSegment> = db
        .active_version_segments(meeting_id)?
        .into_iter()
        .flat_map(|VersionSegment { segment, is_edited }| {
            if segment.source == "system"
                && !is_edited
                && was_automatically_labeled(&segment, &previous_turns)
            {
                relabel_segment(segment, &turns)
            } else {
                vec![segment]
            }
        })
        .collect();
    let version_id = db.save_diarization_result(
        meeting_id,
        job_id,
        &diarizer.info.id,
        summary.detected_speakers,
        &serde_json::json!({ "expected_speakers": num_speakers, "turns": summary.turns }),
        &relabeled,
    )?;

    let warning = (!summary.warnings.is_empty()).then(|| summary.warnings.join(" "));
    Ok((version_id, warning))
}

/// Queues speaker identification for a meeting's active transcript.
pub(crate) fn start_diarization(
    app: tauri::AppHandle,
    mut request: DiarizeRequestDto,
) -> Result<i64> {
    let diarizer = models_catalog::resolve_model_by_id(&app, &request.diarization_model_id)?;
    anyhow::ensure!(
        diarizer.info.roles.iter().any(|role| role == "diarize"),
        "Model is not listed as a speaker identification model"
    );
    let storage = app.state::<StorageManager>();
    let _guard = storage.begin_recording()?;
    let paths = storage.paths()?;
    let db = Database::open(&paths.data_root)?;
    let (_, expected) = db.meeting_diarization(&request.meeting_id)?;
    request.num_speakers = request.num_speakers.or(expected);
    anyhow::ensure!(
        request
            .num_speakers
            .is_none_or(|count| count > 0 && count <= diarizer.info.max_speakers.unwrap_or(32)),
        "Expected speaker count exceeds the model’s supported range"
    );
    let sources = db.get_recording_source_paths(&request.meeting_id)?;
    let audio = super::audio_inputs::AudioInputs::discover(
        &paths.recordings,
        &request.meeting_id,
        &sources,
    )?;
    anyhow::ensure!(
        audio.provenance().get("system").is_some(),
        "System audio is required for speaker identification"
    );
    let meeting_id = request.meeting_id.clone();
    let job_id = db
        .enqueue_diarize_job(&meeting_id, &serde_json::to_string(&request)?)?
        .context("Speaker identification needs a transcript, and only one run can be queued per meeting.")?;
    emit_progress(&app, job_id, &meeting_id, "queued", 0.0, None, None, None);
    Ok(job_id)
}

/// Gives system-audio words their diarized speakers. A segment without word timings, or whose
/// words all fall under one speaker, takes the speaker that dominates its time span.
fn relabel_segment(segment: NewSegment, turns: &[SpeakerSegment]) -> Vec<NewSegment> {
    if turns.is_empty() {
        return vec![segment];
    }
    let parts = split_by_speaker(segment.clone(), turns);
    if parts.len() > 1 {
        return parts;
    }
    let mut segment = segment;
    segment.speaker_label = assign_speaker_for_window(segment.start_ms, segment.end_ms, turns);
    vec![segment]
}

/// True when the segment's current label is what automatic relabeling with `previous_turns`
/// would produce. Other labels were set by hand (rename, reassignment) and must survive.
fn was_automatically_labeled(segment: &NewSegment, previous_turns: &[SpeakerSegment]) -> bool {
    if previous_turns.is_empty() {
        // Never diarized: only the default labels are known to be automatic.
        return segment.speaker_label == "Remote"
            || segment
                .speaker_label
                .strip_prefix("Remote ")
                .is_some_and(|id| id.parse::<u32>().is_ok());
    }
    relabel_segment(segment.clone(), previous_turns)
        .iter()
        .any(|part| part.speaker_label == segment.speaker_label)
}

pub(super) struct ChunkTranscript {
    pub text: String,
    pub words_json: Option<String>,
    /// Set only when the model detected the language (no hint was given).
    pub language: Option<String>,
}

pub(super) fn transcribe_chunk(
    session: &mut impl Recognize,
    samples: &[f32],
    offset_ms: u64,
) -> Result<Option<ChunkTranscript>> {
    if samples.is_empty() {
        return Ok(None);
    }
    let sum_sq: f32 = samples.iter().map(|x| x * x).sum();
    let rms = (sum_sq / samples.len() as f32).sqrt();
    if rms < SILENCE_RMS_THRESHOLD {
        return Ok(None);
    }
    recognize_text(session, samples, offset_ms)
}

fn recognize_text(
    session: &mut impl Recognize,
    samples: &[f32],
    offset_ms: u64,
) -> Result<Option<ChunkTranscript>> {
    let recognition = session.recognize(samples)?;
    let text = recognition.text.replace('\n', " ").trim().to_string();
    if text.is_empty() || text == "[BLANK_AUDIO]" || text == "(silence)" {
        return Ok(None);
    }
    Ok(Some(ChunkTranscript {
        text,
        words_json: recognition.words_json(offset_ms),
        language: recognition.language,
    }))
}

fn check_cancelled(token: &CancelToken) -> Result<()> {
    if token.is_cancelled() {
        anyhow::bail!("re-transcription cancelled by user");
    }
    Ok(())
}

/// Audio is fed to a diarization stream in pieces of this many samples.
const DIARIZE_PIECE_SAMPLES: usize = SAMPLE_RATE * 60;
/// Longest recording a non-streaming diarizer can process in one batch call.
const MAX_BATCH_DIARIZATION_SAMPLES: usize = SAMPLE_RATE * 60 * 10;

/// The part of `transcribe_cpp::DiarizeStream` used by [`stream_diarization`].
pub(super) trait DiarizeFeed {
    fn feed_pcm(&mut self, pcm: &[f32]) -> Result<()>;
    fn flush_pcm(&mut self) -> Result<Vec<SpeakerSegment>>;
}

/// Feeds `total_samples` of audio to `stream` in pieces, checking for cancellation before
/// each piece, and returns the final turns sorted by start time.
pub(super) fn stream_diarization(
    stream: &mut impl DiarizeFeed,
    total_samples: usize,
    mut read: impl FnMut(usize, usize) -> Result<Vec<f32>>,
    mut check: impl FnMut() -> Result<()>,
    mut progress: impl FnMut(f32) -> Result<()>,
) -> Result<Vec<SpeakerSegment>> {
    let mut fed = 0usize;
    while fed < total_samples {
        check()?;
        let end = (fed + DIARIZE_PIECE_SAMPLES).min(total_samples);
        let pcm = read(fed, end)?;
        stream.feed_pcm(&pcm)?;
        fed = end;
        progress(fed as f32 / total_samples as f32)?;
    }
    check()?;
    let mut turns = stream.flush_pcm()?;
    turns.sort_by_key(|turn| turn.t0_ms);
    Ok(turns)
}

impl DiarizeFeed for transcribe_cpp::DiarizeStream<'_> {
    fn feed_pcm(&mut self, pcm: &[f32]) -> Result<()> {
        // Each update repeats every turn so far; only the flush result is final.
        transcribe_cpp::DiarizeStream::feed(self, pcm)?;
        Ok(())
    }

    fn flush_pcm(&mut self) -> Result<Vec<SpeakerSegment>> {
        Ok(transcribe_cpp::DiarizeStream::flush(self)?.segments)
    }
}

/// Maps raw diarizer speaker IDs to a contiguous `1..=K` range, merging the
/// shortest-duration minor speakers into the dominant speaker when the user
/// requests fewer speakers than detected.
pub(crate) fn reconcile_speaker_count(
    turns: Vec<SpeakerSegment>,
    requested_speakers: Option<u32>,
) -> (Vec<SpeakerSegment>, u32) {
    if turns.is_empty() {
        return (turns, 0);
    }

    let mut durations: HashMap<i32, i64> = HashMap::new();
    for turn in &turns {
        let dur = (turn.t1_ms - turn.t0_ms).max(0) as i64;
        *durations.entry(turn.speaker_id).or_insert(0) += dur;
    }

    let mut ranked: Vec<(i32, i64)> = durations.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let keep_count = match requested_speakers {
        Some(k) if k > 0 => (k as usize).min(ranked.len()),
        _ => ranked.len(),
    };

    let mut remap: HashMap<i32, i32> = HashMap::new();
    for (idx, (speaker_id, _)) in ranked.iter().enumerate() {
        let target = if idx < keep_count {
            (idx + 1) as i32
        } else {
            // Merge excess minor speaker into the dominant speaker (Remote 1).
            1
        };
        remap.insert(*speaker_id, target);
    }

    let remapped: Vec<SpeakerSegment> = turns
        .into_iter()
        .map(|mut t| {
            t.speaker_id = *remap.get(&t.speaker_id).unwrap_or(&1);
            t
        })
        .collect();

    (remapped, keep_count as u32)
}

pub(crate) fn assign_speaker_for_window(
    start_ms: u64,
    end_ms: u64,
    turns: &[SpeakerSegment],
) -> String {
    let mut overlap_by_speaker: HashMap<i32, i64> = HashMap::new();
    let s = start_ms as i64;
    let e = end_ms as i64;

    for turn in turns {
        let overlap_start = s.max(turn.t0_ms as i64);
        let overlap_end = e.min(turn.t1_ms as i64);
        if overlap_end > overlap_start {
            *overlap_by_speaker.entry(turn.speaker_id).or_insert(0) += overlap_end - overlap_start;
        }
    }

    overlap_by_speaker
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(id, _)| format!("Remote {id}"))
        .unwrap_or_else(|| "Remote".to_string())
}

/// Splits a system-audio segment at speaker changes using its word timings. Segments without
/// word timings, or whose words all fall under one speaker, are returned unchanged.
fn split_by_speaker(segment: NewSegment, turns: &[SpeakerSegment]) -> Vec<NewSegment> {
    if turns.is_empty() {
        return vec![segment];
    }
    let words: Option<Vec<RecognizedWord>> = segment
        .words_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok());
    let Some(words) = words else {
        return vec![segment];
    };
    let groups = group_words_by_speaker(&words, turns);
    if groups.len() <= 1 {
        return vec![segment];
    }
    groups
        .into_iter()
        .filter_map(|group| {
            Some(NewSegment {
                source: segment.source.clone(),
                speaker_label: speaker_label(group.speaker_id),
                start_ms: group.start_ms.max(0) as u64,
                end_ms: group.end_ms.max(0) as u64,
                text: group.text(),
                words_json: Some(serde_json::to_string(&group.words).ok()?),
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_progress(
    app: &tauri::AppHandle,
    job_id: i64,
    meeting_id: &str,
    phase: &str,
    progress: f32,
    version_id: Option<i64>,
    warning: Option<String>,
    error: Option<String>,
) {
    let payload = RetranscriptionProgressDto {
        job_id,
        meeting_id: meeting_id.to_string(),
        phase: phase.to_string(),
        progress,
        version_id,
        warning,
        error,
    };
    if let Err(err) = app.emit("retranscription-progress", payload) {
        tracing::warn!(error = ?err, "failed to emit retranscription-progress event");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChunkTranscript, DIARIZE_PIECE_SAMPLES, DiarizeFeed, SAMPLE_RATE,
        assign_speaker_for_window, reconcile_speaker_count, relabel_segment, stream_diarization,
        was_automatically_labeled,
    };
    use crate::models::NewSegment;
    use transcribe_cpp::SpeakerSegment;

    fn system_segment(start_ms: u64, end_ms: u64, words_json: Option<&str>) -> NewSegment {
        NewSegment {
            source: "system".into(),
            speaker_label: "Remote".into(),
            start_ms,
            end_ms,
            text: "one two".into(),
            words_json: words_json.map(str::to_string),
        }
    }

    #[test]
    fn relabel_splits_system_segment_at_speaker_change() {
        let turns = [
            SpeakerSegment {
                speaker_id: 1,
                t0_ms: 0,
                t1_ms: 1_000,
                p: 1.0,
            },
            SpeakerSegment {
                speaker_id: 2,
                t0_ms: 1_000,
                t1_ms: 2_000,
                p: 1.0,
            },
        ];
        let words = serde_json::json!([
            {"t0_ms": 100, "t1_ms": 400, "text": "one"},
            {"t0_ms": 1_200, "t1_ms": 1_600, "text": "two"}
        ])
        .to_string();

        let parts = relabel_segment(system_segment(100, 1_600, Some(&words)), &turns);

        let labels: Vec<_> = parts.iter().map(|s| s.speaker_label.as_str()).collect();
        assert_eq!(labels, ["Remote 1", "Remote 2"]);
    }

    #[test]
    fn manual_labels_are_not_treated_as_automatic() {
        let turns = [SpeakerSegment {
            speaker_id: 1,
            t0_ms: 0,
            t1_ms: 1_000,
            p: 1.0,
        }];
        let mut auto = system_segment(0, 500, None);
        auto.speaker_label = "Remote 1".into();
        let mut renamed = auto.clone();
        renamed.speaker_label = "Alice".into();
        let mut reassigned = auto.clone();
        reassigned.speaker_label = "Remote 2".into();

        assert!(was_automatically_labeled(&auto, &turns));
        assert!(!was_automatically_labeled(&renamed, &turns));
        assert!(!was_automatically_labeled(&reassigned, &turns));
        assert!(was_automatically_labeled(&auto, &[]));
        assert!(!was_automatically_labeled(&renamed, &[]));
    }

    #[test]
    fn relabel_without_words_uses_dominant_speaker() {
        let turns = [
            SpeakerSegment {
                speaker_id: 2,
                t0_ms: 0,
                t1_ms: 300,
                p: 1.0,
            },
            SpeakerSegment {
                speaker_id: 1,
                t0_ms: 300,
                t1_ms: 1_000,
                p: 1.0,
            },
        ];

        let parts = relabel_segment(system_segment(0, 1_000, None), &turns);

        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].speaker_label, "Remote 1");
    }

    #[test]
    fn relabel_keeps_segment_when_no_turns_are_available() {
        let parts = relabel_segment(system_segment(0, 1_000, None), &[]);

        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].speaker_label, "Remote");
    }

    /// Records pushed piece lengths and returns canned turns on flush.
    struct FakeStream {
        pushed: Vec<usize>,
        turns: Vec<SpeakerSegment>,
        flushed: bool,
    }

    impl DiarizeFeed for FakeStream {
        fn feed_pcm(&mut self, pcm: &[f32]) -> anyhow::Result<()> {
            self.pushed.push(pcm.len());
            Ok(())
        }

        fn flush_pcm(&mut self) -> anyhow::Result<Vec<SpeakerSegment>> {
            self.flushed = true;
            Ok(self.turns.clone())
        }
    }

    fn turn(speaker_id: i32, t0_ms: i64, t1_ms: i64) -> SpeakerSegment {
        SpeakerSegment {
            speaker_id,
            t0_ms,
            t1_ms,
            p: 1.0,
        }
    }

    fn silent(start: usize, end: usize) -> anyhow::Result<Vec<f32>> {
        Ok(vec![0.0; end - start])
    }

    #[test]
    fn long_audio_is_streamed_in_contiguous_one_minute_pieces() {
        let total = SAMPLE_RATE * 60 * 45;
        let mut stream = FakeStream {
            pushed: Vec::new(),
            turns: Vec::new(),
            flushed: false,
        };
        let mut ranges = Vec::new();
        let turns = stream_diarization(
            &mut stream,
            total,
            |start, end| {
                ranges.push((start, end));
                silent(start, end)
            },
            || Ok(()),
            |_| Ok(()),
        )
        .expect("streams");

        assert_eq!(ranges.len(), 45);
        assert_eq!(DIARIZE_PIECE_SAMPLES, SAMPLE_RATE * 60);
        assert_eq!(ranges.first(), Some(&(0, DIARIZE_PIECE_SAMPLES)));
        assert_eq!(ranges.last().map(|r| r.1), Some(total));
        assert!(ranges.windows(2).all(|w| w[0].1 == w[1].0));
        assert_eq!(stream.pushed.len(), 45);
        assert!(stream.flushed);
        assert!(turns.is_empty());
    }

    #[test]
    fn streamed_turns_are_sorted_by_start_time() {
        let mut stream = FakeStream {
            pushed: Vec::new(),
            turns: vec![
                turn(2, 9_000, 9_500),
                turn(1, 1_000, 2_000),
                turn(2, 5_000, 6_000),
            ],
            flushed: false,
        };
        let turns = stream_diarization(&mut stream, SAMPLE_RATE, silent, || Ok(()), |_| Ok(()))
            .expect("streams");
        let starts: Vec<i64> = turns.iter().map(|t| t.t0_ms).collect();
        assert_eq!(starts, [1_000, 5_000, 9_000]);
    }

    #[test]
    fn cancellation_stops_streaming_before_flush() {
        let mut stream = FakeStream {
            pushed: Vec::new(),
            turns: vec![turn(1, 0, 1_000)],
            flushed: false,
        };
        let mut checks = 0;
        let result = stream_diarization(
            &mut stream,
            SAMPLE_RATE * 60 * 10,
            silent,
            || {
                checks += 1;
                if checks > 2 {
                    anyhow::bail!("re-transcription cancelled by user");
                }
                Ok(())
            },
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(stream.pushed.len(), 2);
        assert!(!stream.flushed);
    }

    #[test]
    fn defers_on_low_battery_but_not_on_ac_or_unknown_power() {
        assert!(super::should_defer_for_power(0, 20));
        assert!(!super::should_defer_for_power(0, 21));
        assert!(!super::should_defer_for_power(1, 10));
        assert!(!super::should_defer_for_power(255, 255));
    }

    #[test]
    fn idle_policy_requires_power_and_five_minutes_of_idle_time() {
        assert_eq!(
            super::idle_plugged_block_reason(0, Some(600_000)),
            Some("waiting_for_power")
        );
        assert_eq!(
            super::idle_plugged_block_reason(255, None),
            Some("waiting_for_power")
        );
        assert_eq!(
            super::idle_plugged_block_reason(1, None),
            Some("waiting_for_idle")
        );
        assert_eq!(
            super::idle_plugged_block_reason(1, Some(299_999)),
            Some("waiting_for_idle")
        );
        assert_eq!(super::idle_plugged_block_reason(1, Some(300_000)), None);
    }

    #[test]
    fn checkpoint_identity_changes_when_recording_or_model_changes() {
        use std::collections::HashMap;
        let root = std::env::temp_dir().join(format!("orca-identity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("root");
        let audio = root.join("recording.wav");
        let model_path = root.join("model.gguf");
        std::fs::write(&audio, b"audio one").expect("audio");
        std::fs::write(&model_path, b"model one").expect("model");
        let model = crate::models_catalog::ResolvedModel {
            path: model_path.clone(),
            info: crate::models::ModelInfoDto {
                id: "model".into(),
                name: "model".into(),
                file_name: "model.gguf".into(),
                size_bytes: 9,
                roles: vec!["asr".into()],
                max_speakers: None,
                capabilities_verified: false,
                languages: Vec::new(),
                supports_streaming: false,
            },
        };
        let sources = HashMap::from([("microphone".to_string(), audio.clone())]);
        let original = super::recording_identity(&sources, &model, None, None).expect("identity");
        std::fs::write(&audio, b"audio two").expect("changed audio");
        assert_ne!(
            original,
            super::recording_identity(&sources, &model, None, None).expect("changed")
        );
        std::fs::write(&audio, b"audio one").expect("restore audio");
        std::fs::write(&model_path, b"model two").expect("changed model");
        assert_ne!(
            original,
            super::recording_identity(&sources, &model, None, None).expect("changed")
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn retranscribe_language_is_optional_in_queued_requests() -> anyhow::Result<()> {
        let legacy: crate::models::RetranscribeRequestDto = serde_json::from_str(
            r#"{"meeting_id":"m","asr_model_id":"local:asr.gguf","diarization_model_id":null,"num_speakers":null}"#,
        )?;
        assert_eq!(legacy.language, None);
        let with_language: crate::models::RetranscribeRequestDto = serde_json::from_str(
            r#"{"meeting_id":"m","asr_model_id":"local:asr.gguf","diarization_model_id":null,"num_speakers":null,"language":"de"}"#,
        )?;
        assert_eq!(with_language.language.as_deref(), Some("de"));
        Ok(())
    }

    #[test]
    fn queued_requests_open_with_and_without_model_revisions() -> anyhow::Result<()> {
        let mut request: super::QueuedRequest = serde_json::from_str(
            r#"{"meeting_id":"m","asr_model_id":"local:asr.gguf","num_speakers":null}"#,
        )?;
        assert!(request.model_revision.is_none());
        assert!(request.selection.vad_model_id.is_none());
        request.selection.vad_model_id = Some("local:vad.gguf".into());
        request.model_revision = Some(super::ModelRevision {
            asr: "asr revision".into(),
            diarizer: None,
            vad: Some("vad revision".into()),
        });
        let reopened: super::QueuedRequest =
            serde_json::from_str(&serde_json::to_string(&request)?)?;
        assert_eq!(
            reopened.selection.vad_model_id.as_deref(),
            Some("local:vad.gguf")
        );
        assert_eq!(
            reopened
                .model_revision
                .and_then(|revision| revision.vad)
                .as_deref(),
            Some("vad revision")
        );
        Ok(())
    }

    #[test]
    fn completed_chunk_is_reused_after_interruption() {
        use std::collections::HashMap;
        let root = std::env::temp_dir().join(format!("orca-chunk-resume-{}", uuid::Uuid::new_v4()));
        let db = crate::storage::Database::open(&root).expect("database");
        let meeting = crate::models::MeetingMetadata {
            meeting_id: "m".into(),
            title: "meeting".into(),
            start_time_ms: 1,
            duration_ms: 1,
            mic_device: "m".into(),
            sys_device: "s".into(),
            status: "completed".into(),
        };
        db.upsert_meeting(&meeting).expect("meeting");
        let job = db.enqueue_job("m", "{}").expect("enqueue");
        db.claim_queued_job().expect("claim");
        let mut saved = HashMap::new();
        let first = super::checkpointed_chunk(
            &db,
            job,
            &mut saved,
            "microphone",
            0,
            0,
            500,
            "You".into(),
            || {
                Ok(Some(ChunkTranscript {
                    text: "hello".into(),
                    words_json: None,
                    language: None,
                }))
            },
        )
        .expect("first");
        assert_eq!(first.text.as_deref(), Some("hello"));
        db.interrupt_running_job(job).expect("interrupt");
        db.recover_queue().expect("recover");
        db.claim_queued_job().expect("claim again");
        let mut saved = db
            .job_checkpoints(job)
            .expect("checkpoints")
            .into_iter()
            .map(|chunk| ((chunk.source.clone(), chunk.chunk_index), chunk))
            .collect();
        let recovered = super::checkpointed_chunk(
            &db,
            job,
            &mut saved,
            "microphone",
            0,
            0,
            500,
            "You".into(),
            || panic!("completed chunk must not be rerun"),
        )
        .expect("recover");
        assert_eq!(recovered.text.as_deref(), Some("hello"));
        assert!(saved.is_empty());
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn assigns_speaker_with_greatest_overlap() {
        let turns = vec![
            SpeakerSegment {
                speaker_id: 1,
                t0_ms: 0,
                t1_ms: 2_000,
                p: 1.0,
            },
            SpeakerSegment {
                speaker_id: 2,
                t0_ms: 1_500,
                t1_ms: 5_000,
                p: 1.0,
            },
        ];
        assert_eq!(assign_speaker_for_window(1_000, 5_000, &turns), "Remote 2");
        assert_eq!(assign_speaker_for_window(0, 1_800, &turns), "Remote 1");
        assert_eq!(assign_speaker_for_window(6_000, 8_000, &turns), "Remote");
    }

    #[test]
    fn reconciles_detected_speakers_down_to_requested_limit() {
        let turns = vec![
            SpeakerSegment {
                speaker_id: 10,
                t0_ms: 0,
                t1_ms: 5_000,
                p: 1.0,
            },
            SpeakerSegment {
                speaker_id: 20,
                t0_ms: 5_000,
                t1_ms: 8_000,
                p: 1.0,
            },
            SpeakerSegment {
                speaker_id: 30,
                t0_ms: 8_000,
                t1_ms: 8_500,
                p: 1.0,
            },
        ];

        let (remapped, count) = reconcile_speaker_count(turns, Some(2));
        assert_eq!(count, 2);
        assert!(
            remapped
                .iter()
                .all(|t| t.speaker_id == 1 || t.speaker_id == 2)
        );
    }
}

#[cfg(test)]
mod lease_tests {
    use super::{lease_file, recover_abandoned};
    use crate::storage::Database;

    #[test]
    fn exclusive_queue_lease_prevents_a_second_worker() {
        let root = std::env::temp_dir().join(format!("orca-queue-lease-{}", uuid::Uuid::new_v4()));
        let first = lease_file(&root).expect("first lease");
        let second = lease_file(&root).expect("second lease");
        fs2::FileExt::try_lock_exclusive(&first).expect("first lock");
        assert!(fs2::FileExt::try_lock_exclusive(&second).is_err());
        drop(first);
        fs2::FileExt::try_lock_exclusive(&second).expect("second lock after release");
        drop(second);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn active_process_lease_protects_running_jobs_from_recovery() {
        let root = std::env::temp_dir().join(format!("orca-job-lease-{}", uuid::Uuid::new_v4()));
        let db = Database::open(&root).expect("database");
        let connection = rusqlite::Connection::open(root.join("database").join("meetings.db"))
            .expect("connection");
        connection.execute("INSERT INTO meetings(id,title,start_time_ms,duration_ms,mic_device,sys_device,status,created_at_ms) VALUES ('m','Meeting',0,0,'','','completed',0)", []).expect("meeting");
        let file = lease_file(&root).expect("lease");
        fs2::FileExt::lock_shared(&file).expect("lock");
        let id = db.create_job("m", "retranscribe", Some("{}")).expect("job");
        recover_abandoned(&root, &db).expect("recovery");
        assert_eq!(db.meeting_jobs("m").expect("jobs")[0].2, "running");
        drop(file);
        recover_abandoned(&root, &db).expect("recovery");
        assert_eq!(db.meeting_jobs("m").expect("jobs")[0].2, "interrupted");
        assert!(db.retry_job_request("m", id).is_ok());
        drop(connection);
        drop(db);
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}

/// Called by the executable before creating the Tauri application.
pub(crate) fn worker_entry_if_requested() -> bool {
    super::isolated::worker_entry_if_requested()
}
