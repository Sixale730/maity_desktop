//! Servicio de la burbuja de reunión (AC-6): loop de 2 s que lee la señal
//! (app de reunión con el micrófono en uso), alimenta el `Tracker` puro y
//! avisa al coach-float.
//!
//! Reglas que este archivo NO debe romper (spec burbuja-reunion § Qué NO hacer):
//! - El estado sale SOLO con `emit_to("coach-float", …)`, nunca en broadcast:
//!   un broadcast del detector viejo montó N diálogos e inició 5 grabaciones.
//! - La burbuja nunca arranca la grabación desde Rust (eso es `commands.rs`,
//!   que la pide a main) y solo auto-detiene la grabación que ELLA arrancó
//!   (`ownership::is_owned()` + fase `Recording`/`Paused`).
//! - La apertura del coach-float es SIN foco (`open_floating_coach_without_focus`):
//!   no se le roba el foco a la app de la llamada.
//! - Ningún guard de `Mutex` cruza un `.await` (mismo motivo que el comentario
//!   de self-deadlock de `scheduled_recording/service.rs`); además el futuro
//!   del loop debe ser `Send`, y el compilador lo hace cumplir.
//!
//! El estado vive en un `OnceLock` global ([`service`]) y no en `app.manage`:
//! así los comandos funcionan aunque el loop todavía no haya arrancado y no
//! hace falta tocar `lib.rs` más que para `spawn` (B4).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use log::{error, info, warn};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_store::StoreExt;

use super::classify::MeetingApp;
use super::ownership;
use super::signal;
use super::tracker::{
    AnnounceKind, BubblePhase, BubbleState, Source, SourceKind, TickOutput, Tracker,
    TrackerAction,
};
use super::MEETING_BUBBLE_KILL_SWITCH;
use crate::audio::recording_phase::{self, RecordingPhase};
use crate::audio::recording_preferences::RecordingPreferences;
use crate::events;
use crate::logging::telemetry::catalog;
use crate::logging::telemetry::context::process_session_id;
use crate::logging::telemetry::emit::emit_event;
use crate::logging::telemetry::status::TelemetryStatus;

/// Periodo de lectura de la señal.
pub const TICK_INTERVAL: Duration = Duration::from_secs(2);
/// Piso entre lecturas cuando el hook de títulos despierta el loop: una ráfaga
/// de cambios de título no dispara N lecturas seguidas.
pub const WAKE_MIN_GAP: Duration = Duration::from_millis(250);

/// Despertador del loop. En Windows lo toca `title_hook_windows` cuando un
/// título nuevo es de reunión; `notify_one` guarda el permiso si el loop no
/// está esperando, así que no se pierde un evento entre lecturas.
pub(crate) fn wake() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// Label de la ventana del coach-float (privado en `coach/commands.rs`; se
/// duplica aquí a propósito para no ampliar la API de `coach`).
pub(crate) const COACH_FLOAT_LABEL: &str = "coach-float";

/// Store y clave de `RecordingPreferences` (los mismos que
/// `audio::recording_preferences::load_recording_preferences`).
const RECORDING_PREFS_STORE: &str = "recording_preferences.json";
const RECORDING_PREFS_KEY: &str = "preferences";

/// Estado compartido entre el loop y los comandos.
pub struct MeetingBubbleService {
    tracker: Mutex<Tracker>,
    /// Última reunión anunciada (app + `now_ms` del anuncio). La usan el nombre
    /// de la reunión al grabar y `secs_since_detected` de la telemetría (B5).
    last_announced: Mutex<Option<(MeetingApp, i64)>>,
}

impl Default for MeetingBubbleService {
    fn default() -> Self {
        Self::new()
    }
}

impl MeetingBubbleService {
    pub fn new() -> Self {
        Self {
            tracker: Mutex::new(Tracker::new()),
            last_announced: Mutex::new(None),
        }
    }

    fn tracker(&self) -> Result<MutexGuard<'_, Tracker>, String> {
        self.tracker
            .lock()
            .map_err(|e| format!("meeting_bubble: tracker lock envenenado: {}", e))
    }

    fn last_announced_guard(&self) -> Result<MutexGuard<'_, Option<(MeetingApp, i64)>>, String> {
        self.last_announced
            .lock()
            .map_err(|e| format!("meeting_bubble: last_announced lock envenenado: {}", e))
    }

    /// Copia del estado actual (contrato de `meeting_bubble_get_state`).
    pub fn state(&self) -> Result<BubbleState, String> {
        Ok(self.tracker()?.state().clone())
    }

    /// Una lectura del tracker. Devuelve la salida y el estado resultante.
    pub fn tick(
        &self,
        sources: &[Source],
        phase: RecordingPhase,
        owned: bool,
        now_ms: i64,
    ) -> Result<(TickOutput, BubbleState), String> {
        let (out, state) = {
            let mut t = self.tracker()?;
            let out = t.tick(sources, phase, owned, now_ms);
            (out, t.state().clone())
        };
        for action in &out.actions {
            if let TrackerAction::Announced { app, .. } = action {
                *self.last_announced_guard()? = Some((*app, now_ms));
            }
        }
        Ok((out, state))
    }

    /// Gate cerrado: olvida la sesión. Devuelve `Some(estado idle)` SOLO si
    /// antes no estaba en `idle` (hay que avisar al coach-float una vez).
    pub fn reset(&self) -> Result<Option<BubbleState>, String> {
        let mut t = self.tracker()?;
        let was_idle = t.state().phase == BubblePhase::Idle;
        t.reset();
        Ok(if was_idle { None } else { Some(t.state().clone()) })
    }

    /// X de la burbuja: suprime la sesión. `Some(estado)` si cambió.
    pub fn dismiss(&self) -> Result<Option<BubbleState>, String> {
        let mut t = self.tracker()?;
        Ok(if t.dismiss() { Some(t.state().clone()) } else { None })
    }

    /// "Seguir grabando": cancela el aviso de fin. El llamador pone
    /// `owned=false`. `Some(estado)` si cambió.
    pub fn keep_recording(&self) -> Result<Option<BubbleState>, String> {
        let mut t = self.tracker()?;
        Ok(if t.keep_recording() { Some(t.state().clone()) } else { None })
    }

    /// App de la última reunión anunciada, si hay.
    pub fn last_announced_app(&self) -> Option<MeetingApp> {
        self.last_announced_guard().ok().and_then(|g| (*g).map(|(app, _)| app))
    }

    /// `(app, now_ms)` del último anuncio, si hay (telemetría, B5).
    pub fn last_announced(&self) -> Option<(MeetingApp, i64)> {
        self.last_announced_guard().ok().and_then(|g| *g)
    }
}

static SERVICE: OnceLock<MeetingBubbleService> = OnceLock::new();
static SPAWNED: AtomicBool = AtomicBool::new(false);

/// Instancia global del servicio (la crea el primer uso).
pub fn service() -> &'static MeetingBubbleService {
    SERVICE.get_or_init(MeetingBubbleService::new)
}

// ── Decisiones puras (testeadas) ────────────────────────────────────────────

/// ¿Hay que abrir (o mostrar) el coach-float para este estado? Solo
/// `detected` y `ending` piden ventana; `recording_confirm` nunca la abre
/// (es un aviso de 3 s que solo tiene sentido si el coach ya está a la vista).
pub fn should_open_window(phase: BubblePhase, window_shown: bool) -> bool {
    !window_shown && matches!(phase, BubblePhase::Detected | BubblePhase::Ending)
}

/// Nombre de la reunión que se pasa a main al grabar desde la burbuja.
pub fn meeting_name(app: Option<MeetingApp>) -> String {
    match app {
        Some(app) => format!("Reunión de {}", app.label()),
        None => "Reunión".to_string(),
    }
}

/// El auto-stop solo toca la grabación propia y en curso.
pub fn should_auto_stop(owned: bool, phase: RecordingPhase) -> bool {
    owned && phase.is_session_active()
}

/// Gate del tick (sin el kill-switch, que termina el loop).
pub fn gate_open(enabled: bool, has_session: bool, registered: bool) -> bool {
    enabled && has_session && registered
}

/// `meeting_bubble_enabled` a partir del valor guardado en el store. Mismo
/// resultado que `load_recording_preferences` (sin valor o JSON ilegible →
/// `RecordingPreferences::default()`, que es ON) pero sin sus `info!` por
/// llamada: este loop corre cada 2 s.
pub fn meeting_bubble_enabled_from_store_value(value: Option<serde_json::Value>) -> bool {
    value
        .and_then(|v| serde_json::from_value::<RecordingPreferences>(v).ok())
        .unwrap_or_default()
        .meeting_bubble_enabled
}

// ── Telemetría (AC-11): payloads puros + emisión ────────────────────────────

fn source_str(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Desktop => "desktop",
        SourceKind::Browser => "browser",
    }
}

fn bubble_str(kind: AnnounceKind) -> &'static str {
    match kind {
        AnnounceKind::Offered => "offered",
        AnnounceKind::Confirm => "confirm",
        AnnounceKind::Silent => "silent",
    }
}

fn platform_str() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "other"
    }
}

/// Payload de `meeting.detected`.
pub fn detected_payload(
    meeting: MeetingApp,
    kind: SourceKind,
    bubble: AnnounceKind,
    platform: &str,
) -> serde_json::Value {
    serde_json::json!({
        "app": meeting.label(),
        "source": source_str(kind),
        "platform": platform,
        "bubble": bubble_str(bubble),
    })
}

/// Segundos enteros entre el último anuncio y `now_ms` (`None` sin anuncio).
pub fn secs_since_detected(last: Option<(MeetingApp, i64)>, now_ms: i64) -> Option<i64> {
    last.map(|(_, at)| ((now_ms - at).max(0)) / 1000)
}

/// Payload de `meeting.bubble_action`. `action`: `start|dismiss|timeout|
/// keep_recording|auto_stop`.
pub fn action_payload(
    action: &str,
    meeting: Option<MeetingApp>,
    secs_since_detected: Option<i64>,
) -> serde_json::Value {
    serde_json::json!({
        "action": action,
        "app": meeting.map(|m| m.label()),
        "secs_since_detected": secs_since_detected,
    })
}

async fn emit_detected<R: Runtime>(
    app: &AppHandle<R>,
    meeting: MeetingApp,
    kind: SourceKind,
    bubble: AnnounceKind,
) {
    emit_event(
        app,
        process_session_id(),
        catalog::MEETING_DETECTED,
        detected_payload(meeting, kind, bubble, platform_str()),
        Some(TelemetryStatus::Ok),
        None,
        None,
    )
    .await;
}

/// Emite `meeting.bubble_action`. `error` solo para un `auto_stop` fallido.
/// `app` y `secs_since_detected` salen del último anuncio del servicio.
pub(crate) async fn emit_bubble_action<R: Runtime>(
    app: &AppHandle<R>,
    action: &str,
    error: Option<&str>,
) {
    let last = service().last_announced();
    let payload = action_payload(
        action,
        last.map(|(m, _)| m),
        secs_since_detected(last, now_ms()),
    );
    let status = if error.is_some() {
        TelemetryStatus::Error
    } else {
        TelemetryStatus::Ok
    };
    emit_event(
        app,
        process_session_id(),
        catalog::MEETING_BUBBLE_ACTION,
        payload,
        Some(status),
        error,
        None,
    )
    .await;
}

// ── E/S ─────────────────────────────────────────────────────────────────────

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn read_enabled_pref<R: Runtime>(app: &AppHandle<R>) -> bool {
    match app.store(RECORDING_PREFS_STORE) {
        Ok(store) => meeting_bubble_enabled_from_store_value(store.get(RECORDING_PREFS_KEY)),
        // Igual que `load_recording_preferences`: sin store → defaults (ON).
        Err(_) => RecordingPreferences::default().meeting_bubble_enabled,
    }
}

/// Emite el estado SOLO al coach-float (nunca broadcast).
pub(crate) fn emit_state<R: Runtime>(app: &AppHandle<R>, state: &BubbleState) {
    if let Err(e) = app.emit_to(COACH_FLOAT_LABEL, events::MEETING_BUBBLE_STATE, state.clone()) {
        warn!("meeting_bubble: no se pudo emitir el estado al coach-float: {}", e);
    }
}

fn coach_float_shown<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window(COACH_FLOAT_LABEL)
        .map(|w| w.is_visible().unwrap_or(true))
        .unwrap_or(false)
}

/// Arranca el loop de 2 s. Idempotente: una segunda llamada no hace nada.
/// Lo llama `setup()` de `lib.rs` después del scheduler (B4).
pub fn spawn<R: Runtime>(app: AppHandle<R>) {
    if SPAWNED.swap(true, Ordering::SeqCst) {
        warn!("meeting_bubble: spawn llamado dos veces; se ignora");
        return;
    }
    tauri::async_runtime::spawn(async move {
        run_loop(app).await;
    });
    #[cfg(target_os = "windows")]
    if !MEETING_BUBBLE_KILL_SWITCH {
        super::title_hook_windows::spawn();
    }
}

async fn run_loop<R: Runtime>(app: AppHandle<R>) {
    let mut interval = tokio::time::interval(TICK_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    info!("meeting_bubble: servicio iniciado (cada {:?})", TICK_INTERVAL);
    let svc = service();
    let mut last_tick = std::time::Instant::now();

    loop {
        tokio::select! {
            _ = interval.tick() => {}
            _ = wake().notified() => {
                let since = last_tick.elapsed();
                if since < WAKE_MIN_GAP {
                    tokio::time::sleep(WAKE_MIN_GAP - since).await;
                }
            }
        }
        let tick_started = std::time::Instant::now();
        last_tick = tick_started;

        if MEETING_BUBBLE_KILL_SWITCH {
            info!("meeting_bubble: MEETING_BUBBLE_KILL_SWITCH activo; el servicio termina");
            if let Ok(Some(state)) = svc.reset() {
                emit_state(&app, &state);
            }
            break;
        }

        // Gates: preferencia, sesión y registro (fail-closed). Ningún lock
        // vivo cruza estos `.await`.
        let enabled = read_enabled_pref(&app);
        let session = crate::state::has_session(&app).await;
        let registered = crate::state::registration_completed(&app).await;
        if !gate_open(enabled, session, registered) {
            match svc.reset() {
                Ok(Some(state)) => emit_state(&app, &state),
                Ok(None) => {}
                Err(e) => warn!("{}", e),
            }
            continue;
        }

        // Registro, tabla de procesos y EnumWindows/CoreAudio: fuera del runtime.
        let sources = match tokio::task::spawn_blocking(signal::read_active_sources).await {
            Ok(s) => s,
            Err(e) => {
                warn!("meeting_bubble: la lectura de la señal falló: {}", e);
                Vec::new()
            }
        };

        let phase = recording_phase::current_phase();
        if phase == RecordingPhase::Idle {
            ownership::set_owned(false);
        }
        let owned = ownership::is_owned();

        let (out, state) = match svc.tick(&sources, phase, owned, now_ms()) {
            Ok(v) => v,
            Err(e) => {
                warn!("{}", e);
                continue;
            }
        };

        if out.changed {
            if should_open_window(state.phase, coach_float_shown(&app)) {
                let opening = std::time::Instant::now();
                match crate::coach::commands::open_floating_coach_without_focus(app.clone()).await
                {
                    Ok(()) => info!(
                        "meeting_bubble: coach-float abierto en {} ms",
                        opening.elapsed().as_millis()
                    ),
                    Err(e) => warn!("meeting_bubble: no se pudo abrir el coach-float: {}", e),
                }
            }
            emit_state(&app, &state);
        }

        for action in out.actions {
            match action {
                TrackerAction::Announced { app: meeting, kind, bubble } => {
                    info!(
                        "meeting_bubble: reunión detectada app={} kind={:?} bubble={:?} tick_ms={}",
                        meeting.label(),
                        kind,
                        bubble,
                        tick_started.elapsed().as_millis()
                    );
                    emit_detected(&app, meeting, kind, bubble).await;
                }
                TrackerAction::Timeout { app: meeting } => {
                    info!("meeting_bubble: aviso sin respuesta (timeout) app={}", meeting.label());
                    emit_bubble_action(&app, "timeout", None).await;
                }
                TrackerAction::SessionEnded { app: meeting } => {
                    info!("meeting_bubble: la reunión terminó app={}", meeting.label());
                }
                TrackerAction::AutoStop { app: meeting } => {
                    auto_stop(&app, meeting).await;
                }
            }
        }
    }
}

/// Auto-stop de la grabación propia por la ruta normal del coach-float.
/// Relee propiedad y fase justo antes: si la grabación ya no es de la burbuja
/// (otro arranque pisó `owned`) o ya no está activa, no toca nada.
async fn auto_stop<R: Runtime>(app: &AppHandle<R>, meeting: MeetingApp) {
    let phase = recording_phase::current_phase();
    if !should_auto_stop(ownership::is_owned(), phase) {
        info!(
            "meeting_bubble: auto-stop omitido (owned={}, fase={})",
            ownership::is_owned(),
            phase.as_str()
        );
        return;
    }
    info!("meeting_bubble: auto-stop de la grabación propia app={}", meeting.label());
    match crate::coach::commands::coach_float_stop_recording(app.clone()).await {
        Ok(()) => {
            info!("meeting_bubble: auto-stop completado");
            emit_bubble_action(app, "auto_stop", None).await;
        }
        Err(e) => {
            error!("meeting_bubble: auto-stop falló: {}", e);
            emit_bubble_action(app, "auto_stop", Some(&e.to_string())).await;
        }
    }
    ownership::set_owned(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting_bubble::tracker::SourceKind;

    const T0: i64 = 1_000_000;

    fn zoom() -> Source {
        Source {
            app: MeetingApp::Zoom,
            kind: SourceKind::Desktop,
        }
    }

    #[test]
    fn detected_payload_has_the_contract_keys() {
        let v = detected_payload(
            MeetingApp::GoogleMeet,
            SourceKind::Browser,
            AnnounceKind::Offered,
            "windows",
        );
        assert_eq!(v["app"], "Google Meet");
        assert_eq!(v["source"], "browser");
        assert_eq!(v["platform"], "windows");
        assert_eq!(v["bubble"], "offered");
        assert_eq!(
            detected_payload(MeetingApp::Zoom, SourceKind::Desktop, AnnounceKind::Confirm, "macos")
                ["bubble"],
            "confirm"
        );
        assert_eq!(
            detected_payload(MeetingApp::Zoom, SourceKind::Desktop, AnnounceKind::Silent, "macos")
                ["bubble"],
            "silent"
        );
    }

    #[test]
    fn action_payload_and_secs_since_detected() {
        let last = Some((MeetingApp::Zoom, T0));
        assert_eq!(secs_since_detected(last, T0 + 12_999), Some(12));
        assert_eq!(secs_since_detected(last, T0 - 5), Some(0));
        assert_eq!(secs_since_detected(None, T0), None);
        let v = action_payload("auto_stop", Some(MeetingApp::Zoom), Some(61));
        assert_eq!(v["action"], "auto_stop");
        assert_eq!(v["app"], "Zoom");
        assert_eq!(v["secs_since_detected"], 61);
        let v = action_payload("dismiss", None, None);
        assert!(v["app"].is_null() && v["secs_since_detected"].is_null());
    }

    #[test]
    fn tick_interval_is_two_seconds() {
        assert_eq!(TICK_INTERVAL, Duration::from_secs(2));
    }

    #[test]
    fn only_detected_and_ending_open_the_window() {
        assert!(should_open_window(BubblePhase::Detected, false));
        assert!(should_open_window(BubblePhase::Ending, false));
        assert!(!should_open_window(BubblePhase::RecordingConfirm, false));
        assert!(!should_open_window(BubblePhase::Idle, false));
    }

    #[test]
    fn a_shown_window_is_not_reopened() {
        for phase in [
            BubblePhase::Idle,
            BubblePhase::Detected,
            BubblePhase::RecordingConfirm,
            BubblePhase::Ending,
        ] {
            assert!(!should_open_window(phase, true));
        }
    }

    #[test]
    fn meeting_name_uses_the_app_label() {
        assert_eq!(meeting_name(Some(MeetingApp::Zoom)), "Reunión de Zoom");
        assert_eq!(
            meeting_name(Some(MeetingApp::Teams)),
            "Reunión de Microsoft Teams"
        );
        assert_eq!(
            meeting_name(Some(MeetingApp::GoogleMeet)),
            "Reunión de Google Meet"
        );
        assert_eq!(meeting_name(None), "Reunión");
    }

    #[test]
    fn auto_stop_only_for_owned_and_active_recording() {
        assert!(should_auto_stop(true, RecordingPhase::Recording));
        assert!(should_auto_stop(true, RecordingPhase::Paused));
        for phase in [
            RecordingPhase::Idle,
            RecordingPhase::Starting,
            RecordingPhase::Stopping,
        ] {
            assert!(!should_auto_stop(true, phase));
        }
        for phase in [
            RecordingPhase::Idle,
            RecordingPhase::Starting,
            RecordingPhase::Recording,
            RecordingPhase::Paused,
            RecordingPhase::Stopping,
        ] {
            assert!(!should_auto_stop(false, phase), "no propia: {:?}", phase);
        }
    }

    #[test]
    fn gate_requires_pref_session_and_registration() {
        assert!(gate_open(true, true, true));
        assert!(!gate_open(false, true, true));
        assert!(!gate_open(true, false, true));
        assert!(!gate_open(true, true, false));
        assert!(!gate_open(false, false, false));
    }

    #[test]
    fn pref_defaults_to_on_when_missing_or_old_or_unreadable() {
        assert!(meeting_bubble_enabled_from_store_value(None));
        // JSON viejo sin el campo: el serde default lo pone en true.
        let viejo = serde_json::to_value(RecordingPreferences::default())
            .map(|mut v| {
                v.as_object_mut().map(|o| o.remove("meeting_bubble_enabled"));
                v
            })
            .expect("serializa");
        assert!(meeting_bubble_enabled_from_store_value(Some(viejo)));
        // JSON ilegible: igual que load_recording_preferences, defaults (ON).
        assert!(meeting_bubble_enabled_from_store_value(Some(
            serde_json::json!("basura")
        )));
    }

    #[test]
    fn pref_false_is_respected() {
        let mut p = RecordingPreferences::default();
        p.meeting_bubble_enabled = false;
        let v = serde_json::to_value(p).expect("serializa");
        assert!(!meeting_bubble_enabled_from_store_value(Some(v)));
    }

    #[test]
    fn reset_reports_idle_only_if_it_was_not_idle() {
        let svc = MeetingBubbleService::new();
        assert_eq!(svc.reset().unwrap(), None);
        svc.tick(&[zoom()], RecordingPhase::Idle, false, T0).unwrap();
        svc.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 2_000).unwrap();
        assert_eq!(svc.state().unwrap().phase, BubblePhase::Detected);
        let st = svc.reset().unwrap().expect("debe avisar idle una vez");
        assert_eq!(st.phase, BubblePhase::Idle);
        // Segunda vez ya está en idle: no se vuelve a emitir.
        assert_eq!(svc.reset().unwrap(), None);
    }

    #[test]
    fn tick_records_the_last_announcement() {
        let svc = MeetingBubbleService::new();
        assert_eq!(svc.last_announced_app(), None);
        svc.tick(&[zoom()], RecordingPhase::Idle, false, T0).unwrap();
        let (out, state) = svc
            .tick(&[zoom()], RecordingPhase::Idle, false, T0 + 2_000)
            .unwrap();
        assert!(out.changed);
        assert_eq!(state.phase, BubblePhase::Detected);
        assert_eq!(svc.last_announced(), Some((MeetingApp::Zoom, T0 + 2_000)));
        assert_eq!(svc.last_announced_app(), Some(MeetingApp::Zoom));
    }

    #[test]
    fn dismiss_returns_new_state_only_when_it_changes() {
        let svc = MeetingBubbleService::new();
        assert_eq!(svc.dismiss().unwrap(), None);
        svc.tick(&[zoom()], RecordingPhase::Idle, false, T0).unwrap();
        svc.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 2_000).unwrap();
        let st = svc.dismiss().unwrap().expect("cambia a idle");
        assert_eq!(st.phase, BubblePhase::Idle);
        assert_eq!(svc.dismiss().unwrap(), None);
    }

    #[test]
    fn keep_recording_returns_new_state_only_from_ending() {
        let svc = MeetingBubbleService::new();
        assert_eq!(svc.keep_recording().unwrap(), None);
        svc.tick(&[zoom()], RecordingPhase::Recording, true, T0).unwrap();
        svc.tick(&[zoom()], RecordingPhase::Recording, true, T0 + 2_000).unwrap();
        let (_, st) = svc
            .tick(&[], RecordingPhase::Recording, true, T0 + 4_000)
            .unwrap();
        assert_eq!(st.phase, BubblePhase::Ending);
        let st = svc.keep_recording().unwrap().expect("cancela el fin");
        assert_eq!(st.phase, BubblePhase::Idle);
    }
}
