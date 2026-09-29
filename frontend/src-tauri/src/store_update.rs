//! Actualizaciones del canal Microsoft Store (MSIX) vía la API oficial
//! `Windows.Services.Store.StoreContext`.
//!
//! Antes el aviso comparaba contra `maity.system_config['desktop_store_latest_version']`,
//! una fila que alguien debía bumpear a mano al publicar — y se olvidó de 0.2.58 a
//! 0.2.61 (incidente 2026-09-22: ningún usuario Store vio el aviso). Aquí la Store
//! misma dice si hay update para ESTA instalación, y puede instalarlo con su propio
//! diálogo de permiso. La fila queda como respaldo en `updateService.ts` si esto falla.
//!
//! - App de escritorio (Desktop Bridge): el `StoreContext` DEBE ligarse a la ventana
//!   dueña con `IInitializeWithWindow`, o los diálogos de la Store no tienen owner.
//! - Los `.get()` bloquean: corren en `startup_task::with_mta` (spawn_blocking + MTA),
//!   nunca en el hilo STA de wry.
//! - Sólo funciona con el paquete instalado DESDE la Store (`SignatureKind: Store`).
//!   Un MSIX de prueba (`Developer`) no tiene updates que la Store le sirva: con
//!   otra firma NO se consulta StoreContext y se reporta `signatureKind` para que
//!   el frontend muestre el aviso de "copia de prueba" (reinstalar desde la Store).
//! - La API NO expone el número de la versión nueva: `StorePackageUpdate.Package`
//!   es el paquete INSTALADO (leerlo hacía decir "Actual X / Nueva X"). El número
//!   lo pone el frontend desde `system_config` cuando es mayor al instalado.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoreUpdateCheck {
    pub available: bool,
    pub mandatory: bool,
    /// `utils::package_signature_kind()`: `store` | `developer` | … (`None` sin paquete).
    pub signature_kind: Option<String>,
}

/// ¿Esta firma recibe updates de la Store? Sólo `store`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_store_signed(signature_kind: Option<&str>) -> bool {
    signature_kind == Some("store")
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum StoreInstallOutcome {
    /// Instalado. Normalmente Windows cierra la app antes de que esto llegue al frontend.
    Completed,
    /// El usuario rechazó el diálogo de la Store.
    Canceled,
    /// La Store ya no reporta updates (p. ej. se aplicó en segundo plano).
    NoUpdates,
    /// Hay una grabación en curso: no se arranca una instalación que cerraría la app.
    RecordingActive,
    Error(String),
}

/// Traduce el `StorePackageUpdateState` final (su valor i32) al resultado del comando.
/// Pura para poder testearla sin WinRT. Valores de `Windows.Services.Store.StorePackageUpdateState`.
pub fn map_outcome(state: i32) -> StoreInstallOutcome {
    match state {
        3 => StoreInstallOutcome::Completed,
        4 => StoreInstallOutcome::Canceled,
        6 => StoreInstallOutcome::Error("batería baja".into()),
        7 => StoreInstallOutcome::Error("la Store recomienda Wi-Fi".into()),
        8 => StoreInstallOutcome::Error("la Store requiere Wi-Fi".into()),
        0..=2 => StoreInstallOutcome::Error(format!("la instalación quedó incompleta (estado {state})")),
        other => StoreInstallOutcome::Error(format!("error de la Store (estado {other})")),
    }
}

// ── Auto-update silencioso (estilo VS Code/Steam, sep-2026) ─────────────────────
//
// Maity vive en la bandeja todo el día y la Store NO reemplaza un MSIX en
// ejecución, así que su auto-update casi nunca tenía ventana (incidente 09-29:
// "dice actualizado; solo al cerrar Maity la Store ofrece Actualizar"). Aquí:
//  1. Cada `AUTO_CHECK_EVERY` se pregunta a la Store y, si hay update, se DESCARGA
//     en silencio (`TrySilentDownloadStorePackageUpdatesAsync`, sin UI) y se deja
//     el marcador `store-update-staged.json`.
//  2. Con marcador, se INSTALA en silencio en el primer momento seguro
//     (`may_apply`): al abrir la app (antes de que la jornada arranque) o, con la
//     app corriendo, en reposo, fuera de la jornada y con la main oculta. Windows
//     cierra Maity y la reabre gracias a `RegisterApplicationRestart` (sólo para
//     updates: sin crash/hang/reboot).
// El aviso con botón ("Actualizar ahora", `store_install_updates`) sigue igual para
// quien tenga la ventana abierta.

/// Qué disparó el intento de instalación.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApplyTrigger {
    /// Primer tick tras abrir la app: el usuario (o el boot) acaba de lanzarla.
    Startup,
    /// Tick periódico con la app ya en uso.
    Idle,
}

impl ApplyTrigger {
    fn as_str(self) -> &'static str {
        match self {
            ApplyTrigger::Startup => "startup",
            ApplyTrigger::Idle => "idle",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ApplyInputs {
    pub trigger: ApplyTrigger,
    /// `recording_phase == Idle` (ni grabando, ni arrancando, ni en post-proceso).
    pub phase_idle: bool,
    /// Hay un job del lote en `processing` (Parakeet transcribiendo).
    pub batch_processing: bool,
    /// Jornada habilitada y dentro de su horario.
    pub jornada_in_window: bool,
    /// La main está visible (el usuario la puede estar usando).
    pub main_visible: bool,
    /// Publicado como OBLIGATORIO en Partner Center.
    pub mandatory: bool,
}

/// Pura. ¿Se puede cerrar Maity para instalar ya? Al arrancar basta con estar en
/// reposo: la app se acaba de abrir y reabrirla a los segundos es justo lo que se
/// pide ("al abrir se aplica sola"). Con la app en uso además hace falta estar
/// fuera de la jornada y con la ventana oculta: nunca se cierra en la cara —
/// salvo un update OBLIGATORIO, que solo respeta la grabación y el lote.
pub(crate) fn may_apply(i: &ApplyInputs) -> bool {
    if !i.phase_idle || i.batch_processing {
        return false;
    }
    match i.trigger {
        ApplyTrigger::Startup => true,
        ApplyTrigger::Idle => i.mandatory || (!i.jornada_in_window && !i.main_visible),
    }
}

// ── Update OBLIGATORIO al abrir: retención de la jornada (sep-2026) ─────────────
//
// "Mandatory" en Partner Center es solo una marca (`StorePackageUpdate.Mandatory`):
// la Store no fuerza nada. Maity la honra así: al abrir, ANTES de que la jornada
// pueda grabar, pregunta a la Store; si hay un update obligatorio, retiene el
// arranque de la jornada (`SkipReason::UpdatePending`) hasta `MANDATORY_HOLD`,
// trae la main al frente con el diálogo sin "Más tarde" y lo descarga e instala
// en silencio. Si en ese plazo no se pudo (sin red, la Store falla), la jornada
// arranca y el update se instala en el primer momento sin grabación.

/// Máximo que se retiene la jornada por un update obligatorio (decisión 09-29).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const MANDATORY_HOLD: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// Retención provisional mientras se pregunta a la Store al abrir: la jornada no
/// arranca a media consulta. Se suelta en cuanto la Store responde.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const PROBE_HOLD: std::time::Duration = std::time::Duration::from_secs(20);

/// Epoch ms hasta el que la jornada no arranca (0 = sin retención).
static HOLD_UNTIL_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn set_hold(d: Option<std::time::Duration>) {
    let until = d.map_or(0, |d| now_ms() + d.as_millis() as i64);
    HOLD_UNTIL_MS.store(until, std::sync::atomic::Ordering::SeqCst);
}

/// Pura. ¿Sigue vigente la retención?
pub(crate) fn hold_active_at(until_ms: i64, now_ms: i64) -> bool {
    until_ms > 0 && now_ms < until_ms
}

/// ¿La jornada debe esperar por un update obligatorio? Lo consulta el scheduler
/// antes de arrancar un segmento.
pub fn jornada_held_for_update() -> bool {
    hold_active_at(HOLD_UNTIL_MS.load(std::sync::atomic::Ordering::SeqCst), now_ms())
}

/// Pura. Línea de comando con la que Windows reabre Maity tras instalar. Si el
/// usuario abrió la app a mano, vuelve visible; en cualquier otro caso vuelve a la
/// bandeja como en el boot (`--autostart`).
pub(crate) fn relaunch_args(trigger: ApplyTrigger, started_at_boot: bool) -> &'static str {
    match trigger {
        ApplyTrigger::Startup if !started_at_boot => "",
        _ => "--autostart",
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use tauri::{AppHandle, Manager};
    use windows::core::Interface;
    use windows::Services::Store::{StoreContext, StorePackageUpdate};
    use windows::Foundation::Collections::IVectorView;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::IInitializeWithWindow;

    /// HWND de la ventana principal como entero (los punteros crudos no son `Send`).
    pub fn main_hwnd(app: &AppHandle) -> Result<isize, String> {
        let window = app
            .get_webview_window("main")
            .ok_or_else(|| "ventana main no disponible".to_string())?;
        // tauri devuelve el HWND de windows 0.61; el de esta app es 0.58 — mismo layout.
        let hwnd = window.hwnd().map_err(|e| format!("hwnd() falló: {e}"))?;
        Ok(hwnd.0 as isize)
    }

    pub fn store_context(hwnd: isize) -> Result<StoreContext, String> {
        let ctx = StoreContext::GetDefault().map_err(|e| format!("StoreContext::GetDefault falló: {e}"))?;
        let init: IInitializeWithWindow = ctx
            .cast()
            .map_err(|e| format!("StoreContext sin IInitializeWithWindow: {e}"))?;
        unsafe { init.Initialize(HWND(hwnd as *mut core::ffi::c_void)) }
            .map_err(|e| format!("IInitializeWithWindow::Initialize falló: {e}"))?;
        Ok(ctx)
    }

    pub fn pending_updates(ctx: &StoreContext) -> Result<IVectorView<StorePackageUpdate>, String> {
        ctx.GetAppAndOptionalStorePackageUpdatesAsync()
            .and_then(|op| op.get())
            .map_err(|e| format!("GetAppAndOptionalStorePackageUpdatesAsync falló: {e}"))
    }

    /// Sin versión a propósito: `update.Package()` es el paquete INSTALADO, no el nuevo.
    pub fn summarize(
        updates: &IVectorView<StorePackageUpdate>,
        signature_kind: Option<String>,
    ) -> Result<StoreUpdateCheck, String> {
        let count = updates.Size().map_err(|e| format!("Size() falló: {e}"))?;
        let mut mandatory = false;
        for update in updates {
            mandatory |= update.Mandatory().unwrap_or(false);
        }
        Ok(StoreUpdateCheck { available: count > 0, mandatory, signature_kind })
    }

    pub fn install(ctx: &StoreContext, updates: &IVectorView<StorePackageUpdate>) -> Result<StoreInstallOutcome, String> {
        let result = ctx
            .RequestDownloadAndInstallStorePackageUpdatesAsync(updates)
            .and_then(|op| op.get())
            .map_err(|e| format!("RequestDownloadAndInstallStorePackageUpdatesAsync falló: {e}"))?;
        let state = result
            .OverallState()
            .map_err(|e| format!("OverallState() falló: {e}"))?;
        Ok(map_outcome(state.0))
    }

    /// Descarga sin UI. `Ok(false)` si la Store no permite descarga silenciosa
    /// (red medida, política) — se reintenta en el siguiente ciclo.
    pub fn silent_download(ctx: &StoreContext, updates: &IVectorView<StorePackageUpdate>) -> Result<bool, String> {
        if !ctx.CanSilentlyDownloadStorePackageUpdates().unwrap_or(false) {
            return Ok(false);
        }
        let result = ctx
            .TrySilentDownloadStorePackageUpdatesAsync(updates)
            .and_then(|op| op.get())
            .map_err(|e| format!("TrySilentDownloadStorePackageUpdatesAsync falló: {e}"))?;
        let state = result.OverallState().map_err(|e| format!("OverallState() falló: {e}"))?;
        match map_outcome(state.0) {
            StoreInstallOutcome::Completed => Ok(true),
            StoreInstallOutcome::Error(e) => Err(e),
            other => Err(format!("descarga no completada: {other:?}")),
        }
    }

    /// Instala sin UI. Si se completa, Windows cierra Maity antes de volver aquí.
    pub fn silent_install(ctx: &StoreContext, updates: &IVectorView<StorePackageUpdate>) -> Result<StoreInstallOutcome, String> {
        let result = ctx
            .TrySilentDownloadAndInstallStorePackageUpdatesAsync(updates)
            .and_then(|op| op.get())
            .map_err(|e| format!("TrySilentDownloadAndInstallStorePackageUpdatesAsync falló: {e}"))?;
        let state = result.OverallState().map_err(|e| format!("OverallState() falló: {e}"))?;
        Ok(map_outcome(state.0))
    }

    /// Pide a Windows reabrir Maity SOLO cuando la cierra un update (flags sin
    /// crash/hang/reboot: no cambia qué pasa ante un crash o un reinicio del SO).
    pub fn register_restart_for_update(args: &str) {
        use windows::core::HSTRING;
        use windows::Win32::System::Recovery::{
            RegisterApplicationRestart, RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_REBOOT,
        };
        let flags = RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT;
        if let Err(e) = unsafe { RegisterApplicationRestart(&HSTRING::from(args), flags) } {
            log::warn!("[store_update] RegisterApplicationRestart falló: {e}");
        }
    }
}

const STAGED_MARKER: &str = "store-update-staged.json";
/// Cada cuánto se pregunta a la Store (la descarga es lo caro; la consulta no).
const AUTO_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(4 * 60 * 60);
/// Cadencia con la que se reevalúa si ya es momento seguro de instalar.
const AUTO_TICK: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Primer intento tras abrir: la DB ya está (setup la inicializa antes de este
/// spawn) y la jornada aún no graba — necesita la sesión que el webview restaura
/// segundos después, y su loop arranca a evaluar al instante. Con más espera el
/// intento "al abrir" encontraba casi siempre la jornada grabando.
const STARTUP_DELAY: std::time::Duration = std::time::Duration::from_secs(10);
/// Primera consulta a la Store: después del primer intento de instalación.
const FIRST_CHECK_DELAY: std::time::Duration = std::time::Duration::from_secs(3 * 60);

fn staged_marker_path<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    app.path().app_data_dir().ok().map(|d| d.join(STAGED_MARKER))
}

/// Arranca el auto-update silencioso. No-op fuera de un paquete firmado por la Store.
pub fn spawn_auto_updater(app: tauri::AppHandle) {
    #[cfg(target_os = "windows")]
    {
        if !crate::utils::is_running_under_package_identity()
            || !is_store_signed(crate::utils::package_signature_kind())
        {
            log::info!("[store_update] auto-update inactivo (sin firma de la Store)");
            return;
        }
        // Síncrono, antes del spawn: la jornada no arranca mientras se pregunta.
        set_hold(Some(PROBE_HOLD));
        tauri::async_runtime::spawn(async move {
            let started = std::time::Instant::now();
            if startup_probe(&app).await {
                // Obligatorio: descargar ya (si no estaba) e instalar al abrir. Si no
                // se puede, el diálogo queda al frente y la retención vence sola.
                check_and_download(&app).await;
                try_apply_staged(&app, ApplyTrigger::Startup).await;
            } else {
                tokio::time::sleep(STARTUP_DELAY.saturating_sub(started.elapsed())).await;
                try_apply_staged(&app, ApplyTrigger::Startup).await;
            }
            tokio::time::sleep(FIRST_CHECK_DELAY.saturating_sub(started.elapsed())).await;
            let mut last_check: Option<std::time::Instant> = None;
            loop {
                if last_check.map_or(true, |t| t.elapsed() >= AUTO_CHECK_EVERY) {
                    last_check = Some(std::time::Instant::now());
                    check_and_download(&app).await;
                }
                try_apply_staged(&app, ApplyTrigger::Idle).await;
                tokio::time::sleep(AUTO_TICK).await;
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
    }
}

/// Al abrir: ¿hay un update OBLIGATORIO? Si sí, retiene la jornada
/// `MANDATORY_HOLD` y pone al frente la main con el diálogo; si no (o la Store no
/// responde), suelta la retención provisional. Devuelve si es obligatorio.
#[cfg(target_os = "windows")]
async fn startup_probe(app: &tauri::AppHandle) -> bool {
    let mandatory = match imp::main_hwnd(app) {
        Ok(hwnd) => crate::startup_task::with_mta(move || {
            let ctx = imp::store_context(hwnd)?;
            let updates = imp::pending_updates(&ctx)?;
            imp::summarize(&updates, None)
        })
        .await
        .map(|c| c.available && c.mandatory),
        Err(e) => Err(e),
    };
    match mandatory {
        Ok(true) => {
            log::info!("[store_update] update OBLIGATORIO al abrir: jornada retenida");
            set_hold(Some(MANDATORY_HOLD));
            MANDATORY_FOREGROUND.store(true, std::sync::atomic::Ordering::SeqCst);
            crate::tray::check_updates_handler(app);
            emit_auto(app, "mandatory_hold", Some(ApplyTrigger::Startup), crate::logging::telemetry::status::TelemetryStatus::Ok, None).await;
            true
        }
        Ok(false) => {
            set_hold(None);
            false
        }
        Err(e) => {
            log::warn!("[store_update] consulta al abrir falló (sin retención): {e}");
            set_hold(None);
            false
        }
    }
}

/// Un update obligatorio al abrir pide la main al frente: el `app-ready` del
/// autostart no la minimiza (lib.rs).
static MANDATORY_FOREGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn mandatory_wants_foreground() -> bool {
    MANDATORY_FOREGROUND.load(std::sync::atomic::Ordering::SeqCst)
}

/// `mandatory` del marcador (ausente en marcadores viejos = no obligatorio).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn marker_mandatory(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("mandatory").and_then(|m| m.as_bool()))
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
async fn check_and_download(app: &tauri::AppHandle) {
    let Some(marker) = staged_marker_path(app) else { return };
    if marker.exists() {
        return; // ya descargado; solo falta el momento de instalar
    }
    let Ok(hwnd) = imp::main_hwnd(app) else { return };
    let result = crate::startup_task::with_mta(move || {
        let ctx = imp::store_context(hwnd)?;
        let updates = imp::pending_updates(&ctx)?;
        if updates.Size().unwrap_or(0) == 0 {
            return Ok(None);
        }
        let mandatory = imp::summarize(&updates, None)?.mandatory;
        imp::silent_download(&ctx, &updates).map(|ok| Some((ok, mandatory)))
    })
    .await;
    match result {
        Ok(None) => log::info!("[store_update] auto: sin updates"),
        Ok(Some((false, _))) => log::info!("[store_update] auto: la Store no permite descarga silenciosa ahora"),
        Ok(Some((true, mandatory))) => {
            let body = serde_json::json!({
                "downloaded_at_ms": chrono::Utc::now().timestamp_millis(),
                "mandatory": mandatory,
            });
            if let Err(e) = std::fs::write(&marker, body.to_string()) {
                log::warn!("[store_update] no se pudo escribir el marcador: {e}");
            }
            log::info!("[store_update] auto: update descargado, pendiente de instalar");
            emit_auto(app, "downloaded", None, crate::logging::telemetry::status::TelemetryStatus::Ok, None).await;
        }
        Err(e) => {
            log::warn!("[store_update] auto: descarga falló: {e}");
            emit_auto(app, "download_failed", None, crate::logging::telemetry::status::TelemetryStatus::Error, Some(&e)).await;
        }
    }
}

#[cfg(target_os = "windows")]
async fn try_apply_staged(app: &tauri::AppHandle, trigger: ApplyTrigger) {
    use crate::logging::telemetry::status::TelemetryStatus;
    use tauri::Manager;
    let Some(marker) = staged_marker_path(app) else { return };
    if !marker.exists() {
        return;
    }
    let phase = crate::audio::recording_phase::current_phase();
    let (_, jornada) =
        crate::scheduled_recording::status_snapshot::heartbeat_fields(phase, chrono::Local::now().naive_local());
    let inputs = ApplyInputs {
        trigger,
        phase_idle: phase == crate::audio::recording_phase::RecordingPhase::Idle,
        batch_processing: batch_processing(app).await,
        jornada_in_window: jornada.map_or(false, |j| j.enabled && j.in_window),
        main_visible: app
            .get_webview_window("main")
            .map_or(false, |w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false)),
        mandatory: marker_mandatory(&marker),
    };
    if !may_apply(&inputs) {
        log::info!("[store_update] auto: update listo, esperando momento seguro ({:?})", inputs);
        return;
    }
    let Ok(hwnd) = imp::main_hwnd(app) else { return };
    let args = relaunch_args(trigger, crate::STARTED_AT_BOOT.load(std::sync::atomic::Ordering::Relaxed));
    // Fila ANTES de instalar: si se completa, Windows mata el proceso sin más.
    emit_auto(app, "install_started", Some(trigger), TelemetryStatus::Ok, None).await;
    let marker_for_mta = marker.clone();
    let outcome = crate::startup_task::with_mta(move || {
        let ctx = imp::store_context(hwnd)?;
        let updates = imp::pending_updates(&ctx)?;
        if updates.Size().unwrap_or(0) == 0 {
            // La Store ya lo aplicó con la app cerrada: marcador obsoleto.
            let _ = std::fs::remove_file(&marker_for_mta);
            return Ok(StoreInstallOutcome::NoUpdates);
        }
        imp::register_restart_for_update(args);
        crate::logging::telemetry::lifecycle::record_update_intent("store_auto", None);
        imp::silent_install(&ctx, &updates)
    })
    .await;
    if !matches!(outcome, Ok(StoreInstallOutcome::Completed)) {
        crate::logging::telemetry::lifecycle::clear_update_intent();
    }
    match outcome {
        Ok(StoreInstallOutcome::Completed) => log::info!("[store_update] auto: instalado"),
        Ok(StoreInstallOutcome::NoUpdates) => {
            log::info!("[store_update] auto: marcador obsoleto, la Store ya lo había aplicado");
        }
        Ok(other) => {
            let msg = format!("{other:?}");
            log::warn!("[store_update] auto: instalación no completada: {msg}");
            emit_auto(app, "install_failed", Some(trigger), TelemetryStatus::Error, Some(&msg)).await;
        }
        Err(e) => {
            log::warn!("[store_update] auto: instalación falló: {e}");
            emit_auto(app, "install_failed", Some(trigger), TelemetryStatus::Error, Some(&e)).await;
        }
    }
}

#[cfg(target_os = "windows")]
async fn batch_processing(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    let Some(state) = app.try_state::<crate::state::AppState>() else { return false };
    let pool = state.db_manager.pool().clone();
    crate::database::repositories::batch_queue::BatchQueueRepository::processing_count(&pool)
        .await
        .map(|n| n > 0)
        // Sin poder leer la cola, no se arriesga un job a medias.
        .unwrap_or(true)
}

#[cfg(target_os = "windows")]
async fn emit_auto(
    app: &tauri::AppHandle,
    stage: &str,
    trigger: Option<ApplyTrigger>,
    status: crate::logging::telemetry::status::TelemetryStatus,
    error: Option<&str>,
) {
    crate::logging::telemetry::emit::emit_event(
        app,
        crate::logging::telemetry::context::process_session_id(),
        crate::logging::telemetry::catalog::UPDATE_STORE_AUTO,
        serde_json::json!({ "stage": stage, "trigger": trigger.map(ApplyTrigger::as_str) }),
        Some(status),
        error,
        None,
    )
    .await;
}

/// ¿La Store tiene una versión nueva de Maity para esta instalación?
/// `Err("unsupported")` fuera de MSIX: el frontend sigue por su ruta de siempre.
#[tauri::command]
pub async fn store_check_updates(app: tauri::AppHandle) -> Result<StoreUpdateCheck, String> {
    #[cfg(target_os = "windows")]
    {
        if !crate::utils::is_running_under_package_identity() {
            return Err("unsupported".into());
        }
        let hwnd = imp::main_hwnd(&app)?;
        let check = crate::startup_task::with_mta(move || {
            let signature_kind = crate::utils::package_signature_kind().map(str::to_string);
            if !is_store_signed(signature_kind.as_deref()) {
                // Copia de prueba: la Store nunca le servirá el update; ni se le pregunta.
                return Ok(StoreUpdateCheck { available: false, mandatory: false, signature_kind });
            }
            let ctx = imp::store_context(hwnd)?;
            let updates = imp::pending_updates(&ctx)?;
            imp::summarize(&updates, signature_kind)
        })
        .await;
        match &check {
            Ok(c) => log::info!("[store_update] check: {:?}", c),
            Err(e) => log::warn!("[store_update] check falló: {e}"),
        }
        check
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Err("unsupported".into())
    }
}

/// Descarga e instala el update con el diálogo nativo de la Store. Si se completa,
/// Windows cierra Maity para aplicar el paquete. Se niega con una grabación en curso.
#[tauri::command]
pub async fn store_install_updates(app: tauri::AppHandle) -> Result<StoreInstallOutcome, String> {
    #[cfg(target_os = "windows")]
    {
        if !crate::utils::is_running_under_package_identity() {
            return Err("unsupported".into());
        }
        if crate::audio::recording_commands::is_recording().await {
            log::warn!("[store_update] install rechazado: grabación en curso");
            return Ok(StoreInstallOutcome::RecordingActive);
        }
        let hwnd = imp::main_hwnd(&app)?;
        let outcome = crate::startup_task::with_mta(move || {
            if !is_store_signed(crate::utils::package_signature_kind()) {
                return Ok(StoreInstallOutcome::Error(
                    "instalación de prueba: la Store no la actualiza".into(),
                ));
            }
            let ctx = imp::store_context(hwnd)?;
            let updates = imp::pending_updates(&ctx)?;
            if updates.Size().unwrap_or(0) == 0 {
                return Ok(StoreInstallOutcome::NoUpdates);
            }
            // #83 (L3): intención durable ANTES de instalar. Si se completa, Windows
            // cierra Maity sin `RunEvent::Exit` propio y el siguiente `app.start`
            // reporta `prev_exit_reason: update` / `store_api`. Síncrona: OK en MTA.
            crate::logging::telemetry::lifecycle::record_update_intent("store_api", None);
            // Sin esto Windows cierra Maity y no la reabre: el usuario pidió
            // actualizar con la ventana abierta, así que vuelve visible.
            imp::register_restart_for_update("");
            imp::install(&ctx, &updates)
        })
        .await;
        // Update no aplicado (cancelado, error, sin updates o Err): sin intención.
        if !matches!(outcome, Ok(StoreInstallOutcome::Completed)) {
            crate::logging::telemetry::lifecycle::clear_update_intent();
        }
        match &outcome {
            Ok(o) => log::info!("[store_update] install: {:?}", o),
            Err(e) => log::warn!("[store_update] install falló: {e}"),
        }
        outcome
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Err("unsupported".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_y_canceled_se_distinguen_de_los_errores() {
        assert_eq!(map_outcome(3), StoreInstallOutcome::Completed);
        assert_eq!(map_outcome(4), StoreInstallOutcome::Canceled);
    }

    #[test]
    fn estados_de_error_y_no_terminales_son_error() {
        for state in [0, 1, 2, 5, 6, 7, 8, 99] {
            assert!(
                matches!(map_outcome(state), StoreInstallOutcome::Error(_)),
                "estado {state} debería ser Error"
            );
        }
    }

    #[test]
    fn solo_la_firma_store_recibe_updates_de_la_store() {
        assert!(is_store_signed(Some("store")));
        for other in [None, Some("developer"), Some("none"), Some("enterprise"), Some("unknown")] {
            assert!(!is_store_signed(other), "{other:?} no debería consultar StoreContext");
        }
    }

    #[test]
    fn check_serializa_signature_kind_en_camel_case_y_sin_version() {
        let json = serde_json::to_value(StoreUpdateCheck {
            available: false,
            mandatory: false,
            signature_kind: Some("developer".into()),
        })
        .unwrap();
        assert_eq!(json["signatureKind"], "developer");
        assert!(json.get("version").is_none(), "la API no conoce la versión nueva");
    }

    fn inputs(trigger: ApplyTrigger) -> ApplyInputs {
        ApplyInputs {
            trigger,
            phase_idle: true,
            batch_processing: false,
            jornada_in_window: false,
            main_visible: false,
            mandatory: false,
        }
    }

    #[test]
    fn obligatorio_se_instala_en_jornada_y_con_la_ventana_visible_pero_nunca_grabando() {
        let i = ApplyInputs { mandatory: true, jornada_in_window: true, main_visible: true, ..inputs(ApplyTrigger::Idle) };
        assert!(may_apply(&i));
        assert!(!may_apply(&ApplyInputs { phase_idle: false, ..i }));
        assert!(!may_apply(&ApplyInputs { batch_processing: true, ..i }));
    }

    #[test]
    fn la_retencion_vence_y_cero_es_sin_retencion() {
        assert!(!hold_active_at(0, 1_000));
        assert!(hold_active_at(2_000, 1_000));
        assert!(!hold_active_at(2_000, 2_000));
    }

    #[test]
    fn marcador_viejo_sin_campo_no_es_obligatorio() {
        let dir = std::env::temp_dir().join(format!("maity-marker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(STAGED_MARKER);
        std::fs::write(&p, r#"{"downloaded_at_ms":1}"#).unwrap();
        assert!(!marker_mandatory(&p));
        std::fs::write(&p, r#"{"downloaded_at_ms":1,"mandatory":true}"#).unwrap();
        assert!(marker_mandatory(&p));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nunca_se_instala_grabando_ni_con_un_job_del_lote_a_medias() {
        for trigger in [ApplyTrigger::Startup, ApplyTrigger::Idle] {
            assert!(may_apply(&inputs(trigger)));
            assert!(!may_apply(&ApplyInputs { phase_idle: false, ..inputs(trigger) }));
            assert!(!may_apply(&ApplyInputs { batch_processing: true, ..inputs(trigger) }));
        }
    }

    #[test]
    fn al_abrir_se_instala_aunque_sea_horario_de_jornada_o_la_ventana_se_vea() {
        let i = ApplyInputs { jornada_in_window: true, main_visible: true, ..inputs(ApplyTrigger::Startup) };
        assert!(may_apply(&i));
    }

    #[test]
    fn en_uso_solo_fuera_de_la_jornada_y_con_la_ventana_oculta() {
        let t = ApplyTrigger::Idle;
        assert!(!may_apply(&ApplyInputs { jornada_in_window: true, ..inputs(t) }));
        assert!(!may_apply(&ApplyInputs { main_visible: true, ..inputs(t) }));
    }

    #[test]
    fn reabre_visible_solo_si_el_usuario_la_abrio_a_mano() {
        assert_eq!(relaunch_args(ApplyTrigger::Startup, false), "");
        assert_eq!(relaunch_args(ApplyTrigger::Startup, true), "--autostart");
        assert_eq!(relaunch_args(ApplyTrigger::Idle, false), "--autostart");
        assert_eq!(relaunch_args(ApplyTrigger::Idle, true), "--autostart");
    }

    #[test]
    fn outcome_serializa_con_kind_en_camel_case() {
        let json = serde_json::to_value(StoreInstallOutcome::RecordingActive).unwrap();
        assert_eq!(json["kind"], "recordingActive");
        let json = serde_json::to_value(StoreInstallOutcome::Error("x".into())).unwrap();
        assert_eq!(json["kind"], "error");
        assert_eq!(json["detail"], "x");
    }
}
