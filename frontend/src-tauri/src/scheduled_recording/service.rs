//! Servicio de grabación programada por jornada.
//!
//! Replica el patrón estructural del Meeting Detector (`meeting_detector/detector.rs`):
//! un struct con estado compartido `Arc<RwLock<_>>` + un canal MPSC de comandos + un loop
//! de fondo con `tokio::select!`. La diferencia clave (arquitectura híbrida): este servicio
//! **arranca/detiene la grabación directamente en Rust** —igual que el tray (fix UX-007)—
//! en vez de delegar al frontend, para funcionar con la ventana minimizada. Los eventos
//! hacia el frontend son best-effort, solo para sincronizar la UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use chrono::{Duration, Local, NaiveDateTime};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::{mpsc, RwLock};
use tokio::time::{interval, Duration as TokioDuration};

use crate::audio::recording_preferences::TranscriptionMode;
use crate::events;

use super::runtime_state::{self, RestoreOutcome};
use super::schedule;
use super::schedule::start_of_next_day;
use super::settings::{load_settings, save_settings, settings_file_exists, ScheduledRecordingSettings};
use super::status_snapshot;

/// Shape idéntico al `TranscriptSegment` que escribe `recording_saver` en `transcripts.json`.
/// Lo mantengo local (en vez de reusar el struct público) para dos motivos: (a) desacoplo el
/// scheduler del layout interno del saver — un cambio allí queda contenido aquí; (b) tengo
/// TODOS los campos (incluye `sequence_id` y `display_time`) para servir a los DOS consumidores
/// downstream sin doble parse: `save_transcript` (mapea a `api::models::TranscriptSegment`) y
/// el payload de sync cloud (usa `sequence_id` como `segment_index`, espejando el frontend).
#[derive(Debug, Deserialize)]
struct RawTranscriptSegment {
    id: String,
    text: String,
    audio_start_time: f64,
    audio_end_time: f64,
    duration: f64,
    display_time: String,
    sequence_id: u64,
    #[serde(default)]
    source_type: Option<String>,
}

/// Fase del scheduler. Ortogonal a la fase de grabación (`recording_phase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SchedulerPhase {
    Disabled,
    Idle,
    Armed,
    Recording,
    Grace,
    Stopping,
}

/// Razón por la que una ventana arranca pero se omite.
///
/// `pub(crate)` desde J5: `status_snapshot::idle_reason` (otro módulo del crate) necesita
/// leerla para clasificar `idle_reason`. Sigue sin usarse fuera de `scheduled_recording`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkipReason {
    ManualInProgress,
    TranscriptionNotReady,
    RearmingNextHour,
    /// Cierre automático por hora fija (J2): el rearme dura hasta el siguiente inicio de
    /// ventana, no hasta "la siguiente hora en punto" (`RearmingNextHour` es del paro manual).
    ClosedForDay,
    NoSession,
    /// Sesión viva pero sin registro completado (o desconocido) — #66.
    RegistrationIncomplete,
    /// El equipo no tiene micrófono. Piloto Dingler ago-2026.
    NoInputDevice,
    /// Windows bloquea el acceso al micrófono (privacidad del SO, `0x80070005`).
    MicAccessDenied,
    /// Fallo de arranque en back-off: se reintentará, pero no en este tick.
    StartBackoff,
    /// Update OBLIGATORIO de la Store al abrir: la jornada espera a que se
    /// instale, como máximo `MANDATORY_HOLD` (store_update.rs, sep-2026).
    UpdatePending,
}

impl SkipReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            SkipReason::ManualInProgress => "manual_in_progress",
            SkipReason::TranscriptionNotReady => "transcription_not_ready",
            SkipReason::RearmingNextHour => "rearming_next_hour",
            SkipReason::ClosedForDay => "closed_for_day",
            SkipReason::NoSession => "no_session",
            SkipReason::RegistrationIncomplete => "registration_incomplete",
            SkipReason::NoInputDevice => "no_input_device",
            SkipReason::MicAccessDenied => "mic_access_denied",
            SkipReason::StartBackoff => "start_backoff",
            SkipReason::UpdatePending => "update_pending",
        }
    }

    fn message(self) -> &'static str {
        match self {
            SkipReason::ManualInProgress => {
                "Hay una grabación manual en curso; se respeta y no se inicia la jornada."
            }
            SkipReason::TranscriptionNotReady => {
                "El motor de transcripción no está listo; se reintentará automáticamente."
            }
            SkipReason::RearmingNextHour => {
                "Grabación de jornada detenida; se reanudará a la siguiente hora en punto."
            }
            SkipReason::ClosedForDay => {
                "La jornada de hoy ya se cerró; la grabación se reanudará en tu siguiente horario."
            }
            SkipReason::NoSession => "Inicia sesión en Maity para grabar la jornada.",
            SkipReason::RegistrationIncomplete => {
                "Completa tu registro en Maity para grabar la jornada."
            }
            // Estos dos textos son deliberadamente el `user_message()` de
            // `AudioStartError`: una sola redacción por problema, venga del
            // scheduler o del toast de `audio-device-error`.
            SkipReason::NoInputDevice => "No se detectó ningún micrófono disponible.",
            SkipReason::MicAccessDenied => {
                "Windows está bloqueando el acceso al micrófono de Maity."
            }
            SkipReason::StartBackoff => {
                "No se pudo iniciar la jornada; se reintentará más tarde."
            }
            SkipReason::UpdatePending => {
                "Maity se está actualizando; la jornada empieza en cuanto termine."
            }
        }
    }
}

// ── Causa del rearme y retención de fin de sesión (#83, J1) ───────────────────
//
// Antes el rearme era un `Option<NaiveDateTime>` sin causa y la ruta de salida
// (`close_owned_segment_for_exit`, que usan logout, bandeja, `RunEvent::Exit` e
// instalación rival) reusaba `close_scheduled`, que escribía "suprimir hasta
// medianoche": un logout+login el mismo día dejaba la jornada apagada el resto del día.
// Ahora el rearme lleva causa y la salida NUNCA escribe supresión de día: pone una
// retención en memoria `SessionEnd` ANTES del stop (el loop sigue haciendo ticks
// durante la salida: el runtime de tauri es multi-hilo) que se libera en cuanto no
// hay sesión, al volver a entrar (`cancel_session_end`) o por el tope de 15 min.

/// Por qué no se debe (re)arrancar la jornada antes de `until`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RearmCause {
    /// El usuario detuvo la grabación de la jornada dentro del horario.
    UserStop,
    /// Cierre por hora fija: el día de jornada terminó.
    AutoClose,
    /// Salida, logout, instalación rival o apagado en curso. SOLO memoria.
    SessionEnd,
}

impl RearmCause {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RearmCause::UserStop => "user_stop",
            RearmCause::AutoClose => "auto_close",
            RearmCause::SessionEnd => "session_end",
        }
    }

    /// Aviso que corresponde mientras el rearme de esta causa siga vigente (J2/AC-4).
    /// `SessionEnd` no tiene aviso: en el arm de arranque siempre gana antes la retención
    /// de fin de sesión (más arriba en `evaluate_tick`), así que este brazo es inalcanzable
    /// para esa causa — se deja `None` en vez de un `unreachable!` para no volver frágil el
    /// tipo ante un reordenamiento futuro del arm.
    fn skip_reason(self) -> Option<SkipReason> {
        match self {
            RearmCause::UserStop => Some(SkipReason::RearmingNextHour),
            RearmCause::AutoClose => Some(SkipReason::ClosedForDay),
            RearmCause::SessionEnd => None,
        }
    }
}

/// Rearme vigente: no arrancar la jornada antes de `until`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rearm {
    pub(crate) until: NaiveDateTime,
    pub(crate) cause: RearmCause,
    pub(crate) set_at: NaiveDateTime,
}

impl Rearm {
    /// Paro del usuario dentro del horario: hasta la siguiente hora en punto.
    pub(crate) fn user_stop(now: NaiveDateTime) -> Self {
        Self {
            until: schedule::next_hour_boundary(now),
            cause: RearmCause::UserStop,
            set_at: now,
        }
    }

    /// Cierre por hora fija: hasta el siguiente inicio de ventana (turno 22-06 que cierra
    /// a las 06:00 conserva 22:00-00:00 en vez de perderlo hasta medianoche, J2/AC-4).
    /// Sin ventana futura configurada (`next_fire_at` devuelve `None`) cae a medianoche.
    pub(crate) fn auto_close(now: NaiveDateTime, settings: &ScheduledRecordingSettings) -> Self {
        Self {
            until: schedule::next_fire_at(now, settings).unwrap_or_else(|| start_of_next_day(now)),
            cause: RearmCause::AutoClose,
            set_at: now,
        }
    }

    /// Retención de fin de sesión: tope corto (backstop si la sesión nunca se limpia).
    pub(crate) fn session_end(now: NaiveDateTime) -> Self {
        Self {
            until: now + Duration::minutes(SESSION_END_HOLD_MINUTES),
            cause: RearmCause::SessionEnd,
            set_at: now,
        }
    }
}

/// Quién pide el cierre del segmento propio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseTrigger {
    /// Cierre por hora fija desde `evaluate_tick`.
    AutoClose,
    /// Salida de la app, logout, instalación rival o apagado.
    SessionEnd,
}

/// Tope de la retención de fin de sesión (backstop si la sesión nunca se limpia).
pub(crate) const SESSION_END_HOLD_MINUTES: i64 = 15;

/// Bandera de fin de sesión SIN lock. Hay una sola instancia del servicio, así que vive a
/// nivel de módulo: toda ruta de salida la marca de forma síncrona ANTES de pedir el
/// `RwLock` del servicio, de modo que un timeout de ese lock nunca la deja en `false`
/// (el tick escribiría entonces un rearme `UserStop` en plena salida).
pub(crate) static SESSION_ENDING: AtomicBool = AtomicBool::new(false);

/// Marca que la sesión está terminando (salida, logout, instalación rival). Síncrona.
pub fn mark_session_ending() {
    SESSION_ENDING.store(true, Ordering::SeqCst);
}

/// Limpia la bandera de fin de sesión. Síncrona.
pub fn clear_session_ending_flag() {
    SESSION_ENDING.store(false, Ordering::SeqCst);
}

fn session_ending_flag() -> bool {
    SESSION_ENDING.load(Ordering::SeqCst)
}

/// Calcula la transición de `idle_reason` desde la instantánea publicada (J5) y, si hay
/// algo que reportar, la emite por el outbox en una task aparte — para no retrasar quien
/// llama (el `initialize`/`update_settings` retienen el lock exterior del servicio y el
/// loop no debe demorar el tick por una emisión de telemetría).
fn spawn_idle_reason_emit<R: Runtime>(app: &AppHandle<R>) {
    let now = Local::now().naive_local();
    let rec = crate::audio::recording_phase::current_phase();
    if let Some(payload) = status_snapshot::take_idle_transition(rec, now) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::logging::telemetry::emit::emit_event(
                &app,
                crate::logging::telemetry::context::process_session_id(),
                crate::logging::telemetry::catalog::JORNADA_IDLE_REASON_CHANGED,
                payload,
                Some(crate::logging::telemetry::status::TelemetryStatus::Ok),
                None,
                None,
            )
            .await;
        });
    }
}

/// Emite `jornada.settings_changed` solo si `changed_fields` encontró un diff real —
/// el gate de activación (`ScheduledRecordingSetupGate.tsx`) llama `update_settings` dos
/// veces con el mismo contenido y eso debe dejar UNA sola fila. En task aparte por el
/// mismo motivo que `spawn_idle_reason_emit`: no retrasar a quien llama.
fn spawn_settings_changed_emit<R: Runtime>(
    app: &AppHandle<R>,
    from: status_snapshot::JornadaConfig,
    to: status_snapshot::JornadaConfig,
) {
    let changed = status_snapshot::changed_fields(&from, &to);
    if changed.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::logging::telemetry::emit::emit_event(
            &app,
            crate::logging::telemetry::context::process_session_id(),
            crate::logging::telemetry::catalog::JORNADA_SETTINGS_CHANGED,
            serde_json::json!({ "from": from, "to": to, "changed": changed }),
            Some(crate::logging::telemetry::status::TelemetryStatus::Ok),
            None,
            None,
        )
        .await;
    });
}

fn log_rearm(r: &Rearm) {
    info!(
        "[scheduled] rearme {} hasta {} (puesto {})",
        r.cause.as_str(),
        r.until,
        r.set_at
    );
}

// ── Back-off de arranque (piloto Dingler, ago-2026) ───────────────────────────
//
// El tick de 30 s reintentaba el arranque indefinidamente y etiquetaba TODO fallo
// como `TranscriptionNotReady` ("se reintentará automáticamente"): una razón que
// además de equivocada se auto-justificaba. Una usuaria sin micrófono generó 965
// `recording_start_failed` en 8 h — el 27 % de `platform_logs` de todo el piloto.
//
// La política distingue por causa porque los dos fallos no son simétricos: sin
// hardware no hay nada que esperar, mientras que un permiso denegado el usuario
// SÍ lo puede conceder sin reconectar nada.

/// Nº de fallos consecutivos sin micrófono antes de parar por hoy.
/// Dos (60 s) y no uno: absorbe un hueco de enumeración durante un re-emparejamiento.
const NO_INPUT_HALT_AFTER: u32 = 2;
/// Nº de fallos consecutivos por permiso denegado antes de parar por hoy.
const MIC_DENIED_HALT_AFTER: u32 = 5;
/// Escalada para el permiso denegado, en segundos.
const MIC_DENIED_BACKOFF_SECS: [i64; 4] = [60, 120, 300, 900];
/// Escalada para el resto de fallos, en segundos.
const OTHER_BACKOFF_SECS: [i64; 3] = [60, 120, 300];
/// Cadencia del sondeo barato de enumeración mientras se está parado sin micrófono.
const NO_INPUT_PROBE_SECS: i64 = 300;

/// Causa clasificada de un fallo de arranque, a efectos de política de reintento.
///
/// `pub(crate)` desde J5 (queda disponible para `status_snapshot`, aunque hoy solo lo
/// consume este archivo vía `BackoffView.code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartFailureKind {
    /// El equipo no tiene micrófono (`AudioStartError::MicNotFound`).
    NoInputDevice,
    /// Windows deniega el acceso (`0x80070005`).
    MicAccessDenied,
    /// Cualquier otra cosa (motor de transcripción no listo, etc.).
    Other,
}

impl StartFailureKind {
    /// Clasifica reusando `audio::device_errors`, que mira el HRESULT antes que
    /// el texto — Windows traduce sus mensajes, así que ramificar por substring
    /// funciona en la máquina del desarrollador y falla en la del usuario.
    fn classify(raw: &str) -> Self {
        use crate::audio::device_errors::AudioStartError;
        match crate::audio::device_errors::classify_device_error(raw) {
            AudioStartError::MicNotFound => Self::NoInputDevice,
            AudioStartError::MicPermissionDenied => Self::MicAccessDenied,
            _ => Self::Other,
        }
    }

    /// Razón de omisión que ve el usuario mientras esta causa esté vigente.
    fn skip_reason(self) -> SkipReason {
        match self {
            Self::NoInputDevice => SkipReason::NoInputDevice,
            Self::MicAccessDenied => SkipReason::MicAccessDenied,
            Self::Other => SkipReason::TranscriptionNotReady,
        }
    }
}

/// Estado del back-off tras uno o más fallos de arranque consecutivos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StartBackoff {
    kind: StartFailureKind,
    /// Código estable de `audio::device_errors::classify_device_error(raw).code()`
    /// (J5): telemetría necesita el código real (`mic_not_found` / `mic_permission_denied` /
    /// `mic_in_use` / `mic_format_unsupported` / `audio_unknown`), no solo el `kind` de la
    /// política de reintento (que agrupa varios códigos bajo `Other`). Si la causa cambia
    /// de un fallo a otro, `code` es siempre el del fallo ACTUAL.
    code: &'static str,
    consecutive: u32,
    /// Antes de este instante no se vuelve a intentar.
    retry_at: NaiveDateTime,
    /// `true` = no se intenta más hoy; sólo lo levanta un re-arme explícito
    /// (`CheckNow` / guardar ajustes) o el sondeo barato de micrófono.
    halted_for_day: bool,
    /// Latch: ya se notificó este episodio. Evita repetir el toast nativo.
    notified: bool,
}

/// Resultado de aplicar la política a un fallo. Función pura para poder testearla.
fn next_backoff(
    kind: StartFailureKind,
    consecutive: u32,
    now: NaiveDateTime,
) -> (NaiveDateTime, bool) {
    let idx = consecutive.saturating_sub(1) as usize;
    match kind {
        // Sin micrófono no hay nada que esperar: se para y se sondea barato.
        StartFailureKind::NoInputDevice => {
            if consecutive >= NO_INPUT_HALT_AFTER {
                (now + Duration::seconds(NO_INPUT_PROBE_SECS), true)
            } else {
                (now, false)
            }
        }
        // El permiso SÍ se puede conceder sin tocar hardware: se reintenta con
        // escalada antes de rendirse por hoy.
        StartFailureKind::MicAccessDenied => {
            if consecutive >= MIC_DENIED_HALT_AFTER {
                (start_of_next_day(now), true)
            } else {
                let secs = MIC_DENIED_BACKOFF_SECS[idx.min(MIC_DENIED_BACKOFF_SECS.len() - 1)];
                (now + Duration::seconds(secs), false)
            }
        }
        // Fallos transitorios: escalada corta y nunca alto (el motor puede
        // terminar de descargarse en cualquier momento).
        StartFailureKind::Other => {
            let secs = OTHER_BACKOFF_SECS[idx.min(OTHER_BACKOFF_SECS.len() - 1)];
            (now + Duration::seconds(secs), false)
        }
    }
}

/// Comandos hacia el loop de fondo.
#[derive(Debug)]
pub enum SchedulerCommand {
    Stop,
    UpdateSettings(ScheduledRecordingSettings),
    CheckNow,
}

/// Estado que comparten el servicio y su loop de fondo.
///
/// CONTRATO DE LOCKS: jamás sostener un guard de estos `RwLock` a través de un `.await`
/// (tokio es write-preferring: un `write()` posterior del MISMO task se auto-deadlockea).
/// Leer con snapshot en statement propio (`let v = *lock.read().await;`) antes de llamar
/// helpers async que escriben el mismo lock. Cuidado especial con `if let`: el scrutinee
/// mantiene el guard vivo todo el bloque en edition 2021.
#[derive(Clone)]
struct SchedulerShared {
    settings: Arc<RwLock<ScheduledRecordingSettings>>,
    is_running: Arc<RwLock<bool>>,
    phase: Arc<RwLock<SchedulerPhase>>,
    /// `true` si la grabación ACTIVA fue iniciada por este scheduler (ownership, §9).
    owned: Arc<AtomicBool>,
    /// Instante en que arrancó la grabación que poseemos (para calcular el cierre por hora fija
    /// de forma robusta a turnos noche). `None` cuando no poseemos ninguna grabación.
    owned_since: Arc<RwLock<Option<NaiveDateTime>>>,
    /// Rearme vigente con su causa: NO (re)arrancar una grabación programada antes de
    /// `until`. `UserStop` (paro manual, siguiente hora en punto), `AutoClose` (cierre por
    /// hora fija, siguiente inicio de ventana) o `SessionEnd` (retención de salida/logout:
    /// SOLO memoria, nunca se persiste; la acompaña la bandera estática `SESSION_ENDING`).
    ///
    /// ÚNICO escritor: `update_rearm`/`set_rearm` (J4), que además persiste `UserStop` y
    /// `AutoClose` en `runtime_state` — salvo la restauración de `initialize`, que ya viene
    /// del disco.
    rearm: Arc<RwLock<Option<Rearm>>>,
    /// Serializa la E/S del archivo de supresión (J4). Mutex PROPIO, fuera del contrato de
    /// los `RwLock` de arriba: SÍ cruza el `.await` de la E/S, y nunca se toma sosteniendo
    /// un guard de ellos.
    persist_lock: Arc<tokio::sync::Mutex<()>>,
    /// Ruta del archivo de supresión. Se fija en `initialize`; vacía (tests, o sin
    /// `app_local_data_dir`) ⇒ el rearme vive solo en memoria.
    runtime_path: Arc<std::sync::OnceLock<std::path::PathBuf>>,
    /// Límite del periodo de gracia del cierre por hora fija (None salvo en fase Grace).
    grace_deadline: Arc<RwLock<Option<NaiveDateTime>>>,
    /// Back-off tras fallos de arranque. `None` = sin fallos pendientes.
    ///
    /// Deliberadamente separado de `rearm`: aquél lleva su propia causa y su
    /// propio aviso y lo limpia el arm de reposo, así que reusarlo mezclaría
    /// mensajes distintos para el usuario.
    start_backoff: Arc<RwLock<Option<StartBackoff>>>,
}

impl SchedulerShared {
    fn new() -> Self {
        Self {
            settings: Arc::new(RwLock::new(ScheduledRecordingSettings::default())),
            is_running: Arc::new(RwLock::new(false)),
            phase: Arc::new(RwLock::new(SchedulerPhase::Disabled)),
            owned: Arc::new(AtomicBool::new(false)),
            owned_since: Arc::new(RwLock::new(None)),
            rearm: Arc::new(RwLock::new(None)),
            persist_lock: Arc::new(tokio::sync::Mutex::new(())),
            runtime_path: Arc::new(std::sync::OnceLock::new()),
            grace_deadline: Arc::new(RwLock::new(None)),
            start_backoff: Arc::new(RwLock::new(None)),
        }
    }
}

/// Estado expuesto al frontend (`get_scheduled_recording_status`).
#[derive(Debug, Clone, Serialize)]
pub struct ScheduledStatus {
    pub phase: SchedulerPhase,
    pub running: bool,
    pub enabled: bool,
    pub in_window: bool,
    pub next_fire_at: Option<String>,
}

/// Servicio de grabación programada.
pub struct ScheduledRecordingService {
    shared: SchedulerShared,
    command_tx: Option<mpsc::Sender<SchedulerCommand>>,
}

impl ScheduledRecordingService {
    pub fn new() -> Self {
        Self {
            shared: SchedulerShared::new(),
            command_tx: None,
        }
    }

    /// Carga settings persistidos en el estado compartido.
    pub async fn initialize<R: Runtime>(&mut self, app_handle: &AppHandle<R>) -> Result<()> {
        // `settings_load` (J5/AC-7): distingue, para telemetría, "primer arranque sin
        // archivo todavía" de un JSON corrupto/ilegible — ambos caen en el mismo
        // `unwrap_or_default()`, pero solo el segundo es un error real.
        let had_file = settings_file_exists(app_handle);
        let (settings, load) = match load_settings(app_handle).await {
            Ok(s) => (s, if had_file { "ok" } else { "missing" }),
            Err(e) => {
                warn!("[scheduled] no se pudieron cargar los settings: {}", e);
                (ScheduledRecordingSettings::default(), "error")
            }
        };
        *self.shared.settings.write().await = settings.clone();
        self.restore_persisted_rearm(app_handle).await;
        status_snapshot::publish_settings(&settings, load);
        spawn_idle_reason_emit(app_handle);
        info!("Scheduled recording service initialized");
        Ok(())
    }

    /// Restaura la supresión persistida (J4/AC-6): paro del usuario (hasta la siguiente
    /// hora en punto) y cierre del día (hasta el siguiente horario) sobreviven al reinicio.
    /// Corre en `initialize`, ANTES de que exista el loop (el setup lo llama bajo `write()`
    /// antes de `start()`), y aunque `enabled=false`. NO se persiste ni restaura el back-off
    /// (reiniciar es un reintento legítimo) ni el ownership.
    async fn restore_persisted_rearm<R: Runtime>(&self, app_handle: &AppHandle<R>) {
        let path = match runtime_state::state_path(app_handle) {
            Ok(p) => p,
            Err(e) => {
                warn!("[scheduled] sin ruta para el estado de supresión: {}", e);
                return;
            }
        };
        // `OnceLock::set` devuelve Err si ya estaba fijada (initialize repetido): se ignora.
        let _ = self.shared.runtime_path.set(path.clone());
        let Some(content) = runtime_state::read_to_string_opt(&path).await else {
            return;
        };
        let now = Local::now().naive_local();
        match runtime_state::restore(&content, now) {
            RestoreOutcome::Restored(r) => {
                info!(
                    "[scheduled] supresión restaurada: {} hasta {} (puesta {})",
                    r.cause.as_str(),
                    r.until,
                    r.set_at
                );
                // ÚNICA excepción a "`update_rearm` es el único escritor": el valor viene
                // del disco, así que no hay nada que persistir.
                *self.shared.rearm.write().await = Some(r);
            }
            RestoreOutcome::Empty => {
                let _ = runtime_state::write_to_path(&path, None).await;
            }
            RestoreOutcome::Discard(why) => {
                warn!("[scheduled] estado de supresión descartado ({})", why);
                let _ = runtime_state::write_to_path(&path, None).await;
            }
            RestoreOutcome::Ignore(why) => {
                warn!("[scheduled] estado de supresión ignorado ({}); no se borra", why);
            }
        }
    }

    /// Arranca el loop de fondo (idempotente: no-op si ya corre).
    pub async fn start<R: Runtime + 'static>(&mut self, app_handle: AppHandle<R>) -> Result<()> {
        if *self.shared.is_running.read().await {
            return Ok(());
        }

        let (tx, rx) = mpsc::channel::<SchedulerCommand>(32);
        self.command_tx = Some(tx);
        *self.shared.is_running.write().await = true;

        let shared = self.shared.clone();
        // Nueva generación ANTES del spawn: un tick tardío de un loop anterior (ya
        // detenido) nunca debe pisar la instantánea de éste (J5).
        let gen = status_snapshot::begin_loop();
        // Clon PROPIO para la emisión: `app_handle` se mueve al loop de abajo.
        let handle_for_emit = app_handle.clone();
        tokio::spawn(async move {
            run_scheduler_loop(app_handle, shared, rx, gen).await;
        });
        spawn_idle_reason_emit(&handle_for_emit);

        info!("Scheduled recording loop spawned");
        Ok(())
    }

    /// Detiene el loop de fondo. No detiene una grabación en curso (eso lo decide el loop).
    pub async fn stop(&mut self) {
        *self.shared.is_running.write().await = false;
        if let Some(tx) = &self.command_tx {
            let _ = tx.send(SchedulerCommand::Stop).await;
        }
        self.command_tx = None;
        *self.shared.phase.write().await = SchedulerPhase::Disabled;
        // Sin `AppHandle` aquí: no emite. La transición a `jornada_off` la emite
        // `update_settings`, que en `set_scheduled_recording_enabled` corre ANTES del
        // `stop()` (J5; ver Trampas del plan).
        status_snapshot::publish_stopped();
        info!("Scheduled recording loop stopped");
    }

    pub async fn get_settings(&self) -> ScheduledRecordingSettings {
        self.shared.settings.read().await.clone()
    }

    /// Persiste settings, actualiza el estado compartido y notifica al loop.
    pub async fn update_settings<R: Runtime>(
        &self,
        app_handle: &AppHandle<R>,
        settings: ScheduledRecordingSettings,
    ) -> Result<(), String> {
        save_settings(app_handle, &settings)
            .await
            .map_err(|e| format!("Failed to save scheduled recording settings: {}", e))?;
        let (from, to) = {
            let mut guard = self.shared.settings.write().await;
            let from = status_snapshot::JornadaConfig::from(&*guard);
            *guard = settings.clone();
            (from, status_snapshot::JornadaConfig::from(&settings))
        };
        status_snapshot::publish_settings(&settings, "ok");
        spawn_idle_reason_emit(app_handle);
        spawn_settings_changed_emit(app_handle, from, to);
        if let Some(tx) = &self.command_tx {
            let _ = tx.send(SchedulerCommand::UpdateSettings(settings)).await;
        }
        Ok(())
    }

    pub async fn is_running(&self) -> bool {
        *self.shared.is_running.read().await
    }

    pub async fn get_status(&self) -> ScheduledStatus {
        let settings = self.shared.settings.read().await.clone();
        let phase = *self.shared.phase.read().await;
        let running = *self.shared.is_running.read().await;
        let now = Local::now().naive_local();
        let next_fire_at =
            schedule::next_fire_at(now, &settings).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string());
        let in_window = schedule::active_window_at(now, &settings).is_some();
        ScheduledStatus {
            phase,
            running,
            enabled: settings.enabled,
            in_window,
            next_fire_at,
        }
    }

    pub async fn check_now(&self) -> Result<()> {
        if let Some(tx) = &self.command_tx {
            tx.send(SchedulerCommand::CheckNow)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to send check command: {}", e))?;
        }
        Ok(())
    }

    /// Cierra y persiste el segmento de jornada que poseemos ANTES de que la app salga
    /// (o de que se cierre la sesión). Reusa `close_scheduled` (stop + finalize a SQLite +
    /// sync jobs), que es idempotente frente al scheduler vía StopGate. NUNCA suprime el
    /// día: pone la retención de fin de sesión (memoria) antes del stop y cierra con
    /// `CloseTrigger::SessionEnd`, que no escribe rearme. Devuelve `true` si había
    /// segmento propio.
    pub async fn close_owned_segment_for_exit<R: Runtime>(&self, app: &AppHandle<R>) -> bool {
        if !self.shared.owned.load(Ordering::SeqCst) {
            return false;
        }
        // Snapshot (contrato de locks de SchedulerShared): jamás guard vivo cruzando el await.
        let owned_since_snapshot = *self.shared.owned_since.read().await;
        let Some(since) = owned_since_snapshot else {
            return false;
        };
        // Orden OBLIGATORIO: retención ANTES de soltar ownership, así un tick concurrente
        // cae en la retención y nunca en el brazo de "paro externo" (que escribiría UserStop).
        self.begin_session_end().await;
        self.shared.owned.store(false, Ordering::SeqCst);
        let settings = self.shared.settings.read().await.clone();
        let now = Local::now().naive_local();
        info!("[scheduled] salida de la app con jornada activa: cerrando y guardando segmento");
        close_scheduled(app, &self.shared, &settings, since, now, CloseTrigger::SessionEnd).await;
        true
    }

    /// Pone la retención de fin de sesión: bandera + rearme en memoria `SessionEnd`
    /// (hasta `now + SESSION_END_HOLD_MINUTES`). Idempotente: una retención vigente no se
    /// extiende y un `UserStop`/`AutoClose` vigente se conserva (ya impide arrancar).
    /// Sin E/S de disco: la bandera se pone DENTRO del guard y ANTES de calcular el valor,
    /// así `update_rearm` la ve puesta y no toca el archivo (un `UserStop` persistido
    /// conservado durante la salida sigue en disco; la retención jamás lo borra).
    pub async fn begin_session_end(&self) {
        let now = Local::now().naive_local();
        // Bandera y rearme bajo el MISMO guard de escritura: así un tick que libera la
        // retención nunca intercala su `store(false)` entre ambos. Sin `.await` dentro.
        update_rearm(&self.shared, |cur| {
            mark_session_ending();
            hold_for_session_end(cur, now)
        })
        .await;
    }

    /// Quita la retención de fin de sesión (bandera + rearme `SessionEnd`). Un rearme
    /// `UserStop`/`AutoClose` se conserva. Lo llaman el login/logout (transición de sesión)
    /// y la instalación rival fallida.
    /// La bandera se limpia ANTES de soltar la retención: `SessionEnd` y `None` tienen la
    /// misma proyección persistible, así que no hay E/S.
    pub async fn cancel_session_end(&self) {
        let (prev, _) = update_rearm(&self.shared, |cur| {
            clear_session_ending_flag();
            match cur {
                Some(r) if r.cause == RearmCause::SessionEnd => None,
                other => other,
            }
        })
        .await;
        if matches!(prev, Some(r) if r.cause == RearmCause::SessionEnd) {
            info!("[scheduled] retención de fin de sesión liberada");
        }
    }
}

impl Default for ScheduledRecordingService {
    fn default() -> Self {
        Self::new()
    }
}

/// Loop principal del scheduler. Evalúa el reloj contra las ventanas en cada tick.
async fn run_scheduler_loop<R: Runtime>(
    app: AppHandle<R>,
    shared: SchedulerShared,
    mut command_rx: mpsc::Receiver<SchedulerCommand>,
    gen: u64,
) {
    let mut tick = {
        let s = shared.settings.read().await;
        interval(TokioDuration::from_secs(s.check_interval_seconds.max(5) as u64))
    };

    // Monitor de procesos para la señal de actividad del periodo de gracia (D4).
    let mut process_monitor = crate::meeting_detector::process_monitor::ProcessMonitor::new();

    // Cambios locales solo para detectar transiciones (evita re-emitir el mismo evento).
    let mut prev_phase: Option<SchedulerPhase> = None;
    let mut prev_skip: Option<SkipReason> = None;

    info!("Scheduled recording loop started");

    loop {
        tokio::select! {
            _ = tick.tick() => {
                if !*shared.is_running.read().await {
                    break;
                }

                let settings = shared.settings.read().await.clone();
                // Wall-clock absoluto: robusto ante sleep/suspend y DST (§11).
                let now = Local::now().naive_local();

                let (new_phase, skip) =
                    evaluate_tick(&app, &shared, &settings, now, &mut process_monitor, gen).await;

                *shared.phase.write().await = new_phase;

                // Instantánea para telemetría (J5), en TODOS los ticks (no solo en el
                // cambio de fase: `idle_reason` puede cambiar sin que cambie `new_phase`,
                // p. ej. de `mic_in_use` a `start_failed` dentro de la misma fase Armed).
                {
                    let rearm = *shared.rearm.read().await;
                    let backoff = *shared.start_backoff.read().await;
                    status_snapshot::publish_tick(
                        gen,
                        new_phase,
                        skip,
                        rearm,
                        backoff.map(|b| status_snapshot::BackoffView {
                            code: b.code,
                            consecutive: b.consecutive,
                            halted_for_day: b.halted_for_day,
                        }),
                    );
                }
                spawn_idle_reason_emit(&app);

                if prev_phase != Some(new_phase) {
                    emit_status(&app, new_phase, &settings, now);
                    prev_phase = Some(new_phase);
                }
                if prev_skip != skip {
                    if let Some(reason) = skip {
                        emit_skipped(&app, reason);
                    }
                    prev_skip = skip;
                }
            }

            Some(cmd) = command_rx.recv() => {
                match cmd {
                    SchedulerCommand::Stop => {
                        info!("Scheduled recording loop received stop");
                        break;
                    }
                    SchedulerCommand::UpdateSettings(new_settings) => {
                        let old = shared.settings.read().await.check_interval_seconds;
                        if new_settings.check_interval_seconds != old {
                            tick = interval(TokioDuration::from_secs(
                                new_settings.check_interval_seconds.max(5) as u64,
                            ));
                        }
                        *shared.settings.write().await = new_settings;
                        // Guardar ajustes es un acto deliberado del usuario: se
                        // interpreta como "ya lo arreglé, vuelve a intentar".
                        *shared.start_backoff.write().await = None;
                        info!("Scheduled recording settings updated");
                    }
                    SchedulerCommand::CheckNow => {
                        // "Evaluar ahora" es el escape hatch del alto del día:
                        // el usuario concedió el permiso y quiere reintentar ya.
                        *shared.start_backoff.write().await = None;
                        // "Evaluar ahora" evalúa en el siguiente instante (el
                        // `reset()` de tokio suma un periodo completo; por eso
                        // `reset_immediately`).
                        tick.reset_immediately();
                    }
                }
            }
        }
    }

    info!("Scheduled recording loop ended");
}

/// Evalúa una iteración y ejecuta los efectos (arranque/paro/notificación).
/// Devuelve la nueva fase + una eventual razón de omisión (para los eventos del loop).
async fn evaluate_tick<R: Runtime>(
    app: &AppHandle<R>,
    shared: &SchedulerShared,
    settings: &ScheduledRecordingSettings,
    now: NaiveDateTime,
    process_monitor: &mut crate::meeting_detector::process_monitor::ProcessMonitor,
    gen: u64,
) -> (SchedulerPhase, Option<SkipReason>) {
    if !settings.enabled {
        shared.owned.store(false, Ordering::SeqCst);
        *shared.owned_since.write().await = None;
        return (SchedulerPhase::Disabled, None);
    }

    // --- Retención de fin de sesión (J1). Mientras la salida/logout está en curso no se
    // muta nada ni se avisa. Se libera en cuanto no hay sesión o venció el tope, y este
    // mismo tick sigue con la evaluación normal: un logout+login reanuda en ≤ 1 tick.
    if session_ending_flag() {
        // `has_session` ANTES de tomar el guard: jamás guard vivo cruzando un `.await`.
        let has_session = crate::state::has_session(app).await;
        // La bandera se limpia DENTRO del guard y antes de soltar la retención: `SessionEnd`
        // y `None` proyectan igual ⇒ sin E/S (J4).
        let mut still_held = true;
        update_rearm(shared, |rearm| {
            if should_release_hold(rearm, has_session, now) {
                still_held = false;
                clear_session_ending_flag();
                if matches!(rearm, Some(r) if r.cause == RearmCause::SessionEnd) {
                    return None;
                }
            }
            rearm
        })
        .await;
        if still_held {
            return (SchedulerPhase::Armed, None);
        }
        info!("[scheduled] retención de fin de sesión liberada (sesión={})", has_session);
    }

    let active = schedule::active_window_at(now, settings).cloned();
    let is_rec = crate::audio::recording_commands::is_recording_active_fn();
    let owned = shared.owned.load(Ordering::SeqCst);

    // --- Cierre por hora fija (Incremento 3; headless-safe desde el gap #54). Aplica a NUESTRA
    // grabación esté o no en ventana, porque depende de un instante ABSOLUTO (no del borde de la
    // ventana). Reutiliza el periodo de gracia: si a la hora de cierre sigue una reunión abierta,
    // espera hasta el margen. La mutación de estado del scheduler vive DENTRO de
    // `close_scheduled` (todos sus paths de salida limpian ownership/grace y setean rearm).
    if owned && is_rec && settings.auto_close_enabled {
        // Snapshot en statement propio: el guard se suelta al terminar el `let`. Con
        // `if let Some(x) = *lock.read().await` el guard vive todo el bloque (edition 2021)
        // y `close_scheduled` escribe este mismo RwLock → self-deadlock permanente del loop.
        let owned_since_snapshot = *shared.owned_since.read().await;
        if let Some(since) = owned_since_snapshot {
            if let Some(close_at) = schedule::auto_close_at(since, &settings.auto_close_time) {
                if now >= close_at {
                    let deadline = {
                        let mut guard = shared.grace_deadline.write().await;
                        if guard.is_none() {
                            *guard =
                                Some(close_at + Duration::minutes(settings.grace_period_minutes as i64));
                        }
                        guard.expect("grace_deadline just set")
                    };
                    let still_active =
                        settings.grace_period_minutes > 0 && process_monitor.is_meeting_active();

                    if now >= deadline || !still_active {
                        info!(
                            "[scheduled] cierre por hora fija {} (past_deadline={}, still_active={})",
                            settings.auto_close_time,
                            now >= deadline,
                            still_active
                        );
                        let phase = close_scheduled(
                            app,
                            shared,
                            settings,
                            since,
                            now,
                            CloseTrigger::AutoClose,
                        )
                        .await;
                        return (phase, None);
                    }
                    return (SchedulerPhase::Grace, None);
                }
            }
        }
    }

    // --- Rotación por hora (Incremento 4; ON por defecto desde 0.2.52, apagable en Settings).
    // Como el cierre por hora fija, actúa sobre NUESTRA grabación por un instante ABSOLUTO,
    // pero SOLO dentro de la ventana: en overtime el cierre lo maneja `auto_close`. Deriva la
    // frontera de `owned_since`, así que no añade estado nuevo y es robusto a sleep/suspend
    // (un salto de horas dispara UNA sola rotación).
    if owned && is_rec && settings.hourly_rotation_enabled {
        // Mismo patrón que auto_close: snapshot y soltar el guard ANTES del await de
        // `rotate_scheduled`, que escribe `owned_since` (deadlock que congeló la rotación
        // tras el primer disparo en 0.2.52 — auditoría jul-2026).
        let owned_since_snapshot = *shared.owned_since.read().await;
        if let Some(since) = owned_since_snapshot {
            if schedule::should_rotate(since, now, active.is_some(), settings.hourly_rotation_enabled) {
                info!(
                    "[scheduled] rotación por hora: cerrando segmento (arranque {}) @ {}",
                    since, now
                );
                let phase = rotate_scheduled(app, shared, settings, since, now).await;
                return (phase, None);
            }
        }
    }

    match (owned, active.as_ref()) {
        // Dentro de ventana y NO somos dueños de una grabación → intentar arrancar.
        (false, Some(_)) => {
            // Sin sesión no se arranca la jornada: al loguearse, el siguiente
            // tick (≤ check_interval) la inicia desde ese momento. Los paths de
            // cierre/rotación NO llevan este gate — si la sesión muere con una
            // grabación owned, el cierre debe poder correr igual.
            if !crate::state::has_session(app).await {
                return (SchedulerPhase::Armed, Some(SkipReason::NoSession));
            }
            // Gate de registro (#66): la jornada era el camino por el que una
            // cuenta sin registrar grababa a diario. Al completar el formulario
            // el frontend sincroniza `set_registration_status(true)` y el
            // siguiente tick arranca. El embudo `initialize_recording` también
            // lo rechaza; aquí se skipea antes para no quemar un intento.
            if !crate::state::registration_completed(app).await {
                return (SchedulerPhase::Armed, Some(SkipReason::RegistrationIncomplete));
            }
            // Update OBLIGATORIO al abrir: esperar a que se instale (máx. 10 min;
            // store_update.rs). Solo el ARRANQUE: cierre y rotación no pasan por aquí.
            if crate::store_update::jornada_held_for_update() {
                return (SchedulerPhase::Armed, Some(SkipReason::UpdatePending));
            }

            // ¿Re-arme pendiente (paro manual reciente o supresión por cierre)? No arrancar aún.
            // El aviso depende de la causa (J2/AC-4): `UserStop` promete "la siguiente hora en
            // punto", `AutoClose` promete "tu siguiente horario" (turno 22-06 cerrado a las
            // 06:00 ya no se come 22:00-00:00, porque `Rearm::auto_close` apunta al próximo
            // `next_fire_at`, no a medianoche).
            {
                let rearm = *shared.rearm.read().await;
                if let Some(r) = rearm {
                    if now < r.until {
                        return (SchedulerPhase::Armed, r.cause.skip_reason());
                    }
                    // Vencido: limpiarlo (y borrar el archivo). Re-comprobado bajo el guard
                    // para no pisar un rearme que se haya puesto entre la lectura y aquí.
                    clear_rearm_if_expired(shared, now).await;
                }
            }

            // Respetar cualquier grabación que no iniciamos nosotros (manual / tray) (D3).
            if is_rec {
                return (SchedulerPhase::Armed, Some(SkipReason::ManualInProgress));
            }

            // ¿Back-off tras fallos previos? Va justo ANTES del intento, que es
            // la parte cara: sin esto, un equipo sin micrófono quema 120
            // arranques por hora y otras tantas filas de telemetría.
            if let Some(reason) = check_start_backoff(shared, now).await {
                return (SchedulerPhase::Armed, Some(reason));
            }

            // Publica la fase ANTES de arrancar (F2): `start_recording_with_meeting_name`
            // emite `recording-started`, y el latido `recording-start` lee el SLOT antes
            // de que este tick llegue a `publish_tick`. Si el arranque falla, el
            // `publish_tick` de este mismo tick sobrescribe esto con la fase real.
            status_snapshot::publish_starting(gen);

            // Arranque autónomo (ruta Rust-directa, igual que el tray).
            let meeting_name = render_segment_name(settings, now);
            match crate::audio::recording_commands::start_recording_with_meeting_name(
                app.clone(),
                Some(meeting_name),
                Some("scheduler".to_string()),
            )
            .await
            {
                Ok(()) => {
                    shared.owned.store(true, Ordering::SeqCst);
                    *shared.owned_since.write().await = Some(now);
                    *shared.grace_deadline.write().await = None;
                    // Arrancó: el episodio de fallos (si lo había) se cierra.
                    *shared.start_backoff.write().await = None;
                    if settings.notify_on_start {
                        notify_started(app).await;
                    }
                    // La jornada arranca headless (ruta nativa), así que la UI no
                    // se entera. Al auto-arrancar en background mostramos el
                    // coach-float para que el usuario VEA que está grabando —
                    // respetando su preferencia de visibilidad (si lo desactivó
                    // a propósito en Settings, no se lo imponemos). Cerrar con la
                    // X no persiste `false`, así que el caso normal reaparece.
                    if crate::coach::commands::coach_float_get_visibility_pref(app.clone()).await {
                        if let Err(e) =
                            crate::coach::commands::open_floating_coach(app.clone(), None).await
                        {
                            warn!("[scheduled] no se pudo abrir el coach-float: {}", e);
                        }
                    }
                    info!("[scheduled] grabación de jornada iniciada (ruta nativa)");
                    (SchedulerPhase::Recording, None)
                }
                Err(e) if e.contains("already in progress") => {
                    // Carrera benigna: alguien arrancó justo antes. Se trata como
                    // manual y NO cuenta como fallo — escalarla castigaría al
                    // usuario por usar la app.
                    (SchedulerPhase::Armed, Some(SkipReason::ManualInProgress))
                }
                Err(e) => {
                    let reason = record_start_failure(app, shared, &e, now).await;
                    (SchedulerPhase::Armed, Some(reason))
                }
            }
        }

        // Fuera de toda ventana y sin grabación nuestra → reposo.
        (false, None) => {
            // Limpiar el re-arme SOLO si ya venció (no borrar la supresión del cierre por hora fija).
            clear_rearm_if_expired(shared, now).await;
            *shared.grace_deadline.write().await = None;
            // Fuera de ventana el episodio de fallos ya no aplica: mañana se
            // vuelve a evaluar desde cero.
            *shared.start_backoff.write().await = None;
            (SchedulerPhase::Idle, None)
        }

        // Somos dueños y seguimos dentro de la ventana.
        (true, Some(_)) => {
            if !is_rec {
                // El usuario detuvo NUESTRA grabación dentro del horario → re-armar a la sig. hora
                // (sin pisar una retención de fin de sesión en curso).
                set_rearm_after_external_stop(shared, now).await;
                shared.owned.store(false, Ordering::SeqCst);
                *shared.owned_since.write().await = None;
                (SchedulerPhase::Armed, Some(SkipReason::RearmingNextHour))
            } else {
                (SchedulerPhase::Recording, None)
            }
        }

        // Somos dueños pero la ventana terminó. Incremento 3: ya NO se auto-detiene; la grabación
        // sigue hasta el paro manual (o hasta el cierre por hora fija, evaluado arriba).
        (true, None) => {
            if !is_rec {
                // El usuario la detuvo (fuera de ventana) → soltar ownership e ir a reposo.
                shared.owned.store(false, Ordering::SeqCst);
                *shared.owned_since.write().await = None;
                (SchedulerPhase::Idle, None)
            } else {
                (SchedulerPhase::Recording, None)
            }
        }
    }
}

/// Rearme que deja el cierre del segmento propio según quién lo pide. La ruta de salida
/// (`SessionEnd`) NO escribe rearme de día: deja intacta la retención que ya existe.
fn rearm_for_close(
    trigger: CloseTrigger,
    now: NaiveDateTime,
    settings: &ScheduledRecordingSettings,
) -> Option<Rearm> {
    match trigger {
        CloseTrigger::AutoClose => Some(Rearm::auto_close(now, settings)),
        CloseTrigger::SessionEnd => None,
    }
}

/// ¿Se libera la retención de fin de sesión? Sí cuando ya no hay sesión (el logout
/// terminó) o cuando el rearme vigente venció (tope de la retención). Sin rearme la
/// bandera sola no retiene (p. ej. el lock del servicio no respondió a tiempo).
fn should_release_hold(rearm: Option<Rearm>, has_session: bool, now: NaiveDateTime) -> bool {
    !has_session || rearm.map_or(true, |r| now >= r.until)
}

/// Rearme tras un paro externo de nuestra grabación (usuario o carrera de rotación):
/// `UserStop` hasta la siguiente hora en punto, salvo que haya una retención de fin de
/// sesión vigente en curso, que no se pisa.
fn rearm_after_external_stop(
    current: Option<Rearm>,
    session_ending: bool,
    now: NaiveDateTime,
) -> Option<Rearm> {
    match current {
        Some(r) if session_ending && r.cause == RearmCause::SessionEnd => current,
        _ => Some(Rearm::user_stop(now)),
    }
}

/// Retención que deja `begin_session_end`: sin rearme o con uno vencido ⇒ `SessionEnd`
/// nuevo; con uno vigente (cualquier causa) ⇒ se conserva (idempotente, sin extender el tope).
fn hold_for_session_end(current: Option<Rearm>, now: NaiveDateTime) -> Option<Rearm> {
    match current {
        Some(r) if now < r.until => current,
        _ => Some(Rearm::session_end(now)),
    }
}

/// Aplica `rearm_after_external_stop` bajo un único guard de escritura (sin `.await` dentro).
async fn set_rearm_after_external_stop(shared: &SchedulerShared, now: NaiveDateTime) {
    update_rearm(shared, |cur| {
        rearm_after_external_stop(cur, session_ending_flag(), now)
    })
    .await;
}

/// Escribe el rearme de cierre (si el trigger lo produce). El `if let` es sobre un valor,
/// no sobre un guard.
async fn apply_close_rearm(
    shared: &SchedulerShared,
    trigger: CloseTrigger,
    now: NaiveDateTime,
    settings: &ScheduledRecordingSettings,
) {
    if let Some(r) = rearm_for_close(trigger, now, settings) {
        set_rearm(shared, Some(r)).await;
    }
}

/// Limpia el rearme SOLO si ya venció (no borra la supresión del cierre por hora fija ni
/// una retención vigente). Lectura barata primero: el arm de reposo lo llama cada tick.
async fn clear_rearm_if_expired(shared: &SchedulerShared, now: NaiveDateTime) {
    let rearm = *shared.rearm.read().await;
    if !matches!(rearm, Some(r) if now >= r.until) {
        return;
    }
    update_rearm(shared, |cur| match cur {
        Some(r) if now >= r.until => None,
        other => other,
    })
    .await;
}

// ── Supresión persistida entre reinicios (#83, J4 / B4) ───────────────────────
//
// `update_rearm` es el ÚNICO escritor de `SchedulerShared.rearm` (salvo la restauración
// de `initialize`). Aplica el cambio bajo un solo guard (lectura-modificación-escritura
// atómica, sin `.await` dentro) y DESPUÉS, ya sin guard, persiste `UserStop`/`AutoClose`
// si cambió la proyección persistible. Invariante más cara del módulo: con
// `SESSION_ENDING` puesto NADA toca disco — una supresión escrita desde la ruta de
// salida/logout/apagado apagaría la jornada tras cualquier reinicio.

/// Aplica `f` al rearme bajo un único guard de escritura y persiste si hace falta.
/// Devuelve `(anterior, nuevo)`. `f` es síncrona: jamás un `.await` con el guard vivo.
async fn update_rearm<F>(shared: &SchedulerShared, f: F) -> (Option<Rearm>, Option<Rearm>)
where
    F: FnOnce(Option<Rearm>) -> Option<Rearm>,
{
    let (prev, next) = {
        let mut guard = shared.rearm.write().await;
        let prev = *guard;
        let next = f(prev);
        *guard = next;
        (prev, next)
    }; // el guard muere aquí
    if next != prev {
        if let Some(r) = &next {
            log_rearm(r);
        }
    }
    persist_rearm_change(shared, prev, next).await;
    (prev, next)
}

/// Pone el rearme a `value` (atajo de `update_rearm`).
async fn set_rearm(shared: &SchedulerShared, value: Option<Rearm>) {
    update_rearm(shared, |_| value).await;
}

/// Lleva el cambio de rearme al disco. Sin E/S si: hay una salida en curso, la proyección
/// persistible no cambió (p. ej. `SessionEnd` ↔ `None`) o no hay ruta (tests). Si la E/S
/// falla solo `warn!`: la memoria manda en este proceso.
async fn persist_rearm_change(shared: &SchedulerShared, prev: Option<Rearm>, next: Option<Rearm>) {
    if session_ending_flag() {
        return; // NUNCA disco durante una salida
    }
    if runtime_state::persisted_projection(prev.as_ref())
        == runtime_state::persisted_projection(next.as_ref())
    {
        return;
    }
    let Some(path) = shared.runtime_path.get().cloned() else {
        return;
    };
    let _io = shared.persist_lock.lock().await;
    if session_ending_flag() {
        return; // re-check bajo el lock: la salida pudo empezar mientras esperábamos
    }
    let snap = *shared.rearm.read().await; // gana el último valor en memoria (statement propio)
    if let Err(e) = runtime_state::write_to_path(&path, runtime_state::serialize_state(snap.as_ref())).await {
        warn!("[scheduled] no se pudo persistir la supresión: {}", e);
    }
}

/// Renderiza el nombre de reunión a partir de la plantilla.
fn render_meeting_name(template: &str, now: NaiveDateTime) -> String {
    template
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H:%M").to_string())
}

/// Nombre del segmento de jornada. Igual que `render_meeting_name`, pero cuando la rotación por
/// hora está activa y la plantilla no incluye `{time}`, añade la hora en punto (" HH:00") para
/// que los segmentos horarios se distingan en la lista de conversaciones. Con rotación apagada
/// el nombre queda idéntico al histórico (sin cambios para usuarios que no rotan).
fn render_segment_name(settings: &ScheduledRecordingSettings, ts: NaiveDateTime) -> String {
    let base = render_meeting_name(&settings.meeting_name_template, ts);
    if settings.hourly_rotation_enabled && !settings.meeting_name_template.contains("{time}") {
        format!("{} {}", base, ts.format("%H:00"))
    } else {
        base
    }
}

/// Detiene la grabación de jornada (ruta nativa). Devuelve `true` si ESTE caller adquirió
/// el StopGate, `false` si otro actor ya estaba deteniendo/detuvo (stop idempotente) — los
/// flujos de rotación/cierre usan ese bool para NO duplicar el guardado ni pisar la
/// intención del usuario. El `save_path` es ignorado por `stop_recording_reporting`
/// (`_args`), pero se construye por compatibilidad.
async fn stop_current_recording<R: Runtime>(app: &AppHandle<R>) -> Result<bool, String> {
    let save_path = app
        .path()
        .app_data_dir()
        .ok()
        .map(|dir| {
            dir.join(format!(
                "scheduled-{}.wav",
                Local::now().format("%Y-%m-%dT%H-%M-%S")
            ))
            .to_string_lossy()
            .to_string()
        })
        .unwrap_or_else(|| "scheduled-recording.wav".to_string());

    crate::audio::recording_commands::stop_recording_reporting(
        app.clone(),
        crate::audio::recording_commands::RecordingArgs { save_path },
    )
    .await
}

/// Cierre por hora fija / fin de día (gap #54): una rotación SIN re-arranque. Guarda el
/// último segmento de la jornada headless (local + outbox cloud vía
/// `finalize_segment_native`) sin depender del webview: el buffer de React no es durable
/// para una sesión de 8h (un crash del webview + recarga lo vacía aunque la ventana esté
/// visible) y con la ventana al tray el guardado legacy dependía de un webview
/// oculto/throttled.
///
/// Exclusión mutua ESTRUCTURAL con el guardado del frontend: emite
/// `SCHEDULED_JORNADA_CLOSED` (limpiar buffer, sin navegar) XOR `RECORDING_STOP_COMPLETE`
/// (fallback best-effort SOLO cuando el finalize headless no persistió NADA, para que un
/// webview vivo intente el guardado legacy). Nunca ambos: la ruta del frontend genera su
/// propio meeting_id (`early_meeting_id`/UUID), así que un doble guardado duplicaría la
/// reunión — la razón por la que el viejo `stop_scheduled` no podía simplemente sumarle
/// un guardado nativo. Deja el scheduler en reposo; SOLO con `CloseTrigger::AutoClose`
/// suprime el re-arranque por el resto del día. Con `CloseTrigger::SessionEnd` (salida,
/// logout, instalación rival) no escribe rearme: manda la retención de fin de sesión.
async fn close_scheduled<R: Runtime>(
    app: &AppHandle<R>,
    shared: &SchedulerShared,
    settings: &ScheduledRecordingSettings,
    owned_since: NaiveDateTime,
    now: NaiveDateTime,
    trigger: CloseTrigger,
) -> SchedulerPhase {
    // 1. Capturar el folder ANTES del stop (`stop_recording` hace `take()` del manager) y
    //    re-render determinista del nombre con el que arrancó el segmento que cerramos.
    let folder = crate::audio::recording_commands::get_meeting_folder_path()
        .await
        .ok()
        .flatten();
    let closing_name = render_segment_name(settings, owned_since);
    // 1-bis. Modo SELLADO del segmento que cerramos, leído ANTES del stop (el `take()`
    //    del manager lo borra). Nunca la preferencia viva: ver `closing_segment_is_batch`.
    let closing_batch = closing_segment_is_batch(app).await;

    // 2. Detener el segmento. `Ok(false)` = otro actor (usuario) ganó el StopGate en la
    //    carrera: su path hace el post-procesado completo (guardado + navegación), así que
    //    aquí NO se finaliza (duplicaría la reunión) ni se notifica — solo soltar ownership
    //    y, con `AutoClose`, suprimir el re-arranque del día (el cierre ocurrió de facto).
    match stop_current_recording(app).await {
        Ok(false) => {
            info!("[scheduled] cierre: otro actor detuvo primero; su path hace el guardado");
            shared.owned.store(false, Ordering::SeqCst);
            *shared.owned_since.write().await = None;
            *shared.grace_deadline.write().await = None;
            apply_close_rearm(shared, trigger, now, settings).await;
            return SchedulerPhase::Idle;
        }
        Ok(true) => {}
        Err(e) => {
            // Best-effort: el Drop del StopGate garantiza fase Idle y transcripts.json
            // puede existir en disco; intentar el finalize de todos modos.
            error!("[scheduled] cierre: stop_recording falló: {}", e);
        }
    }

    // 3-bis (F3, modo LOTE): el `transcripts.json` aún no existe — lo escribirá el
    // planner. La fila quedó 'pending' en el stop; aquí solo se pide el DRENAJE de
    // fin de jornada (procesa FIFO ignorando el gate salvo Critical) y se emite el
    // evento de cierre con `batch: true` para que el frontend limpie su buffer
    // (vacío en lote) sin esperar meetingId — llegará por batch-transcription-status.
    if closing_batch {
        crate::audio::transcription::batch::planner::request_drain();
        if let Err(e) = app.emit(
            events::SCHEDULED_JORNADA_CLOSED,
            serde_json::json!({
                "meetingId": serde_json::Value::Null,
                "meetingName": closing_name,
                "batch": true,
            }),
        ) {
            warn!("[scheduled] no se pudo emitir scheduled-jornada-closed (lote): {}", e);
        }
        shared.owned.store(false, Ordering::SeqCst);
        *shared.owned_since.write().await = None;
        *shared.grace_deadline.write().await = None;
        apply_close_rearm(shared, trigger, now, settings).await;
        return SchedulerPhase::Idle;
    }

    // 3. Guardado LOCAL headless + outbox cloud (mismo camino que la rotación).
    let outcome = match folder.as_deref() {
        Some(f) => finalize_segment_native(app, f, &closing_name, owned_since, "close", true, false, None).await,
        None => {
            warn!("[scheduled] cierre: sin folder del segmento; no se guarda a DB");
            SegmentOutcome::Failed(FailReason::ReadError)
        }
    };

    // 4. Emisión EXCLUYENTE (ver doc-comment). Con `Saved`, el frontend solo limpia su
    //    buffer (nunca emitir ADEMÁS el fallback: `clearTranscripts` vaciaría el buffer
    //    antes del flush de `handleRecordingStop` y mataría el guardado legacy). Con
    //    `Failed` (nada persistido), fallback al flujo legacy completo del webview — que
    //    además notifica por su cuenta, por eso aquí no se duplica el aviso.
    match &outcome {
        SegmentOutcome::Saved(mid) => {
            if let Err(e) = app.emit(
                events::SCHEDULED_JORNADA_CLOSED,
                serde_json::json!({ "meetingId": mid, "meetingName": closing_name }),
            ) {
                warn!("[scheduled] no se pudo emitir scheduled-jornada-closed: {}", e);
            }
            notify_jornada_saved(app, &closing_name).await;
        }
        // Descarte deliberado: NO va el fallback legacy (el webview volvería a guardar justo
        // lo que acabamos de decidir tirar) y NO se notifica (no hay minuta que ofrecer). Sí se
        // emite el evento con `discarded: true` para que el frontend limpie su buffer Y marque
        // el registro como guardado — sin esa marca, `autoRecoverAll` lo resucita al arrancar.
        SegmentOutcome::Discarded => {
            if let Err(e) = app.emit(
                events::SCHEDULED_JORNADA_CLOSED,
                serde_json::json!({
                    "meetingId": serde_json::Value::Null,
                    "meetingName": closing_name,
                    "discarded": true,
                }),
            ) {
                warn!("[scheduled] no se pudo emitir scheduled-jornada-closed: {}", e);
            }
        }
        SegmentOutcome::Failed(_) => {
            error!(
                "[scheduled] cierre sin persistencia headless; fallback a webview (si está vivo)"
            );
            if let Err(e) = app.emit(events::RECORDING_STOP_COMPLETE, true) {
                warn!("[scheduled] no se pudo emitir recording-stop-complete: {}", e);
            }
        }
    }

    // 5. Reposo + (solo con `AutoClose`) supresión del re-arranque por el resto del día.
    shared.owned.store(false, Ordering::SeqCst);
    *shared.owned_since.write().await = None;
    *shared.grace_deadline.write().await = None;
    apply_close_rearm(shared, trigger, now, settings).await;
    SchedulerPhase::Idle
}

/// Rota el segmento por hora (Incremento 4): cierra el segmento actual y arranca uno nuevo, SIN
/// navegar ni resetear la UI a "detenido". Secuencial y seguro: `stop_recording` deja la fase en
/// `Idle` antes de retornar, así el `StartGate` del nuevo arranque no colisiona. Devuelve la fase
/// resultante (`Recording` si re-arrancó, `Armed` si el re-arranque falló y hay que reintentar).
async fn rotate_scheduled<R: Runtime>(
    app: &AppHandle<R>,
    shared: &SchedulerShared,
    settings: &ScheduledRecordingSettings,
    owned_since: NaiveDateTime,
    now: NaiveDateTime,
) -> SchedulerPhase {
    // 1. Capturar el folder ANTES del stop: `stop_recording` hace `take()` del manager, así que
    //    después `get_meeting_folder_path()` devolvería None.
    let folder = crate::audio::recording_commands::get_meeting_folder_path()
        .await
        .ok()
        .flatten();
    // Re-render determinista del nombre con el que arrancó el segmento que cerramos.
    let closing_name = render_segment_name(settings, owned_since);
    // 1-bis. Modo SELLADO del segmento que cerramos, leído ANTES del stop (el `take()`
    //    del manager lo borra). Nunca la preferencia viva: ver `closing_segment_is_batch`.
    let closing_batch = closing_segment_is_batch(app).await;

    // 2. Detener el segmento actual (finaliza audio.mp4 + transcripts.json en el folder).
    match stop_current_recording(app).await {
        Ok(true) => {}
        Ok(false) => {
            // Race: otro actor (usuario) ganó el StopGate justo en la frontera de hora. Su
            // path hace el post-procesado completo (guardado + navegación); la intención
            // del usuario gana: NO finalize (leería un transcripts.json que el otro path
            // aún está drenando y duplicaría la reunión), NO re-arranque. Mismo estado que
            // el paro manual dentro de ventana: re-armar a la siguiente hora.
            info!("[scheduled] rotación: otro actor detuvo primero; su path guarda");
            shared.owned.store(false, Ordering::SeqCst);
            *shared.owned_since.write().await = None;
            *shared.grace_deadline.write().await = None;
            set_rearm_after_external_stop(shared, now).await;
            return SchedulerPhase::Armed;
        }
        Err(e) => {
            error!("[scheduled] rotación: stop_recording falló: {}", e);
            // El segmento parcial queda en disco; seguimos intentando re-arrancar abajo.
        }
    }

    // 3-bis (F3, modo LOTE): sin finalize inmediato — la fila quedó 'pending' en el
    // stop y el planner híbrido decide cuándo transcribir (con memoria/CPU libre; la
    // grabación del nuevo segmento no bloquea porque no consume el motor). El evento
    // de rotación va con `batch: true` y meetingId null; el buffer del frontend está
    // vacío en lote, así que el registro fantasma lo limpia el filtro existente.
    if closing_batch {
        crate::audio::transcription::batch::planner::notify_enqueued();
        if let Err(e) = app.emit(
            events::SCHEDULED_SEGMENT_ROTATED,
            serde_json::json!({
                "meetingId": serde_json::Value::Null,
                "meetingName": closing_name,
                "discarded": false,
                "batch": true,
            }),
        ) {
            warn!("[scheduled] no se pudo emitir scheduled-segment-rotated (lote): {}", e);
        }
    } else {
    // 3. Guardado LOCAL headless del segmento cerrado (no depende del buffer del frontend).
    let outcome = match folder.as_deref() {
        Some(f) => finalize_segment_native(app, f, &closing_name, owned_since, "rotation", true, false, None).await,
        None => {
            warn!("[scheduled] rotación: sin folder del segmento; no se guarda a DB");
            SegmentOutcome::Failed(FailReason::ReadError)
        }
    };

    // 4. Evento para que el frontend (si está vivo) resetee su buffer, SIN navegar. La sync
    //    cloud ya la encoló `finalize_segment_native` (headless): este evento SOLO limpia el
    //    buffer de React para que el nuevo segmento arranque limpio y el stop manual final NO
    //    reguarde los segmentos ya rotados como una reunión duplicada.
    //
    //    `discarded` distingue el descarte deliberado del fallo: con `meetingId: null` a secas el
    //    frontend deja el registro sin marcar (red de seguridad para el fallo) y `autoRecoverAll`
    //    lo guardaría solo al siguiente arranque — resucitando justo lo que tiramos.
    let (meeting_id, discarded) = match &outcome {
        SegmentOutcome::Saved(mid) => (Some(mid.clone()), false),
        SegmentOutcome::Discarded => (None, true),
        SegmentOutcome::Failed(_) => (None, false),
    };
    if let Err(e) = app.emit(
        events::SCHEDULED_SEGMENT_ROTATED,
        serde_json::json!({
            "meetingId": meeting_id,
            "meetingName": closing_name,
            "discarded": discarded,
        }),
    ) {
        warn!("[scheduled] no se pudo emitir scheduled-segment-rotated: {}", e);
    }
    } // fin rama streaming (3-4)

    // 5. Arrancar el nuevo segmento (nombre re-renderizado con la hora actual).
    let new_name = render_segment_name(settings, now);
    match crate::audio::recording_commands::start_recording_with_meeting_name(
        app.clone(),
        Some(new_name),
        Some("scheduler_rotation".to_string()),
    )
    .await
    {
        Ok(()) => {
            shared.owned.store(true, Ordering::SeqCst);
            *shared.owned_since.write().await = Some(now);
            *shared.grace_deadline.write().await = None;
            *shared.start_backoff.write().await = None;
            info!("[scheduled] rotación por hora: nuevo segmento iniciado @ {}", now);
            SchedulerPhase::Recording
        }
        Err(e) => {
            // No se pudo re-arrancar (ej. transcripción no lista): soltar ownership. El próximo
            // tick `(false, Some)` reintenta, pero AHORA sujeto al back-off: el
            // "auto-sanado" sin límite era la segunda vía de la tormenta de
            // reintentos (soltar ownership reinyecta el tick en el arm de arranque).
            shared.owned.store(false, Ordering::SeqCst);
            *shared.owned_since.write().await = None;
            record_start_failure(app, shared, &e, now).await;
            SchedulerPhase::Armed
        }
    }
}

/// Política pura: ¿el segmento que se va a cerrar grabó en LOTE?
///
/// El modo SELLADO de la sesión (`RecordingState::transcription_mode`, fijado en
/// `initialize_recording` con `recording_preferences::session_is_batch`) gana SIEMPRE
/// sobre la preferencia: la preferencia viva puede decir `batch` con `auto_save=false`
/// (el segmento grabó en streaming) o haber cambiado a mitad de jornada (aplica a la
/// siguiente grabación, no a la que está abierta). Decidir "no finalizar porque es lote"
/// con la preferencia dejaba un segmento streaming sin `finalize_segment_native`, con
/// `batch:true` en el evento y sin fila en la cola (el stop tuvo `was_batch=false`) —
/// el segmento se perdía. `prefs_effective` (`RecordingPreferences::effective_mode`, que
/// ya incluye `auto_save`) es SOLO el fallback cuando no hay sesión de la que leer.
fn segment_is_batch(sealed: Option<TranscriptionMode>, prefs_effective: TranscriptionMode) -> bool {
    sealed.unwrap_or(prefs_effective) == TranscriptionMode::Batch
}

/// ¿El segmento en curso grabó en LOTE? Lee el modo sellado de la sesión activa
/// (misma verdad que `was_batch` en el stop). DEBE llamarse ANTES de
/// `stop_current_recording` (que hace `take()` del manager). Sin manager (no debería
/// pasar cuando el scheduler es dueño de la grabación) cae a la preferencia EFECTIVA.
async fn closing_segment_is_batch<R: Runtime>(app: &AppHandle<R>) -> bool {
    let sealed = crate::audio::recording_lifecycle::active_session_transcription_mode();
    let prefs_effective = match sealed {
        Some(_) => TranscriptionMode::Streaming, // no se consulta: el sellado manda
        None => {
            warn!("[scheduled] sin sesión activa al decidir el modo del segmento; fallback a la preferencia efectiva");
            crate::audio::recording_preferences::load_recording_preferences(app)
                .await
                .map(|p| p.effective_mode())
                .unwrap_or(if crate::audio::recording_preferences::LIVE_TRANSCRIPTION_KILL_SWITCH {
                    TranscriptionMode::Batch
                } else {
                    TranscriptionMode::Streaming
                })
        }
    };
    segment_is_batch(sealed, prefs_effective)
}

/// Mínimo de palabras (AMBOS canales) para que un segmento de jornada se convierta en
/// conversación. Por debajo se descarta: ni SQLite, ni outbox cloud, ni cuota, ni ruido en la
/// lista del usuario.
///
/// **Por qué existe:** en el piloto Dingler (ago-2026) la jornada headless produjo 144
/// conversaciones de las que 80 no eran analizables — 36 con menos de 100 palabras del usuario
/// (media 32, 12 min) y 44 con palabras de sobra pero sin un solo tramo de 5 min de conversación
/// continua, o sea una hora de ruido ambiente. Todas viajaban a la nube y gastaban cuota.
///
/// **Por qué palabras TOTALES y no del usuario:** para no castigar a quien estuvo escuchando. Una
/// junta donde el interlocutor habló mucho sobrevive aunque el usuario casi no hable. Contar solo
/// las del usuario tiraría esa reunión entera.
///
/// **Por qué no una regla de densidad** (palabras/minuto), que parecería más precisa: se descartó
/// con los datos del piloto. Las conversaciones que SÍ se analizaron bajan hasta 3.6 palabras/min
/// y las inservibles llegan a 18.3 — los rangos se solapan, así que cualquier corte por densidad
/// pierde conversaciones buenas. El conteo bruto sí separa las poblaciones.
const MIN_SEGMENT_WORDS: usize = 250;

/// Palabras totales del segmento, ambos canales. `split_whitespace` ignora tokens vacíos y
/// espacios repetidos — mismo criterio que el `words_count` de `enqueue_cloud_sync_jobs`.
fn count_segment_words(raws: &[RawTranscriptSegment]) -> usize {
    raws.iter().map(|r| r.text.split_whitespace().count()).sum()
}

/// Desenlace de `finalize_segment_native`. Los tres casos NO son intercambiables:
///
/// - `Saved(meeting_id)`: se creó la reunión local y se encoló la sync cloud.
/// - `Discarded`: decisión DELIBERADA (por debajo de `MIN_SEGMENT_WORDS`). El segmento no debe
///   revivir por ningún camino.
/// - `Failed(reason)`: fallo real (I/O, parseo, sin usuario, error de DB, dueño distinto). Conserva
///   el fallback al guardado legacy del webview, que es la red de seguridad histórica. El motivo
///   (`FailReason`) lo usa el planner de lote para no reintentar lo determinístico.
///
/// **Por qué no basta `Option<String>`** (que es lo que devolvía antes, con `None` = "falló"):
/// un descarte deliberado señalizado como `None` revivía por partida DOBLE. (1) `close_scheduled`
/// interpreta `None` como "no se persistió nada" y emite `RECORDING_STOP_COMPLETE`, con lo que el
/// webview guarda el segmento por el camino legacy. (2) El frontend deja el registro de IndexedDB
/// sin marcar a propósito para que el diálogo de recuperación sea red de seguridad, y desde
/// ago-2026 `autoRecoverAll` lo guarda solo en el siguiente arranque. El filtro de fantasmas solo
/// borra los de `transcriptCount === 0`, así que un segmento de 40 palabras volvía como reunión.
pub(crate) enum SegmentOutcome {
    Saved(String),
    Discarded,
    Failed(FailReason),
}

/// Motivo de un `SegmentOutcome::Failed` (hotfix 0.2.64, E1). Antes `Failed` no decía POR QUÉ y
/// el planner de lote reintentaba 5 veces re-transcribiendo el mismo audio aunque el fallo fuera
/// determinístico (hipótesis principal de los 17 de 19 manuales `finalize_failed` de 0.2.63): una
/// manual con 0 segmentos no puede dar otro resultado por mucho que se repita.
///
/// - Reintentables (`is_retryable() == true`): el siguiente intento puede salir distinto —
///   `ReadError` (I/O), `DbError`, `NoAppState` (arranque), `NoUser` (sesión aún no lista).
/// - Determinísticos: `InvalidJson`, `NoSegmentsKey`, `EmptyTranscript`, `InvalidSegments` —
///   el mismo `transcripts.json` da el mismo resultado.
/// - `OwnerMismatch`: el job es de otra cuenta que la logueada; NO es reintentable como fallo
///   (no debe quemar intentos): el planner lo devuelve a `pending` (requeue) sin guardar nada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailReason {
    ReadError,
    InvalidJson,
    NoSegmentsKey,
    EmptyTranscript,
    InvalidSegments,
    NoAppState,
    NoUser,
    OwnerMismatch,
    DbError,
}

impl FailReason {
    /// Todas las variantes (tablas de tests y de disposición).
    #[cfg(test)]
    pub(crate) const ALL: [FailReason; 9] = [
        FailReason::ReadError,
        FailReason::InvalidJson,
        FailReason::NoSegmentsKey,
        FailReason::EmptyTranscript,
        FailReason::InvalidSegments,
        FailReason::NoAppState,
        FailReason::NoUser,
        FailReason::OwnerMismatch,
        FailReason::DbError,
    ];

    /// snake_case estable: viaja en `last_error` (`finalize_failed:<reason>`) y en la columna
    /// `error` de `stt.batch_job`. No renombrar sin migrar las queries de telemetría.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            FailReason::ReadError => "read_error",
            FailReason::InvalidJson => "invalid_json",
            FailReason::NoSegmentsKey => "no_segments_key",
            FailReason::EmptyTranscript => "empty_transcript",
            FailReason::InvalidSegments => "invalid_segments",
            FailReason::NoAppState => "no_app_state",
            FailReason::NoUser => "no_user",
            FailReason::OwnerMismatch => "owner_mismatch",
            FailReason::DbError => "db_error",
        }
    }

    /// `true` si repetir el finalize puede dar otro resultado (ver doc del enum).
    pub(crate) fn is_retryable(self) -> bool {
        match self {
            FailReason::ReadError | FailReason::DbError | FailReason::NoAppState | FailReason::NoUser => true,
            FailReason::InvalidJson
            | FailReason::NoSegmentsKey
            | FailReason::EmptyTranscript
            | FailReason::InvalidSegments => false,
            // Lo maneja el planner como requeue (sin intento), nunca como reintento.
            FailReason::OwnerMismatch => false,
        }
    }
}

/// Guarda a SQLite el segmento recién cerrado leyendo su `transcripts.json` Y encola los 3 jobs
/// de sync cloud (`save_conversation` → `save_transcript_segments` → `finalize_conversation`)
/// contra el mismo `meeting_id`. Todo headless: sin depender del buffer de React ni de la ventana
/// viva. Devuelve `Saved(meeting_id)`, `Discarded` si el segmento no llega a
/// `MIN_SEGMENT_WORDS`, o `Failed` si no hay usuario logueado o falla la lectura/parseo/DB.
/// La brecha original —"el frontend hace la sync via `scheduled-segment-rotated`"— nunca se
/// implementó y era la causa de que los segmentos intermedios rotados quedaran local-only.
///
/// `segment_started_at` es la hora REAL de arranque del segmento (`owned_since`), sellada por el
/// scheduler al abrirlo. No se deriva del cierre — ver `enqueue_cloud_sync_jobs`.
///
/// Patrón: Transactional Outbox (Chris Richardson). Fuente de verdad = `transcripts.json` en disco;
/// tanto el guardado local como el encolado a la cola de sync se derivan de la misma lectura, así
/// no divergen. El worker de sync (fuera de este archivo) drena `sync_queue` y publica a Supabase.
/// `enforce_min_words` (F3 del lote): los segmentos de JORNADA aplican el umbral
/// `MIN_SEGMENT_WORDS`; las grabaciones MANUALES nunca descartan por contenido
/// (paridad con el flujo streaming, donde el guardado manual no tiene umbral).
/// El planner de lote invoca esta función con el flag según `trigger_kind`.
/// `empty_is_discard`: SOLO el planner de lote lo pasa en `true` (ver el chequeo de 0 segmentos).
/// `expected_owner` (0.2.64, E1): el planner pasa el `user_id` dueño del job; si no coincide con
/// el usuario logueado se devuelve `Failed(OwnerMismatch)` ANTES de tocar SQLite (nunca se guarda
/// la grabación de una cuenta en otra). El scheduler pasa `None` (el segmento es de la sesión viva).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn finalize_segment_native<R: Runtime>(
    app: &AppHandle<R>,
    folder_path: &str,
    meeting_name: &str,
    segment_started_at: NaiveDateTime,
    trigger: &'static str,
    enforce_min_words: bool,
    empty_is_discard: bool,
    expected_owner: Option<&str>,
) -> SegmentOutcome {
    // Dueño esperado (planner de lote): se verifica ANTES de leer nada, para que un job de otra
    // cuenta tampoco termine `Discarded` (el descarte por umbral borra su audio) ni marcado como
    // fallo determinístico. Se re-chequea justo antes de `save_transcript` (abajo).
    if expected_owner.is_some() {
        let current = match app.try_state::<crate::state::AppState>() {
            Some(state) => state.current_user_id().await,
            None => {
                warn!("[scheduled] AppState no inicializado; no se guarda el segmento");
                return SegmentOutcome::Failed(FailReason::NoAppState);
            }
        };
        if let Err(reason) = owner_check(expected_owner, current.as_deref()) {
            warn!("[scheduled] finalize sin la cuenta dueña del job ({}); no se toca nada", reason.as_str());
            return SegmentOutcome::Failed(reason);
        }
    }

    let json_path = std::path::Path::new(folder_path).join("transcripts.json");
    let content = match tokio::fs::read_to_string(&json_path).await {
        Ok(c) => c,
        Err(e) => {
            warn!("[scheduled] no se pudo leer {}: {}", json_path.display(), e);
            return SegmentOutcome::Failed(FailReason::ReadError);
        }
    };

    let parsed: serde_json::Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(e) => {
            warn!("[scheduled] transcripts.json inválido; segmento queda local-only: {}", e);
            return SegmentOutcome::Failed(FailReason::InvalidJson);
        }
    };
    let Some(raw_segments) = parsed.get("segments").and_then(|v| v.as_array()) else {
        warn!("[scheduled] transcripts.json sin clave 'segments'; segmento queda local-only");
        return SegmentOutcome::Failed(FailReason::NoSegmentsKey);
    };
    // 0 transcripts sigue siendo `Failed` A PROPÓSITO, no `Discarded`: el archivo puede estar
    // vacío porque falló la escritura a disco mientras el buffer de React sí tiene contenido, y
    // el fallback legacy del webview es justo la red de seguridad para ese caso. El descarte
    // deliberado es SOLO el del umbral de palabras, más abajo.
    //
    // Excepción: el modo LOTE (`empty_is_discard`). Ahí `transcripts.json` lo escribe el propio
    // transcriptor tras leer el audio, no hay buffer de React detrás, así que 0 segmentos = el
    // audio no tenía voz. Tratarlo como `Failed` quemaba los 5 intentos del planner y dejaba el
    // corte en "No se pudo transcribir" para siempre (cortes de 8-12 s, sep-2026). Con el flag,
    // cae al umbral de palabras de abajo (0 < MIN_SEGMENT_WORDS) y se descarta como cualquier
    // segmento pobre. Solo aplica si además `enforce_min_words` (jornada; manual nunca descarta).
    let empty_is_discard = empty_is_discard && enforce_min_words;
    if raw_segments.is_empty() && !empty_is_discard {
        info!("[scheduled] segmento sin transcripts; no se guarda a DB");
        return SegmentOutcome::Failed(FailReason::EmptyTranscript);
    }

    // Deserializar UNA vez al shape completo del saver. Los dos consumidores downstream
    // (save_transcript local + payload de sync cloud) leen del mismo Vec — un solo parse.
    let total_raw = raw_segments.len();
    let raws: Vec<RawTranscriptSegment> = raw_segments
        .iter()
        .filter_map(|s| serde_json::from_value(s.clone()).ok())
        .collect();

    // Observabilidad: `RawTranscriptSegment` tiene campos requeridos (id, text, timestamps,
    // sequence_id...). Si `recording_saver` cambiara su shape y dejara de escribir alguno,
    // `from_value` fallaría y `filter_map(...).ok()` descartaría el segmento en SILENCIO. Contar
    // y loggear los descartes convierte esa pérdida silenciosa en una señal diagnosticable
    // (análogo a un Dead Letter Channel: no se tira el mensaje corrupto sin dejar rastro).
    let dropped = total_raw - raws.len();
    if dropped > 0 {
        warn!(
            "[scheduled] {}/{} segmentos descartados por deserialización inválida \
             (posible drift de shape con recording_saver::TranscriptSegment)",
            dropped, total_raw
        );
    }

    if raws.is_empty() && total_raw > 0 {
        warn!("[scheduled] segmento con transcripts inválidos; no se guarda a DB");
        return SegmentOutcome::Failed(FailReason::InvalidSegments);
    }

    // Umbral de contenido: el ÚNICO camino que produce `Discarded`. Va aquí, antes de tocar
    // SQLite y antes de encolar nada, para que un segmento pobre no cueste ni fila local, ni
    // job de outbox, ni unidad de cuota en la nube.
    let words_total = count_segment_words(&raws);
    if enforce_min_words && words_total < MIN_SEGMENT_WORDS {
        info!(
            "[scheduled] segmento descartado por contenido insuficiente: {} palabras (< {})",
            words_total, MIN_SEGMENT_WORDS
        );
        emit_segment_discarded(app, words_total, trigger).await;

        // Carpeta HUÉRFANA: el descarte retorna antes de tocar SQLite, así que
        // esta carpeta nunca tendrá fila en `meetings` ni `folder_path` que la
        // apunte — el barrido de retención (que trabaja sobre `folder_path`) no
        // la vería JAMÁS y su `audio.mp4` se quedaría en disco para siempre. Es
        // el único punto donde todavía sabemos dónde está.
        //
        // Se liberan sólo los artefactos de AUDIO y se conservan
        // `transcripts.json` + `metadata.json` como rastro auditable de por qué
        // se descartó (y porque el filtro de fantasmas del frontend nunca toca
        // disco: borrar la carpeta entera sería quitarle su red de seguridad).
        //
        // NO consulta `RecordingPreferences::audio_retention_days`: aquí el
        // borrado es inmediato aunque el usuario haya elegido "nunca borrar".
        // Respetarla equivaldría a conservar para siempre un audio que ningún
        // otro camino puede volver a encontrar (sin fila en `meetings`, no hay
        // `folder_path`, y el barrido periódico parte de ahí). La opción de la
        // UI lo dice: "de las reuniones guardadas".
        //
        // Seguro por construcción: `folder_path` es la carpeta del segmento YA
        // cerrado (se captura antes del `stop_recording` en `close_scheduled` y
        // `rotate_scheduled`, y el `stop` ya ocurrió), y ninguno de los dos
        // callers vuelve a leer `folder` después de esta llamada — sólo usan el
        // `SegmentOutcome`.
        //
        // Best-effort: un fallo aquí no cambia el desenlace del segmento.
        let folder = std::path::PathBuf::from(folder_path);
        let folder_para_log = folder_path.to_string();
        match tokio::task::spawn_blocking(move || {
            crate::audio::audio_retention::remove_audio_artifacts(&folder)
        })
        .await
        {
            Ok(Ok(bytes)) => info!(
                "[scheduled] segmento descartado: liberados {} bytes de audio en {}",
                bytes, folder_para_log
            ),
            Ok(Err(e)) => warn!(
                "[scheduled] segmento descartado: no se pudo liberar el audio de {}: {}",
                folder_para_log, e
            ),
            Err(e) => warn!(
                "[scheduled] segmento descartado: tarea de borrado abortada ({}): {}",
                folder_para_log, e
            ),
        }

        return SegmentOutcome::Discarded;
    }

    // Vista compatible con el repositorio (api::models::TranscriptSegment usa `timestamp`
    // en vez de `display_time`, y todos los campos numéricos son Option<f64>).
    let segments: Vec<crate::api::models::TranscriptSegment> = raws
        .iter()
        .map(|r| crate::api::models::TranscriptSegment {
            id: r.id.clone(),
            text: r.text.clone(),
            timestamp: r.display_time.clone(),
            audio_start_time: Some(r.audio_start_time),
            audio_end_time: Some(r.audio_end_time),
            duration: Some(r.duration),
            source_type: r.source_type.clone(),
        })
        .collect();

    // Extraer usuario + pool y SOLTAR el guard de State antes del await largo del guardado
    // (evita mantener `State<AppState>` vivo cruzando el await dentro de la task del scheduler).
    let (user_id, pool) = {
        let state = match app.try_state::<crate::state::AppState>() {
            Some(s) => s,
            None => {
                warn!("[scheduled] AppState no inicializado; no se guarda el segmento");
                return SegmentOutcome::Failed(FailReason::NoAppState);
            }
        };
        let Some(user_id) = state.current_user_id().await else {
            // Sin usuario => no se guarda (privacidad). Antes era un `?` silencioso: la
            // auditoria jul-2026 encontro 2 de 5 rotaciones sin rastro de por que no guardaron.
            warn!("[scheduled] sin usuario logueado; segmento queda local-only (audio en disco, sin SQLite)");
            return SegmentOutcome::Failed(FailReason::NoUser);
        };
        // Re-chequeo del dueño justo antes de tocar SQLite: la cuenta pudo cambiar entre el
        // chequeo de entrada y este punto. Nunca se guarda con el usuario actual si difiere.
        if let Err(reason) = owner_check(expected_owner, Some(&user_id)) {
            warn!("[scheduled] el dueño del segmento no es la cuenta logueada; no se guarda");
            return SegmentOutcome::Failed(reason);
        }
        (user_id, state.db_manager.pool().clone()) // SqlitePool es Arc: clonar es barato
    };

    // Modo de grabación (Ponente vs Conversación). Lo mantiene un atomic global que setea el
    // arranque de grabación. El scheduler nunca lo pone en "presentation" (no hay UI para ello),
    // así que en la práctica siempre es "conversation" — pero leemos el flag para respetar el
    // toggle en vivo del coach si el usuario lo activó durante la jornada.
    let recording_mode = if crate::coach::live_feedback::is_presentation_mode() {
        "presentation"
    } else {
        "conversation"
    };

    match crate::database::repositories::transcript::TranscriptsRepository::save_transcript(
        &pool,
        meeting_name,
        &segments,
        Some(folder_path.to_string()),
        None,
        &user_id,
        Some(recording_mode),
    )
    .await
    {
        Ok(mid) => {
            info!(
                "[scheduled] segmento guardado a DB: {} ({} segmentos)",
                mid,
                segments.len()
            );

            // Outbox: encolar los 3 jobs de sync cloud contra el mismo meeting_id, ANTES de
            // reportar éxito. Un fallo aquí NO invalida el guardado local (ya committed), pero sí
            // se loggea al nivel error para diagnosticar rotaciones que no lleguen a la nube.
            if let Err(e) = enqueue_cloud_sync_jobs(
                &pool,
                &mid,
                meeting_name,
                &raws,
                &user_id,
                recording_mode,
                segment_started_at,
            )
            .await
            {
                error!(
                    "[scheduled] fallo al encolar sync cloud para {} (local OK, nube pendiente): {}",
                    mid, e
                );
            }
            SegmentOutcome::Saved(mid)
        }
        Err(e) => {
            error!("[scheduled] fallo al guardar segmento a DB: {}", e);
            SegmentOutcome::Failed(FailReason::DbError)
        }
    }
}

/// Pura. ¿El job puede finalizarse con la cuenta logueada? `expected == None` (scheduler: el
/// segmento es de la sesión viva) siempre pasa. Con dueño esperado: sin usuario ⇒ `NoUser`
/// (reintentable: la sesión puede no estar lista aún); distinto ⇒ `OwnerMismatch`.
fn owner_check(expected: Option<&str>, current: Option<&str>) -> Result<(), FailReason> {
    match (expected, current) {
        (None, _) => Ok(()),
        (Some(_), None) => Err(FailReason::NoUser),
        (Some(o), Some(c)) if o != c => Err(FailReason::OwnerMismatch),
        (Some(_), Some(_)) => Ok(()),
    }
}

/// Telemetría del descarte deliberado (#4 del piloto Dingler).
///
/// Evento PROPIO y no `save_skipped_no_transcripts`: ese nombre afirma "no transcripts" y aquí sí
/// los hay, solo que pocos. Reusarlo repetiría la patología que costó el hallazgo #1 — una razón
/// falsa que además se auto-justifica al leer la telemetría. Además `scheduled_recording` no
/// emitía telemetría ninguna, así que sin este evento el descarte sería invisible en
/// `platform_logs` y no habría forma de calibrar el umbral con datos reales.
async fn emit_segment_discarded<R: Runtime>(
    app: &AppHandle<R>,
    words_total: usize,
    trigger: &'static str,
) {
    crate::logging::telemetry::emit::emit_event(
        app,
        // El `session-…` de la grabación ya no está en scope: `finalize` corre DESPUÉS del stop,
        // con el manager dropeado. Se usa la identidad de proceso, igual que los eventos de app.
        crate::logging::telemetry::context::process_session_id(),
        crate::logging::telemetry::catalog::RECORDING_SEGMENT_DISCARDED,
        serde_json::json!({
            "words_total": words_total,
            "threshold": MIN_SEGMENT_WORDS,
            "trigger": trigger,
        }),
        Some(crate::logging::telemetry::status::TelemetryStatus::Skipped),
        None,
        None,
    )
    .await;
}

/// Encola los 3 jobs de sync cloud (save_conversation → save_transcript_segments →
/// finalize_conversation) para el segmento rotado. Espeja 1:1 el shape que arma el frontend en
/// `useRecordingStop.ts:enqueueCloudSync` — si el contrato del Cloudflare Worker / Vercel API
/// diverge (nombres de campo, tipos), la fila cae corrupta en Supabase, así que cualquier cambio
/// en el frontend debe replicarse aquí (y viceversa).
async fn enqueue_cloud_sync_jobs(
    pool: &SqlitePool,
    meeting_id: &str,
    meeting_name: &str,
    raws: &[RawTranscriptSegment],
    user_id: &str,
    recording_mode: &str,
    segment_started_at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // Orden cronológico: los chunks dual-channel llegan al buffer fuera de orden (mic + system),
    // así que ordenar por `audio_start_time` garantiza que transcript_text lea natural y que
    // `duration_seconds` se compute contra el último sample real. Mismo criterio que el frontend.
    let mut sorted: Vec<&RawTranscriptSegment> = raws.iter().collect();
    sorted.sort_by(|a, b| {
        a.audio_start_time
            .partial_cmp(&b.audio_start_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Idempotency key para la reunión: cross-retry-stable UUID persistido en meetings. Si un job
    // reintenta tras un fallo mid-sync, Supabase colapsa el duplicado por UNIQUE(idempotency_key).
    let idempotency_key =
        crate::database::repositories::meeting::MeetingsRepository::get_or_create_idempotency_key(
            pool, meeting_id,
        )
        .await?;

    // Idioma de transcripción (Deepgram default `es-419`); fallback `"es"` conservador si la
    // tabla `transcript_settings` está vacía (primer arranque antes de guardar config).
    let language = crate::database::repositories::setting::SettingsRepository::get_transcript_config(pool)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.language)
        .unwrap_or_else(|| "es".to_string());

    // transcript_text espeja el join del frontend: `"Usuario: ..."` / `"Interlocutor: ..."` por
    // línea. Es lo que el análisis V4 en la nube consume como cuerpo.
    let transcript_text = sorted
        .iter()
        .map(|t| {
            let speaker = match t.source_type.as_deref() {
                Some("user") => "Usuario",
                _ => "Interlocutor",
            };
            format!("{}: {}", speaker, t.text)
        })
        .collect::<Vec<_>>()
        .join("\n");

    // words_count: `split_whitespace` ignora tokens vacíos y espacios repetidos. Diverge a
    // PROPÓSITO del frontend (`text.split(/\s+/).length`, que cuenta 1 para "" y sobre-cuenta con
    // espacio inicial): la versión de Rust es la correcta y la diferencia es ±1 sólo en segmentos
    // vacíos — inocua para los umbrales del análisis V4. No alineamos el frontend para no tocar el
    // path caliente `enqueueCloudSync`. El golden test de este módulo fija este comportamiento.
    let words_count: i64 = sorted
        .iter()
        .map(|t| t.text.split_whitespace().count() as i64)
        .sum();

    // Duración: fallback del frontend (max audio_end_time redondeado). En rotación no tenemos
    // wall-clock del segmento (finalize corre después del stop y ya se dropeó el manager), pero
    // el max de los timestamps VAD/Deepgram es lo mismo que usa el frontend cuando no hay wall-clock.
    let max_end = sorted
        .iter()
        .map(|t| t.audio_end_time)
        .fold(0.0_f64, f64::max);
    let duration_seconds = max_end.round() as i64;

    // Timestamps: `started_at` SELLADO al abrir el segmento (`owned_since`), nunca derivado.
    //
    // Antes era `now - duration_seconds`, copiando al frontend. Eso miente en cuanto la máquina
    // se suspende: en el piloto Dingler (ago-2026) una jornada cerró con `duration_seconds` de
    // 24,316 (6 h 45) para 67 min de audio real, y el `started_at` resultante cayó a las 02:19 de
    // la madrugada siguiente. Dos errores se sumaban — la duración venía de un reloj que sigue
    // contando dormido, y la hora de arranque se reconstruía a partir de ella.
    //
    // `owned_since` es wall-clock local del momento en que el scheduler abrió ESTE segmento, así
    // que sobrevive a la suspensión sin depender de ninguna duración. `duration_seconds` se queda
    // como la duración de AUDIO (contenido real) y ya no gobierna ninguna fecha: por eso
    // `finished_at - started_at` puede ser mayor que `duration_seconds`, y está bien — esa
    // diferencia es exactamente el tiempo que la máquina estuvo dormida o en silencio.
    let finished_at = chrono::Utc::now().to_rfc3339();
    let started_at = segment_started_at
        .and_local_timezone(chrono::Local)
        .earliest()
        .map(|dt| dt.with_timezone(&chrono::Utc).to_rfc3339())
        // DST: en el salto de primavera hay horas locales que no existen. Es preferible una
        // marca aproximada a perder el job entero, así que se cae al comportamiento anterior.
        .unwrap_or_else(|| {
            (chrono::Utc::now() - chrono::Duration::seconds(duration_seconds)).to_rfc3339()
        });

    let segments_payload: Vec<serde_json::Value> = sorted
        .iter()
        .map(|t| {
            let is_user = t.source_type.as_deref() == Some("user");
            serde_json::json!({
                "segment_index": t.sequence_id,
                "text": t.text,
                "speaker": if is_user { "user" } else { "interlocutor" },
                "speaker_id": if is_user { 0 } else { 1 },
                "is_user": is_user,
                "start_time": t.audio_start_time,
                "end_time": t.audio_end_time,
            })
        })
        .collect();

    // Outbox ATÓMICO: los 3 jobs entran en UNA sola transacción. O el worker ve el grafo
    // completo (save_conversation → save_transcript_segments → finalize_conversation), o no ve
    // ninguno. Sin la transacción, un fallo tras el primer INSERT dejaría un outbox a medias:
    // el worker compuerta por `depends_on` completado (ver `SyncQueueRepository::get_ready_jobs`),
    // así que ejecutaría `save_conversation` solo y publicaría en Supabase una conversación SIN
    // segmentos ni finalize — dato corrupto. Es el invariante de atomicidad del patrón Outbox.
    //
    // El idempotency key y `language` se leyeron arriba (fuera de la tx, son lecturas): si la tx
    // hace rollback, un idempotency key ya persistido queda inofensivo (se reusa en el próximo
    // intento gracias al COALESCE de `get_or_create_idempotency_key`).
    let mut tx = pool.begin().await?;

    // Job 1: save_conversation (root, sin dependencia).
    let job1_payload = serde_json::json!({
        "user_id": user_id,
        "title": meeting_name,
        "started_at": started_at,
        "finished_at": finished_at,
        "transcript_text": transcript_text,
        "source": "maity_desktop",
        "language": language,
        "words_count": words_count,
        "duration_seconds": duration_seconds,
        "idempotency_key": idempotency_key,
    })
    .to_string();

    let job1_id = crate::database::repositories::sync_queue::SyncQueueRepository::enqueue(
        &mut *tx,
        "save_conversation",
        meeting_id,
        &job1_payload,
        10,
        None,
        user_id,
    )
    .await?;

    // Job 2: save_transcript_segments (depende de Job 1).
    let job2_payload = serde_json::json!({
        "user_id": user_id,
        "segments": segments_payload,
    })
    .to_string();

    let job2_id = crate::database::repositories::sync_queue::SyncQueueRepository::enqueue(
        &mut *tx,
        "save_transcript_segments",
        meeting_id,
        &job2_payload,
        10,
        Some(job1_id),
        user_id,
    )
    .await?;

    // Job 3: finalize_conversation (depende de Job 2). `recording_mode` viaja al backend cloud
    // para que el análisis V4 no penalice al ponente por dominancia de talk_ratio.
    let job3_payload = serde_json::json!({
        "duration_seconds": duration_seconds,
        "recording_mode": recording_mode,
    })
    .to_string();

    crate::database::repositories::sync_queue::SyncQueueRepository::enqueue(
        &mut *tx,
        "finalize_conversation",
        meeting_id,
        &job3_payload,
        10,
        Some(job2_id),
        user_id,
    )
    .await?;

    // Commit: recién aquí los 3 jobs se hacen visibles al worker, todos juntos.
    tx.commit().await?;

    info!(
        "[scheduled] 3 jobs de sync cloud encolados para {} (dur={}s, palabras={}, segments={})",
        meeting_id,
        duration_seconds,
        words_count,
        sorted.len()
    );

    Ok(())
}

/// Notificación al usuario (best-effort).
async fn notify_started<R: Runtime>(app: &AppHandle<R>) {
    let notif_state = app.state::<crate::NotificationManagerState<R>>();
    if let Err(e) = crate::notifications::commands::show_recording_started_notification(
        app,
        &notif_state,
        Some("Grabación de jornada".to_string()),
    )
    .await
    {
        warn!("[scheduled] notificación falló: {}", e);
    }
}

/// Notificación nativa best-effort al cerrar la jornada headless. Sin click-action: el
/// emisor de Rust ignora `actions` (system.rs solo hace .title/.body/.show), a diferencia
/// del path del webview. Tipo `RecordingStopped` a propósito: queda gated por la
/// preferencia "notificar al detener" del usuario (además de consent/DND).
async fn notify_jornada_saved<R: Runtime>(app: &AppHandle<R>, meeting_name: &str) {
    let notif_state = app.state::<crate::NotificationManagerState<R>>();
    let guard = notif_state.read().await;
    match guard.as_ref() {
        Some(manager) => {
            let notification = crate::notifications::types::Notification::new(
                "Jornada guardada",
                format!("«{}» se guardó localmente y se está sincronizando.", meeting_name),
                crate::notifications::types::NotificationType::RecordingStopped,
            );
            if let Err(e) = manager.show_notification(notification).await {
                warn!("[scheduled] notificación de cierre falló: {}", e);
            }
        }
        None => warn!("[scheduled] NotificationManager no inicializado; sin aviso de cierre"),
    }
}

fn emit_status<R: Runtime>(
    app: &AppHandle<R>,
    phase: SchedulerPhase,
    settings: &ScheduledRecordingSettings,
    now: NaiveDateTime,
) {
    let next = schedule::next_fire_at(now, settings).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string());
    let _ = app.emit(
        events::SCHEDULED_RECORDING_STATUS,
        serde_json::json!({
            "phase": phase,
            "next_fire_at": next,
            "in_window": schedule::active_window_at(now, settings).is_some(),
        }),
    );
}

fn emit_skipped<R: Runtime>(app: &AppHandle<R>, reason: SkipReason) {
    let _ = app.emit(
        events::SCHEDULED_RECORDING_SKIPPED,
        serde_json::json!({
            "reason": reason.as_str(),
            "message": reason.message(),
        }),
    );
}

// ── Gestión del back-off de arranque ─────────────────────────────────────────

/// ¿Hay un micrófono enumerado en el sistema?
///
/// Comprobación **barata a propósito**: sólo enumera, nunca abre un
/// `build_input_stream`. Es lo que permite sondear mientras se está parado sin
/// tocar el pipeline de audio (ver `docs/TELEMETRIA.md`, la probe honesta va en
/// onboarding/ajustes, jamás en el camino de grabación).
///
/// OJO: en Windows la enumeración NO está bloqueada por la privacidad del SO, así
/// que esto sólo sirve para el caso "no hay hardware", nunca para el `0x80070005`.
fn has_any_input_device() -> bool {
    crate::audio::devices::default_input_device().is_ok()
}

/// Consulta el back-off antes de intentar arrancar.
///
/// Devuelve `Some(reason)` para omitir este tick, o `None` para seguir adelante.
async fn check_start_backoff(
    shared: &SchedulerShared,
    now: NaiveDateTime,
) -> Option<SkipReason> {
    // Snapshot en statement propio: el contrato de locks prohíbe sostener el
    // guard a través de los `.await` de más abajo.
    let backoff = *shared.start_backoff.read().await;
    let state = backoff?;

    if now < state.retry_at {
        return Some(if state.halted_for_day {
            state.kind.skip_reason()
        } else {
            SkipReason::StartBackoff
        });
    }

    // Venció el plazo estando en alto. Sólo el caso "sin micrófono" tiene sondeo:
    // la enumeración es barata y detecta que el usuario conectó uno. El permiso
    // denegado no se puede sondear sin abrir un stream, así que su `retry_at` es
    // la medianoche siguiente y vencerlo significa "día nuevo, intento nuevo".
    if state.halted_for_day {
        if state.kind == StartFailureKind::NoInputDevice && !has_any_input_device() {
            // Sigue sin haber micrófono: reprograma el sondeo sin quemar un
            // intento de arranque.
            let mut next = state;
            next.retry_at = now + Duration::seconds(NO_INPUT_PROBE_SECS);
            *shared.start_backoff.write().await = Some(next);
            return Some(state.kind.skip_reason());
        }
        info!(
            "[scheduled] se levanta el alto de arranque ({:?}) y se permite un intento",
            state.kind
        );
        // Se levanta el alto ⇒ episodio nuevo: la cuenta y el latch del aviso
        // arrancan de cero. Si no, el primer fallo del día siguiente volvería a
        // parar en seco y sin avisar.
        *shared.start_backoff.write().await = None;
        return None;
    }

    // Back-off normal vencido: se permite un intento más SIN limpiar el estado,
    // para que `consecutive` siga escalando si vuelve a fallar. Lo limpia el
    // arranque exitoso.
    None
}

/// Registra un fallo de arranque, aplica la política y notifica UNA vez si se
/// llega al alto del día. Devuelve la razón de omisión a reportar.
async fn record_start_failure<R: Runtime>(
    app: &AppHandle<R>,
    shared: &SchedulerShared,
    raw: &str,
    now: NaiveDateTime,
) -> SkipReason {
    let kind = StartFailureKind::classify(raw);
    // Código estable del fallo ACTUAL (J5): telemetría necesita el código real, no solo
    // el `kind` de la política de reintento (que agrupa formatos y `Unknown` bajo `Other`).
    let code = crate::audio::device_errors::classify_device_error(raw).code();

    let previous = *shared.start_backoff.read().await;
    // Una causa distinta reinicia la cuenta y el latch: son problemas distintos
    // y cada uno merece su propio aviso.
    let same_kind = previous.filter(|p| p.kind == kind);
    let consecutive = same_kind.map_or(1, |p| p.consecutive.saturating_add(1));
    let already_notified = same_kind.is_some_and(|p| p.notified);

    let (retry_at, halted_for_day) = next_backoff(kind, consecutive, now);
    let should_notify = halted_for_day && !already_notified;

    *shared.start_backoff.write().await = Some(StartBackoff {
        kind,
        code,
        consecutive,
        retry_at,
        halted_for_day,
        notified: already_notified || should_notify,
    });

    if halted_for_day {
        warn!(
            "[scheduled] arranque detenido por hoy tras {} fallos consecutivos ({:?}): {}",
            consecutive, kind, raw
        );
    } else {
        warn!(
            "[scheduled] fallo de arranque #{} ({:?}), reintento a las {}: {}",
            consecutive,
            kind,
            retry_at.format("%H:%M:%S"),
            raw
        );
    }

    if should_notify {
        notify_start_halted(app, kind);
    }

    kind.skip_reason()
}

/// Aviso nativo único por episodio.
///
/// Va por `show_native_toast` DIRECTO y no por `NotificationManager`: éste filtra
/// por consentimiento, DND y tipo de notificación, y esto no es una cortesía sino
/// un fallo que deja al usuario sin grabar. La jornada arranca headless, así que
/// el toast in-app de `audio-device-error` no basta: puede no haber webview vivo.
///
/// El cuerpo lleva la instrucción porque un toast nativo de Windows **no puede
/// llevar botón** en esta app (ver `lib.rs`, `action_type_id` se ignora a propósito).
fn notify_start_halted<R: Runtime>(app: &AppHandle<R>, kind: StartFailureKind) {
    let (title, body) = match kind {
        StartFailureKind::NoInputDevice => (
            "Maity no encuentra micrófono",
            "La jornada no puede grabar. Conecta un micrófono y Maity reanudará solo.",
        ),
        StartFailureKind::MicAccessDenied => (
            "Windows bloquea el micrófono",
            "Actívalo en Configuración → Privacidad → Micrófono para que la jornada pueda grabar.",
        ),
        StartFailureKind::Other => return,
    };

    if let Err(e) = crate::notifications::toast::show_native_toast(app, title, body) {
        warn!("[scheduled] no se pudo mostrar el aviso de micrófono: {}", e);
    }
}

#[cfg(test)]
mod segment_mode_tests {
    //! `segment_is_batch` es pura a propósito: la pérdida de segmentos por decidir
    //! "lote" con la preferencia viva (refutación de F4/F5) fue un error de POLÍTICA,
    //! y una política se fija con una tabla, sin `AppHandle` ni manager global.
    use super::*;

    #[test]
    fn el_modo_sellado_gana_sobre_la_preferencia() {
        // transcription_mode='batch' con auto_save=false, o cambio de modo a mitad de
        // jornada: la sesión abierta grabó en streaming → hay que finalizar.
        assert!(!segment_is_batch(Some(TranscriptionMode::Streaming), TranscriptionMode::Batch));
        // Y al revés: la preferencia volvió a streaming pero el segmento abierto es de lote.
        assert!(segment_is_batch(Some(TranscriptionMode::Batch), TranscriptionMode::Streaming));
        assert!(segment_is_batch(Some(TranscriptionMode::Batch), TranscriptionMode::Batch));
        assert!(!segment_is_batch(Some(TranscriptionMode::Streaming), TranscriptionMode::Streaming));
    }

    #[test]
    fn sin_sesion_cae_a_la_preferencia_efectiva() {
        assert!(segment_is_batch(None, TranscriptionMode::Batch));
        assert!(!segment_is_batch(None, TranscriptionMode::Streaming));
    }

    #[test]
    fn la_preferencia_efectiva_incluye_auto_save() {
        // El fallback usa el modo EFECTIVO, nunca `is_batch_mode()` a secas. Sin el
        // kill-switch de la transcripción en vivo, lote sin auto_save grabó en streaming.
        let mut prefs = crate::audio::recording_preferences::RecordingPreferences::default();
        prefs.transcription_mode = "batch".to_string();
        prefs.auto_save = false;
        assert!(!segment_is_batch(None, prefs.effective_mode_with(false)), "sin switch: sin auto_save el segmento grabó en streaming");
        assert!(segment_is_batch(None, prefs.effective_mode_with(true)), "con switch: todo segmento es lote (auto_save forzado)");
        prefs.auto_save = true;
        assert!(segment_is_batch(None, prefs.effective_mode_with(false)));
        // Con el switch vigente, ni siquiera `streaming` persistido vuelve a streaming.
        prefs.transcription_mode = "streaming".to_string();
        assert_eq!(
            segment_is_batch(None, prefs.effective_mode()),
            crate::audio::recording_preferences::LIVE_TRANSCRIPTION_KILL_SWITCH
        );
    }
}

#[cfg(test)]
mod fail_reason_tests {
    //! `FailReason` (hotfix 0.2.64, E1): el planner decide reintentar, fallar permanente,
    //! descartar o devolver a `pending` según el motivo. La tabla fija esa política.
    use super::*;

    #[test]
    fn fail_reason_tabla() {
        // (motivo, as_str, reintentable)
        let tabla: [(FailReason, &str, bool); 9] = [
            (FailReason::ReadError, "read_error", true),
            (FailReason::InvalidJson, "invalid_json", false),
            (FailReason::NoSegmentsKey, "no_segments_key", false),
            (FailReason::EmptyTranscript, "empty_transcript", false),
            (FailReason::InvalidSegments, "invalid_segments", false),
            (FailReason::NoAppState, "no_app_state", true),
            (FailReason::NoUser, "no_user", true),
            (FailReason::OwnerMismatch, "owner_mismatch", false),
            (FailReason::DbError, "db_error", true),
        ];
        for (r, s, retry) in tabla {
            assert_eq!(r.as_str(), s, "{:?}", r);
            assert_eq!(r.is_retryable(), retry, "{:?}", r);
        }
        // La tabla cubre TODAS las variantes y los nombres no se repiten.
        assert_eq!(FailReason::ALL.len(), tabla.len());
        let mut nombres: Vec<&str> = FailReason::ALL.iter().map(|r| r.as_str()).collect();
        nombres.sort_unstable();
        nombres.dedup();
        assert_eq!(nombres.len(), FailReason::ALL.len());
        // snake_case puro (viaja en `last_error` y en la columna `error`).
        for r in FailReason::ALL {
            assert!(r.as_str().chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{:?}", r);
        }
    }

    #[test]
    fn owner_check_tabla() {
        // Scheduler: sin dueño esperado siempre pasa, haya o no usuario.
        assert_eq!(owner_check(None, None), Ok(()));
        assert_eq!(owner_check(None, Some("u1")), Ok(()));
        // Planner: mismo dueño pasa; otro dueño ⇒ OwnerMismatch; sin sesión ⇒ NoUser.
        assert_eq!(owner_check(Some("u1"), Some("u1")), Ok(()));
        assert_eq!(owner_check(Some("u1"), Some("u2")), Err(FailReason::OwnerMismatch));
        assert_eq!(owner_check(Some("u1"), None), Err(FailReason::NoUser));
    }
}

#[cfg(test)]
mod rearm_tests {
    //! Causa del rearme y retención de fin de sesión (#83, J1). Bug que cubren: salir,
    //! cerrar sesión o la instalación rival escribían "suprimir hasta medianoche", así que
    //! un logout+login el mismo día dejaba la jornada apagada el resto del día.
    use super::*;
    use super::super::settings::ScheduleWindow;

    fn t(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
    }

    #[test]
    fn salida_nunca_produce_rearme_de_dia() {
        let settings = ScheduledRecordingSettings::default();
        for now in [t(2026, 9, 23, 9, 0), t(2026, 9, 23, 17, 0), t(2026, 9, 23, 23, 59)] {
            assert_eq!(rearm_for_close(CloseTrigger::SessionEnd, now, &settings), None);
        }
    }

    /// Ventana(s) explícita(s) sobre `ScheduledRecordingSettings::default()`, para no
    /// depender de que el default no cambie de horario.
    fn settings_with_windows(windows: Vec<ScheduleWindow>) -> ScheduledRecordingSettings {
        ScheduledRecordingSettings {
            windows,
            ..ScheduledRecordingSettings::default()
        }
    }

    fn window(days: &[u8], start: &str, end: &str) -> ScheduleWindow {
        ScheduleWindow {
            days_of_week: days.to_vec(),
            start_time: start.to_string(),
            end_time: end.to_string(),
        }
    }

    #[test]
    fn cierre_automatico_produce_auto_close() {
        // Diurna L-V 09-18, cierre martes 17:00 ⇒ hasta el siguiente inicio de ventana,
        // que es el mismo miércoles 09:00 (J2/AC-4: ya no "hasta medianoche").
        let settings = settings_with_windows(vec![window(&[1, 2, 3, 4, 5], "09:00", "18:00")]);
        let now = t(2026, 9, 22, 17, 0); // martes
        let r = rearm_for_close(CloseTrigger::AutoClose, now, &settings).expect("AutoClose rearma");
        assert_eq!(r.cause, RearmCause::AutoClose);
        assert_eq!(r.set_at, now);
        assert_eq!(r.until, t(2026, 9, 23, 9, 0)); // miércoles 09:00
    }

    #[test]
    fn cierre_automatico_viernes_salta_al_lunes() {
        let settings = settings_with_windows(vec![window(&[1, 2, 3, 4, 5], "09:00", "18:00")]);
        let now = t(2026, 9, 25, 17, 0); // viernes
        let r = rearm_for_close(CloseTrigger::AutoClose, now, &settings).expect("AutoClose rearma");
        assert_eq!(r.until, t(2026, 9, 28, 9, 0)); // lunes siguiente
    }

    #[test]
    fn cierre_automatico_turno_nocturno_no_pierde_22_00_00_00() {
        // Turno 22-06 todos los días, cierre martes 06:00 ⇒ ya no se come 22:00-00:00: el
        // siguiente inicio de ventana es el MISMO día martes a las 22:00.
        let settings = settings_with_windows(vec![window(&[1, 2, 3, 4, 5, 6, 7], "22:00", "06:00")]);
        let now = t(2026, 9, 22, 6, 0); // martes 06:00 (fin de la ventana que arrancó el lunes)
        let r = rearm_for_close(CloseTrigger::AutoClose, now, &settings).expect("AutoClose rearma");
        assert_eq!(r.until, t(2026, 9, 22, 22, 0)); // martes 22:00, mismo día
    }

    #[test]
    fn cierre_automatico_sin_ventanas_cae_a_medianoche() {
        let settings = settings_with_windows(vec![]);
        let now = t(2026, 9, 23, 17, 0);
        let r = rearm_for_close(CloseTrigger::AutoClose, now, &settings).expect("AutoClose rearma");
        assert_eq!(r.until, start_of_next_day(now));
    }

    #[test]
    fn session_end_no_produce_rearme_con_cualquier_settings() {
        assert_eq!(
            rearm_for_close(
                CloseTrigger::SessionEnd,
                t(2026, 9, 23, 17, 0),
                &settings_with_windows(vec![])
            ),
            None
        );
    }

    #[test]
    fn retencion_se_libera_sin_sesion_o_al_vencer() {
        let now = t(2026, 9, 23, 10, 15);
        let hold = Some(Rearm::session_end(now));
        // Sin sesión (el logout terminó) ⇒ liberar.
        assert!(should_release_hold(hold, false, now));
        // Con sesión y dentro del tope ⇒ retener.
        assert!(!should_release_hold(hold, true, now));
        assert!(!should_release_hold(hold, true, now + Duration::minutes(14)));
        // Con sesión al vencer el tope ⇒ liberar.
        assert!(should_release_hold(
            hold,
            true,
            now + Duration::minutes(SESSION_END_HOLD_MINUTES)
        ));
        // Bandera sin rearme (lock del servicio sin respuesta) ⇒ no retiene.
        assert!(should_release_hold(None, true, now));
    }

    #[test]
    fn retencion_respeta_un_paro_del_usuario_vigente() {
        let now = t(2026, 9, 23, 10, 15);
        let stop = Some(Rearm::user_stop(now));
        // Con sesión y el UserStop vigente sigue retenido hasta la hora en punto.
        assert!(!should_release_hold(stop, true, now));
        assert!(should_release_hold(stop, true, t(2026, 9, 23, 11, 0)));
    }

    #[test]
    fn paro_externo_no_pisa_la_retencion() {
        let now = t(2026, 9, 23, 10, 15);
        let hold = Some(Rearm::session_end(now));
        assert_eq!(rearm_after_external_stop(hold, true, now), hold);
        let r = rearm_after_external_stop(hold, false, now).expect("UserStop");
        assert_eq!(r.cause, RearmCause::UserStop);
        assert_eq!(r.until, schedule::next_hour_boundary(now));
        assert_eq!(r.set_at, now);
        // Sin rearme previo ⇒ UserStop aunque la bandera esté puesta.
        let r = rearm_after_external_stop(None, true, now).expect("UserStop");
        assert_eq!(r.cause, RearmCause::UserStop);
    }

    #[test]
    fn begin_session_end_es_idempotente_y_no_extiende_el_tope() {
        let t0 = t(2026, 9, 23, 10, 15);
        let first = hold_for_session_end(None, t0).expect("retención");
        assert_eq!(first.cause, RearmCause::SessionEnd);
        assert_eq!(first.until, t0 + Duration::minutes(SESSION_END_HOLD_MINUTES));
        // Segunda llamada 5 min después: misma retención, mismo tope.
        let later = t0 + Duration::minutes(5);
        assert_eq!(hold_for_session_end(Some(first), later), Some(first));
        // Un UserStop / AutoClose vigente se conserva.
        let stop = Rearm::user_stop(t0);
        assert_eq!(hold_for_session_end(Some(stop), t0), Some(stop));
        let close = Rearm::auto_close(t(2026, 9, 23, 17, 0), &ScheduledRecordingSettings::default());
        assert_eq!(hold_for_session_end(Some(close), t(2026, 9, 23, 18, 0)), Some(close));
        // Uno vencido se reemplaza por la retención.
        let expired = Rearm::user_stop(t(2026, 9, 23, 8, 10));
        let r = hold_for_session_end(Some(expired), t0).expect("retención");
        assert_eq!(r.cause, RearmCause::SessionEnd);
    }

    #[test]
    fn logout_y_login_el_mismo_dia_no_apagan_la_jornada() {
        // Secuencia de la ruta de salida: retención → cierre SessionEnd (sin rearme) →
        // sin sesión se libera. Nunca queda un AutoClose hasta medianoche.
        let now = t(2026, 9, 23, 12, 30);
        let hold = hold_for_session_end(None, now);
        assert_eq!(
            rearm_for_close(CloseTrigger::SessionEnd, now, &ScheduledRecordingSettings::default()),
            None
        );
        assert!(should_release_hold(hold, false, now + Duration::seconds(30)));
        assert_ne!(hold.map(|r| r.cause), Some(RearmCause::AutoClose));
        assert!(hold.map_or(false, |r| r.until < start_of_next_day(now)));
    }

    #[test]
    fn rearm_cause_as_str_y_serde() {
        assert_eq!(RearmCause::UserStop.as_str(), "user_stop");
        assert_eq!(RearmCause::AutoClose.as_str(), "auto_close");
        assert_eq!(RearmCause::SessionEnd.as_str(), "session_end");
        for c in [RearmCause::UserStop, RearmCause::AutoClose, RearmCause::SessionEnd] {
            let s = serde_json::to_string(&c).unwrap();
            assert_eq!(s, format!("\"{}\"", c.as_str()));
            let back: RearmCause = serde_json::from_str(&s).unwrap();
            assert_eq!(back, c);
        }
        let r = Rearm::user_stop(t(2026, 9, 23, 10, 15));
        let back: Rearm = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn la_retencion_de_salida_no_es_persistible() {
        // J4: la ruta de salida (SessionEnd) nunca produce nada que llegue a disco.
        let now = t(2026, 9, 23, 17, 0);
        let settings = ScheduledRecordingSettings::default();
        let close = rearm_for_close(CloseTrigger::SessionEnd, now, &settings);
        assert_eq!(runtime_state::persisted_projection(close.as_ref()), None);
        assert_eq!(
            runtime_state::persisted_projection(Some(&Rearm::session_end(now))),
            None
        );
        assert_eq!(
            runtime_state::persisted_projection(hold_for_session_end(None, now).as_ref()),
            None
        );
        // Y las causas legítimas sí.
        assert!(runtime_state::persisted_projection(Some(&Rearm::user_stop(now))).is_some());
        let auto = rearm_for_close(CloseTrigger::AutoClose, now, &settings);
        assert!(runtime_state::persisted_projection(auto.as_ref()).is_some());
    }

    /// Limpia la bandera estática aunque falle una aserción (no contaminar otros tests).
    struct FlagReset;
    impl Drop for FlagReset {
        fn drop(&mut self) {
            clear_session_ending_flag();
        }
    }

    /// UN solo test toca la bandera estática `SESSION_ENDING` (los tests corren en hilos
    /// paralelos): las dos secuencias van en serie aquí dentro.
    #[tokio::test]
    async fn la_supresion_solo_toca_disco_fuera_de_una_salida() {
        let _reset = FlagReset;
        let now = t(2026, 9, 23, 10, 15);

        // (a) `set_rearm` directo.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(runtime_state::FILE_NAME);
        let shared = SchedulerShared::new();
        shared.runtime_path.set(path.clone()).unwrap();

        mark_session_ending();
        set_rearm(&shared, Some(Rearm::user_stop(now))).await;
        assert!(!path.exists(), "con la salida en curso no se crea archivo");

        clear_session_ending_flag();
        set_rearm(&shared, None).await;
        set_rearm(&shared, Some(Rearm::user_stop(now))).await;
        assert!(path.exists(), "fuera de una salida el paro del usuario se persiste");
        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            runtime_state::restore(&content, now + Duration::minutes(5)),
            RestoreOutcome::Restored(Rearm::user_stop(now))
        );

        mark_session_ending();
        set_rearm(&shared, Some(Rearm::session_end(now))).await;
        assert!(path.exists(), "la retención de salida no borra el UserStop persistido");
        clear_session_ending_flag();

        // Proyección sin cambios ⇒ sin E/S: SessionEnd → None no borra el archivo.
        set_rearm(&shared, None).await; // SessionEnd → None: ambas proyectan a None
        assert!(path.exists());

        // (b) Flujo del servicio: retención + paro externo concurrente + cancelación.
        let dir2 = tempfile::tempdir().unwrap();
        let path2 = dir2.path().join(runtime_state::FILE_NAME);
        let service = ScheduledRecordingService::new();
        service.shared.runtime_path.set(path2.clone()).unwrap();

        service.begin_session_end().await;
        assert!(session_ending_flag());
        let held = *service.shared.rearm.read().await;
        assert_eq!(held.map(|r| r.cause), Some(RearmCause::SessionEnd));
        // Un tick que ve el paro de nuestra grabación en plena salida no pisa la retención
        // ni escribe nada.
        set_rearm_after_external_stop(&service.shared, now).await;
        assert!(!path2.exists());
        // Un cierre de salida tampoco.
        apply_close_rearm(
            &service.shared,
            CloseTrigger::SessionEnd,
            now,
            &ScheduledRecordingSettings::default(),
        )
        .await;
        assert!(!path2.exists());

        service.cancel_session_end().await;
        assert!(!session_ending_flag());
        assert_eq!(*service.shared.rearm.read().await, None);
        assert!(!path2.exists(), "logout+login no deja supresión en disco");

        // Tras la salida, un cierre automático legítimo sí se persiste y un vencido se borra.
        let settings = ScheduledRecordingSettings::default();
        apply_close_rearm(&service.shared, CloseTrigger::AutoClose, now, &settings).await;
        assert!(path2.exists());
        let until = service.shared.rearm.read().await.expect("AutoClose").until;
        clear_rearm_if_expired(&service.shared, until - Duration::minutes(1)).await;
        assert!(path2.exists(), "vigente: no se borra");
        clear_rearm_if_expired(&service.shared, until).await;
        assert!(!path2.exists(), "vencido: se limpia en memoria y en disco");
    }

    #[test]
    fn rearm_cause_skip_reason_por_causa() {
        assert_eq!(RearmCause::AutoClose.skip_reason(), Some(SkipReason::ClosedForDay));
        assert_eq!(RearmCause::UserStop.skip_reason(), Some(SkipReason::RearmingNextHour));
        assert_eq!(RearmCause::SessionEnd.skip_reason(), None);
    }

    #[test]
    fn closed_for_day_mensaje_y_as_str() {
        assert_eq!(SkipReason::ClosedForDay.as_str(), "closed_for_day");
        let msg = SkipReason::ClosedForDay.message();
        assert!(
            !msg.contains("siguiente hora en punto"),
            "el cierre por hora fija no promete la siguiente hora en punto: {}",
            msg
        );
        assert!(
            msg.contains("siguiente horario"),
            "debe prometer el siguiente horario, no medianoche: {}",
            msg
        );
    }

    #[test]
    fn todas_las_variantes_de_skip_reason_tienen_as_str_no_vacio_y_unico() {
        let all = [
            SkipReason::ManualInProgress,
            SkipReason::TranscriptionNotReady,
            SkipReason::RearmingNextHour,
            SkipReason::ClosedForDay,
            SkipReason::NoSession,
            SkipReason::RegistrationIncomplete,
            SkipReason::NoInputDevice,
            SkipReason::MicAccessDenied,
            SkipReason::StartBackoff,
        ];
        let mut seen = std::collections::HashSet::new();
        for reason in all {
            let s = reason.as_str();
            assert!(!s.is_empty());
            assert!(seen.insert(s), "as_str duplicado: {}", s);
        }
    }
}

#[cfg(test)]
mod backoff_tests {
    //! Política de reintento del arranque (piloto Dingler, ago-2026).
    //!
    //! `next_backoff` es pura a propósito: la tormenta de 965 reintentos fue una
    //! decisión de política, no un problema de concurrencia, y una política se
    //! testea con una tabla — sin tokio, sin `AppHandle`, sin reloj real.
    use super::*;

    fn t(h: u32, m: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 8, 25)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    #[test]
    fn sin_microfono_para_al_segundo_fallo() {
        let now = t(8, 40);
        // El primero no para: absorbe un hueco de enumeración transitorio.
        let (retry, halted) = next_backoff(StartFailureKind::NoInputDevice, 1, now);
        assert!(!halted);
        assert_eq!(retry, now, "el primer fallo no debe retrasar el siguiente tick");

        let (retry, halted) = next_backoff(StartFailureKind::NoInputDevice, 2, now);
        assert!(halted, "dos fallos seguidos sin micrófono ⇒ alto del día");
        assert_eq!(retry, now + Duration::seconds(NO_INPUT_PROBE_SECS));
    }

    #[test]
    fn permiso_denegado_escala_y_luego_para() {
        let now = t(9, 0);
        let esperado = [60, 120, 300, 900];
        for (i, secs) in esperado.iter().enumerate() {
            let consecutive = (i + 1) as u32;
            let (retry, halted) = next_backoff(StartFailureKind::MicAccessDenied, consecutive, now);
            assert!(!halted, "el intento {} aún no debe parar", consecutive);
            assert_eq!(retry, now + Duration::seconds(*secs));
        }
        let (retry, halted) = next_backoff(StartFailureKind::MicAccessDenied, 5, now);
        assert!(halted, "al quinto fallo se para por hoy");
        assert_eq!(retry, start_of_next_day(now), "reintenta al día siguiente");
    }

    #[test]
    fn otros_fallos_escalan_pero_nunca_paran() {
        let now = t(10, 0);
        // El motor de transcripción puede terminar de descargarse en cualquier
        // momento: pararlo por hoy convertiría un retraso en una jornada perdida.
        for consecutive in [1u32, 2, 3, 10, 500] {
            let (_, halted) = next_backoff(StartFailureKind::Other, consecutive, now);
            assert!(!halted, "Other nunca para (consecutive={})", consecutive);
        }
        assert_eq!(
            next_backoff(StartFailureKind::Other, 99, now).0,
            now + Duration::seconds(300),
            "la escalada satura en el tope, no se desborda"
        );
    }

    #[test]
    fn clasificacion_de_las_dos_cadenas_del_piloto() {
        // Las cadenas exactas que produjeron los 965 eventos.
        assert_eq!(
            StartFailureKind::classify(
                "No microphone device available: No default input device found"
            ),
            StartFailureKind::NoInputDevice
        );
        // En español, como lo vio la usuaria: la clasificación es por HRESULT,
        // así que el idioma de Windows no debe cambiar el resultado.
        assert_eq!(
            StartFailureKind::classify(
                "Failed to start recording: Acceso denegado. (0x80070005)"
            ),
            StartFailureKind::MicAccessDenied
        );
        assert_eq!(
            StartFailureKind::classify("Failed to start recording: Access is denied. (0x80070005)"),
            StartFailureKind::MicAccessDenied
        );
        assert_eq!(
            StartFailureKind::classify("Transcription engine not ready"),
            StartFailureKind::Other
        );
    }

    #[test]
    fn cada_causa_tiene_su_propia_razon_de_omision() {
        // La regresión que este cambio arregla: TODO fallo se reportaba como
        // "el motor de transcripción no está listo; se reintentará
        // automáticamente" — un mensaje falso que además prometía el bucle.
        assert_eq!(
            StartFailureKind::NoInputDevice.skip_reason().as_str(),
            "no_input_device"
        );
        assert_eq!(
            StartFailureKind::MicAccessDenied.skip_reason().as_str(),
            "mic_access_denied"
        );
    }
}

#[cfg(test)]
mod tests {
    //! Golden / contract test del outbox de sync cloud de segmentos rotados.
    //!
    //! `enqueue_cloud_sync_jobs` DEBE producir payloads idénticos a los que arma el frontend en
    //! `useRecordingStop.ts::enqueueCloudSync`. Ese contrato hoy sólo lo protege un comentario; si
    //! divergen (una key renombrada, un campo perdido, un mapeo de speaker cambiado), la fila cae
    //! corrupta en Supabase sin error visible. Este test fija el shape EXACTO (keys + valores) del
    //! lado Rust, de modo que cualquier cambio accidental falle ruidosamente en CI local.
    //!
    //! Es una versión ligera de un Consumer-Driven Contract (Fowler) de un solo lado — golden
    //! master / characterization test. El salto a un fixture compartido Rust+TS (estilo Pact) que
    //! detecte drift también del frontend queda como trabajo futuro (issue de seguimiento).
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;
    use sqlx::SqlitePool;

    /// Pool in-memory con el ESQUEMA REAL (migraciones), no un SCHEMA a mano: el test necesita
    /// `meetings.cloud_idempotency_key` + `transcript_settings` + `sync_queue`, y aplicar las
    /// migraciones evita el drift que sufre el SCHEMA hand-written de `sync_queue.rs`.
    async fn setup_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1) // `:memory:` da una DB por conexión; capar a 1 mantiene una sola.
            .connect(":memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("run migrations");
        pool
    }

    /// `get_or_create_idempotency_key` hace `UPDATE meetings ... WHERE id = ?`; la fila debe existir.
    async fn insert_meeting(pool: &SqlitePool, id: &str) {
        sqlx::query("INSERT INTO meetings (id, title, created_at, updated_at) VALUES (?, ?, ?, ?)")
            .bind(id)
            .bind("Segmento de prueba")
            .bind("2026-01-01T00:00:00Z")
            .bind("2026-01-01T00:00:00Z")
            .execute(pool)
            .await
            .expect("insert meeting");
    }

    /// Hora de arranque del segmento (`owned_since`) para los tests del outbox. Deliberadamente
    /// MUY lejos de "ahora": si alguien reintrodujera el `started_at = now - duración`, el valor
    /// caería en la fecha de hoy y `started_at_se_sella_no_se_deriva` fallaría.
    fn fixture_started_at() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 8, 20)
            .unwrap()
            .and_hms_opt(16, 1, 0)
            .unwrap()
    }

    /// Fixture DESORDENADO por `audio_start_time` a propósito: así el test verifica el sort
    /// cronológico (user@1.0 debe quedar antes que interlocutor@5.0) además del mapeo de speaker.
    fn fixture_segments() -> Vec<RawTranscriptSegment> {
        vec![
            RawTranscriptSegment {
                id: "seg-b".to_string(),
                text: "que tal".to_string(),
                audio_start_time: 5.0,
                audio_end_time: 7.5,
                duration: 2.5,
                display_time: "[00:05]".to_string(),
                sequence_id: 2,
                source_type: Some("interlocutor".to_string()),
            },
            RawTranscriptSegment {
                id: "seg-a".to_string(),
                text: "hola mundo".to_string(),
                audio_start_time: 1.0,
                audio_end_time: 3.0,
                duration: 2.0,
                display_time: "[00:01]".to_string(),
                sequence_id: 1,
                source_type: Some("user".to_string()),
            },
        ]
    }

    fn keys(v: &serde_json::Value) -> std::collections::BTreeSet<String> {
        v.as_object()
            .expect("objeto JSON")
            .keys()
            .cloned()
            .collect()
    }

    fn expected_keys(list: &[&str]) -> std::collections::BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[tokio::test]
    async fn enqueue_cloud_sync_jobs_mirrors_frontend_contract() {
        let pool = setup_pool().await;
        let meeting_id = "mid-test";
        insert_meeting(&pool, meeting_id).await;

        let raws = fixture_segments();
        enqueue_cloud_sync_jobs(
            &pool,
            meeting_id,
            "Segmento de prueba",
            &raws,
            "user-test",
            "conversation",
            fixture_started_at(),
        )
        .await
        .expect("encolar outbox");

        // Los 3 jobs, en orden de inserción.
        let jobs: Vec<crate::database::models::SyncQueueJob> =
            sqlx::query_as("SELECT * FROM sync_queue WHERE meeting_id = ? ORDER BY id ASC")
                .bind(meeting_id)
                .fetch_all(&pool)
                .await
                .expect("leer jobs");

        assert_eq!(jobs.len(), 3, "deben encolarse exactamente 3 jobs");
        assert_eq!(jobs[0].job_type, "save_conversation");
        assert_eq!(jobs[1].job_type, "save_transcript_segments");
        assert_eq!(jobs[2].job_type, "finalize_conversation");

        // Cadena de dependencias 1 ← 2 ← 3 (el worker compuerta por `depends_on` completado).
        assert_eq!(jobs[0].depends_on, None);
        assert_eq!(jobs[1].depends_on, Some(jobs[0].id));
        assert_eq!(jobs[2].depends_on, Some(jobs[1].id));

        let job1: serde_json::Value = serde_json::from_str(&jobs[0].payload).unwrap();
        let job2: serde_json::Value = serde_json::from_str(&jobs[1].payload).unwrap();
        let job3: serde_json::Value = serde_json::from_str(&jobs[2].payload).unwrap();

        // ---- Job 1: save_conversation ----
        assert_eq!(
            keys(&job1),
            expected_keys(&[
                "user_id",
                "title",
                "started_at",
                "finished_at",
                "transcript_text",
                "source",
                "language",
                "words_count",
                "duration_seconds",
                "idempotency_key",
            ]),
            "las keys de save_conversation deben espejar el frontend 1:1"
        );
        assert_eq!(job1["user_id"], "user-test");
        assert_eq!(job1["title"], "Segmento de prueba");
        assert_eq!(job1["source"], "maity_desktop");
        assert_eq!(job1["language"], "es"); // fallback: transcript_settings vacío
        // transcript_text ORDENADO cronológicamente (user@1.0 antes que interlocutor@5.0).
        assert_eq!(
            job1["transcript_text"],
            "Usuario: hola mundo\nInterlocutor: que tal"
        );
        assert_eq!(job1["words_count"], 4); // "hola mundo" (2) + "que tal" (2)
        assert_eq!(job1["duration_seconds"], 8); // round(max_end = 7.5)
        assert!(!job1["idempotency_key"].as_str().unwrap().is_empty());
        assert!(job1["started_at"].is_string());
        assert!(job1["finished_at"].is_string());

        // ---- Job 2: save_transcript_segments ----
        assert_eq!(job2["user_id"], "user-test");
        let segs = job2["segments"].as_array().unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(
            keys(&segs[0]),
            expected_keys(&[
                "segment_index",
                "text",
                "speaker",
                "speaker_id",
                "is_user",
                "start_time",
                "end_time",
            ]),
            "las keys de cada segmento deben espejar el frontend 1:1"
        );
        // Primero tras el sort = user@1.0
        assert_eq!(segs[0]["segment_index"], 1);
        assert_eq!(segs[0]["text"], "hola mundo");
        assert_eq!(segs[0]["speaker"], "user");
        assert_eq!(segs[0]["speaker_id"], 0);
        assert_eq!(segs[0]["is_user"], true);
        assert_eq!(segs[0]["start_time"], 1.0);
        assert_eq!(segs[0]["end_time"], 3.0);
        // Segundo = interlocutor@5.0
        assert_eq!(segs[1]["segment_index"], 2);
        assert_eq!(segs[1]["speaker"], "interlocutor");
        assert_eq!(segs[1]["speaker_id"], 1);
        assert_eq!(segs[1]["is_user"], false);

        // ---- Job 3: finalize_conversation ----
        assert_eq!(
            keys(&job3),
            expected_keys(&["duration_seconds", "recording_mode"]),
            "las keys de finalize_conversation deben espejar el frontend 1:1"
        );
        assert_eq!(job3["duration_seconds"], 8);
        assert_eq!(job3["recording_mode"], "conversation");

        // ---- Idempotencia: el key viajó en el payload Y se persistió en meetings ----
        let persisted: (Option<String>,) =
            sqlx::query_as("SELECT cloud_idempotency_key FROM meetings WHERE id = ?")
                .bind(meeting_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            persisted.0.as_deref(),
            job1["idempotency_key"].as_str(),
            "el idempotency_key del payload debe ser el persistido en meetings"
        );
        // Resolver de nuevo devuelve el MISMO key (cross-retry-stable).
        let again =
            crate::database::repositories::meeting::MeetingsRepository::get_or_create_idempotency_key(
                &pool, meeting_id,
            )
            .await
            .unwrap();
        assert_eq!(Some(again.as_str()), job1["idempotency_key"].as_str());
    }

    #[tokio::test]
    async fn enqueue_cloud_sync_jobs_propagates_presentation_mode() {
        let pool = setup_pool().await;
        let meeting_id = "mid-presentation";
        insert_meeting(&pool, meeting_id).await;

        let raws = fixture_segments();
        enqueue_cloud_sync_jobs(
            &pool,
            meeting_id,
            "Ponencia",
            &raws,
            "user-test",
            "presentation",
            fixture_started_at(),
        )
        .await
        .expect("encolar outbox");

        let finalize: (String,) = sqlx::query_as(
            "SELECT payload FROM sync_queue WHERE meeting_id = ? AND job_type = 'finalize_conversation'",
        )
        .bind(meeting_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let payload: serde_json::Value = serde_json::from_str(&finalize.0).unwrap();
        assert_eq!(
            payload["recording_mode"], "presentation",
            "recording_mode debe viajar tal cual al finalize cloud (no penalizar al ponente)"
        );
    }

    /// Hallazgo #5 del piloto Dingler: `started_at` se SELLA al abrir el segmento; no se
    /// reconstruye restando la duración al cierre. Con la fórmula vieja una jornada cerró con
    /// `duration_seconds` de 6 h 45 (reloj que sigue contando dormido) y el `started_at` cayó a
    /// las 02:19 de la madrugada siguiente.
    ///
    /// La comparación es en hora LOCAL a propósito: `owned_since` es wall-clock local y el payload
    /// viaja en UTC, así que comparar contra un literal UTC ataría el test a la zona horaria de la
    /// máquina que lo corre (verde en CDMX, rojo en CI).
    #[tokio::test]
    async fn started_at_se_sella_no_se_deriva() {
        let pool = setup_pool().await;
        let meeting_id = "mid-sellado";
        insert_meeting(&pool, meeting_id).await;

        enqueue_cloud_sync_jobs(
            &pool,
            meeting_id,
            "Segmento",
            &fixture_segments(),
            "user-test",
            "conversation",
            fixture_started_at(),
        )
        .await
        .expect("encolar outbox");

        let row: (String,) = sqlx::query_as(
            "SELECT payload FROM sync_queue WHERE meeting_id = ? AND job_type = 'save_conversation'",
        )
        .bind(meeting_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let payload: serde_json::Value = serde_json::from_str(&row.0).unwrap();

        let started = chrono::DateTime::parse_from_rfc3339(payload["started_at"].as_str().unwrap())
            .expect("started_at debe ser RFC3339")
            .with_timezone(&chrono::Local)
            .naive_local();

        assert_eq!(
            started,
            fixture_started_at(),
            "started_at debe ser el owned_since sellado, no una resta contra el cierre"
        );

        // La duración de audio del fixture son ~8 s. Si alguien reintrodujera la derivación,
        // `started_at` quedaría a segundos de ahora en vez de en agosto de 2026.
        let finished = chrono::DateTime::parse_from_rfc3339(
            payload["finished_at"].as_str().unwrap(),
        )
        .expect("finished_at debe ser RFC3339");
        assert!(
            finished.signed_duration_since(started.and_local_timezone(chrono::Local).unwrap())
                > chrono::Duration::days(1),
            "el fixture arranca en el pasado: finished_at - started_at debe ser enorme, \
             y esa diferencia (máquina dormida o en silencio) es legítima"
        );
    }

    /// Hallazgo #4: el umbral cuenta palabras de AMBOS canales.
    #[test]
    fn umbral_cuenta_los_dos_canales_para_no_castigar_a_quien_escucha() {
        let mut raws = fixture_segments();
        // "que tal" (interlocutor) + "hola mundo" (user) = 4 palabras.
        assert_eq!(count_segment_words(&raws), 4);
        assert!(
            count_segment_words(&raws) < MIN_SEGMENT_WORDS,
            "un segmento de 4 palabras debe caer bajo el umbral"
        );

        // Una junta donde el usuario casi no habla pero el interlocutor sí: DEBE sobrevivir.
        // Contar solo las palabras del usuario la habría tirado entera.
        raws[0].text = (0..MIN_SEGMENT_WORDS).map(|_| "palabra ").collect::<String>();
        assert!(
            count_segment_words(&raws) >= MIN_SEGMENT_WORDS,
            "el interlocutor solo también debe bastar para conservar el segmento"
        );
    }

    /// `split_whitespace` ignora espacios repetidos y tokens vacíos — mismo criterio que el
    /// `words_count` que viaja a la nube, para que umbral y payload no discrepen.
    #[test]
    fn umbral_no_cuenta_espacios_repetidos_como_palabras() {
        let raws = vec![RawTranscriptSegment {
            id: "s".to_string(),
            text: "  hola    mundo  ".to_string(),
            audio_start_time: 0.0,
            audio_end_time: 1.0,
            duration: 1.0,
            display_time: "[00:00]".to_string(),
            sequence_id: 1,
            source_type: Some("user".to_string()),
        }];
        assert_eq!(count_segment_words(&raws), 2);
    }
}
