// audio/transcription/batch/planner.rs
//
// Planificador HÍBRIDO de la transcripción por lote (F2): decide CUÁNDO correr
// los jobs de `batch_transcription_queue` — al cerrar el segmento si hay
// memoria/CPU libre (política #22), y si no, difiere (reintento cada 5 min,
// drenaje a fin de jornada, o el siguiente arranque). Nunca pierde audio: un
// job que no puede correr simplemente espera.
//
// **Tarea propia** arrancada en `lib.rs` junto a `audio_retention` (mismo
// criterio: el tick del scheduler solo corre con jornada habilitada, el worker
// de cloud_sync se gatea por sesión, y el `mem_sampler` no debe cargar con
// trabajo ajeno a su timing).
//
// **Single-flight**: este loop es el ÚNICO consumidor de `pending` (y el
// `claim` del repo es un mutex por fila) — jamás dos jobs de lote a la vez.
//
// **Recuperación de huérfanos** (`recover_orphans`): al arranque Y en cada
// despertar del loop, antes de `process_queue`. La fila VIVA se distingue por
// `process_id` + fase (`is_orphan`), NO por "¿hay grabación activa?": con
// jornada + arranque automático con Windows SIEMPRE hay grabación a los 120 s,
// y posponer la pasada entera dejaba el segmento del día anterior en
// `recording` para siempre, invisible en la UI (2026-09-11).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use log::{info, warn};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::Notify;

use crate::audio::recording_phase::{self, RecordingPhase};
use crate::database::repositories::batch_queue::{BatchQueueRepository, QueueStats};
use crate::logging::telemetry::status::TelemetryStatus;
use crate::logging::mem_sampler::{self, PressureLevel};

use super::remote_config::{self, BatchMode, EffectiveTuning};
use super::transcriber::{transcribe_folder, BatchError, JobOptions};

// Los pisos de memoria y el tope de CPU ya NO son constantes de este módulo
// (hotfix 0.2.64): viven en `remote_config::EffectiveTuning` — defaults
// compilados = la garantía (`floor_mb` 512, `footprint_mb` 900,
// `away_floor_mb` 900, `cpu_max_pct` 80), afinables por `desktop_batch_tuning`.
// El antiguo `BATCH_HEADROOM_MB = 1800` asumía un pico de ~1.3 GB que no
// apareció al medir (740 MB cargado, 865 MB al inferir).

/// Reintentos por job antes de `failed` (el audio queda en disco).
const MAX_ATTEMPTS: i64 = 5;
/// Pista libre al arranque: `autoRecoverAll` y la init de motores van primero
/// (mismo delay que `audio_retention`).
const STARTUP_DELAY: Duration = Duration::from_secs(120);
/// Tick de reintento cuando el gate difirió o llegó un fallo transitorio.
const RETRY_TICK: Duration = Duration::from_secs(5 * 60);

static NOTIFY: LazyLock<Notify> = LazyLock::new(Notify::new);
/// Modo drenaje: procesar hasta vaciar con el gate RELAJADO (tolera presión
/// `Elevated`), nunca sin gate: el piso de memoria, la CPU, `Critical` y la
/// espera al arrancar/reanudar siguen difiriendo (invariante "el drenaje solo
/// relaja", test `drain_solo_relaja`). Lo piden el cierre de jornada (F3) y el
/// arranque con backlog.
static DRAIN: AtomicBool = AtomicBool::new(false);
/// Instante en que arrancó `run()`: base de la espera `startup_wait_s`.
static PLANNER_STARTED: OnceLock<Instant> = OnceLock::new();
/// Latch del evento `stt.batch_deferred`: una fila por episodio de deferral
/// (misma razón consecutiva no re-emite), no una por tick.
static DEFER_LATCH: Mutex<Option<&'static str>> = Mutex::new(None);
/// Último atraso de la cola (lo leen los latidos de salud sin consultar la DB).
static QUEUE_STATS: Mutex<Option<QueueStats>> = Mutex::new(None);

/// Snapshot del atraso de la cola, refrescado tras cada pasada y cada tick.
/// `None` hasta la primera lectura.
pub(crate) fn queue_stats_snapshot() -> Option<QueueStats> {
    QUEUE_STATS.lock().ok().and_then(|g| *g)
}

async fn refresh_queue_stats(pool: &sqlx::SqlitePool) {
    match BatchQueueRepository::queue_stats(pool).await {
        Ok(stats) => {
            if let Ok(mut g) = QUEUE_STATS.lock() {
                *g = Some(stats);
            }
        }
        Err(e) => warn!("[batch-planner] queue_stats falló: {}", e),
    }
}

/// Señal "hay un job nuevo en pending" (la llaman los disparadores de F3).
pub fn notify_enqueued() {
    NOTIFY.notify_one();
}

/// Señal de drenaje (fin de jornada / arranque con backlog).
pub fn request_drain() {
    DRAIN.store(true, Ordering::SeqCst);
    NOTIFY.notify_one();
}

// ────────────────────────────────────────────────────────────────────────────
// Gate híbrido — política PURA, tabulada en tests
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub(crate) struct GateInputs {
    pub pressure: PressureLevel,
    /// `None` antes del primer tick del sampler: fail-open con RAM ≥
    /// `low_ram_gb`; con menos, `Defer("no_sample")`.
    pub sys_avail_mb: Option<u64>,
    /// CPU del SISTEMA (0-100), incluida la de Maity.
    pub cpu_pct: Option<f32>,
    /// CPU de Maity normalizada ×nb_cpus (100 % = UN core; `MemSample`).
    pub proc_cpu_pct: Option<f32>,
    /// Con el modelo residente el piso exigido baja (no hay pico de carga).
    pub model_loaded: bool,
    /// Fase de grabación distinta de `Idle`.
    pub recording_active: bool,
    /// `true` = la grabación activa es streaming (consume el motor).
    pub recording_uses_stt: bool,
    pub drain: bool,
    /// La persona no está frente a la PC (`presence::user_away`): sin entrada ni
    /// voz ≥10 min. Elige la rama `Away` (piso propio, tolera `Elevated`).
    pub user_away: bool,
    /// RAM total de la PC (`HardwareProfile.memory_gb`). Decide la espera al
    /// arrancar y el trato de "sin muestra" (no el tier: con CUDA, 8 GB es
    /// `Medium`).
    pub memory_gb: u8,
    /// Hilos LÓGICOS (`HardwareProfile.cpu_cores`): normaliza `proc_cpu_pct`.
    pub cpu_cores: u8,
    /// Desde que arrancó el planner.
    pub since_start: Duration,
    /// Desde la última reanudación del SO (`lifecycle::since_last_resume`).
    pub since_resume: Option<Duration>,
    /// Edad de la muestra del sampler (s).
    pub sample_age_s: Option<u64>,
    /// El job es de una grabación manual (alguien la espera).
    pub trigger_manual: bool,
    pub tuning: EffectiveTuning,
    /// Modo por persona (RPC); `None` = manda `tuning.mode`.
    pub person_mode: Option<BatchMode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateDecision {
    Go,
    /// Razón para `stt.batch_deferred`.
    Defer(&'static str),
}

/// Rama del gate que rige el job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateBranch {
    /// Persona presente, sin drenaje: el gate más estricto.
    Normal,
    /// Persona ausente (y el modo no es `Off`): piso relajado
    /// `away_floor_mb`, tolera `Elevated`; el job aborta si la persona vuelve.
    Away,
    /// Drenaje (fin de jornada / backlog al arranque): mismo piso que
    /// `Normal`, tolera `Elevated`.
    Drain,
}

impl GateBranch {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            GateBranch::Normal => "normal",
            GateBranch::Away => "away",
            GateBranch::Drain => "drain",
        }
    }
}

/// Modo efectivo: el de la persona manda sobre el del tier.
fn effective_mode(i: &GateInputs) -> BatchMode {
    i.person_mode.unwrap_or(i.tuning.mode)
}

/// Pura. `Away` si la persona no está (y el modo no es `Off`); si no `Drain`
/// si hay drenaje; si no `Normal`.
pub(crate) fn branch(i: &GateInputs) -> GateBranch {
    if i.user_away && effective_mode(i) != BatchMode::Off {
        GateBranch::Away
    } else if i.drain {
        GateBranch::Drain
    } else {
        GateBranch::Normal
    }
}

/// Pura. CPU del sistema SIN la de Maity: `cpu_pct − proc_cpu_pct / cpu_cores`
/// (saturando en 0). Así el propio lote no se difiere a sí mismo a media
/// pasada. `None` sin muestra de CPU del sistema.
pub(crate) fn effective_cpu_pct(i: &GateInputs) -> Option<f32> {
    let sys = i.cpu_pct?;
    let own = i.proc_cpu_pct.unwrap_or(0.0).max(0.0) / f32::from(i.cpu_cores.max(1));
    Some((sys - own).max(0.0))
}

/// Pura. Piso de memoria de la rama: `Normal`/`Drain` exigen `footprint_mb +
/// floor_mb` en frío (1412 con los defaults) y `floor_mb` (512) con el modelo
/// residente; `Away` exige `away_floor_mb` (900). Devuelve `(piso, razón)`.
pub(crate) fn memory_floor(i: &GateInputs, b: GateBranch) -> (u64, &'static str) {
    let t = &i.tuning;
    match b {
        GateBranch::Away => (t.away_floor_mb, "away_floor"),
        GateBranch::Normal | GateBranch::Drain => {
            if i.model_loaded {
                (t.floor_mb, "floor")
            } else {
                (t.footprint_mb.saturating_add(t.floor_mb), "floor")
            }
        }
    }
}

/// Decisión de tomar (o no) el siguiente job. Política PURA (hotfix 0.2.64,
/// AC-2), en este orden:
///
/// 1. Grabación STREAMING activa ⇒ `streaming_active`, en toda rama.
/// 2. Modo efectivo (`person_mode` ← `tuning.mode`): `Off` ⇒ `mode_off` para
///    todo, manuales incluidos; `AwayOnly` ⇒ `mode_away_only` fuera de la rama
///    `Away`, salvo manuales.
/// 3. RAM < `low_ram_gb` (12) y job NO manual: `startup_wait` si el planner
///    arrancó o el SO reanudó hace < `startup_wait_s`; `no_sample` sin muestra
///    de memoria; `stale_sample` con muestra más vieja que `stale_sample_s`.
///    Con RAM ≥ 12 GB, sin muestra sigue siendo fail-open.
/// 4. Presión: `Critical` difiere en toda rama; `Elevated` solo en `Normal`.
/// 5. Piso de memoria de la rama (`memory_floor`): `floor` / `away_floor`.
///    Los manuales siguen el piso de su rama.
/// 6. CPU sin la propia (`effective_cpu_pct`) > `cpu_max_pct` ⇒ `cpu`, en
///    TODA rama (drenaje incluido).
///
/// Invariante: con la persona presente, si `Normal` deja pasar, `Drain`
/// también ("el drenaje solo relaja, nunca endurece").
pub(crate) fn gate(i: &GateInputs) -> GateDecision {
    if i.recording_active && i.recording_uses_stt {
        return GateDecision::Defer("streaming_active");
    }
    let b = branch(i);
    match effective_mode(i) {
        BatchMode::Off => return GateDecision::Defer("mode_off"),
        BatchMode::AwayOnly if b != GateBranch::Away && !i.trigger_manual => {
            return GateDecision::Defer("mode_away_only");
        }
        _ => {}
    }
    let t = &i.tuning;
    if i.memory_gb < t.low_ram_gb && !i.trigger_manual {
        let wait = Duration::from_secs(t.startup_wait_s);
        if i.since_start < wait || i.since_resume.is_some_and(|d| d < wait) {
            return GateDecision::Defer("startup_wait");
        }
        if i.sys_avail_mb.is_none() {
            return GateDecision::Defer("no_sample");
        }
        if i.sample_age_s.is_some_and(|age| age > t.stale_sample_s) {
            return GateDecision::Defer("stale_sample");
        }
    }
    if i.pressure >= PressureLevel::Critical
        || (i.pressure > PressureLevel::Normal && b == GateBranch::Normal)
    {
        return GateDecision::Defer("pressure");
    }
    if let Some(avail) = i.sys_avail_mb {
        let (floor, reason) = memory_floor(i, b);
        if avail < floor {
            return GateDecision::Defer(reason);
        }
    }
    if let Some(cpu) = effective_cpu_pct(i) {
        if cpu > t.cpu_max_pct {
            return GateDecision::Defer("cpu");
        }
    }
    GateDecision::Go
}

/// Qué hacer al diferir (AC-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeferActions {
    /// Apagar el drenaje: `Critical` en pleno drenaje o espera al
    /// arrancar/reanudar (el tick de 5 min lo retoma con el gate normal).
    pub clear_drain: bool,
    /// Soltar el modelo residente: diferir con el modelo cargado lo dejaba
    /// ocupando ~740 MB toda la jornada en las PCs que difieren por memoria.
    pub unload_model: bool,
}

/// Pura. Acciones de la rama `Defer` de `process_queue`.
pub(crate) fn defer_actions(reason: &str, drain: bool, model_loaded: bool) -> DeferActions {
    DeferActions {
        clear_drain: drain && (reason == "pressure" || reason == "startup_wait"),
        unload_model: model_loaded,
    }
}

/// Pura. Etiqueta aditiva `deferred` del evento de estado de un job manual
/// diferido (la UI muestra "se transcribirá cuando haya memoria").
pub(crate) fn deferred_label(reason: &str) -> Option<&'static str> {
    match reason {
        "floor" | "away_floor" | "pressure" | "no_sample" | "stale_sample" => Some("memory"),
        "cpu" => Some("cpu"),
        "mode_off" | "mode_away_only" => Some("mode_off"),
        _ => None,
    }
}

/// Pura. Fuera del drenaje una pasada procesa a lo sumo `max` jobs.
pub(crate) fn should_stop_pass(processed: usize, drain: bool, max: usize) -> bool {
    !drain && processed >= max
}

/// Pura. Un segmento de jornada (`rotation`/`auto_close`) más corto que
/// `min_secs` se descarta SIN cargar el modelo: jamás llegaría a
/// `MIN_SEGMENT_WORDS`. `None` (duración desconocida) y `manual` ⇒ `false`.
pub(crate) fn short_segment_discard(
    trigger_kind: &str,
    duration_secs: Option<f64>,
    min_secs: f64,
) -> bool {
    matches!(trigger_kind, "rotation" | "auto_close") && duration_secs.is_some_and(|d| d < min_secs)
}

/// Duración del segmento desde `metadata.json.duration_seconds` (sin decodificar
/// el audio). `None` si falta o es ilegible.
pub(crate) fn read_segment_duration(folder_path: &str) -> Option<f64> {
    let meta = Path::new(folder_path).join("metadata.json");
    std::fs::read_to_string(&meta)
        .ok()
        .and_then(|c| serde_json::from_str::<serde_json::Value>(&c).ok())
        .and_then(|v| v.get("duration_seconds").and_then(|d| d.as_f64()))
        .filter(|d| d.is_finite() && *d >= 0.0)
}

// ────────────────────────────────────────────────────────────────────────────
// Huérfanos — clasificación y orden de recuperación PUROS, tabulados en tests
// ────────────────────────────────────────────────────────────────────────────

/// ¿Es huérfana una fila `recording`? Invariante: una fila `recording`
/// pertenece al PROCESO que la escribió (`process_id` = `process_session_id()`
/// sellado en `upsert_recording`). Es huérfana si ese proceso no somos nosotros
/// (murió con la grabación abierta: corte de luz, kill, crash) o si somos
/// nosotros pero la fase ya es `Idle` (el stop falló antes de `mark_pending`,
/// `recording_lifecycle.rs`; nadie la escribe ya). `row_pid == None` = fila de
/// un build anterior a la columna: siempre ajena, porque dos procesos jamás
/// comparten esta DB (single-instance + AppData por canal).
///
/// Por qué la fila VIVA nunca califica: se inserta DESPUÉS de
/// `start_gate.commit()` (`recording_helpers.rs`), así que si aparece en el
/// SELECT, la fase leída DESPUÉS del SELECT ya no es `Idle`; y `mark_pending`
/// precede estrictamente a `drop(stop_gate)` en el stop, así que en `Idle` no
/// existe ninguna fila `recording` legítima. En la rotación (finalize de hasta
/// 300 s, fase `Stopping`) la fila del segmento que se cierra lleva NUESTRO
/// pid → se salta. Sin comparar carpetas (la del segmento que se cierra ya no
/// es la activa) y sin reloj (un ajuste NTP tras un corte de luz no puede
/// volver "huérfana" a la fila viva). Un falso negativo solo espera al
/// siguiente despertar; toda mutación conserva `AND status='recording'`.
pub(crate) fn is_orphan(row_pid: Option<&str>, my_pid: &str, phase_idle: bool) -> bool {
    row_pid != Some(my_pid) || phase_idle
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryAction {
    /// Carpeta desaparecida → `failed` permanente (`folder_missing`).
    FolderMissing,
    /// Hay `.checkpoints/*.mp4`: re-fusionar SIEMPRE. Un `audio.mp4` presente
    /// puede estar truncado (corte de luz a mitad del concat de `finalize()`,
    /// que escribe in-place y solo borra `.checkpoints/` al terminar);
    /// `concat_args` lleva `-y`, así que sobreescribe.
    Merge,
    /// Sin checkpoints y con `audio.mp4`: el finalize completó y la app murió
    /// después → listo para transcribir.
    AlreadyMerged,
    /// Ni checkpoints ni audio → `failed` permanente (`recovery_none`).
    Nothing,
}

/// Orden checkpoints-first. Antes se confiaba en "existe `audio.mp4` ⇒ ya
/// fusionado", y un mp4 sin header quemaba los 5 intentos de transcripción.
pub(crate) fn recovery_action(
    folder_exists: bool,
    has_checkpoints: bool,
    has_audio: bool,
) -> RecoveryAction {
    if !folder_exists {
        return RecoveryAction::FolderMissing;
    }
    if has_checkpoints {
        return RecoveryAction::Merge;
    }
    if has_audio {
        return RecoveryAction::AlreadyMerged;
    }
    RecoveryAction::Nothing
}

// ────────────────────────────────────────────────────────────────────────────
// Tarea
// ────────────────────────────────────────────────────────────────────────────

pub fn spawn<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        run(app).await;
    });
}

/// Reintentos cortos si el pool de SQLite aún no está al arrancar.
const STARTUP_POOL_RETRIES: u32 = 10;
const STARTUP_POOL_RETRY_DELAY: Duration = Duration::from_secs(3);

/// Cada cuánto se relee `desktop_batch_tuning` + el modo por persona. El loop
/// despierta al menos cada `RETRY_TICK`, así que la cadencia real es 60–65 min.
const TUNING_REFRESH_EVERY: Duration = Duration::from_secs(60 * 60);

/// Pura: ¿toca releer la config remota?
fn tuning_refresh_due(since_last_refresh: Duration) -> bool {
    since_last_refresh >= TUNING_REFRESH_EVERY
}

/// Relee la config remota en una task APARTE: una red lenta (o un refresh de
/// token) nunca bloquea una pasada; mientras tanto rige el valor cacheado.
fn spawn_tuning_refresh<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        remote_config::refresh(&app).await;
    });
}

async fn run<R: Runtime>(app: AppHandle<R>) {
    let _ = PLANNER_STARTED.set(Instant::now());
    // Último tuning conocido (caché local) ANTES de cualquier decisión: sin red
    // ni caché rige la garantía compilada (`EffectiveTuning::default()`).
    remote_config::init_from_store(&app);
    // Recuperación ANTES de la pista libre (hotfix 0.2.64): un `processing`
    // abandonado debe dejar de bloquear la actualización de la Store
    // (`store_update.rs::may_apply` rehúsa con `batch_processing`) desde el
    // primer segundo, no a los 120 s — y cuenta intento, así un job que tumba
    // la app termina en `failed` en vez de repetirse en cada arranque.
    startup_recovery(&app).await;
    tokio::time::sleep(STARTUP_DELAY).await;
    // Config remota tras la pista libre (la sesión nativa ya se sembró).
    spawn_tuning_refresh(&app);
    let mut last_tuning_refresh = Instant::now();
    // El drenaje por backlog se pide igual que antes (tras la pista libre, con
    // la sesión ya restaurada), pero queda SUJETO al gate: en RAM < 12 GB la
    // espera `startup_wait` lo difiere y lo apaga (`defer_actions`).
    request_drain_if_backlog(&app).await;
    loop {
        tokio::select! {
            _ = NOTIFY.notified() => {}
            _ = tokio::time::sleep(RETRY_TICK) => {}
        }
        if tuning_refresh_due(last_tuning_refresh.elapsed()) {
            spawn_tuning_refresh(&app);
            last_tuning_refresh = Instant::now();
        }
        // Huérfanos primero (barato: un SELECT casi siempre vacío): así una
        // pasada perdida al arranque (pool no listo, error de DB) se reintenta,
        // y se reclaman filas del propio proceso cuyo stop falló. Misma task
        // que `process_queue`: el single-flight se conserva.
        if let Some(pool) = db_pool(&app) {
            recover_orphans(&pool).await;
            refresh_queue_stats(&pool).await;
        }
        process_queue(&app).await;
    }
}

fn db_pool<R: Runtime>(app: &AppHandle<R>) -> Option<sqlx::SqlitePool> {
    let state = app.try_state::<crate::state::AppState>()?;
    Some(state.db_manager.pool().clone())
}

async fn current_user<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let state = app.try_state::<crate::state::AppState>()?;
    state.current_user_id().await
}

/// Arranque: `processing` abandonado → `pending` contando UN intento (o
/// `failed` al agotar `MAX_ATTEMPTS`; SOLO aquí: en régimen un `processing` es
/// el job en vuelo de esta misma task) y pasada de huérfanos
/// (`recover_orphans`, que además se repite en cada despertar del loop). Corre
/// ANTES de `STARTUP_DELAY`; si el pool aún no existe reintenta
/// `STARTUP_POOL_RETRIES` veces cada `STARTUP_POOL_RETRY_DELAY`.
async fn startup_recovery<R: Runtime>(app: &AppHandle<R>) {
    let mut pool = db_pool(app);
    let mut tries = 0;
    while pool.is_none() && tries < STARTUP_POOL_RETRIES {
        tries += 1;
        tokio::time::sleep(STARTUP_POOL_RETRY_DELAY).await;
        pool = db_pool(app);
    }
    let Some(pool) = pool else {
        // La pasada de huérfanos se repite en cada despertar del loop.
        warn!("[batch-planner] AppState no disponible al arranque; sin recuperación");
        return;
    };

    match BatchQueueRepository::reset_processing_counting(&pool, MAX_ATTEMPTS).await {
        Ok(0) => {}
        Ok(n) => info!(
            "[batch-planner] {} job(s) 'processing' abandonados → pending/failed (intento contado, 'interrupted')",
            n
        ),
        Err(e) => warn!("[batch-planner] reset_processing_counting falló: {}", e),
    }

    recover_orphans(&pool).await;
}

/// Backlog al arranque (pendientes diferidos de la sesión anterior): pide
/// drenaje. El gate decide si de verdad corre (`startup_wait` en RAM < 12 GB).
async fn request_drain_if_backlog<R: Runtime>(app: &AppHandle<R>) {
    let Some(pool) = db_pool(app) else { return };
    if let Some(user) = current_user(app).await {
        match BatchQueueRepository::pending_count(&pool, &user).await {
            Ok(n) if n > 0 => {
                info!("[batch-planner] {} job(s) pendientes al arranque: drenaje", n);
                request_drain();
            }
            Ok(_) => {}
            Err(e) => warn!("[batch-planner] pending_count falló: {}", e),
        }
    }
}

/// Pasada de huérfanos: `recording_rows` → fase (leída UNA vez, DESPUÉS del
/// SELECT — ver `is_orphan`) → `recover_orphan` por fila huérfana. No exige
/// sesión: el merge es agnóstico del usuario; el drenaje posterior sí la exige.
async fn recover_orphans(pool: &sqlx::SqlitePool) {
    let rows = match BatchQueueRepository::recording_rows(pool).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!("[batch-planner] no se pudieron listar filas 'recording': {}", e);
            return;
        }
    };
    if rows.is_empty() {
        return;
    }
    let phase_idle = recording_phase::current_phase() == RecordingPhase::Idle;
    let my_pid = crate::logging::telemetry::context::process_session_id();
    for job in rows
        .iter()
        .filter(|j| is_orphan(j.process_id.as_deref(), my_pid, phase_idle))
    {
        info!(
            "[batch-planner] fila {} huérfana ({}, pid {:?}, fase idle={}): recuperando {}",
            job.id, job.trigger_kind, job.process_id, phase_idle, job.folder_path
        );
        recover_orphan(pool, job).await;
    }
}

async fn recover_orphan(pool: &sqlx::SqlitePool, job: &crate::database::models::BatchQueueJob) {
    let folder = Path::new(&job.folder_path);
    let folder_exists = folder.exists();
    let has_checkpoints = if folder_exists {
        // Mismo detector que la recuperación clásica del webview (filtra `.mp4`;
        // cambiar el contenedor rompería AMBAS rutas, ver REGLAS_AUDIO_GRABACION).
        match crate::audio::incremental_saver::has_audio_checkpoints(job.folder_path.clone()).await {
            Ok(b) => b,
            Err(e) => {
                // `.checkpoints/` ilegible (¿disco desconectado?): transitorio,
                // reintento acotado.
                warn!("[batch-planner] job {} no se pudo inspeccionar .checkpoints/: {}", job.id, e);
                let _ = BatchQueueRepository::fail_recovery(pool, job.id, &e, MAX_ATTEMPTS).await;
                return;
            }
        }
    } else {
        false
    };
    let has_audio = folder_exists && folder.join("audio.mp4").exists();

    match recovery_action(folder_exists, has_checkpoints, has_audio) {
        RecoveryAction::FolderMissing => {
            warn!("[batch-planner] carpeta desaparecida, job {} → failed: {}", job.id, job.folder_path);
            let _ = BatchQueueRepository::fail_permanent(pool, job.id, "folder_missing").await;
        }
        RecoveryAction::AlreadyMerged => {
            // El finalize completó (borró `.checkpoints/`) y la app murió después.
            let _ = BatchQueueRepository::mark_crash_recovery(pool, job.id).await;
            info!("[batch-planner] job {} recuperado (audio.mp4 ya fusionado, sin checkpoints)", job.id);
        }
        RecoveryAction::Nothing => {
            warn!("[batch-planner] job {} sin audio recuperable (ni checkpoints ni audio.mp4): failed", job.id);
            let _ = BatchQueueRepository::fail_permanent(pool, job.id, "recovery_none").await;
        }
        RecoveryAction::Merge => {
            // Fusionar los checkpoints (reusa el comando de la recuperación
            // clásica; sample rate legacy, el fn lo ignora). `-y` sobreescribe
            // un `audio.mp4` truncado.
            match crate::audio::incremental_saver::recover_audio_from_checkpoints(
                job.folder_path.clone(),
                48_000,
            )
            .await
            {
                Ok(status) if status.status == "success" || status.status == "partial" => {
                    let _ = BatchQueueRepository::mark_crash_recovery(pool, job.id).await;
                    info!(
                        "[batch-planner] job {} recuperado de checkpoints ({}, {} chunks)",
                        job.id, status.status, status.chunk_count
                    );
                }
                Ok(status) if status.status == "none" => {
                    // Los checkpoints desaparecieron entre el detector y el merge.
                    warn!("[batch-planner] job {} sin checkpoints al fusionar: failed", job.id);
                    let _ = BatchQueueRepository::fail_permanent(pool, job.id, "recovery_none").await;
                }
                Ok(status) => {
                    // Concat fallido: puede ser transitorio (ffmpeg, disco) o un
                    // checkpoint corrupto; reintento acotado y luego `failed`
                    // visible con Reintentar. NUNCA `fail`: su guarda es
                    // `processing` y dejaba la fila `recording` e invisible.
                    warn!(
                        "[batch-planner] job {} merge de checkpoints falló ({}): reintento acotado",
                        job.id, status.status
                    );
                    let _ = BatchQueueRepository::fail_recovery(
                        pool,
                        job.id,
                        &format!("recovery_{}", status.status),
                        MAX_ATTEMPTS,
                    )
                    .await;
                }
                Err(e) => {
                    warn!("[batch-planner] recuperación del job {} falló: {}", job.id, e);
                    let _ = BatchQueueRepository::fail_recovery(pool, job.id, &e, MAX_ATTEMPTS).await;
                }
            }
        }
    }
}

async fn collect_gate_inputs(trigger_manual: bool) -> GateInputs {
    let hw = crate::audio::hardware_detector::HardwareProfile::detect();
    // UNA lectura del sampler: avail, CPU y edad salen de la misma muestra.
    let sample = mem_sampler::last_sample();
    let recording_active = recording_phase::current_phase() != RecordingPhase::Idle;
    GateInputs {
        pressure: mem_sampler::pressure_level(),
        sys_avail_mb: sample.as_ref().map(|(s, _)| s.sys_avail_mb),
        cpu_pct: sample.as_ref().map(|(s, _)| s.cpu_pct),
        proc_cpu_pct: sample.as_ref().map(|(s, _)| s.proc_cpu_pct),
        model_loaded: crate::audio::transcription::engine::any_local_engine_loaded().await,
        recording_active,
        recording_uses_stt: crate::audio::transcription::engine::active_recording_uses_stt(),
        drain: DRAIN.load(Ordering::SeqCst),
        user_away: super::presence::user_away(recording_active),
        memory_gb: hw.memory_gb,
        cpu_cores: hw.cpu_cores,
        // Sin `PLANNER_STARTED` (no debería pasar: lo fija `run`) cuenta como
        // recién arrancado: conservador.
        since_start: PLANNER_STARTED.get().map(|t| t.elapsed()).unwrap_or_default(),
        since_resume: crate::logging::telemetry::lifecycle::since_last_resume(),
        sample_age_s: sample.as_ref().map(|(_, age)| *age),
        trigger_manual,
        tuning: remote_config::current(),
        person_mode: remote_config::person_mode(),
    }
}

/// Qué rama del gate rige el job (telemetría de `stt.batch_job`):
/// `normal|away|drain`, el nombre de `branch(i)`.
pub(crate) fn gate_path(i: &GateInputs) -> &'static str {
    branch(i).as_str()
}

/// Procesa jobs hasta vaciar la cola o hasta que el gate difiera.
async fn process_queue<R: Runtime>(app: &AppHandle<R>) {
    let Some(pool) = db_pool(app) else { return };
    process_queue_inner(app, &pool).await;
    refresh_queue_stats(&pool).await;
}

async fn process_queue_inner<R: Runtime>(app: &AppHandle<R>, pool: &sqlx::SqlitePool) {
    let pool = pool.clone();
    let Some(user) = current_user(app).await else {
        // Sin sesión el STT no calienta (fail-closed): los jobs esperan.
        return;
    };

    let mut processed_any = false;
    // Jobs que ocuparon un turno de la pasada (tope `max_jobs_per_pass`).
    let mut passed: usize = 0;
    // Jobs que fallaron en ESTA pasada: su reintento espera a la siguiente
    // (tick/arranque) en vez de re-tomarse en el acto y quemar los 5 intentos
    // en un segundo contra el mismo fallo.
    let mut failed_this_pass: Vec<i64> = Vec::new();
    let mut capped = false;
    loop {
        // Tope por pasada (fuera del drenaje): el resto espera al siguiente despertar.
        if should_stop_pass(passed, DRAIN.load(Ordering::SeqCst), remote_config::current().max_jobs_per_pass) {
            capped = true;
            break;
        }
        let job = match BatchQueueRepository::next_pending_excluding(&pool, &user, &failed_this_pass).await {
            Ok(Some(j)) => j,
            Ok(None) => break,
            Err(e) => {
                warn!("[batch-planner] next_pending falló: {}", e);
                break;
            }
        };

        // Pre-chequeo de dueño (E1): la cuenta pudo cambiar desde que arrancó la pasada.
        // Un job ajeno NO carga el modelo ni se toca: vuelve a `pending` sin gastar intento
        // y la pasada termina (todos los jobs que quedan son de la cuenta anterior).
        let now_user = current_user(app).await;
        if job.user_id.as_deref() != now_user.as_deref() {
            if BatchQueueRepository::claim(&pool, job.id).await.unwrap_or(false) {
                match BatchQueueRepository::requeue(&pool, job.id, "owner_mismatch").await {
                    Ok(true) => {}
                    Ok(false) => warn!("[batch-planner] job {}: requeue sin fila en processing", job.id),
                    Err(e) => warn!("[batch-planner] job {}: requeue falló: {}", job.id, e),
                }
            }
            info!("[batch-planner] job {}: la cuenta logueada no es la dueña; vuelve a pendiente", job.id);
            break;
        }

        // Segmento de jornada demasiado corto para llegar a MIN_SEGMENT_WORDS:
        // se descarta ANTES del gate y sin cargar el modelo (ni lease).
        let duration = read_segment_duration(&job.folder_path);
        if short_segment_discard(&job.trigger_kind, duration, remote_config::current().short_segment_secs) {
            if !BatchQueueRepository::claim(&pool, job.id).await.unwrap_or(false) {
                continue;
            }
            let _ = BatchQueueRepository::complete(&pool, job.id, "discarded").await;
            let folder = std::path::PathBuf::from(&job.folder_path);
            match tokio::task::spawn_blocking(move || {
                crate::audio::audio_retention::remove_audio_artifacts(&folder)
            })
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => warn!("[batch-planner] job {}: no se pudo borrar el audio corto: {}", job.id, e),
                Err(e) => warn!("[batch-planner] job {}: borrado de audio corto abortó: {}", job.id, e),
            }
            emit_status(app, &job.folder_path, None, "discarded", Some(&job.trigger_kind), None);
            info!(
                "[batch-planner] job {} ({}) descartado sin transcribir: segmento corto ({:?} s)",
                job.id, job.trigger_kind, duration
            );
            emit_batch_job(
                app,
                &job.trigger_kind,
                "none",
                false,
                TelemetryStatus::Ok,
                job.attempts + 1,
                None,
                "discarded",
                None,
                &[
                    ("discard_reason", serde_json::json!("short_segment")),
                    ("audio_secs", serde_json::json!(duration)),
                ],
            )
            .await;
            continue;
        }

        let inputs = collect_gate_inputs(job.trigger_kind == "manual").await;
        match gate(&inputs) {
            GateDecision::Defer(reason) => {
                if job.trigger_kind == "manual" {
                    if let Some(label) = deferred_label(reason) {
                        emit_status(app, &job.folder_path, None, "pending", Some("manual"), Some(label));
                    }
                }
                emit_deferred_latched(app, reason, &inputs).await;
                let actions = defer_actions(reason, inputs.drain, inputs.model_loaded);
                if actions.clear_drain {
                    // Critical o espera al arrancar/reanudar en pleno drain:
                    // soltar el modo drenaje; el tick de 5 min lo retoma con
                    // el gate normal.
                    DRAIN.store(false, Ordering::SeqCst);
                }
                if actions.unload_model {
                    // Diferir NUNCA deja el modelo cargado (antes quedaba
                    // residente toda la jornada en las PCs que difieren).
                    // `unload_stt` rehúsa solo si hay streaming o un lease.
                    let outcome =
                        crate::audio::transcription::engine::unload_stt(app, "batch_deferred").await;
                    info!("[batch-planner] diferido ({}), unload: {:?}", reason, outcome);
                }
                return;
            }
            GateDecision::Go => clear_defer_latch(),
        }
        let path = gate_path(&inputs);

        if !BatchQueueRepository::claim(&pool, job.id).await.unwrap_or(false) {
            continue;
        }
        // Telemetría: la fila venía de una recuperación post-crash. Fiable en
        // el intento 1 (un fallo posterior pisa `last_error`).
        let recovered = job.last_error.as_deref() == Some("crash_recovery");
        emit_status(app, &job.folder_path, None, "processing", Some(&job.trigger_kind), None);
        emit_batch_job_started(app, &job, &inputs, path).await;

        info!(
            "[batch-planner] job {} ({}, intento {}): {}",
            job.id,
            job.trigger_kind,
            job.attempts + 1,
            job.folder_path
        );
        // Reuso (E1, AC-22): el intento anterior YA escribió `transcripts.json` y falló en el
        // finalize ⇒ no se vuelve a pagar la transcripción (ni se carga el modelo).
        let transcripts_exists = Path::new(&job.folder_path).join("transcripts.json").is_file();
        if can_reuse_transcript(job.last_error.as_deref(), transcripts_exists) {
            info!("[batch-planner] job {}: reusa el transcripts.json del intento anterior", job.id);
            processed_any = true;
            passed += 1;
            let outcome = finalize_job(app, &job).await;
            let stop = apply_finalize_outcome(app, &pool, &job, path, recovered, None, true, outcome, &mut failed_this_pass).await;
            if stop {
                break;
            }
            continue;
        }

        // La rama decide si el job puede abortar por regreso (solo `Away`).
        let opts = JobOptions { branch: branch(&inputs), vad: inputs.tuning.vad };
        let result =
            transcribe_folder(app, Path::new(&job.folder_path), "transcripts.json", &opts).await;
        processed_any = true;
        passed += 1;
        match result {
            Ok(metrics) => {
                // transcripts.json escrito: finalizar por el MISMO camino que el
                // streaming headless (SQLite + outbox cloud + descarte por umbral
                // según origen — manual NUNCA descarta).
                let outcome = finalize_job(app, &job).await;
                let stop = apply_finalize_outcome(app, &pool, &job, path, recovered, Some(&metrics), false, outcome, &mut failed_this_pass).await;
                if stop {
                    break;
                }
            }
            Err(BatchError::Aborted(reason)) => {
                // La persona volvió a media transcripción de ausencia: NO es un
                // fallo. El job regresa a `pending` SIN gastar intento, se
                // suelta el modelo (el lease ya cayó al salir del transcriptor)
                // y la pasada termina: alguien está usando la PC.
                info!("[batch-planner] job {} abortado ({}): vuelve a pendiente", job.id, reason);
                match BatchQueueRepository::requeue(&pool, job.id, reason).await {
                    Ok(true) => {}
                    Ok(false) => warn!("[batch-planner] job {}: requeue sin fila en processing", job.id),
                    Err(e) => warn!("[batch-planner] job {}: requeue falló: {}", job.id, e),
                }
                emit_status(app, &job.folder_path, None, "pending", Some(&job.trigger_kind), None);
                let outcome =
                    crate::audio::transcription::engine::unload_stt(app, "batch_aborted").await;
                info!("[batch-planner] aborto por regreso, unload: {:?}", outcome);
                emit_batch_job(
                    app,
                    &job.trigger_kind,
                    path,
                    recovered,
                    TelemetryStatus::Skipped,
                    // Número del intento en curso (como los demás outcomes);
                    // `requeue` NO lo quemó en la cola.
                    job.attempts + 1,
                    None,
                    "aborted",
                    None,
                    &[("abort_reason", serde_json::json!(reason))],
                )
                .await;
                return;
            }
            Err(BatchError::Failed(e)) => {
                warn!("[batch-planner] job {} falló: {}", job.id, e);
                let _ = BatchQueueRepository::fail(&pool, job.id, &e, MAX_ATTEMPTS).await;
                failed_this_pass.push(job.id);
                let terminal = job.attempts + 1 >= MAX_ATTEMPTS;
                emit_status(app, &job.folder_path, None, if terminal { "failed" } else { "pending" }, Some(&job.trigger_kind), None);
                let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok();
                let reason = scrub_batch_error(&e, &job.folder_path, home.as_deref());
                emit_batch_job(app, &job.trigger_kind, path, recovered, TelemetryStatus::Error, job.attempts + 1, None, "transcribe_failed", Some(&reason), &[]).await;
            }
        }
    }

    // Cola vacía: fin del drenaje y, si trabajamos, soltar el modelo (#02).
    DRAIN.store(false, Ordering::SeqCst);
    if processed_any {
        let outcome = crate::audio::transcription::engine::unload_stt(app, "batch_done").await;
        info!("[batch-planner] cola vacía, unload: {:?}", outcome);
    }
    if capped {
        // Quedó trabajo: despertar de inmediato en vez de esperar el tick de 5 min.
        if let Ok(Some(_)) =
            BatchQueueRepository::next_pending_excluding(&pool, &user, &failed_this_pass).await
        {
            NOTIFY.notify_one();
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Telemetría (contrato de 3 entradas: catalog.rs + telemetry-events.ts + doc)
// ────────────────────────────────────────────────────────────────────────────

/// Finaliza un job cuyo `transcripts.json` ya está en disco, reusando el mismo
/// finalize headless del scheduler. El origen (`trigger_kind` de la fila,
/// sellado al ARRANCAR el segmento) decide la política: los segmentos de
/// jornada aplican `MIN_SEGMENT_WORDS`; los manuales nunca descartan.
async fn finalize_job<R: Runtime>(
    app: &AppHandle<R>,
    job: &crate::database::models::BatchQueueJob,
) -> crate::scheduled_recording::service::SegmentOutcome {
    let meeting_name = read_meeting_name(&job.folder_path);
    let started_at = job
        .segment_started_at
        .as_deref()
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok())
        .unwrap_or_else(|| chrono::Local::now().naive_local());
    let (trigger, enforce): (&'static str, bool) = match job.trigger_kind.as_str() {
        "manual" => ("manual", false),
        "auto_close" => ("auto_close", true),
        _ => ("rotation", true),
    };
    crate::scheduled_recording::service::finalize_segment_native(
        app,
        &job.folder_path,
        &meeting_name,
        started_at,
        trigger,
        enforce,
        // Lote: 0 segmentos = audio sin voz, no un fallo (lo escribió el transcriptor).
        true,
        // Dueño del job: si la cuenta logueada es otra ⇒ `Failed(OwnerMismatch)` sin tocar
        // SQLite (nunca se guarda en la cuenta nueva). Una fila sin `user_id` (legacy) no
        // puede verificarse contra nadie: se trata como ajena.
        Some(job.user_id.as_deref().unwrap_or("")),
    )
    .await
}

/// Aplica a la cola, la UI y la telemetría el desenlace del finalize de un job ya reclamado
/// (`processing`). `metrics == None` cuando se reusó el `transcripts.json` (sin métricas de
/// audio). Devuelve `true` si la pasada debe terminar (el job es de otra cuenta).
#[allow(clippy::too_many_arguments)]
async fn apply_finalize_outcome<R: Runtime>(
    app: &AppHandle<R>,
    pool: &sqlx::SqlitePool,
    job: &crate::database::models::BatchQueueJob,
    path: &str,
    recovered: bool,
    metrics: Option<&super::transcriber::BatchMetrics>,
    reused: bool,
    outcome: crate::scheduled_recording::service::SegmentOutcome,
    failed_this_pass: &mut Vec<i64>,
) -> bool {
    use crate::scheduled_recording::service::SegmentOutcome;
    let attempt = job.attempts + 1;
    let reused_extra = ("reused_transcript", serde_json::json!(reused));
    match outcome {
        SegmentOutcome::Saved(meeting_id) => {
            let _ = BatchQueueRepository::complete(pool, job.id, "done").await;
            emit_status(app, &job.folder_path, Some(&meeting_id), "ready", Some(&job.trigger_kind), None);
            emit_batch_job(app, &job.trigger_kind, path, recovered, TelemetryStatus::Ok, attempt, metrics, "saved", None, &[reused_extra]).await;
            false
        }
        SegmentOutcome::Discarded => {
            let _ = BatchQueueRepository::complete(pool, job.id, "discarded").await;
            emit_status(app, &job.folder_path, None, "discarded", Some(&job.trigger_kind), None);
            emit_batch_job(app, &job.trigger_kind, path, recovered, TelemetryStatus::Ok, attempt, metrics, "discarded", None, &[reused_extra]).await;
            false
        }
        SegmentOutcome::Failed(reason) => {
            let marker = format!("finalize_failed:{}", reason.as_str());
            match finalize_disposition(reason, &job.trigger_kind) {
                Disposition::Retry => {
                    let _ = BatchQueueRepository::fail(pool, job.id, &marker, MAX_ATTEMPTS).await;
                    failed_this_pass.push(job.id);
                    let terminal = attempt >= MAX_ATTEMPTS;
                    emit_status(app, &job.folder_path, None, if terminal { "failed" } else { "pending" }, Some(&job.trigger_kind), None);
                    emit_batch_job(app, &job.trigger_kind, path, recovered, TelemetryStatus::Error, attempt, None, "finalize_failed", Some(reason.as_str()), &[reused_extra]).await;
                    false
                }
                Disposition::Permanent => {
                    // Determinístico: repetir el finalize (o re-transcribir) da lo mismo.
                    warn!("[batch-planner] job {}: finalize sin reintento ({})", job.id, reason.as_str());
                    let _ = BatchQueueRepository::fail_permanent(pool, job.id, &marker).await;
                    failed_this_pass.push(job.id);
                    emit_status(app, &job.folder_path, None, "failed", Some(&job.trigger_kind), None);
                    emit_batch_job(app, &job.trigger_kind, path, recovered, TelemetryStatus::Error, attempt, None, "finalize_failed", Some(reason.as_str()), &[reused_extra]).await;
                    false
                }
                Disposition::DiscardNoSpeech => {
                    // Manual sin voz: decisión, no fallo. El audio se CONSERVA (a diferencia
                    // del descarte por umbral de jornada): la persona grabó a propósito.
                    info!("[batch-planner] job {} ({}): sin voz detectada, descartado", job.id, job.trigger_kind);
                    let _ = BatchQueueRepository::complete(pool, job.id, "discarded").await;
                    emit_status_with_reason(app, &job.folder_path, None, "discarded", Some(&job.trigger_kind), None, Some("no_speech"));
                    emit_batch_job(
                        app,
                        &job.trigger_kind,
                        path,
                        recovered,
                        TelemetryStatus::Ok,
                        attempt,
                        metrics,
                        "discarded",
                        None,
                        &[("discard_reason", serde_json::json!("no_speech")), reused_extra],
                    )
                    .await;
                    false
                }
                Disposition::Requeue => {
                    // Cambio de cuenta a mitad del job: nunca se guarda en la cuenta nueva.
                    info!("[batch-planner] job {}: la cuenta cambió durante el job; vuelve a pendiente", job.id);
                    match BatchQueueRepository::requeue(pool, job.id, "owner_mismatch").await {
                        Ok(true) => {}
                        Ok(false) => warn!("[batch-planner] job {}: requeue sin fila en processing", job.id),
                        Err(e) => warn!("[batch-planner] job {}: requeue falló: {}", job.id, e),
                    }
                    emit_status(app, &job.folder_path, None, "pending", Some(&job.trigger_kind), None);
                    true
                }
            }
        }
    }
}

/// Qué hace el planner con un `SegmentOutcome::Failed(reason)` (hotfix 0.2.64, E1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Disposition {
    /// Fallo transitorio: `fail(.., "finalize_failed:<reason>", MAX_ATTEMPTS)` como siempre.
    Retry,
    /// Fallo determinístico: repetir da lo mismo ⇒ `fail_permanent` sin quemar los 5 intentos.
    Permanent,
    /// Manual sin voz (0 segmentos): `discarded` con `reason: "no_speech"`, audio CONSERVADO.
    DiscardNoSpeech,
    /// El job es de otra cuenta: vuelve a `pending` sin gastar intento (`requeue`).
    Requeue,
}

/// Pura. Disposición de un finalize fallido. `EmptyTranscript` ⇒ `DiscardNoSpeech` para
/// cualquier origen: en jornada el finalize ya devuelve `Discarded` por `empty_is_discard`,
/// así que en la práctica solo llega aquí una manual. `_trigger_kind` queda en la firma para
/// que la tabla de tests fije la política por origen (manual/jornada) explícitamente.
pub(crate) fn finalize_disposition(
    reason: crate::scheduled_recording::service::FailReason,
    _trigger_kind: &str,
) -> Disposition {
    use crate::scheduled_recording::service::FailReason;
    match reason {
        FailReason::OwnerMismatch => Disposition::Requeue,
        FailReason::EmptyTranscript => Disposition::DiscardNoSpeech,
        r if r.is_retryable() => Disposition::Retry,
        _ => Disposition::Permanent,
    }
}

/// Pura. ¿Se puede finalizar con el `transcripts.json` que ya está en disco, sin volver a
/// transcribir? Solo si el intento anterior llegó a escribirlo y falló DESPUÉS, en el
/// finalize (`last_error = "finalize_failed[:<reason>]"`), y el archivo sigue ahí. Cualquier
/// otra marca (`interrupted`, `user_returned`, un error del transcriptor…) puede venir de un
/// archivo a medio escribir o de otro intento: se re-transcribe.
pub(crate) fn can_reuse_transcript(last_error: Option<&str>, transcripts_exists: bool) -> bool {
    last_error.is_some_and(|e| e.starts_with("finalize_failed")) && transcripts_exists
}

/// Nombre de la reunión desde `metadata.json` (el saver lo escribe al arrancar);
/// fallback: el nombre de la carpeta. `pub(crate)`: lo reusa
/// `database::batch_queue_commands` para proyectar las filas de la cola en la UI.
pub(crate) fn read_meeting_name(folder_path: &str) -> String {
    let meta = Path::new(folder_path).join("metadata.json");
    std::fs::read_to_string(&meta)
        .ok()
        .and_then(|c| serde_json::from_str::<serde_json::Value>(&c).ok())
        .and_then(|v| v.get("meeting_name").and_then(|n| n.as_str()).map(str::to_string))
        .unwrap_or_else(|| {
            Path::new(folder_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Reunión".to_string())
        })
}

/// Evento gemelo `batch-transcription-status` para la UI (F4 lo consume).
/// `trigger` (aditivo, F4) es el `trigger_kind` de la fila — solo para los
/// textos del provider ("Transcripción lista" manual vs jornada silenciosa);
/// el stop lo emite `null` porque no relee la fila.
fn emit_status<R: Runtime>(
    app: &AppHandle<R>,
    folder_path: &str,
    meeting_id: Option<&str>,
    status: &str,
    trigger: Option<&str>,
    deferred: Option<&str>,
) {
    emit_status_with_reason(app, folder_path, meeting_id, status, trigger, deferred, None);
}

/// `emit_status` con el campo aditivo `reason` (0.2.64, E1): hoy solo `"no_speech"` en el
/// `discarded` de una manual sin voz (la UI muestra "Sin voz detectada").
fn emit_status_with_reason<R: Runtime>(
    app: &AppHandle<R>,
    folder_path: &str,
    meeting_id: Option<&str>,
    status: &str,
    trigger: Option<&str>,
    deferred: Option<&str>,
    reason: Option<&str>,
) {
    let _ = app.emit(
        crate::events::BATCH_TRANSCRIPTION_STATUS,
        serde_json::json!({
            "meetingId": meeting_id,
            "folderPath": folder_path,
            "status": status,
            "trigger": trigger,
            // Aditivo (0.2.64): `memory|cpu|mode_off` en un manual diferido.
            "deferred": deferred,
            // Aditivo (0.2.64): motivo de un `discarded` (`no_speech`).
            "reason": reason,
        }),
    );
}

/// Nombre estable del modo efectivo para telemetría.
fn mode_str(m: BatchMode) -> &'static str {
    match m {
        BatchMode::Normal => "normal",
        BatchMode::AwayOnly => "away_only",
        BatchMode::Off => "off",
    }
}

/// `stt.batch_job_started`: una fila al reclamar el job. Iniciados − terminados
/// = jobs que murieron a mitad (crash, cierre de la app).
async fn emit_batch_job_started<R: Runtime>(
    app: &AppHandle<R>,
    job: &crate::database::models::BatchQueueJob,
    inputs: &GateInputs,
    path: &str,
) {
    let tier = crate::audio::hardware_detector::HardwareProfile::detect().performance_tier.as_str();
    let vad = match inputs.tuning.vad {
        remote_config::VadKind::Silero => "silero",
        remote_config::VadKind::Energy => "energy",
    };
    let payload = serde_json::json!({
        "trigger": job.trigger_kind,
        "gate": path,
        "attempts": job.attempts + 1,
        "queue_pending": queue_stats_snapshot().map(|s| s.pending),
        "sys_avail_mb": inputs.sys_avail_mb,
        "memory_gb": inputs.memory_gb,
        "tier": tier,
        "since_start_s": inputs.since_start.as_secs(),
        "since_resume_s": inputs.since_resume.map(|d| d.as_secs()),
        "mem_sample_age_s": inputs.sample_age_s,
        "vad": vad,
        "encoder_threads": inputs.tuning.encoder_threads,
        "mode": mode_str(effective_mode(inputs)),
    });
    crate::logging::telemetry::emit::emit_event(
        app,
        crate::logging::telemetry::context::process_session_id(),
        crate::logging::telemetry::catalog::STT_BATCH_JOB_STARTED,
        payload,
        Some(TelemetryStatus::Ok),
        None,
        None,
    )
    .await;
}

async fn emit_batch_job<R: Runtime>(
    app: &AppHandle<R>,
    trigger: &str,
    gate: &str,
    recovered: bool,
    status: TelemetryStatus,
    attempts: i64,
    metrics: Option<&super::transcriber::BatchMetrics>,
    outcome: &str,
    error: Option<&str>,
    extra: &[(&str, serde_json::Value)],
) {
    let mut payload = match metrics {
        Some(m) => serde_json::json!({
            "trigger": trigger,
            "gate": gate,
            "recovered": recovered,
            "attempts": attempts,
            "outcome": outcome,
            "audio_secs": m.audio_secs,
            "voiced_secs": m.voiced_secs,
            "wall_ms": m.wall_ms,
            "rtf": m.rtf,
            "words": m.words,
            "segments": m.segments,
            "load_ms": m.load_ms,
            "min_sys_avail_mb": m.min_sys_avail_mb,
            "proc_cpu_ms": m.proc_cpu_ms,
            "proc_cpu_pct_avg": m.proc_cpu_pct_avg,
            "encoder_threads": m.encoder_threads,
            "small_threads": m.small_threads,
            "spinning": m.spinning,
            "vad": m.vad,
        }),
        None => serde_json::json!({
            "trigger": trigger,
            "gate": gate,
            "recovered": recovered,
            "attempts": attempts,
            "outcome": outcome,
        }),
    };
    if let Some(obj) = payload.as_object_mut() {
        // Contexto de hardware en TODA fila terminal (también sin métricas):
        // permite cruzar capacidad por RAM/tier sin unir con device.profile.
        let hw = crate::audio::hardware_detector::HardwareProfile::detect();
        obj.insert("memory_gb".into(), serde_json::json!(hw.memory_gb));
        obj.insert("tier".into(), serde_json::json!(hw.performance_tier.as_str()));
        obj.insert("physical_cores".into(), serde_json::json!(hw.physical_cores));
        for (k, v) in extra {
            obj.insert((*k).to_string(), v.clone());
        }
    }
    crate::logging::telemetry::emit::emit_event(
        app,
        crate::logging::telemetry::context::process_session_id(),
        crate::logging::telemetry::catalog::STT_BATCH_JOB,
        payload,
        Some(status),
        error,
        None,
    )
    .await;
}

/// Tope de caracteres del motivo que sube en la columna `error`.
const BATCH_ERROR_MAX_CHARS: usize = 300;

/// Pura. Motivo de un fallo del lote apto para la nube: sin la carpeta de la
/// grabación (su nombre es el de la reunión) ni el home del usuario — los logs
/// crudos no salen de la máquina (docs/TELEMETRIA.md). Los errores del decoder
/// y del transcriptor citan `…\audio.mp4` y ffmpeg repite la ruta de entrada;
/// los de carga del motor, la de los modelos bajo `%APPDATA%`. El texto
/// completo sigue en `last_error` de la cola local.
fn scrub_batch_error(error: &str, folder: &str, home: Option<&str>) -> String {
    let mut out = error.to_string();
    if !folder.is_empty() {
        out = out.replace(folder, "<carpeta>");
        let slashed = folder.replace('\\', "/");
        if slashed != folder {
            out = out.replace(&slashed, "<carpeta>");
        }
    }
    if let Some(home) = home.filter(|h| !h.is_empty()) {
        out = out.replace(home, "~");
        let slashed = home.replace('\\', "/");
        if slashed != home {
            out = out.replace(&slashed, "~");
        }
    }
    out.chars().take(BATCH_ERROR_MAX_CHARS).collect()
}

/// `stt.batch_deferred` con latch: la MISMA razón consecutiva no re-emite
/// (un episodio de presión de horas sería una tormenta de filas cada 5 min).
async fn emit_deferred_latched<R: Runtime>(
    app: &AppHandle<R>,
    reason: &'static str,
    inputs: &GateInputs,
) {
    let level = inputs.pressure;
    let should_emit = match DEFER_LATCH.lock() {
        Ok(mut latch) => {
            if *latch == Some(reason) {
                false
            } else {
                *latch = Some(reason);
                true
            }
        }
        Err(_) => false,
    };
    if !should_emit {
        return;
    }
    info!("[batch-planner] job diferido: {} (presión {})", reason, level.as_str());
    crate::logging::telemetry::emit::emit_event(
        app,
        crate::logging::telemetry::context::process_session_id(),
        crate::logging::telemetry::catalog::STT_BATCH_DEFERRED,
        serde_json::json!({
            "reason": reason,
            "level": level.as_str(),
            "sys_avail_mb": inputs.sys_avail_mb,
            "memory_gb": inputs.memory_gb,
            "since_resume_s": inputs.since_resume.map(|d| d.as_secs()),
        }),
        Some(TelemetryStatus::Ok),
        None,
        None,
    )
    .await;
}

fn clear_defer_latch() {
    if let Ok(mut latch) = DEFER_LATCH.lock() {
        *latch = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    /// PC de 16 GB, libre, planner arrancado hace una hora, defaults compilados.
    fn libre() -> GateInputs {
        GateInputs {
            pressure: PressureLevel::Normal,
            sys_avail_mb: Some(4000),
            cpu_pct: Some(20.0),
            proc_cpu_pct: Some(0.0),
            model_loaded: false,
            recording_active: false,
            recording_uses_stt: true,
            drain: false,
            user_away: false,
            memory_gb: 16,
            cpu_cores: 8,
            since_start: 60 * MIN,
            since_resume: None,
            sample_age_s: Some(10),
            trigger_manual: false,
            tuning: EffectiveTuning::default(),
            person_mode: None,
        }
    }

    /// Laptop de 8 GB del piloto: ~700 MB libres, presión Elevated sostenida.
    fn ocho_gb() -> GateInputs {
        GateInputs {
            memory_gb: 8,
            pressure: PressureLevel::Elevated,
            sys_avail_mb: Some(700),
            ..libre()
        }
    }

    fn modo(m: BatchMode) -> EffectiveTuning {
        EffectiveTuning { mode: m, ..EffectiveTuning::default() }
    }

    #[test]
    fn gate_tabla() {
        use GateDecision::*;
        let n = PressureLevel::Normal;
        let casos: Vec<(&str, GateInputs, GateDecision)> = vec![
            // ── 8 GB: la garantía ──
            ("8 GB presente con Elevated difiere", ocho_gb(), Defer("pressure")),
            (
                "8 GB presente con presión Normal difiere por piso (700 < 1412)",
                GateInputs { pressure: n, ..ocho_gb() },
                Defer("floor"),
            ),
            (
                "8 GB ausente con 950 MB pasa por away (tolera Elevated)",
                GateInputs { user_away: true, sys_avail_mb: Some(950), ..ocho_gb() },
                Go,
            ),
            (
                "8 GB ausente con 850 MB difiere por away_floor",
                GateInputs { user_away: true, sys_avail_mb: Some(850), ..ocho_gb() },
                Defer("away_floor"),
            ),
            (
                "ausente con Critical difiere por presión",
                GateInputs {
                    user_away: true,
                    sys_avail_mb: Some(950),
                    pressure: PressureLevel::Critical,
                    ..ocho_gb()
                },
                Defer("pressure"),
            ),
            (
                "ausente NO ignora la CPU",
                GateInputs { user_away: true, sys_avail_mb: Some(950), cpu_pct: Some(90.0), ..ocho_gb() },
                Defer("cpu"),
            ),
            // ── Drenaje: relaja Elevated, nada más ──
            (
                "drain con Elevated pasa",
                GateInputs { drain: true, pressure: PressureLevel::Elevated, ..libre() },
                Go,
            ),
            (
                "drain con 700 MB difiere por piso (ya no ignora memoria)",
                GateInputs { drain: true, sys_avail_mb: Some(700), ..libre() },
                Defer("floor"),
            ),
            (
                "drain con CPU 90 difiere",
                GateInputs { drain: true, cpu_pct: Some(90.0), ..libre() },
                Defer("cpu"),
            ),
            (
                "drain NO ignora Critical",
                GateInputs { drain: true, pressure: PressureLevel::Critical, ..libre() },
                Defer("pressure"),
            ),
            // ── CPU sin la propia ──
            (
                "CPU 85 con Maity al 400 % en 8 núcleos: efectiva 35, pasa",
                GateInputs { cpu_pct: Some(85.0), proc_cpu_pct: Some(400.0), ..libre() },
                Go,
            ),
            (
                "CPU 85 sin carga propia difiere",
                GateInputs { cpu_pct: Some(85.0), proc_cpu_pct: Some(0.0), ..libre() },
                Defer("cpu"),
            ),
            (
                "CPU 85 sin dato de CPU propia difiere",
                GateInputs { cpu_pct: Some(85.0), proc_cpu_pct: None, ..libre() },
                Defer("cpu"),
            ),
            // ── Espera al arrancar / reanudar (RAM < 12 GB) ──
            (
                "8 GB a los 5 min del arranque difiere por startup_wait",
                GateInputs { since_start: 5 * MIN, pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
                Defer("startup_wait"),
            ),
            (
                "8 GB a los 11 min del arranque pasa",
                GateInputs { since_start: 11 * MIN, pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
                Go,
            ),
            (
                "8 GB a los 3 min de reanudar difiere por startup_wait",
                GateInputs { since_resume: Some(3 * MIN), pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
                Defer("startup_wait"),
            ),
            (
                "8 GB a los 11 min de reanudar pasa",
                GateInputs { since_resume: Some(11 * MIN), pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
                Go,
            ),
            (
                "16 GB recién arrancado no espera",
                GateInputs { since_start: MIN, since_resume: Some(MIN), ..libre() },
                Go,
            ),
            (
                "manual exento de la espera",
                GateInputs {
                    trigger_manual: true,
                    since_start: 5 * MIN,
                    pressure: n,
                    sys_avail_mb: Some(2000),
                    ..ocho_gb()
                },
                Go,
            ),
            (
                "manual exento de la espera pero NO del piso",
                GateInputs { trigger_manual: true, since_start: 5 * MIN, pressure: n, ..ocho_gb() },
                Defer("floor"),
            ),
            // ── Muestra de memoria ──
            (
                "8 GB sin muestra difiere por no_sample",
                GateInputs {
                    sys_avail_mb: None,
                    cpu_pct: None,
                    proc_cpu_pct: None,
                    sample_age_s: None,
                    pressure: n,
                    ..ocho_gb()
                },
                Defer("no_sample"),
            ),
            (
                "16 GB sin muestra: fail-open",
                GateInputs { sys_avail_mb: None, cpu_pct: None, proc_cpu_pct: None, sample_age_s: None, ..libre() },
                Go,
            ),
            (
                "8 GB con muestra de 300 s difiere por stale_sample",
                GateInputs { sample_age_s: Some(300), pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
                Defer("stale_sample"),
            ),
            (
                "16 GB con muestra de 300 s pasa",
                GateInputs { sample_age_s: Some(300), ..libre() },
                Go,
            ),
            // ── Modo (tier o persona) ──
            ("mode_off difiere", GateInputs { tuning: modo(BatchMode::Off), ..libre() }, Defer("mode_off")),
            (
                "mode_off difiere hasta manuales",
                GateInputs { tuning: modo(BatchMode::Off), trigger_manual: true, ..libre() },
                Defer("mode_off"),
            ),
            (
                "mode_off difiere también ausente",
                GateInputs { tuning: modo(BatchMode::Off), user_away: true, ..libre() },
                Defer("mode_off"),
            ),
            (
                "persona Off manda sobre tier Normal",
                GateInputs { person_mode: Some(BatchMode::Off), ..libre() },
                Defer("mode_off"),
            ),
            (
                "persona Normal manda sobre tier Off",
                GateInputs { tuning: modo(BatchMode::Off), person_mode: Some(BatchMode::Normal), ..libre() },
                Go,
            ),
            (
                "away_only presente difiere",
                GateInputs { tuning: modo(BatchMode::AwayOnly), ..libre() },
                Defer("mode_away_only"),
            ),
            (
                "away_only en drenaje con la persona presente difiere",
                GateInputs { tuning: modo(BatchMode::AwayOnly), drain: true, ..libre() },
                Defer("mode_away_only"),
            ),
            (
                "away_only ausente pasa",
                GateInputs { tuning: modo(BatchMode::AwayOnly), user_away: true, ..libre() },
                Go,
            ),
            (
                "away_only manual presente pasa",
                GateInputs { tuning: modo(BatchMode::AwayOnly), trigger_manual: true, ..libre() },
                Go,
            ),
            // ── Piso con 16 GB ──
            ("16 GB con 1500 MB en frío pasa", GateInputs { sys_avail_mb: Some(1500), ..libre() }, Go),
            ("piso exacto 1412 en frío pasa", GateInputs { sys_avail_mb: Some(1412), ..libre() }, Go),
            (
                "16 GB con 1300 MB en frío difiere por piso",
                GateInputs { sys_avail_mb: Some(1300), ..libre() },
                Defer("floor"),
            ),
            (
                "modelo residente con 600 MB pasa",
                GateInputs { sys_avail_mb: Some(600), model_loaded: true, ..libre() },
                Go,
            ),
            (
                "modelo residente con 400 MB difiere por piso",
                GateInputs { sys_avail_mb: Some(400), model_loaded: true, ..libre() },
                Defer("floor"),
            ),
            // ── Presión y grabación ──
            ("máquina libre", libre(), Go),
            (
                "Elevated presente difiere",
                GateInputs { pressure: PressureLevel::Elevated, ..libre() },
                Defer("pressure"),
            ),
            (
                "Critical difiere",
                GateInputs { pressure: PressureLevel::Critical, ..libre() },
                Defer("pressure"),
            ),
            (
                "streaming activo difiere (normal)",
                GateInputs { recording_active: true, recording_uses_stt: true, ..libre() },
                Defer("streaming_active"),
            ),
            (
                "streaming activo difiere (ausente)",
                GateInputs { recording_active: true, recording_uses_stt: true, user_away: true, ..libre() },
                Defer("streaming_active"),
            ),
            (
                "streaming activo difiere (drain)",
                GateInputs { recording_active: true, recording_uses_stt: true, drain: true, ..libre() },
                Defer("streaming_active"),
            ),
            (
                "grabación en modo lote no bloquea",
                GateInputs { recording_active: true, recording_uses_stt: false, ..libre() },
                Go,
            ),
        ];
        assert!(casos.len() >= 24);
        for (nombre, inputs, esperado) in casos {
            assert_eq!(gate(&inputs), esperado, "{}", nombre);
        }
    }

    /// AC-2.7: con la persona presente, si `Normal` deja pasar, `Drain` también.
    #[test]
    fn drain_solo_relaja() {
        let n = PressureLevel::Normal;
        let tabla: Vec<GateInputs> = vec![
            libre(),
            GateInputs { pressure: n, ..ocho_gb() },
            GateInputs { pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
            GateInputs { sys_avail_mb: Some(1412), ..libre() },
            GateInputs { sys_avail_mb: Some(600), model_loaded: true, ..libre() },
            GateInputs { cpu_pct: Some(85.0), proc_cpu_pct: Some(400.0), ..libre() },
            GateInputs { cpu_pct: Some(79.0), ..libre() },
            GateInputs { sys_avail_mb: None, cpu_pct: None, sample_age_s: None, ..libre() },
            GateInputs { trigger_manual: true, since_start: MIN, pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
            GateInputs { since_start: 11 * MIN, pressure: n, sys_avail_mb: Some(2000), ..ocho_gb() },
            GateInputs { tuning: modo(BatchMode::AwayOnly), trigger_manual: true, ..libre() },
            GateInputs { person_mode: Some(BatchMode::Normal), tuning: modo(BatchMode::Off), ..libre() },
            GateInputs { recording_active: true, recording_uses_stt: false, ..libre() },
            GateInputs { sample_age_s: Some(300), ..libre() },
        ];
        assert!(tabla.len() >= 12);
        let mut gos = 0;
        for (k, base) in tabla.iter().enumerate() {
            let normal = GateInputs { drain: false, user_away: false, ..*base };
            let drain = GateInputs { drain: true, ..normal };
            if gate(&normal) == GateDecision::Go {
                gos += 1;
                assert_eq!(gate(&drain), GateDecision::Go, "caso {}: el drenaje endureció", k);
            }
        }
        assert!(gos >= 12, "la tabla debe ejercer el invariante (Go en Normal): {}", gos);

        // Barrido exhaustivo sobre una rejilla de entradas.
        let presiones = [PressureLevel::Normal, PressureLevel::Elevated, PressureLevel::Critical];
        let avails = [None, Some(300), Some(600), Some(1000), Some(1412), Some(2000)];
        let cpus = [None, Some(50.0), Some(85.0), Some(95.0)];
        let procs = [None, Some(400.0)];
        let modos = [None, Some(BatchMode::Normal), Some(BatchMode::AwayOnly), Some(BatchMode::Off)];
        for p in presiones {
            for a in avails {
                for c in cpus {
                    for pc in procs {
                        for m in modos {
                            for model in [false, true] {
                                for mem in [8u8, 16] {
                                    for start in [5 * MIN, 60 * MIN] {
                                        for manual in [false, true] {
                                            let normal = GateInputs {
                                                pressure: p,
                                                sys_avail_mb: a,
                                                cpu_pct: c,
                                                proc_cpu_pct: pc,
                                                person_mode: m,
                                                model_loaded: model,
                                                memory_gb: mem,
                                                since_start: start,
                                                sample_age_s: a.map(|_| 10),
                                                trigger_manual: manual,
                                                ..libre()
                                            };
                                            if gate(&normal) == GateDecision::Go {
                                                let drain = GateInputs { drain: true, ..normal };
                                                assert_eq!(gate(&drain), GateDecision::Go, "{:?}", normal);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn finalize_disposition_tabla() {
        use crate::scheduled_recording::service::FailReason;
        // 9 razones × {manual, rotation}: la disposición no depende del origen.
        let tabla: [(FailReason, Disposition); 9] = [
            (FailReason::ReadError, Disposition::Retry),
            (FailReason::InvalidJson, Disposition::Permanent),
            (FailReason::NoSegmentsKey, Disposition::Permanent),
            (FailReason::EmptyTranscript, Disposition::DiscardNoSpeech),
            (FailReason::InvalidSegments, Disposition::Permanent),
            (FailReason::NoAppState, Disposition::Retry),
            (FailReason::NoUser, Disposition::Retry),
            (FailReason::OwnerMismatch, Disposition::Requeue),
            (FailReason::DbError, Disposition::Retry),
        ];
        assert_eq!(tabla.len(), FailReason::ALL.len(), "la tabla cubre todas las razones");
        for (reason, esperado) in tabla {
            for trigger in ["manual", "rotation"] {
                assert_eq!(finalize_disposition(reason, trigger), esperado, "{:?} / {}", reason, trigger);
            }
        }
    }

    #[test]
    fn can_reuse_transcript_tabla() {
        let casos: [(&str, Option<&str>, bool, bool); 4] = [
            ("finalize fallido + archivo ⇒ reusa", Some("finalize_failed:db_error"), true, true),
            ("finalize fallido sin archivo ⇒ re-transcribe", Some("finalize_failed:read_error"), false, false),
            ("otro motivo + archivo ⇒ re-transcribe", Some("interrupted"), true, false),
            ("sin motivo + archivo ⇒ re-transcribe", None, true, false),
        ];
        for (nombre, last_error, exists, esperado) in casos {
            assert_eq!(can_reuse_transcript(last_error, exists), esperado, "{}", nombre);
        }
        // Marca legacy sin motivo (filas de 0.2.63) también reusa.
        assert!(can_reuse_transcript(Some("finalize_failed"), true));
    }

    #[test]
    fn short_segment_discard_tabla() {
        let casos: [(&str, &str, Option<f64>, bool); 8] = [
            ("manual corto nunca", "manual", Some(5.0), false),
            ("rotation 29.9", "rotation", Some(29.9), true),
            ("rotation 30.0 no", "rotation", Some(30.0), false),
            ("auto_close 7", "auto_close", Some(7.0), true),
            ("sin duración no", "rotation", None, false),
            ("manual sin duración", "manual", None, false),
            ("rotation larga", "rotation", Some(3600.0), false),
            ("trigger desconocido no", "otro", Some(1.0), false),
        ];
        for (nombre, trigger, dur, esperado) in casos {
            assert_eq!(short_segment_discard(trigger, dur, 30.0), esperado, "{}", nombre);
        }
    }

    #[test]
    fn should_stop_pass_tabla() {
        assert!(!should_stop_pass(0, false, 2));
        assert!(!should_stop_pass(1, false, 2));
        assert!(should_stop_pass(2, false, 2));
        assert!(should_stop_pass(3, false, 2));
        assert!(!should_stop_pass(50, true, 2), "en drenaje no hay tope");
    }

    #[test]
    fn deferred_label_tabla() {
        for r in ["floor", "away_floor", "pressure", "no_sample", "stale_sample"] {
            assert_eq!(deferred_label(r), Some("memory"), "{}", r);
        }
        assert_eq!(deferred_label("cpu"), Some("cpu"));
        assert_eq!(deferred_label("mode_off"), Some("mode_off"));
        assert_eq!(deferred_label("mode_away_only"), Some("mode_off"));
        assert_eq!(deferred_label("startup_wait"), None);
        assert_eq!(deferred_label("streaming_active"), None);
    }

    #[test]
    fn read_segment_duration_lee_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().to_string_lossy().to_string();
        assert_eq!(read_segment_duration(&folder), None, "sin metadata.json");
        std::fs::write(tmp.path().join("metadata.json"), r#"{"duration_seconds": 12.5}"#).unwrap();
        assert_eq!(read_segment_duration(&folder), Some(12.5));
        std::fs::write(tmp.path().join("metadata.json"), r#"{"duration_seconds": null}"#).unwrap();
        assert_eq!(read_segment_duration(&folder), None);
        std::fs::write(tmp.path().join("metadata.json"), "no es json").unwrap();
        assert_eq!(read_segment_duration(&folder), None);
    }

    #[test]
    fn defer_actions_tabla() {
        let a = |clear_drain, unload_model| DeferActions { clear_drain, unload_model };
        let casos: [(&str, bool, bool, DeferActions); 9] = [
            ("pressure", true, true, a(true, true)),
            ("pressure", false, false, a(false, false)),
            ("startup_wait", true, false, a(true, false)),
            ("startup_wait", false, true, a(false, true)),
            ("floor", true, true, a(false, true)),
            ("away_floor", false, true, a(false, true)),
            ("cpu", true, false, a(false, false)),
            ("no_sample", true, true, a(false, true)),
            ("mode_off", false, false, a(false, false)),
        ];
        for (reason, drain, model, esperado) in casos {
            assert_eq!(defer_actions(reason, drain, model), esperado, "{} drain={} model={}", reason, drain, model);
        }
    }

    #[test]
    fn tuning_refresh_cada_hora() {
        assert!(!tuning_refresh_due(Duration::from_secs(0)));
        assert!(!tuning_refresh_due(Duration::from_secs(59 * 60)));
        assert!(tuning_refresh_due(Duration::from_secs(60 * 60)));
        assert!(tuning_refresh_due(Duration::from_secs(65 * 60)));
    }

    #[test]
    fn gate_path_es_la_rama() {
        assert_eq!(gate_path(&libre()), "normal");
        assert_eq!(gate_path(&GateInputs { user_away: true, ..libre() }), "away");
        assert_eq!(gate_path(&GateInputs { drain: true, ..libre() }), "drain");
        assert_eq!(gate_path(&GateInputs { drain: true, user_away: true, ..ocho_gb() }), "away", "ausente gana a drain");
        assert_eq!(
            gate_path(&GateInputs { user_away: true, tuning: modo(BatchMode::Off), ..libre() }),
            "normal",
            "con modo Off no hay rama de ausencia"
        );
        assert_eq!(
            gate_path(&GateInputs { user_away: true, drain: true, person_mode: Some(BatchMode::Off), ..libre() }),
            "drain"
        );
        assert_eq!(branch(&GateInputs { user_away: true, ..libre() }), GateBranch::Away);
    }

    #[test]
    fn piso_y_cpu_efectiva() {
        assert_eq!(memory_floor(&libre(), GateBranch::Normal), (1412, "floor"));
        assert_eq!(memory_floor(&libre(), GateBranch::Drain), (1412, "floor"));
        assert_eq!(memory_floor(&GateInputs { model_loaded: true, ..libre() }, GateBranch::Normal), (512, "floor"));
        assert_eq!(memory_floor(&libre(), GateBranch::Away), (900, "away_floor"));
        assert_eq!(effective_cpu_pct(&GateInputs { cpu_pct: Some(85.0), proc_cpu_pct: Some(400.0), ..libre() }), Some(35.0));
        assert_eq!(
            effective_cpu_pct(&GateInputs { cpu_pct: Some(10.0), proc_cpu_pct: Some(800.0), ..libre() }),
            Some(0.0),
            "satura en 0"
        );
        assert_eq!(
            effective_cpu_pct(&GateInputs { cpu_pct: Some(50.0), proc_cpu_pct: Some(100.0), cpu_cores: 0, ..libre() }),
            Some(0.0),
            "cpu_cores 0 se trata como 1"
        );
        assert_eq!(effective_cpu_pct(&GateInputs { cpu_pct: None, ..libre() }), None);
    }

    #[test]
    fn is_orphan_tabla() {
        let me = "proc-1-aaaaaaaa";
        let otro = "proc-0-deadbeef";
        let casos: [(&str, Option<&str>, bool, bool); 6] = [
            ("propia con grabación activa: VIVA (también en Stopping/rotación)", Some(me), false, false),
            ("propia con fase Idle: el stop falló antes de mark_pending", Some(me), true, true),
            ("de otro proceso mientras grabamos: huérfana (el otro murió)", Some(otro), false, true),
            ("de otro proceso en Idle: huérfana", Some(otro), true, true),
            ("sin pid (build anterior) mientras grabamos: huérfana", None, false, true),
            ("sin pid en Idle: huérfana", None, true, true),
        ];
        for (nombre, pid, idle, esperado) in casos {
            assert_eq!(is_orphan(pid, me, idle), esperado, "{}", nombre);
        }
    }

    #[test]
    fn recovery_action_tabla() {
        use RecoveryAction::*;
        let casos: [(&str, bool, bool, bool, RecoveryAction); 6] = [
            ("carpeta desaparecida", false, false, false, FolderMissing),
            ("carpeta desaparecida gana a cualquier flag", false, true, true, FolderMissing),
            ("checkpoints sin audio.mp4: merge", true, true, false, Merge),
            ("checkpoints Y audio.mp4: merge (el mp4 puede estar truncado)", true, true, true, Merge),
            ("solo audio.mp4: ya fusionado", true, false, true, AlreadyMerged),
            ("ni checkpoints ni audio.mp4", true, false, false, Nothing),
        ];
        for (nombre, folder, ckpt, audio, esperado) in casos {
            assert_eq!(recovery_action(folder, ckpt, audio), esperado, "{}", nombre);
        }
    }

    const FOLDER: &str = r"C:\Users\ana\Music\maity-recordings\Junta con Cliente X_2026-09-10_16-00";
    const HOME: &str = r"C:\Users\ana";

    #[test]
    fn motivo_sin_la_carpeta_de_la_reunion() {
        let e = format!(r"No existe {}\audio.mp4", FOLDER);
        let s = scrub_batch_error(&e, FOLDER, Some(HOME));
        assert_eq!(s, r"No existe <carpeta>\audio.mp4");
        assert!(!s.contains("Cliente X") && !s.contains("ana"));
    }

    #[test]
    fn motivo_sin_la_carpeta_con_barras_normales() {
        // ffmpeg puede repetir la ruta con `/`.
        let e = format!("ffmpeg decode terminó con exit code: 1: {}/audio.mp4: Invalid data", FOLDER.replace('\\', "/"));
        let s = scrub_batch_error(&e, FOLDER, Some(HOME));
        assert_eq!(s, "ffmpeg decode terminó con exit code: 1: <carpeta>/audio.mp4: Invalid data");
    }

    #[test]
    fn motivo_sin_el_home_del_usuario() {
        let e = r"No se pudo cargar Parakeet: C:\Users\ana\AppData\Roaming\com.maity.ai\models\parakeet\encoder.onnx";
        let s = scrub_batch_error(e, FOLDER, Some(HOME));
        assert_eq!(s, r"No se pudo cargar Parakeet: ~\AppData\Roaming\com.maity.ai\models\parakeet\encoder.onnx");
    }

    #[test]
    fn sin_home_o_texto_ajeno_queda_igual() {
        let e = "Parakeet engine mutex poisoned: PoisonError";
        assert_eq!(scrub_batch_error(e, FOLDER, None), e);
        assert_eq!(scrub_batch_error(e, FOLDER, Some("")), e);
        assert_eq!(scrub_batch_error(e, "", Some(HOME)), e);
    }

    #[test]
    fn motivo_se_trunca_sin_partir_utf8() {
        let e = "é".repeat(BATCH_ERROR_MAX_CHARS + 50);
        let s = scrub_batch_error(&e, FOLDER, Some(HOME));
        assert_eq!(s.chars().count(), BATCH_ERROR_MAX_CHARS);
        assert!(s.chars().all(|c| c == 'é'));
    }
}
