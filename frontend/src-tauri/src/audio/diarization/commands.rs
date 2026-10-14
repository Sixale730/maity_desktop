use super::{control, models, repository, runtime, types::*, worker};
use crate::state::AppState;
use serde::Serialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::SystemTime,
};
use tauri::{AppHandle, Manager, Runtime, State};

#[derive(Serialize)]
pub struct ResultSummary {
    id: String,
    generation: i64,
}
#[derive(Serialize)]
pub struct Status {
    available: bool,
    unavailable_reason: Option<String>,
    model: models::ModelStatus,
    job: Option<Job>,
    result: Option<ResultSummary>,
}
type HashCache = HashMap<PathBuf, (u64, SystemTime, String)>;
static HASH_CACHE: OnceLock<Mutex<HashCache>> = OnceLock::new();
// Serialize enqueue preparation, never inference. Duplicate UI clicks must not
// cancel a generation that another invocation just created.
static START_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Cache only read-side polling. Enqueue and publish hash the complete file afresh.
async fn cached_audio_hash(path: &std::path::Path) -> Result<String, String> {
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|_| "missing_audio")?;
    let modified = metadata
        .modified()
        .map_err(|_| "audio_metadata_unavailable")?;
    let cache = HASH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((len, time, hash)) = cache
        .lock()
        .map_err(|_| "audio_metadata_unavailable")?
        .get(path)
    {
        if *len == metadata.len() && *time == modified {
            return Ok(hash.clone());
        }
    }
    let hash = models::hash_file(path).await?;
    let after = tokio::fs::metadata(path)
        .await
        .map_err(|_| "missing_audio")?;
    if after.len() != metadata.len() || after.modified().ok() != Some(modified) {
        return Err("stale_audio".into());
    }
    let mut guard = cache.lock().map_err(|_| "audio_metadata_unavailable")?;
    if guard.len() > 100 {
        guard.clear();
    }
    guard.insert(path.into(), (metadata.len(), modified, hash.clone()));
    Ok(hash)
}

async fn valid_result(
    pool: &sqlx::SqlitePool,
    user: &str,
    meeting: &str,
) -> Result<Option<DiarizationResult>, String> {
    let result = repository::get_result(pool, user, meeting).await?;
    if let Some(result) = &result {
        let input = repository::load_input(pool, user, meeting).await?;
        if input.transcript_fingerprint != result.transcript_fingerprint {
            return Ok(None);
        }
        if let Ok(audio) = worker::audio_path(&input) {
            if cached_audio_hash(&audio).await? != result.audio_fingerprint {
                return Ok(None);
            }
        } else if let Some(folder) = input.folder_path {
            // Preserve enrichment only when audio is absent. An existing invalid
            // path (e.g. a redirected channel file) is not ordinary retention.
            match tokio::fs::symlink_metadata(PathBuf::from(folder).join("audio.mp4")).await {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Ok(None),
            }
        } // Ordinary retention removes audio, not existing speaker labels.
    }
    Ok(result)
}

#[tauri::command]
pub async fn get_diarization_status<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    meeting_id: String,
) -> Result<Status, String> {
    let account = state.current_user_id.read().await;
    let user = account.as_deref().ok_or("not_authenticated")?;
    let input = repository::load_input(state.db_manager.pool(), user, &meeting_id).await?;
    let reason = if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("unsupported_platform".into())
    } else {
        runtime::helper_path(&app)
            .and_then(|_| worker::input_available(&input))
            .and_then(|_| worker::audio_path(&input).map(|_| ()))
            .err()
    };
    let result = valid_result(state.db_manager.pool(), user, &meeting_id)
        .await?
        .map(|r| ResultSummary {
            id: r.id,
            generation: r.generation,
        });
    Ok(Status {
        available: reason.is_none(),
        unavailable_reason: reason,
        model: models::status(&app).await?,
        job: repository::status(state.db_manager.pool(), user, &meeting_id).await?,
        result,
    })
}

#[tauri::command]
pub async fn install_diarization_models<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let account = state.current_user_id.read().await;
    if account.is_none() {
        return Err("not_authenticated".into());
    }
    models::start_install(app)
}

#[tauri::command]
pub async fn start_diarization<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    meeting_id: String,
    channels: String,
    reprocess: Option<bool>,
) -> Result<Job, String> {
    let _start = START_LOCK.lock().await;
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return Err("unsupported_platform".into());
    }
    if !matches!(channels.as_str(), "microphone" | "system" | "both") {
        return Err("invalid_channels".into());
    }
    runtime::helper_path(&app)?;
    let user = state.current_user_id().await.ok_or("not_authenticated")?;
    let input = repository::load_input(state.db_manager.pool(), &user, &meeting_id).await?;
    worker::input_available(&input)?;
    let reprocess = reprocess.unwrap_or(false);
    let config = models::config_fingerprint();
    if !reprocess {
        if let Some(job) = repository::status(state.db_manager.pool(), &user, &meeting_id).await? {
            if reusable_in_flight(&job, &channels, &input.transcript_fingerprint, &config) {
                let audio = worker::audio_path(&input)?;
                let fingerprint = models::hash_file(&audio).await?;
                if fingerprint == job.audio_fingerprint {
                    let account = state.current_user_id.read().await;
                    if account.as_deref() != Some(user.as_str()) {
                        return Err("account_changed".into());
                    }
                    if let Some(current) =
                        repository::status(state.db_manager.pool(), &user, &meeting_id).await?
                    {
                        if current.id == job.id {
                            return Ok(current);
                        }
                    }
                }
            }
        }
    }
    models::verify(&app).await?;
    // Explicit reruns terminate/reap the old reader before taking its lease.
    // Identical in-flight requests returned above, without waiting on inference.
    let lease = control::audio_mutation_lease(&meeting_id, "cancelled").await?;
    let input = repository::load_input(state.db_manager.pool(), &user, &meeting_id).await?;
    worker::input_available(&input)?;
    let audio = worker::audio_path(&input)?;
    let fingerprint = models::hash_file(&audio).await?;
    let account = state.current_user_id.read().await;
    if account.as_deref() != Some(user.as_str()) {
        return Err("account_changed".into());
    }
    let job = repository::enqueue(
        state.db_manager.pool(),
        EnqueueRequest {
            user_id: &user,
            meeting_id: &meeting_id,
            channels: &channels,
            audio_fingerprint: &fingerprint,
            transcript_fingerprint: &input.transcript_fingerprint,
            config_fingerprint: &config,
            reprocess,
        },
    )
    .await?;
    drop(account);
    drop(lease);
    worker::notify();
    Ok(job)
}

fn reusable_in_flight(job: &Job, channels: &str, transcript: &str, config: &str) -> bool {
    matches!(job.status.as_str(), "pending" | "processing")
        && job.channels == channels
        && job.transcript_fingerprint == transcript
        && job.config_fingerprint == config
}

#[tauri::command]
pub async fn cancel_diarization(
    state: State<'_, AppState>,
    meeting_id: String,
) -> Result<(), String> {
    {
        let account = state.current_user_id.read().await;
        let user = account.as_deref().ok_or("not_authenticated")?;
        repository::cancel(state.db_manager.pool(), user, &meeting_id).await?;
    }
    control::cancel_and_wait(Some(&meeting_id), "cancelled").await
}

#[tauri::command]
pub async fn get_diarization_result(
    state: State<'_, AppState>,
    meeting_id: String,
) -> Result<Option<DiarizationResult>, String> {
    let account = state.current_user_id.read().await;
    let user = account.as_deref().ok_or("not_authenticated")?;
    valid_result(state.db_manager.pool(), user, &meeting_id).await
}

#[tauri::command]
pub async fn rename_diarization_speaker(
    state: State<'_, AppState>,
    meeting_id: String,
    result_id: String,
    speaker_id: String,
    display_name: String,
) -> Result<(), String> {
    let account = state.current_user_id.read().await;
    let user = account.as_deref().ok_or("not_authenticated")?;
    if valid_result(state.db_manager.pool(), user, &meeting_id)
        .await?
        .map_or(true, |r| r.id != result_id)
    {
        return Err("stale_generation".into());
    }
    repository::rename(
        state.db_manager.pool(),
        user,
        &meeting_id,
        &result_id,
        &speaker_id,
        &display_name,
    )
    .await
}

#[tauri::command]
pub async fn get_diarization_audio_path<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    meeting_id: String,
) -> Result<Option<String>, String> {
    let account = state.current_user_id.read().await;
    let user = account.as_deref().ok_or("not_authenticated")?;
    let input = repository::load_input(state.db_manager.pool(), user, &meeting_id).await?;
    let Ok(audio) = worker::audio_path(&input) else {
        return Ok(None);
    };
    app.asset_protocol_scope()
        .allow_file(&audio)
        .map_err(|_| "audio_unavailable")?;
    Ok(Some(audio.to_string_lossy().into_owned()))
}
