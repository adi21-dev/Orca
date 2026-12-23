use super::engine::{CancelToken, Recognize, SpeechModel};
use crate::audio::codec;
use crate::models::{NewSegment, RetranscribeRequestDto, RetranscriptionProgressDto};
use crate::models_catalog;
use crate::storage::{Database, JobChunkCheckpoint};
use crate::storage_settings::StorageManager;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Emitter, Manager};
use transcribe_cpp::{DiarizeOptions, Model, Role, SpeakerSegment};

const SAMPLE_RATE: usize = 16_000;
const CHUNK_SECONDS: usize = 30;
pub(super) const CHUNK_SAMPLES: usize = SAMPLE_RATE * CHUNK_SECONDS;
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
            let hash = codec::sha256_file(&model.path)?;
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

pub(crate) fn start(
    app: tauri::AppHandle,
    _manager: RetranscriptionManager,
    request: RetranscribeRequestDto,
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
            model_revision,
            num_speakers: request.num_speakers,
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
        "schema": 1, "sample_rate": SAMPLE_RATE, "chunk_samples": CHUNK_SAMPLES,
        "microphone": hash_source("microphone")?, "system": hash_source("system")?,
        "asr": codec::sha256_file(&asr.path)?,
        "diarizer": diarizer.map(|model| codec::sha256_file(&model.path)).transpose()?,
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
    transcribe: impl FnOnce() -> Result<Option<String>>,
) -> Result<JobChunkCheckpoint> {
    if let Some(saved) = saved_chunks.remove(&(source.to_string(), idx)) {
        anyhow::ensure!(
            saved.start_ms == start_ms && saved.end_ms == end_ms,
            "checkpoint timing does not match recording"
        );
        return Ok(saved);
    }
    let text = transcribe()?;
    let saved = JobChunkCheckpoint {
        source: source.to_string(),
        chunk_index: idx,
        start_ms,
        end_ms,
        speaker_label,
        text,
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
    model_revision: Option<&ModelRevision>,
    cancel_token: &CancelToken,
) -> Result<(i64, Option<String>)> {
    let mut warnings: Vec<String> = Vec::new();
    let db = Database::open(data_root)?;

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
        let base = serde_json::json!({"base":base,"stream_preparation":1}).to_string();
        match vad_model {
            None => Ok(base),
            Some(model) => Ok(serde_json::json!({
                "base": base, "vad_sha256": codec::sha256_file(&model.path)?,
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
                const MAX_DIARIZATION_SAMPLES: usize = SAMPLE_RATE * 60 * 10;
                anyhow::ensure!(
                    sys_audio.len() <= MAX_DIARIZATION_SAMPLES,
                    "Orca's batch diarization is limited to 10 minutes. Start a new transcription without a speaker model to process this recording."
                );
                db.update_job_phase(job_id, "diarizing", 0.15)?;

                let d_model = Model::load(&diarizer_resolved.path).with_context(|| {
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
                } else {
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
                    let raw_turns = d_session.run(
                        &sys_audio.read(0, sys_audio.len())?,
                        &DiarizeOptions::default(),
                    )?;
                    check_cancelled(cancel_token)?;

                    let (normalized, count) = reconcile_speaker_count(raw_turns, num_speakers);
                    speaker_turns = normalized;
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
                CHUNK_SAMPLES,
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
    let mut session = asr_model.session(Some(cancel_token))?;
    let backend = asr_model.backend();

    let plans = speech_regions.unwrap_or_else(|| {
        [mic_pcm.as_mut(), sys_pcm.as_mut()].map(|audio| {
            let len = audio.map_or(0, |audio| audio.len());
            (0..len)
                .step_by(CHUNK_SAMPLES)
                .map(|start| [start, (start + CHUNK_SAMPLES).min(len)])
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
                end >= start && end - start <= CHUNK_SAMPLES,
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
                    let text = if vad_model.is_some() {
                        recognize_text(&mut session, &chunk)?
                    } else {
                        transcribe_chunk(&mut session, &chunk)?
                    };
                    check_cancelled(cancel_token)?;
                    Ok(text)
                },
            )?;
            if let Some(text) = checkpoint.text {
                segments.push(NewSegment {
                    source: checkpoint.source,
                    speaker_label: checkpoint.speaker_label,
                    start_ms,
                    end_ms,
                    text,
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

    segments.sort_by_key(|s| (s.start_ms, if s.source == "microphone" { 0 } else { 1 }));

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
        "engine": "transcribe-cpp 0.5.1",
        "audio_sample_rate_hz": SAMPLE_RATE,
        "audio_inputs": audio.provenance(),
        "vad_model_id": vad_model.map(|model| model.info.id.as_str()),
        "asr_model_id": asr_model_resolved.info.id,
        "diarization_model_id": diarizer_model_resolved.map(|m| m.info.id.as_str()),
        "requested_speakers": num_speakers,
        "detected_speakers": detected_speakers,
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
        &segments,
    )?;

    let combined_warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join(" "))
    };
    Ok((version_id, combined_warning))
}

pub(super) fn transcribe_chunk(
    session: &mut impl Recognize,
    samples: &[f32],
) -> Result<Option<String>> {
    if samples.is_empty() {
        return Ok(None);
    }
    let sum_sq: f32 = samples.iter().map(|x| x * x).sum();
    let rms = (sum_sq / samples.len() as f32).sqrt();
    if rms < SILENCE_RMS_THRESHOLD {
        return Ok(None);
    }
    recognize_text(session, samples)
}

fn recognize_text(session: &mut impl Recognize, samples: &[f32]) -> Result<Option<String>> {
    let result = session.recognize(samples)?;
    let text = result.replace('\n', " ").trim().to_string();
    if text.is_empty() || text == "[BLANK_AUDIO]" || text == "(silence)" {
        return Ok(None);
    }
    Ok(Some(text))
}

fn check_cancelled(token: &CancelToken) -> Result<()> {
    if token.is_cancelled() {
        anyhow::bail!("re-transcription cancelled by user");
    }
    Ok(())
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
    use super::{assign_speaker_for_window, reconcile_speaker_count};
    use transcribe_cpp::SpeakerSegment;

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
                is_bundled: false,
                roles: vec!["asr".into()],
                max_speakers: None,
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
            || Ok(Some("hello".into())),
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
