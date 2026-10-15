use super::{alignment, control, models, repository, runtime, types::*};
use crate::{
    audio::{
        recording_phase::{self, RecordingPhase},
        transcription::batch::{
            presence,
            remote_config::{self, BatchMode},
        },
    },
    logging::mem_sampler,
    state::AppState,
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

static WAKE: Notify = Notify::const_new();
static STARTED: AtomicBool = AtomicBool::new(false);
pub fn notify() {
    WAKE.notify_one();
}

#[derive(Clone, serde::Serialize)]
struct StatusEvent<'a> {
    user_id: &'a str,
    meeting_id: &'a str,
    job_id: &'a str,
    generation: i64,
    state: &'a str,
    stage: &'a str,
}

async fn emit_stage<R: Runtime>(app: &AppHandle<R>, job: &Job, state: &str, stage: &str) {
    let Some(app_state) = app.try_state::<AppState>() else {
        return;
    };
    // Status is recoverable from SQLite. A queued account writer must never
    // delay native cancellation just to deliver a cosmetic progress event.
    let Ok(account) = app_state.current_user_id.try_read() else {
        return;
    };
    if account.as_deref() != Some(job.user_id.as_str()) {
        return;
    }
    let _ = app.emit(
        crate::events::DIARIZATION_STATUS,
        StatusEvent {
            user_id: &job.user_id,
            meeting_id: &job.meeting_id,
            job_id: &job.id,
            generation: job.generation,
            state,
            stage,
        },
    );
}

pub fn audio_path(input: &MeetingInput) -> Result<PathBuf, String> {
    let folder = PathBuf::from(input.folder_path.as_ref().ok_or("missing_audio")?);
    let root = folder.canonicalize().map_err(|_| "missing_audio")?;
    let audio = folder
        .join("audio.mp4")
        .canonicalize()
        .map_err(|_| "missing_audio")?;
    if audio.parent() != Some(root.as_path()) || !audio.is_file() {
        return Err("missing_audio".into());
    }
    Ok(audio)
}
pub fn input_available(input: &MeetingInput) -> Result<(), String> {
    if input.transcripts.is_empty() {
        return Err("transcript_unavailable".into());
    }
    if input
        .transcripts
        .iter()
        .any(|r| Channel::from_source(r.source_type.as_deref()).is_none())
    {
        return Err("unavailable_channel_mapping".into());
    }
    Ok(())
}
async fn asr_backlog(pool: &sqlx::SqlitePool, user: &str) -> bool {
    sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM batch_transcription_queue WHERE user_id=? AND status IN ('pending','processing'))")
        .bind(user).fetch_one(pool).await.unwrap_or(true)
}
fn memory_gate(loading: bool) -> Option<&'static str> {
    let cfg = remote_config::current();
    let mode = remote_config::person_mode().unwrap_or(cfg.mode);
    if mode == BatchMode::Off {
        return Some("waiting_resources");
    }
    let away = presence::user_away(false);
    if mode == BatchMode::AwayOnly && !away {
        return Some("user_returned");
    }
    let pressure = mem_sampler::pressure_level();
    if pressure >= mem_sampler::PressureLevel::Critical
        || (!away && pressure >= mem_sampler::PressureLevel::Elevated)
    {
        return Some("memory_pressure");
    }
    let Some((sample, age)) = mem_sampler::last_sample() else {
        return Some("waiting_resources");
    };
    if age > cfg.stale_sample_s {
        return Some("waiting_resources");
    }
    if sample.sys_avail_mb
        < if loading {
            1024 + cfg.floor_mb.max(512)
        } else {
            cfg.floor_mb.max(512)
        }
    {
        return Some("memory_pressure");
    }
    if loading && sample.cpu_pct > cfg.cpu_max_pct {
        return Some("waiting_resources");
    }
    None
}
pub async fn interrupt_reason<R: Runtime>(app: &AppHandle<R>, job: &Job) -> Option<String> {
    if recording_phase::current_phase() != RecordingPhase::Idle {
        return Some("recording_active".into());
    }
    let Some(state) = app.try_state::<AppState>() else {
        return Some("account_changed".into());
    };
    if state.current_user_id().await.as_deref() != Some(&job.user_id) {
        return Some("account_changed".into());
    }
    if control::asr_pending() || asr_backlog(state.db_manager.pool(), &job.user_id).await {
        return Some("asr_pending".into());
    }
    if let Some(reason) = memory_gate(false) {
        return Some(reason.into());
    }
    match repository::status(state.db_manager.pool(), &job.user_id, &job.meeting_id).await {
        Ok(Some(current)) if current.id == job.id && current.status == "processing" => None,
        _ => Some("cancelled".into()),
    }
}

pub fn spawn<R: Runtime>(app: AppHandle<R>) {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64"))
        || STARTED.swap(true, Ordering::AcqRel)
    {
        return;
    }
    tauri::async_runtime::spawn(async move {
        clean_abandoned_temp(&app).await;
        let mut recovered = HashSet::new();
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {_ = interval.tick()=>{},_ = WAKE.notified()=>{}}
            let Some(state) = app.try_state::<AppState>() else {
                continue;
            };
            let Some(user) = state.current_user_id().await else {
                continue;
            };
            let pool = state.db_manager.pool().clone();
            drop(state);
            if !recovered.contains(&user) {
                if repository::recover(&pool, &user).await.is_err() {
                    continue;
                }
                recovered.insert(user.clone());
            }
            if let Err(reason) = process_next(&app, &pool, &user).await {
                log::warn!("[diarization] worker outcome={}", reason);
            }
        }
    });
}

async fn process_next<R: Runtime>(
    app: &AppHandle<R>,
    pool: &sqlx::SqlitePool,
    user: &str,
) -> Result<(), String> {
    let Some(job) = repository::next_pending(pool, user).await? else {
        return Ok(());
    };
    if recording_phase::current_phase() != RecordingPhase::Idle {
        repository::defer(pool, user, &job.id, "recording_active").await?;
        return Ok(());
    }
    if asr_backlog(pool, user).await {
        repository::defer(pool, user, &job.id, "asr_pending").await?;
        return Ok(());
    }
    let Some(_permit) = control::try_diarization() else {
        return Ok(());
    };
    let active = control::ActiveGuard::new(&job.meeting_id);
    let _audio_lease = tokio::select! {
        biased;
        _=active.cancel.cancelled()=>return Ok(()),
        lease=control::audio_lease(&job.meeting_id)=>lease,
    };
    if control::audio_blocked(&job.meeting_id)
        || active.cancel.is_cancelled()
        || recording_phase::current_phase() != RecordingPhase::Idle
        || control::asr_pending()
    {
        return Ok(());
    }
    // Free the existing idle ASR model before judging the extra model's headroom.
    let _ = crate::audio::transcription::engine::unload_stt(app, "diarization").await;
    // Model unloading has side effects and must finish rather than be dropped
    // midway. Recheck signals before any new decoding/model work or DB claim.
    if active.cancel.is_cancelled()
        || recording_phase::current_phase() != RecordingPhase::Idle
        || control::asr_pending()
    {
        return Ok(());
    }
    if let Some(reason) = memory_gate(true) {
        repository::defer(pool, user, &job.id, reason).await?;
        return Ok(());
    }
    let Some(state) = app.try_state::<AppState>() else {
        return Ok(());
    };
    let account = tokio::select! {
        biased;
        _=active.cancel.cancelled()=>return Ok(()),
        account=state.current_user_id.read()=>account,
    };
    if account.as_deref() != Some(user) {
        return Ok(());
    }
    if !repository::claim(pool, user, &job.id).await? {
        return Ok(());
    }
    drop(account);
    drop(state);
    emit_stage(app, &job, "processing", "validating").await;
    let start = Instant::now();
    let result = execute(app, pool, &job, &active.cancel).await;
    // Native processes have been reaped and private PCM cleanup completed.
    // Release readers/inference before unrelated status DB writes or events.
    let was_cancelled = active.cancel.is_cancelled();
    let cancellation_reason = active.reason();
    drop(active);
    drop(_audio_lease);
    drop(_permit);
    let outcome = match result {
        Ok(()) => "done".to_string(),
        Err(mut reason) => {
            if reason == "cancelled" && was_cancelled {
                reason = cancellation_reason;
            }
            match reason.as_str() {
                "cancelled" => {
                    let _ = repository::cancel_job(pool, user, &job.id).await;
                }
                "recording_active" | "asr_pending" | "asr_priority" | "memory_pressure"
                | "waiting_resources" | "user_returned" | "account_changed" => {
                    let _ = repository::defer(
                        pool,
                        user,
                        &job.id,
                        if reason == "asr_priority" {
                            "asr_pending"
                        } else {
                            &reason
                        },
                    )
                    .await;
                }
                "missing_audio"
                | "audio_unavailable"
                | "unsupported_duration"
                | "unavailable_channel_mapping"
                | "channel_mapping_unavailable"
                | "stale_audio"
                | "stale_transcript"
                | "stale_config"
                | "models_missing_or_corrupt"
                | "helper_unavailable" => {
                    let _ = repository::skip(
                        pool,
                        user,
                        &job.id,
                        match reason.as_str() {
                            "audio_unavailable" => "missing_audio",
                            "channel_mapping_unavailable" => "unavailable_channel_mapping",
                            "models_missing_or_corrupt" => "model_corrupt",
                            other => other,
                        },
                    )
                    .await;
                }
                "invalid_helper_duration"
                | "invalid_helper_identity"
                | "invalid_helper_output"
                | "invalid_channel_duration"
                | "protocol_error"
                | "invalid_output"
                | "process_output_limit" => {
                    // Repeating deterministic validation failures with unchanged
                    // audio/model/config cannot repair them. Preserve the code
                    // and wait for an explicit retry instead of burning CPU.
                    let _ = repository::fail(pool, user, &job.id, &reason).await;
                }
                _ => {
                    let _ = repository::fail(
                        pool,
                        user,
                        &job.id,
                        if reason == "process_timeout" {
                            "watchdog_timeout"
                        } else {
                            "helper_failed"
                        },
                    )
                    .await;
                }
            }
            reason
        }
    };
    log::info!(
        "[diarization] outcome={} wall_ms={}",
        outcome,
        start.elapsed().as_millis()
    );
    if let Ok(Some(current)) = repository::status(pool, user, &job.meeting_id).await {
        emit_stage(app, &current, &current.status, "idle").await;
    }
    Ok(())
}

async fn execute<R: Runtime>(
    app: &AppHandle<R>,
    pool: &sqlx::SqlitePool,
    job: &Job,
    cancel: &CancellationToken,
) -> Result<(), String> {
    // Pending/crash-recovered jobs retain their enqueue-time provenance. Do not
    // run a new helper/configuration and publish it under the previous hash.
    models::require_current_config(&job.config_fingerprint)?;
    let started = Instant::now();
    let input = tokio::select! {
        biased;
        _=cancel.cancelled()=>return Err("cancelled".into()),
        input=repository::load_input(pool,&job.user_id,&job.meeting_id)=>input?,
    };
    input_available(&input)?;
    if input.transcript_fingerprint != job.transcript_fingerprint {
        return Err("stale_transcript".into());
    }
    let audio = audio_path(&input)?;
    // A recording/ASR waiter may have appeared immediately before registration.
    // Check it before hashing a long recording or loading/verifying weights.
    let interrupted = tokio::select! {
        biased;
        _=cancel.cancelled()=>return Err("cancelled".into()),
        reason=interrupt_reason(app,job)=>reason,
    };
    if let Some(reason) = interrupted {
        return Err(reason);
    }
    let initial_hash = tokio::select! {_ = cancel.cancelled()=>return Err("cancelled".into()),r=models::hash_file(&audio)=>r?};
    if initial_hash != job.audio_fingerprint {
        return Err("stale_audio".into());
    }
    let model_dir = tokio::select! {_ = cancel.cancelled()=>return Err("cancelled".into()),r=models::verify(app)=>r?};
    let interrupted = tokio::select! {
        biased;
        _=cancel.cancelled()=>return Err("cancelled".into()),
        reason=interrupt_reason(app,job)=>reason,
    };
    if let Some(reason) = interrupted {
        return Err(reason);
    }
    let duration = runtime::probe(app, &audio, job, cancel).await?;
    let budget = Duration::from_secs_f64(duration.max(120.0));
    let deadline = tokio::time::Instant::now() + budget;
    let temp = create_temp(app).await?;
    // Each child gets the remaining shared budget and reaps itself on expiry.
    // Dropping an outer timeout future would skip process and temporary-file cleanup.
    let remaining = || {
        deadline
            .checked_duration_since(tokio::time::Instant::now())
            .ok_or_else(|| "process_timeout".to_string())
    };
    let result = async {
        let channels = match job.channels.as_str() {
            "microphone" => vec![Channel::Microphone],
            "system" => vec![Channel::System],
            "both" => vec![Channel::Microphone, Channel::System],
            _ => return Err("invalid_channels".into()),
        };
        let mut outputs = Vec::new();
        for channel in channels {
            let wav = temp.join(format!("{}.wav", channel.as_str()));
            emit_stage(app, job, "processing", "decoding").await;
            runtime::decode(app, &audio, &wav, channel, job, cancel, remaining()?).await?;
            emit_stage(app, job, "processing", "inference").await;
            outputs.push(
                runtime::infer(app, &wav, &model_dir, channel, job, cancel, remaining()?).await?,
            );
            tokio::fs::remove_file(&wav)
                .await
                .map_err(|_| "temp_cleanup_failed")?;
        }
        let decoded_duration = alignment::validated_channel_duration(&outputs)?;
        emit_stage(app, job, "processing", "aligning").await;
        let enrichment = alignment::normalize_and_align(
            &job.meeting_id,
            job.generation,
            &outputs,
            &input.transcripts,
        )?;
        log::info!(
            "[diarization] audio_s={:.3} speakers={} turns={} rtf={:.3}",
            decoded_duration,
            enrichment.speakers.len(),
            enrichment.turns.len(),
            started.elapsed().as_secs_f64() / decoded_duration,
        );
        let current_hash = tokio::select! {
            _=cancel.cancelled()=>return Err("cancelled".into()),
            _=tokio::time::sleep_until(deadline)=>return Err("process_timeout".into()),
            result=models::hash_file(&audio)=>result?,
        };
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let state = app.try_state::<AppState>().ok_or("account_changed")?;
        let account = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Err("cancelled".into()),
            _=tokio::time::sleep_until(deadline)=>return Err("process_timeout".into()),
            account=state.current_user_id.read()=>account,
        };
        if account.as_deref() != Some(job.user_id.as_str()) {
            return Err("account_changed".into());
        }
        let pack = models::manifest()?;
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        remaining()?;
        // Once publication begins, let the atomic SQLite commit finish. Dropping
        // its future after dispatching COMMIT would make completion ambiguous.
        repository::publish(
            pool,
            &job.user_id,
            job,
            &enrichment,
            &pack.engine_version,
            &pack.id,
            decoded_duration,
            &current_hash,
        )
        .await
    }
    .await;
    // Only this generated directory is removed, never the recording folder.
    let _ = tokio::fs::remove_dir_all(&temp).await;
    result
}

async fn temp_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let local = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "temp_unavailable")?;
    tokio::fs::create_dir_all(&local)
        .await
        .map_err(|_| "temp_unavailable")?;
    let local = local.canonicalize().map_err(|_| "temp_unavailable")?;
    let base = local.join("diarization-jobs");
    tokio::fs::create_dir_all(&base)
        .await
        .map_err(|_| "temp_unavailable")?;
    let metadata = tokio::fs::symlink_metadata(&base)
        .await
        .map_err(|_| "temp_unavailable")?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("temp_unavailable".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("temp_unavailable".into());
        }
    }
    let resolved = base.canonicalize().map_err(|_| "temp_unavailable")?;
    if resolved != base {
        return Err("temp_unavailable".into());
    }
    Ok(resolved)
}

async fn create_temp<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let base = temp_root(app).await?;
    let temp = base.join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir(&temp)
        .await
        .map_err(|_| "disk_full")?;
    Ok(temp)
}

async fn clean_abandoned_temp<R: Runtime>(app: &AppHandle<R>) {
    let Ok(base) = temp_root(app).await else {
        return;
    };
    let Ok(mut entries) = tokio::fs::read_dir(&base).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if uuid::Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err() {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = tokio::fs::symlink_metadata(&path).await else {
            continue;
        };
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                continue;
            }
        }
        if path.canonicalize().ok().as_deref().and_then(|p| p.parent()) != Some(base.as_path()) {
            continue;
        }
        let _ = tokio::fs::remove_dir_all(path).await;
    }
}
