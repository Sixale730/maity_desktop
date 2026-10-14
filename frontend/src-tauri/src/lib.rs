use serde::{Deserialize, Serialize};
use std::sync::Mutex as StdMutex;
use tauri::Listener;

// Performance optimization: Conditional logging macros for hot paths
#[cfg(debug_assertions)]
macro_rules! perf_debug {
    ($($arg:tt)*) => {
        log::debug!($($arg)*)
    };
}

#[cfg(not(debug_assertions))]
macro_rules! perf_debug {
    ($($arg:tt)*) => {};
}

#[cfg(debug_assertions)]
macro_rules! perf_trace {
    ($($arg:tt)*) => {
        log::trace!($($arg)*)
    };
}

#[cfg(not(debug_assertions))]
macro_rules! perf_trace {
    ($($arg:tt)*) => {};
}

// Make these macros available to other modules
pub(crate) use perf_debug;
pub(crate) use perf_trace;

// Re-export async logging macros for external use (removed due to macro conflicts)

// Declare audio module
pub mod api;
pub mod audio;
pub mod auth_server;
pub mod autostart_state;
pub mod builtin_ai;
pub mod cloud_sync;
pub mod coach;
pub mod console_utils;
pub mod database;
pub mod direct_update;
pub mod events;
pub mod file_export;
pub mod llm;
pub mod logging;
pub mod meeting_bubble;
pub mod meeting_detector;
pub mod scheduled_recording;
pub mod notifications;
pub mod ollama;
pub mod onboarding;
pub mod openrouter;
pub mod parakeet_engine;
pub mod moonshine_engine;
// Canary (NVIDIA NeMo, 2.69% WER es, idioma forzable): autorado en feb-2026 pero
// jamás compilado dentro del binario hasta ahora. Expuesto dev-only vía settings.
pub mod canary_engine;
pub mod recording_pipeline;
pub mod registration_status;
pub mod rival_install;
// Tipo de fin de sesión de Windows (#83): subclass del HWND de main que captura
// el lParam de WM_QUERYENDSESSION/WM_ENDSESSION que tao descarta.
pub mod session_end;
pub mod startup_task;
pub mod state;
pub mod store_update;
pub mod summary;
pub mod tray;
pub mod utils;
pub mod webview_memory;
pub mod whisper_engine;

use audio::{list_audio_devices, AudioDevice, trigger_audio_permission};
use log::{error as log_error, info as log_info};
use notifications::commands::NotificationManagerState;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_store::StoreExt;
use tokio::sync::RwLock;

// Global language preference storage (default to Spanish for Latin American market)
static LANGUAGE_PREFERENCE: std::sync::LazyLock<StdMutex<String>> =
    std::sync::LazyLock::new(|| StdMutex::new("es".to_string()));

// True cuando Maity arrancó por el autostart del OS (Windows registry / macOS LaunchAgent /
// Linux .desktop). Determinado al inicio leyendo `--autostart` de los args del proceso o de
// los argv que llegan por el callback de `tauri-plugin-single-instance`. Se consulta en el
// listener `app-ready` para decidir si la main window aparece visible+enfocada (apertura
// manual) o visible+minimizada-en-taskbar (apertura por boot, patrón Steam/Discord).
pub(crate) static STARTED_AT_BOOT: AtomicBool = AtomicBool::new(false);

// One-shot: true después del primer `app-ready`. El frontend re-emite `app-ready` en cada
// remount del webview (p. ej. el hard-navigate post-stop de `useRecordingStop`), y el manejo
// de ventana (minimize/set_focus) solo es válido para el PRIMER evento de la sesión:
// re-aplicarlo minimizaba la main window al detener una grabación en sesiones --autostart
// (STARTED_AT_BOOT nunca se resetea) y re-enfocarla en remounts robaría el foco al usuario.
static MAIN_WINDOW_PLACEMENT_DONE: AtomicBool = AtomicBool::new(false);

// Flag one-shot que `stop_recording_from_widget` y `coach_float_stop_recording` setean a
// true ANTES de detener cuando la main window estaba minimizada. El `on_window_event`
// handler de la main window lo consume al primer `Focused(true)` (disparado por el hard
// navigate de `useRecordingStop` a `/conversations`) y re-minimiza la ventana, preservando
// el patrón Steam: el procesamiento ocurre en background sin imponer UI al usuario.
pub static KEEP_MAIN_MINIMIZED_AFTER_STOP: AtomicBool = AtomicBool::new(false);

// True mientras la main window está en modo "login compacto" (480×640, estilo Steam).
// Lo setea/limpia `set_main_window_auth_layout`, invocado por el AuthGate del frontend
// ANTES de emitir `app-ready` (ventana aún oculta → sin flash) y en cada transición de
// sesión. El `swap` lo hace idempotente y garantiza que SOLO restauramos 1100×700 si
// nosotros mismos compactamos antes — arrancar ya logueado es no-op total y respeta el
// tamaño de ventana que el usuario/OS haya restaurado.
static LOGIN_COMPACT_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Deserialize)]
struct RecordingArgs {
    save_path: String,
}

#[derive(Debug, Serialize, Clone)]
struct TranscriptionStatus {
    chunks_in_queue: usize,
    is_processing: bool,
    last_activity_ms: u64,
}

/// Layout de la main window según estado de sesión (login compacto estilo Steam).
/// El AuthGate lo invoca ANTES de emitir `app-ready` (ventana oculta → el primer
/// `show()` ya sale con el tamaño correcto, sin flash grande→chico) y en cada
/// transición login/logout. Ver el comentario de `LOGIN_COMPACT_ACTIVE`.
#[tauri::command]
async fn set_main_window_auth_layout<R: Runtime>(
    app: AppHandle<R>,
    authenticated: bool,
) -> Result<(), String> {
    let Some(w) = app.get_webview_window("main") else {
        return Ok(());
    };
    if !authenticated {
        if !LOGIN_COMPACT_ACTIVE.swap(true, Ordering::SeqCst) {
            let _ = w.set_size(tauri::LogicalSize::new(480.0, 640.0));
            let _ = w.set_resizable(false);
            let _ = w.center();
            log::info!("Main window → login compacto (480×640)");
        }
    } else if LOGIN_COMPACT_ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = w.set_resizable(true);
        let _ = w.set_size(tauri::LogicalSize::new(1100.0, 700.0));
        let _ = w.center();
        log::info!("Main window → layout autenticado (1100×700)");
    }
    Ok(())
}

/// Cleanup al cerrar sesión: detiene y guarda cualquier grabación activa (segmento
/// de jornada → persistencia nativa; manual → stop estándar) ANTES de que el
/// frontend limpie `current_user_id` — sin el user el guardado del segmento falla.
///
/// Orden (#83, AC-19): 1) escribe `auth.logout` al outbox PRIMERO (captura la fase
/// de grabación antes del stop); 2) en paralelo, el stop de la grabación (≤30 s) y
/// el flush dirigido de esa fila (≤3 s, con el token de quien sale, sin refrescar);
/// 3) borra la marca de último login (un logout del usuario no es sesión perdida).
/// `surface` la manda el webview (`invoke('logout_cleanup', { surface })`, S3b);
/// sin ella se reporta `"unknown"`.
/// Best-effort con timeout: nunca bloquea ni falla el logout.
#[tauri::command]
async fn logout_cleanup<R: Runtime>(
    app: AppHandle<R>,
    surface: Option<String>,
) -> Result<(), String> {
    let phase = crate::audio::recording_phase::current_phase();
    let maity_user_id = match app.try_state::<crate::state::AppState>() {
        Some(s) => s.current_user_id().await,
        None => None,
    };
    let facts = logging::telemetry::auth::LogoutFacts {
        surface: logging::telemetry::auth::normalize_surface(surface.as_deref()),
        maity_user_id,
        recording_was_active: phase.is_session_active(),
        recording_phase: phase.as_str(),
    };
    // La fila se escribe ANTES del stop: si fuera después, `recording_was_active`
    // saldría siempre false y la fila competiría con el cierre del segmento.
    let row_id = logging::telemetry::auth::emit_logout(&app, &facts).await;

    let stop = async {
        if tokio::time::timeout(
            std::time::Duration::from_secs(30),
            graceful_shutdown_before_exit(&app),
        )
        .await
        .is_err()
        {
            log::warn!("logout_cleanup: stop de grabación excedió 30s; continuando logout");
        }
    };
    // Sin timeout extra: el presupuesto de 3 s ya es de `flush_row` (cancelar un
    // drenado a medias duplicaría filas).
    let flush = async {
        match row_id {
            Some(id) => Some(
                logging::telemetry::drain::flush_row(&app, id, std::time::Duration::from_secs(3))
                    .await,
            ),
            None => None,
        }
    };
    let (_, flushed) = tokio::join!(stop, flush);
    log::info!(
        "logout_cleanup: auth.logout surface={} fila={:?} flush={:?}",
        facts.surface,
        row_id,
        flushed
    );

    let _ = logging::telemetry::lifecycle::take_last_login_user();
    Ok(())
}

/// Sesión perdida SIN logout del usuario (SIGNED_OUT espontáneo en el webview: refresh
/// rechazado, sesión revocada): detiene y GUARDA la grabación activa mientras
/// `current_user_id` sigue vivo — el frontend espera este comando antes de
/// `clear_current_user` (sin usuario el segmento termina Failed,
/// scheduled_recording/service.rs). La función de stop pone la retención SessionEnd
/// de J1, que `clear_current_user` (o un `set_current_user` de re-login) libera; un
/// re-login reanuda la jornada. Sin telemetría propia (la emite
/// `telemetry_auth_session_lost` antes). Best-effort con timeout: nunca falla.
#[tauri::command]
async fn session_lost_cleanup<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if tokio::time::timeout(
        std::time::Duration::from_secs(30),
        graceful_shutdown_before_exit(&app),
    )
    .await
    .is_err()
    {
        log::warn!("session_lost_cleanup: stop de grabación excedió 30s");
    }
    log::info!("session_lost_cleanup: grabación detenida/guardada antes de soltar al usuario");
    Ok(())
}

#[tauri::command]
async fn start_recording<R: Runtime>(
    app: AppHandle<R>,
    mic_device_name: Option<String>,
    system_device_name: Option<String>,
    meeting_name: Option<String>,
    trigger: Option<String>,
) -> Result<(), String> {
    log_info!("🔥 CALLED start_recording with meeting: {:?}", meeting_name);
    log_info!(
        "📋 Backend received parameters - mic: {:?}, system: {:?}, meeting: {:?}",
        mic_device_name,
        system_device_name,
        meeting_name
    );

    if is_recording().await {
        return Err("Recording already in progress".to_string());
    }

    // Este entrypoint no recibe modo de grabación → conversación (default). Reset
    // defensivo del flag global para que no se filtre el "presentation" de una sesión
    // previa. El path principal del frontend usa start_recording_with_devices_and_meeting.
    crate::coach::live_feedback::set_presentation_mode(false);

    // Call the actual audio recording system with meeting name
    match audio::recording_commands::start_recording_with_devices_and_meeting(
        app.clone(),
        mic_device_name,
        system_device_name,
        meeting_name.clone(),
        trigger,
    )
    .await
    {
        Ok(_) => {
            tray::update_tray_menu(&app);

            log_info!("Recording started successfully");

            // Show recording started notification through NotificationManager
            // This respects user's notification preferences
            let notification_manager_state = app.state::<NotificationManagerState<R>>();
            if let Err(e) = notifications::commands::show_recording_started_notification(
                &app,
                &notification_manager_state,
                meeting_name.clone(),
            )
            .await
            {
                log_error!(
                    "Failed to show recording started notification: {}",
                    e
                );
            } else {
                log_info!("Successfully showed recording started notification");
            }

            Ok(())
        }
        Err(e) => {
            log_error!("Failed to start audio recording: {}", e);
            Err(format!("Failed to start recording: {}", e))
        }
    }
}

/// Detiene la grabación desde la UI. Devuelve `bool`: `true` si ESTE caller adquirió el
/// StopGate e hizo el teardown; `false` si otro actor (scheduler de jornada / otra ventana)
/// ya estaba deteniendo/detuvo (stop idempotente). El frontend usa ese bool para NO correr
/// su post-procesado de guardado cuando `false` — de lo contrario duplicaría la reunión
/// (race inversa del StopGate, issue #56).
#[tauri::command]
async fn stop_recording<R: Runtime>(app: AppHandle<R>, args: RecordingArgs) -> Result<bool, String> {
    log_info!("Attempting to stop recording...");

    // Check the actual audio recording system state instead of the flag.
    // Si la fase ya es Stopping (p.ej. el scheduler está drenando), is_recording()==false:
    // devolvemos Ok(false) para que la UI NO guarde (el otro actor ya lo hace).
    if !audio::recording_commands::is_recording().await {
        log_info!("Recording is already stopped");
        return Ok(false);
    }

    // Call the actual audio recording system to stop. Usamos la variante *_reporting para
    // conocer si ganamos el StopGate (`won`) y propagarlo a la UI.
    match audio::recording_commands::stop_recording_reporting(
        app.clone(),
        audio::recording_commands::RecordingArgs {
            save_path: args.save_path.clone(),
        },
    )
    .await
    {
        Ok(won) => {
            tray::update_tray_menu(&app);

            // Solo el ganador del StopGate anuncia el stop (crea el dir de guardado y muestra
            // la notificación). Si `won == false` otro actor concurrente ya hizo el teardown.
            if won {
                // Create the save directory if it doesn't exist
                if let Some(parent) = std::path::Path::new(&args.save_path).parent() {
                    if !parent.exists() {
                        log_info!("Creating directory: {:?}", parent);
                        if let Err(e) = std::fs::create_dir_all(parent) {
                            let err_msg = format!("Failed to create save directory: {}", e);
                            log_error!("{}", err_msg);
                            return Err(err_msg);
                        }
                    }
                }

                // Show recording stopped notification through NotificationManager
                // This respects user's notification preferences
                let notification_manager_state = app.state::<NotificationManagerState<R>>();
                if let Err(e) = notifications::commands::show_recording_stopped_notification(
                    &app,
                    &notification_manager_state,
                )
                .await
                {
                    log_error!(
                        "Failed to show recording stopped notification: {}",
                        e
                    );
                } else {
                    log_info!("Successfully showed recording stopped notification");
                }
            } else {
                log_info!("Otro actor ganó el StopGate; UI omitirá el guardado (won=false)");
            }

            Ok(won)
        }
        Err(e) => {
            log_error!("Failed to stop audio recording: {}", e);
            tray::update_tray_menu(&app);
            Err(format!("Failed to stop recording: {}", e))
        }
    }
}

#[tauri::command]
async fn is_recording() -> bool {
    audio::recording_commands::is_recording().await
}

#[tauri::command]
fn get_transcription_status() -> TranscriptionStatus {
    TranscriptionStatus {
        chunks_in_queue: 0,
        is_processing: false,
        last_activity_ms: 0,
    }
}

/// Health check endpoint for frontend connectivity monitoring
#[tauri::command]
fn health_check() -> bool {
    true
}

#[tauri::command]
fn read_audio_file(file_path: String) -> Result<Vec<u8>, String> {
    match std::fs::read(&file_path) {
        Ok(data) => Ok(data),
        Err(e) => Err(format!("Failed to read audio file: {}", e)),
    }
}

#[tauri::command]
async fn save_transcript(file_path: String, content: String) -> Result<(), String> {
    log_info!("Saving transcript to: {}", file_path);

    // Ensure parent directory exists
    if let Some(parent) = std::path::Path::new(&file_path).parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory: {}", e))?;
        }
    }

    // Write content to file
    std::fs::write(&file_path, content)
        .map_err(|e| format!("Failed to write transcript: {}", e))?;

    log_info!("Transcript saved successfully");
    Ok(())
}

// Audio level monitoring commands
#[tauri::command]
async fn start_audio_level_monitoring<R: Runtime>(
    app: AppHandle<R>,
    owner_id: String,
    device_names: Vec<String>,
    want_mic: bool,
) -> Result<audio::simple_level_monitor::MonitorStartResult, String> {
    // El log de "arrancando" vive DENTRO de start_monitoring, después de decidir
    // qué se abre de verdad: aquí arriba mentía cuando el arranque era un no-op
    // compartido o cuando el micrófono quedaba vetado por Bluetooth.
    audio::simple_level_monitor::start_monitoring(app, owner_id, device_names, want_mic)
        .await
        .map_err(|e| format!("Failed to start audio level monitoring: {}", e))
}

#[tauri::command]
async fn stop_audio_level_monitoring(owner_id: String) -> Result<(), String> {
    audio::simple_level_monitor::stop_monitoring(owner_id)
        .await
        .map_err(|e| format!("Failed to stop audio level monitoring: {}", e))
}

#[tauri::command]
async fn is_audio_level_monitoring() -> bool {
    audio::simple_level_monitor::is_monitoring()
}

// Whisper commands are now handled by whisper_engine::commands module

#[tauri::command]
async fn get_audio_devices() -> Result<Vec<AudioDevice>, String> {
    list_audio_devices()
        .await
        .map_err(|e| format!("Failed to list audio devices: {}", e))
}

#[tauri::command]
async fn snapshot_audio_devices() -> Result<Vec<AudioDevice>, String> {
    audio::devices::snapshot_device_names()
        .await
        .map_err(|e| format!("Failed to snapshot audio devices: {}", e))
}

#[tauri::command]
async fn trigger_microphone_permission() -> Result<bool, String> {
    trigger_audio_permission()
        .map_err(|e| format!("Failed to trigger microphone permission: {}", e))
}

#[tauri::command]
async fn start_recording_with_devices<R: Runtime>(
    app: AppHandle<R>,
    mic_device_name: Option<String>,
    system_device_name: Option<String>,
    trigger: Option<String>,
) -> Result<(), String> {
    start_recording_with_devices_and_meeting(
        app,
        mic_device_name,
        system_device_name,
        None,
        None,
        trigger,
    )
    .await
}

#[tauri::command]
async fn start_recording_with_devices_and_meeting<R: Runtime>(
    app: AppHandle<R>,
    mic_device_name: Option<String>,
    system_device_name: Option<String>,
    meeting_name: Option<String>,
    recording_mode: Option<String>,
    trigger: Option<String>,
) -> Result<(), String> {
    log_info!("🚀 CALLED start_recording_with_devices_and_meeting - Mic: {:?}, System: {:?}, Meeting: {:?}, Mode: {:?}",
             mic_device_name, system_device_name, meeting_name, recording_mode);

    // Modo Ponente: fijar el flag global ANTES de arrancar la grabación (sincrónicamente,
    // antes del primer await) para que el coach en vivo lo lea al iniciarse. None o
    // cualquier valor distinto de "presentation" => conversación (default seguro).
    let is_presentation = recording_mode.as_deref() == Some("presentation");
    crate::coach::live_feedback::set_presentation_mode(is_presentation);

    // Clone meeting_name for notification use later
    let meeting_name_for_notification = meeting_name.clone();

    // Call the recording module functions that support meeting names
    let recording_result = match (mic_device_name.clone(), system_device_name.clone()) {
        (None, None) => {
            log_info!(
                "No devices specified, starting with defaults and meeting: {:?}",
                meeting_name
            );
            audio::recording_commands::start_recording_with_meeting_name(
                app.clone(),
                meeting_name,
                trigger,
            )
            .await
        }
        _ => {
            log_info!(
                "Starting with specified devices: mic={:?}, system={:?}, meeting={:?}",
                mic_device_name,
                system_device_name,
                meeting_name
            );
            audio::recording_commands::start_recording_with_devices_and_meeting(
                app.clone(),
                mic_device_name,
                system_device_name,
                meeting_name,
                trigger,
            )
            .await
        }
    };

    match recording_result {
        Ok(_) => {
            log_info!("Recording started successfully via tauri command");

            // Show recording started notification through NotificationManager
            // This respects user's notification preferences
            let notification_manager_state = app.state::<NotificationManagerState<R>>();
            if let Err(e) = notifications::commands::show_recording_started_notification(
                &app,
                &notification_manager_state,
                meeting_name_for_notification.clone(),
            )
            .await
            {
                log_error!(
                    "Failed to show recording started notification: {}",
                    e
                );
            }

            Ok(())
        }
        Err(e) => {
            log_error!("Failed to start recording via tauri command: {}", e);
            Err(e)
        }
    }
}

// Language preference commands
#[tauri::command]
async fn get_language_preference() -> Result<String, String> {
    let language = LANGUAGE_PREFERENCE
        .lock()
        .map_err(|e| format!("Failed to get language preference: {}", e))?;
    log_info!("Retrieved language preference: {}", &*language);
    Ok(language.clone())
}

#[tauri::command]
async fn set_language_preference(language: String) -> Result<(), String> {
    let mut lang_pref = LANGUAGE_PREFERENCE
        .lock()
        .map_err(|e| format!("Failed to set language preference: {}", e))?;
    log_info!("Setting language preference to: {}", language);
    *lang_pref = language;
    Ok(())
}

// Internal helper function to get language preference (for use within Rust code)
pub fn get_language_preference_internal() -> Option<String> {
    LANGUAGE_PREFERENCE.lock().ok().map(|lang| lang.clone())
}

/// Restaura la main window y le da foco. Invocado desde el frontend cuando el usuario hace
/// click en la notificación nativa "Grabación lista" — el patrón "click la notif → ventana
/// al frente" tipo Slack/Teams. Idempotente: si la ventana ya está visible/enfocada, no-op.
#[tauri::command]
async fn unminimize_and_focus_main<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    Ok(())
}

/// Transporte único de notificaciones nativas para el frontend. Reemplaza a
/// `sendNotification()` de `@tauri-apps/plugin-notification`, que bajo identidad de paquete
/// (MSIX/Store) fija el `app_id` del toast a `config.identifier` ("com.maity.ai") — un AUMID
/// ajeno que Windows rechaza — y además traga el error dos veces (ver `notifications/toast.rs`).
///
/// `action_type_id` se acepta y se IGNORA a propósito: el plugin nunca soportó action buttons
/// en desktop (`register_action_types` / `onAction` son comandos mobile-only), así que el botón
/// "Abrir Maity" jamás se renderizó en Windows ni macOS. Se mantiene en la firma para no tocar
/// los call sites.
#[tauri::command]
async fn send_native_notification<R: Runtime>(
    app: AppHandle<R>,
    title: String,
    body: String,
    action_type_id: Option<String>,
) -> Result<(), String> {
    let _ = action_type_id;

    // `Toast::show()` bloquea ~10ms y hace activación WinRT: fuera del worker de tokio.
    let app_for_toast = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        notifications::toast::show_native_toast(&app_for_toast, &title, &body)
    })
    .await
    .map_err(|e| format!("join error al mostrar notificación: {}", e))?;

    if let Err(ref e) = result {
        // `warn!` y no `error!`: `rust_error_bridge` solo puentea `Level::ERROR` al frontend y
        // a Sentry, y aquí el caller ya recibe el `Err` y hace su propio fallback in-app.
        log::warn!("[toast] fallo al mostrar notificación nativa: {}", e);
    }
    result
}

/// Diagnóstico: cómo se resolvió el `app_id` del toast en este proceso. Lo consume el botón
/// "Probar" de Ajustes → Notificaciones, único vector de diagnóstico en un build release de la
/// Store (sin devtools).
#[tauri::command]
fn native_notification_target<R: Runtime>(app: AppHandle<R>) -> notifications::toast::ToastTarget {
    notifications::toast::resolve_target(&app)
}

/// Fallback del Flujo G del plan: si el `WindowEvent::Focused(true)` no dispara con el hard
/// navigate en Tauri 2 + Windows (a verificar en testing), el widget invoca este comando
/// 600ms post-stop como red de seguridad. Lee el flag, si true minimiza y lo limpia. El
/// `swap` garantiza que es one-shot — segundas invocaciones son no-op.
#[tauri::command]
async fn minimize_main_if_was_minimized<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if KEEP_MAIN_MINIMIZED_AFTER_STOP.swap(false, Ordering::Relaxed) {
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.minimize();
        }
    }
    Ok(())
}

/// Permite al frontend distinguir entre `pnpm run tauri:dev` / `tauri:build:debug` y un
/// build de release firmado/instalado. `useAutostartBootstrap` lo consulta para SALTAR el
/// auto-registro del autostart en builds de desarrollo — registrar el path absoluto del
/// exe de `target/debug/` en `HKCU\…\Run` provocaría que Windows intente lanzar un exe
/// que ya no existe tras el siguiente `cargo clean` o cambio de target.
#[tauri::command]
fn is_production_build() -> bool {
    !cfg!(debug_assertions)
}

pub fn run() {
    log::set_max_level(log::LevelFilter::Info);

    // Detectar si el proceso fue lanzado por el autostart del OS. El plugin
    // `tauri-plugin-autostart` pasa `--autostart` como argumento al registrar el binario en
    // el Run key de Windows / LaunchAgent de macOS / .desktop de Linux. Cuando es true, el
    // listener `app-ready` minimiza la main window en lugar de enfocarla (patrón Steam).
    // El canal Store (MSIX) no usa el Run key: arranca vía el <desktop:StartupTask> del
    // Package.appxmanifest, que lanza el exe SIN args → se detecta con WinRT.
    #[allow(unused_mut)]
    let mut started_at_boot = std::env::args().any(|arg| arg == "--autostart");
    if started_at_boot {
        log::info!("STARTED_AT_BOOT=true (detectado --autostart en args)");
    }
    #[cfg(target_os = "windows")]
    if !started_at_boot
        && utils::is_running_under_package_identity()
        && startup_task::launched_by_startup_task()
    {
        started_at_boot = true;
        log::info!("STARTED_AT_BOOT=true (activación StartupTask del paquete MSIX)");
    }
    if started_at_boot {
        STARTED_AT_BOOT.store(true, Ordering::Relaxed);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // On Windows/Linux, deep-link URLs arrive as CLI args on a new instance.
            // The single-instance plugin (with deep-link feature) forwards them here.
            log::info!("Single instance callback received");
            // Forward deep-link URLs as a Tauri event so the frontend can handle them
            if let Some(url) = argv.iter().find(|arg| arg.starts_with("maity://")) {
                log::info!("Deep link received via single-instance (URL omitted)");
                let _ = app.emit(events::DEEP_LINK_RECEIVED, url.clone());
            }
            // Si una segunda instancia se lanzó por autostart (poco común — el usuario
            // probablemente la abrió manualmente mientras la primera ya corría), respetar
            // el flag pero NO sobrescribir si la primera era manual. La primera gana.
            let from_autostart = argv.iter().any(|arg| arg == "--autostart");
            if from_autostart {
                log::info!("Second instance from autostart, ignoring focus (main may be intentionally minimized)");
                return;
            }
            // Bring main window to front when single-instance callback fires (manual launch)
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
                let _ = window.show();
            }
        }))
        .manage(Arc::new(RwLock::new(
            None::<notifications::manager::NotificationManager<tauri::Wry>>,
        )) as NotificationManagerState<tauri::Wry>)
        .manage(audio::init_system_audio_state())
        .manage(summary::summary_engine::ModelManagerState(Arc::new(tokio::sync::Mutex::new(None))))
        .manage(Arc::new(RwLock::new(meeting_detector::MeetingDetector::new())) as meeting_detector::commands::MeetingDetectorState)
        .manage(Arc::new(RwLock::new(scheduled_recording::ScheduledRecordingService::new())) as scheduled_recording::commands::ScheduledRecordingState)
        // Sesión Supabase para el sync headless. `manage` PROPIO a propósito:
        // NO puede vivir dentro de `AppState`, que se re-`manage`a en
        // `database/commands.rs` (la sesión se perdería en ese reemplazo).
        // Se registra aquí, en el builder, y no dentro de `setup()`: el setup
        // bloquea inicializando la DB y el frontend podría invocar
        // `cloud_sync_set_session` antes de que termine → `state()` panic.
        .manage(cloud_sync::CloudSyncState::new())
        .setup(|_app| {
            log::info!("Application setup starting");
            log::info!(
                "Transcripción: {}",
                if audio::recording_preferences::LIVE_TRANSCRIPTION_KILL_SWITCH {
                    "por lote forzado (en vivo deshabilitada por LIVE_TRANSCRIPTION_KILL_SWITCH)"
                } else {
                    "default batch (en vivo disponible para admins)"
                }
            );

            // Origen de los `*_ms` de `app.window_shown` (#fixes-pre-0262): primera
            // sentencia del setup, antes de cualquier init que pueda tardar.
            logging::telemetry::window_shown::mark_setup_start();

            // Marcador de ciclo de vida del proceso (#83): se rota ANTES del init
            // de la DB para que un cuelgue de la DB se vea como "arrancó y nunca
            // vivió". Síncrono (std::fs); `app.start` se emite tras la DB.
            logging::telemetry::lifecycle::rotate_at_boot(_app.handle());
            // Centinela de salida (#83): si el proceso sale por `cleanup_before_exit`
            // sin pasar por `RunEvent::Exit` (update NSIS, restart en el hilo
            // principal), deja `process_exit_after_cleanup` en el marcador.
            logging::telemetry::lifecycle::install_exit_sentinel(_app.handle());

            // CRITICAL: Initialize database FIRST, before any spawn that might
            // access AppState. Tauri commands can be invoked before setup completes,
            // and async tasks spawned later (notifications, tray refresh) might race
            // ahead and call `app.state::<AppState>()` before `manage()` runs → panic.
            // See setup.rs — always calls `app.manage(AppState)`, even on first launch.
            match tauri::async_runtime::block_on(async {
                database::setup::initialize_database_on_startup(&_app.handle()).await
            }) {
                Ok(_) => log::info!("Database initialization completed"),
                Err(e) => {
                    log::error!("Failed to initialize database: {}. App will continue but some features may not work.", e);
                    // Surface the failure to the frontend so DbInitErrorGate can show a
                    // blocking recovery screen. Without this, the user only discovers
                    // the broken state when they hit start-recording (engine.rs:240).
                    // Delay the emit so the frontend listener has time to mount —
                    // mirrors the same pattern used for "first-launch-detected".
                    let app_handle_for_db_err = _app.handle().clone();
                    let err_msg = e.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                        let sqlite_path = app_handle_for_db_err
                            .path()
                            .app_data_dir()
                            .ok()
                            .map(|p| p.join("meeting_minutes.sqlite").to_string_lossy().to_string())
                            .unwrap_or_default();
                        if let Err(emit_err) = app_handle_for_db_err.emit(
                            events::DB_INIT_FAILED,
                            serde_json::json!({
                                "error": err_msg,
                                "sqlitePath": sqlite_path,
                            }),
                        ) {
                            log::error!("Failed to emit db-init-failed event: {}", emit_err);
                        }
                    });
                }
            }

            // `app.start` con el resumen del proceso anterior + ticker de vida
            // (`app.resumed`). Spawn: no bloquea el setup; necesita `AppState`.
            logging::telemetry::lifecycle::emit_start(_app.handle());

            // Warm-up de ffmpeg, DETACHED (sep-2026, #32). `find_ffmpeg_path()`
            // toca disco (`current_exe`, `which`, `read_dir`) y en Linux / dev sin
            // bundle puede llegar hasta la descarga de `ffmpeg-sidecar`: por eso va
            // en `spawn_blocking` y SUELTO — nunca dentro del spawn secuencial de
            // config (bloquearía la init de motores y del mem_sampler), ni en la
            // ruta caliente del primer checkpoint de 30 s (que es exactamente el bug).
            // Es seguro que falle: el resolver sólo cachea el ÉXITO, así que el
            // primer encode reintenta.
            let _ = tauri::async_runtime::spawn_blocking(|| {
                match crate::audio::ffmpeg::find_ffmpeg_path() {
                    Some(path) => log::info!("ffmpeg listo (warm-up): {:?}", path),
                    None => log::warn!(
                        "ffmpeg no resuelto en el warm-up; se reintentará en el primer encode"
                    ),
                }
            });

            // Diccionario de correcciones STT: carga el cache del store y
            // compila el regex. Spawn para no bloquear el arranque; cubre
            // sesiones offline y transcripción por lote temprana antes de que
            // el frontend empuje los términos frescos de la RPC.
            let app_handle_for_stt_terms = _app.handle().clone();
            tauri::async_runtime::spawn(async move {
                audio::transcription::stt_corrections::init_from_store(&app_handle_for_stt_terms);
            });

            // Puente Rust ERROR → frontend (telemetría app.error source:'rust',
            // issue #60): arranca la task drenadora del canal que llenó el layer
            // de logging/rust_error_bridge.rs. Los ERROR entre el init del
            // logging (main.rs) y este punto quedaron buffered en el canal.
            logging::rust_error_bridge::start(_app.handle().clone());

            // Listen for "app-ready" event from frontend to show the window.
            // The window starts hidden (visible: false in tauri.conf.json) to avoid
            // showing a black screen or ChunkLoadError while Next.js compiles/loads.
            //
            // Bifurcación introducida con el autostart (US-2), SOLO en el primer app-ready:
            // - STARTED_AT_BOOT=true → show()+minimize(): la ventana aparece en taskbar
            //   pero no se abre en pantalla (patrón Steam/Discord).
            // - STARTED_AT_BOOT=false (apertura manual) → show()+set_focus(): comportamiento
            //   histórico, ventana visible y enfocada.
            // Eventos app-ready posteriores (remounts por hard-navigate) solo hacen show():
            // minimize robaría la ventana al usuario y set_focus robaría el foco. show()
            // sobre una ventana minimizada NO la restaura (SW_SHOW conserva el estado), así
            // que el flujo KEEP_MAIN_MINIMIZED_AFTER_STOP del widget no se ve afectado.
            let app_handle_for_show = _app.handle().clone();
            _app.listen(events::APP_READY, move |_event| {
                logging::telemetry::window_shown::note_app_ready(&app_handle_for_show);
                let at_boot = STARTED_AT_BOOT.load(Ordering::Relaxed);
                let first_ready = !MAIN_WINDOW_PLACEMENT_DONE.swap(true, Ordering::SeqCst);
                log::info!(
                    "Frontend signaled app-ready, started_at_boot={}, first_ready={}",
                    at_boot,
                    first_ready
                );
                if let Some(window) = app_handle_for_show.get_webview_window("main") {
                    let _ = window.show();
                    if !first_ready {
                        return;
                    }
                    // Update OBLIGATORIO al abrir (store_update.rs): el diálogo tiene que
                    // verse antes de que la jornada grabe, aunque sea arranque por boot.
                    if at_boot && !store_update::mandatory_wants_foreground() {
                        // Visible en taskbar de Windows pero no en pantalla. El usuario puede
                        // clickear el ícono para restaurarla cuando quiera.
                        let _ = window.minimize();
                    } else {
                        let _ = window.set_focus();
                    }
                }
            });

            // Safety fallback: show window after 3s even if frontend hasn't signaled.
            // También respeta STARTED_AT_BOOT para no romper el patrón silencioso si por
            // alguna razón el frontend nunca emite app-ready en arranque por boot.
            let app_handle_for_fallback = _app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                if let Some(window) = app_handle_for_fallback.get_webview_window("main") {
                    if !window.is_visible().unwrap_or(true) {
                        log::warn!("Fallback: showing window after 3s timeout");
                        // Consume el one-shot: si este fallback hizo el placement, un
                        // app-ready tardío ya no debe re-minimizar/re-enfocar.
                        MAIN_WINDOW_PLACEMENT_DONE.store(true, Ordering::SeqCst);
                        let _ = window.show();
                        logging::telemetry::window_shown::note_fallback_shown(&app_handle_for_fallback);
                        if STARTED_AT_BOOT.load(Ordering::Relaxed)
                            && !store_update::mandatory_wants_foreground()
                        {
                            let _ = window.minimize();
                        } else {
                            let _ = window.set_focus();
                        }
                    }
                }
            });

            // WindowEvent handler para preservar el estado minimizado de la main window
            // después del hard navigate de useRecordingStop (US-4 / Flujo E del plan).
            //
            // Cuando el usuario apreta Stop en el widget con main minimizada:
            // 1. `stop_recording_from_widget` snapshot `was_minimized` y setea el flag.
            // 2. `useRecordingStop` hace `window.location.href = '/conversations?...'` —
            //    Chromium en Tauri/Windows trae la ventana al frente al navegar.
            // 3. Este handler captura el `Focused(true)` resultante, consume el flag
            //    one-shot vía `swap(false, ...)` y re-minimiza inmediatamente.
            //
            // El `swap` garantiza que solo se aplica una vez por stop — apariciones
            // posteriores de Focused (usuario restaurando manualmente) no se afectan.
            if let Some(main) = _app.get_webview_window("main") {
                let main_for_event = main.clone();
                main.on_window_event(move |event| {
                    if let tauri::WindowEvent::Focused(true) = event {
                        if KEEP_MAIN_MINIMIZED_AFTER_STOP.swap(false, Ordering::Relaxed) {
                            log::info!("Re-minimizing main after post-stop hard navigate");
                            let _ = main_for_event.minimize();
                        }
                    }
                    // Minimizar/restaurar llega como Resized y los show()+set_focus()
                    // de tray/toast/single-instance como Focused: ambos reevalúan el
                    // nivel de memoria del WebView2 (webview_memory.rs, dedup interno).
                    if matches!(
                        event,
                        tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(_)
                    ) {
                        webview_memory::sync(&main_for_event);
                    }
                });
            }

            // NOTA: el auto-open del modal flotante vive en `set_current_user` →
            // `coach::commands::open_coach_on_login` (transición de LOGIN): el coach-float
            // solo aparece con usuario logueado. El `recording-widget` legacy (en
            // `audio/recording_widget.rs`) existe como ventana auxiliar opcional pero NO se
            // abre automáticamente — el commit 45a4cbd lo reemplazó con el coach-float como
            // única ventana flotante de la app.

            // Register deep-link scheme for OAuth callbacks.
            // macOS queda fuera: `register()` del plugin devuelve "unsupported platform"
            // porque ahí el esquema va en el Info.plist generado (`CFBundleURLTypes`,
            // desde `plugins.deep-link` de tauri.conf.json) y LaunchServices lo registra
            // al lanzar la app. Loguearlo como ERROR metía un falso `app.error` en
            // platform_logs en cada arranque (rust_error_bridge, #78).
            #[cfg(all(desktop, not(target_os = "macos")))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                if let Err(e) = _app.deep_link().register("maity") {
                    log::error!("Failed to register deep link scheme 'maity': {}", e);
                } else {
                    log::info!("Deep link scheme 'maity' registered successfully");
                }
            }
            #[cfg(target_os = "macos")]
            log::info!(
                "Deep link scheme 'maity' declarado via CFBundleURLTypes (registro en runtime no aplica en macOS)"
            );

            // Initialize system tray
            if let Err(e) = tray::create_tray(_app.handle()) {
                log::error!("Failed to create system tray: {}", e);
            }

            // Migración one-shot del pref del coach-float (v1). Sesiones previas
            // pudieron dejar `coach_float_visible=false` por close-with-X o por bugs en
            // builds anteriores (el flag persiste cross-launch). Esto bloqueaba que el
            // modal apareciera al arrancar manualmente porque `should_auto_open_coach()`
            // respetaba el false histórico.
            //
            // Esta migración corre UNA SOLA VEZ por instalación (custodiada por su
            // propio flag `coach_pref_migration_v1_done`), corrige el estado sucio
            // forzando `coach_float_visible=true`, y NO sobrescribe futuras decisiones
            // del usuario — si después de la migración el usuario apaga el toggle en
            // Settings, se respeta porque la migración ya no vuelve a correr.
            match _app.store("widget-preferences.json") {
                Ok(store) => {
                    let migration_done = store
                        .get("coach_pref_migration_v1_done")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !migration_done {
                        store.set("coach_float_visible", serde_json::Value::Bool(true));
                        store.set("coach_pref_migration_v1_done", serde_json::Value::Bool(true));
                        if let Err(e) = store.save() {
                            log::warn!("Failed to save coach pref migration v1: {}", e);
                        } else {
                            log::info!("Coach-float pref migration v1 applied (forced visible=true)");
                        }
                    } else {
                        log::debug!("Coach-float pref migration v1 already applied, skipping");
                    }
                }
                Err(e) => log::warn!("Failed to access widget-preferences.json for migration: {}", e),
            }

            // El auto-open del coach-float ya NO vive aquí: se movió a la transición de
            // LOGIN (`set_current_user` → `coach::commands::open_coach_on_login`). El viejo
            // spawn de 800 ms abría la flotante sin consultar sesión y aparecía encima del
            // LoginScreen (bug ago-2026). Con sesión persistida el efecto neto es el mismo:
            // el coach abre segundos después del arranque, cuando el webview restaura la
            // sesión de Supabase y AuthContext invoca `set_current_user`.

            // Interceptar el cierre de la ventana principal: en lugar de matar
            // el proceso, esconder la ventana en el tray y limpiar tareas de
            // idle (audio level monitor, coach-float). El usuario debe usar
            // "Quit" del menu del tray para terminar la app del todo.
            // Si esta grabando, useWindowCloseGuard del frontend ya muestra
            // un confirm antes de invocar appWindow.close() — no se duplica.
            if let Some(main_window) = _app.get_webview_window("main") {
                let app_handle_for_close = _app.handle().clone();
                main_window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        log::info!("Main window close requested — hiding to tray with idle cleanup");

                        if let Some(win) = app_handle_for_close.get_webview_window("main") {
                            let _ = win.hide();
                            // hide() no emite evento de ventana: el nivel LOW se fija aquí.
                            webview_memory::sync(&win);
                        }
                        if let Some(coach) = app_handle_for_close.get_webview_window("coach-float") {
                            let _ = coach.close();
                        }

                        // force_stop_all y no stop_monitoring(owner): el cierre
                        // de ventana no es un consumidor con `start` pareado, así
                        // que liberar "a nombre de alguien" le robaría el slot a
                        // otro y dejaría streams huérfanos. Async — se spawnea
                        // para no bloquear el handler del evento de cierre.
                        tauri::async_runtime::spawn(async {
                            if let Err(e) = audio::simple_level_monitor::force_stop_all().await {
                                log::warn!("Failed to stop level monitor on hide: {}", e);
                            }
                            log::info!("Window hidden — idle cleanup completed");
                        });
                    }
                });
                // Registra el tipo de fin de sesión de Windows (logoff/apagado/
                // Restart Manager) para `app.exit` (#83). No cambia la salida.
                session_end::install(&main_window);
            }

            // Deja constancia en el log de cómo se resolvió el app_id/AUMID del toast. Sin
            // esto, un "no me salen las notificaciones" en un build release de la Store es
            // indiagnosticable (no hay devtools y los errores del OS no llegan al frontend).
            {
                let t = notifications::toast::resolve_target(&_app.handle().clone());
                log::info!(
                    "[toast] target resuelto: packaged={} mode={} app_id={}",
                    t.packaged,
                    t.mode,
                    t.app_id
                );
            }

            // Initialize notification system with proper defaults
            log::info!("Initializing notification system...");
            let app_for_notif = _app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let notif_state = app_for_notif.state::<NotificationManagerState<tauri::Wry>>();
                match notifications::commands::initialize_notification_manager(app_for_notif.clone()).await {
                    Ok(manager) => {
                        // Set default consent and permissions on first launch
                        if let Err(e) = manager.set_consent(true).await {
                            log::error!("Failed to set initial consent: {}", e);
                        }
                        if let Err(e) = manager.request_permission().await {
                            log::error!("Failed to request initial permission: {}", e);
                        }

                        // Store the initialized manager
                        let mut state_lock = notif_state.write().await;
                        *state_lock = Some(manager);
                        log::info!("Notification system initialized with default permissions");
                    }
                    Err(e) => {
                        log::error!("Failed to initialize notification manager: {}", e);
                    }
                }
            });

            // (Database init was already done at the start of setup() — see top of this callback)

            // Reset stale sync queue jobs (in_progress > 5 min → pending)
            if let Some(app_state) = _app.try_state::<state::AppState>() {
                let pool = app_state.db_manager.pool();
                match tauri::async_runtime::block_on(
                    database::repositories::sync_queue::SyncQueueRepository::reset_stale_jobs(pool, 300)
                ) {
                    Ok(count) => {
                        if count > 0 {
                            log::info!("Reset {} stale sync queue jobs on startup", count);
                        }
                    }
                    Err(e) => log::warn!("Failed to reset stale sync queue jobs: {}", e),
                }
            }

            // Loop consumidor de sync_queue en Rust. Va DESPUÉS del reset de
            // arranque para que su primera pasada ya vea revividos los jobs que
            // quedaron 'in_progress' por un cierre abrupto.
            //
            // Es el ÚNICO ejecutor de la cola: `cloudSyncWorker.ts` dejó de
            // ejecutar jobs (WebView2 suspende el JS con la ventana oculta en el
            // tray y en jornada los jobs se acumulaban horas). El loop se
            // auto-gatea: sin `current_user_id` o sin sesión Supabase sembrada
            // no toca la cola.
            cloud_sync::worker::spawn(_app.handle().clone());

            // Drenadora nativa del outbox de telemetría (recording_logs →
            // maity.platform_logs). Mismo racional que el worker de arriba: el
            // sync de JS moría con el webview suspendido; el ÚNICO drenador es
            // este (single-writer — syncToCloud() del frontend se eliminó).
            logging::telemetry::drain::spawn(_app.handle().clone());

            // Barrido de retención del audio local: libera `audio.mp4` +
            // `.checkpoints/` de las reuniones ya sincronizadas Y analizadas.
            // Tarea PROPIA a propósito: `cloud_sync::worker` se auto-gatea por
            // sesión Supabase, así que colgado ahí el barrido moriría con la
            // sesión aunque las reuniones que toca lleven semanas sincronizadas;
            // y el tick del `mem_sampler` mueve un `System` dentro y fuera de
            // `spawn_blocking` — un `remove_file` ahí contaminaría el timing de
            // la muestra. Arranca con 120 s de retraso para no cruzarse con la
            // auto-recuperación de grabaciones interrumpidas.
            audio::audio_retention::spawn(_app.handle().clone());

            // Poda diaria de `sync_queue` (#26 de la auditoría): vacía el
            // `payload` de los jobs completados hace ≥7 días SIN borrar filas
            // (el barrido de audio, la lista y los hijos diferidos por cuota
            // leen esas filas). Tarea propia: ni en el `block_on` del arranque
            // de `reset_stale_jobs` ni en el worker, que se gatea por sesión.
            database::maintenance::spawn(_app.handle().clone());

            // Descarga del motor STT en reposo (tier Low) y prewarm 5 min antes
            // de la jornada (#02 de la auditoría). Tarea propia por el mismo
            // racional que el barrido: el tick del scheduler sólo corre con la
            // jornada habilitada y el usuario de grabación manual también
            // merece el ahorro. Fuera de tier Low retorna sin loop.
            audio::transcription::idle_unload::spawn(_app.handle().clone());

            // Planificador híbrido de la transcripción por lote (F2): consume
            // `batch_transcription_queue` cuando hay memoria/CPU libre
            // (`pressure_level()`, #22) y drena el backlog al arranque. Tarea
            // propia por el mismo racional que las anteriores; 120 s de delay
            // para no cruzarse con la auto-recuperación. En F2 los
            // disparadores aún no insertan filas (llegan en F3).
            audio::transcription::batch::planner::spawn(_app.handle().clone());
            audio::diarization::worker::spawn(_app.handle().clone());

            // Auto-update silencioso del canal Store: descarga en segundo plano e
            // instala al abrir o en reposo fuera de la jornada (store_update.rs).
            // No-op fuera de un paquete firmado por la Store.
            store_update::spawn_auto_updater(_app.handle().clone());

            // Panics → outbox: hook encadenado (el de main.rs sigue mandando a
            // tracing + Sentry) que escribe a un .jsonl síncrono; los panics
            // del proceso ANTERIOR se importan aquí y la drenadora los sube.
            logging::telemetry::panics::install(_app.handle());
            {
                let app_for_panics = _app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    logging::telemetry::panics::import_pending(&app_for_panics).await;
                });
            }

            // Set models directories (always set, even if engines won't be initialized)
            whisper_engine::commands::set_models_directory(&_app.handle());
            parakeet_engine::commands::set_models_directory(&_app.handle());
            moonshine_engine::commands::set_models_directory(&_app.handle());

            // === CONDITIONAL ENGINE INITIALIZATION ===
            // Only initialize local AI engines if configured to use them
            // This saves ~3 seconds on startup for cloud-only users

            let app_handle_for_config = _app.handle().clone();
            tauri::async_runtime::spawn(async move {
                // Reconciliacion one-shot del onboarding contra el disco. Es el UNICO
                // punto donde mirar el disco puede reescribir el estado: leerlo
                // (`get_onboarding_status`, `tray::check_can_record`) ya no muta nada.
                //
                // Va PRIMERO, antes de tocar la DB o los motores: solo necesita el
                // sistema de archivos y el store, y debe ganarle al primer
                // `get_onboarding_status` del frontend para que este lea el estado ya
                // curado. `save_onboarding_status_cmd` protege el caso contrario
                // (nunca deja bajar `completed`), asi que la carrera no es fatal.
                onboarding::reconcile_onboarding_status_at_startup(&app_handle_for_config).await;

                // Read transcript provider from database
                let transcript_provider = {
                    let state = app_handle_for_config.try_state::<crate::state::AppState>();
                    if let Some(app_state) = state {
                        let pool = app_state.db_manager.pool();
                        match crate::database::repositories::setting::SettingsRepository::get_transcript_config(pool).await {
                            Ok(Some(config)) => config.provider,
                            Ok(None) => "parakeet".to_string(), // Default to local Parakeet
                            Err(e) => {
                                log::warn!("Failed to read transcript config: {}, defaulting to parakeet", e);
                                "parakeet".to_string()
                            }
                        }
                    } else {
                        log::warn!("AppState not available, defaulting to parakeet");
                        "parakeet".to_string()
                    }
                };

                // Read summary provider from database
                let summary_provider = {
                    let state = app_handle_for_config.try_state::<crate::state::AppState>();
                    if let Some(app_state) = state {
                        let pool = app_state.db_manager.pool();
                        match crate::database::repositories::setting::SettingsRepository::get_model_config(pool).await {
                            Ok(Some(config)) => config.provider,
                            Ok(None) => "custom-openai".to_string(), // Default to cloud
                            Err(e) => {
                                log::warn!("Failed to read model config: {}, defaulting to custom-openai", e);
                                "custom-openai".to_string()
                            }
                        }
                    } else {
                        log::warn!("AppState not available, defaulting to custom-openai");
                        "custom-openai".to_string()
                    }
                };

                log::info!("Transcript provider: {}, Summary provider: {}", transcript_provider, summary_provider);

                // Initialize Whisper only if using localWhisper
                if transcript_provider == "localWhisper" {
                    log::info!("Initializing Whisper engine (local provider configured)");
                    if let Err(e) = whisper_engine::commands::whisper_init().await {
                        log::error!("Failed to initialize Whisper engine: {}", e);
                    }
                } else {
                    log::info!("Skipping Whisper init - using cloud provider: {}", transcript_provider);
                }

                // Always initialize Parakeet engine (for auto-download at startup)
                log::info!("Initializing Parakeet engine (always - for auto-download)");
                if let Err(e) = parakeet_engine::commands::parakeet_init().await {
                    log::error!("Failed to initialize Parakeet engine: {}", e);
                }

                // Initialize Moonshine only if using moonshine
                if transcript_provider == "moonshine" {
                    log::info!("Initializing Moonshine engine (local provider configured)");
                    if let Err(e) = moonshine_engine::commands::moonshine_init().await {
                        log::error!("Failed to initialize Moonshine engine: {}", e);
                    }
                } else {
                    log::info!("Skipping Moonshine init - using provider: {}", transcript_provider);
                }

                // Initialize ModelManager only if using builtin-ai
                if summary_provider == "builtin-ai" {
                    log::info!("Initializing Summary ModelManager (local provider configured)");
                    match summary::summary_engine::commands::init_model_manager_at_startup(&app_handle_for_config).await {
                        Ok(_) => log::info!("ModelManager initialized successfully"),
                        Err(e) => {
                            log::warn!("Failed to initialize ModelManager: {}", e);
                            log::warn!("ModelManager will be lazy-initialized on first use");
                        }
                    }
                } else {
                    log::info!("Skipping Summary ModelManager - using cloud provider: {}", summary_provider);
                }

                // Telemetría de RSS: [METRIC] mem-sample al log rotativo
                // (maity-desktop, llama-helper, WebView2, sistema), cada 30 s
                // grabando y 60 s en idle. Sin esto, "la memoria no se libera"
                // es indemostrable en campo (auditoría jul-2026: cero señales
                // de memoria en 60 MB de logs). Recibe el AppHandle para (a)
                // armar el incidente con consentimiento (#61) cuando
                // app-rss-critical / system-memory-pressure se sostienen y (b)
                // emitir el latido nativo `health.heartbeat` cuando el webview
                // lleva >20 min sin pedir get_health_snapshot (tray/ventana
                // congelada: WebView2 suspende el JS y el heartbeat del
                // frontend desaparece justo cuando una fuga importa).
                logging::mem_sampler::start(app_handle_for_config.clone());

                // El modelo STT ya NO se precarga aquí (sep-2026, #02 de la
                // auditoría de recursos): los `*_init` de arriba sólo crean los
                // structs. La carga vive en `ensure_stt_warm`, disparada por la
                // transición de login (`set_current_user`), el registro
                // completado, el fin de descarga del modelo y el prewarm de
                // jornada — sin sesión no hay consumidor para 600 MB de RAM.

                // Preload el sidecar Built-in AI (Gemma) en background para que
                // el primer tip/chat sea rápido. Sin esto, la primera interacción
                // con el coach paga ~30s de cold-start (spawn helper + cargar
                // GGUF en VRAM/RAM). Con preload, el modelo ya está caliente.
                let app_for_sidecar = app_handle_for_config.clone();
                tauri::async_runtime::spawn(async move {
                    // Tier Low o modo LOTE (coach por audio, F5): el coach no
                    // usará el LLM al grabar, así que calentarlo dejaría ~1 GB
                    // residente sin consumidor. Mismo punto de decisión que
                    // `live_feedback::start` a propósito; el modo sale de las
                    // preferencias (la verdad sellada por sesión no existe
                    // todavía en el arranque). `Err` al leerlas → Transcript
                    // (el default histórico), salvo con la transcripción en
                    // vivo deshabilitada: ahí no existe otro modo que el lote.
                    let coach_mode = match audio::recording_preferences::load_recording_preferences(
                        &app_for_sidecar,
                    )
                    .await
                    {
                        Ok(prefs) => crate::coach::CoachMode::from(prefs.effective_mode()),
                        Err(_) if audio::recording_preferences::LIVE_TRANSCRIPTION_KILL_SWITCH => {
                            crate::coach::CoachMode::Audio
                        }
                        Err(_) => crate::coach::CoachMode::Transcript,
                    };
                    if !crate::coach::should_use_llm_tips(coach_mode) {
                        match coach_mode {
                            crate::coach::CoachMode::Audio => log::info!(
                                "🦙 Sidecar warmup omitido — modo audio: la grabación va por lote y el \
                                 coach usa heurísticos de audio, sin LLM (ver coach::should_use_llm_tips)"
                            ),
                            crate::coach::CoachMode::Transcript => log::info!(
                                "🦙 Sidecar warmup omitido — tier Low: los tips usan heurísticos y \
                                 el modelo no se carga (ver coach::should_use_llm_tips)"
                            ),
                        }
                        return;
                    }

                    // Presión de memoria (#22): el warmup es una optimización
                    // (evitar el cold-start del primer tip), no una necesidad —
                    // saltarlo no rompe nada porque el coach carga on-demand al
                    // grabar. En el arranque el sampler puede no tener tick aún
                    // (el nivel exige racha sostenida): un sample fresco cubre
                    // el caso "la máquina YA arrancó apretada".
                    let strained = logging::mem_sampler::pressure_level()
                        >= logging::mem_sampler::PressureLevel::Elevated
                        || {
                            let avail = match logging::mem_sampler::last_sys_avail_mb() {
                                Some(mb) => Some(mb),
                                None => tokio::task::spawn_blocking(
                                    logging::mem_sampler::collect_fresh,
                                )
                                .await
                                .ok()
                                .flatten()
                                .map(|s| s.sys_avail_mb),
                            };
                            avail.is_some_and(|mb| mb < logging::mem_sampler::SYS_AVAIL_PRESSURE_MB)
                        };
                    if strained {
                        log::info!(
                            "🦙 Sidecar warmup omitido — presión de memoria: el modelo se \
                             cargará on-demand si el coach lo necesita (#22)"
                        );
                        return;
                    }

                    let app_data_dir = match app_for_sidecar.path().app_data_dir() {
                        Ok(p) => p,
                        Err(e) => {
                            log::warn!("Sidecar preload skipped — sin app_data_dir: {}", e);
                            return;
                        }
                    };

                    log::info!("🦙 Pre-init sidecar Built-in AI...");
                    if let Err(e) = summary::summary_engine::client::init_sidecar_manager(
                        app_data_dir.clone(),
                    )
                    .await
                    {
                        log::warn!("Sidecar init falló (no fatal): {}", e);
                        return;
                    }

                    // Resolver el modelo efectivo con el mismo resolver tier-aware que
                    // usa live_feedback::start — así el warmup precarga EXACTAMENTE el
                    // modelo que el coach usará al grabar. Antes leía la DB directo
                    // (default 4b) y en tier Low podía calentar 4b mientras el coach
                    // resolvía 1b: dos modelos residentes en una máquina de 8 GB.
                    let configured = crate::recording_pipeline::get_active_live_feedback_config(
                        &app_for_sidecar,
                    )
                    .await
                    .map(|c| c.model);
                    let coach_model = match crate::coach::llama_engine::resolve_effective_tips_model(
                        &app_for_sidecar,
                        configured.as_deref(),
                    )
                    .await
                    {
                        crate::coach::llama_engine::TipsResolution::Use(m) => m,
                        crate::coach::llama_engine::TipsResolution::Unavailable { preferred } => {
                            log::info!(
                                "Sidecar warmup skipped — modelo '{}' no descargado todavía",
                                preferred
                            );
                            return;
                        }
                    };

                    let builtin_id = crate::coach::llama_engine::map_to_builtin_id(&coach_model);

                    log::info!(
                        "🦙 Sidecar warmup: cargando '{}' (builtin={}) en RAM/VRAM...",
                        coach_model,
                        builtin_id
                    );
                    let warm_start = std::time::Instant::now();
                    // Usa CoachLlmService (n_ctx=4096) en lugar de generate_with_builtin
                    // (n_ctx=32768 de model_def). Sin esto el warmup falla con OOM en
                    // KV cache en GPUs con <4GB VRAM libre — y al fallar deja el sidecar
                    // inutilizable, rompiendo todas las llamadas posteriores del coach.
                    match crate::coach::llm_helper::build_coach_service_with_model(
                        &app_for_sidecar,
                        builtin_id.to_string(),
                    )
                    .await
                    {
                        Ok(service) => match service.generate_tip("warmup", None).await {
                            Ok(_) => log::info!(
                                "✅ Sidecar Built-in AI warm en {:.1}s — primer tip/chat será rápido",
                                warm_start.elapsed().as_secs_f32()
                            ),
                            Err(e) => log::warn!("Sidecar warmup falló (no fatal): {}", e),
                        },
                        Err(e) => log::warn!(
                            "Sidecar warmup: build_coach_service_with_model falló: {}",
                            e
                        ),
                    }
                });
            });

            // Initialize bundled templates directory for dynamic template discovery
            log::info!("Initializing bundled templates directory...");
            if let Ok(resource_path) = _app.handle().path().resource_dir() {
                let templates_dir = resource_path.join("templates");
                log::info!("Setting bundled templates directory to: {:?}", templates_dir);
                summary::templates::set_bundled_templates_dir(templates_dir);
            } else {
                log::warn!("Failed to resolve resource directory for templates");
            }

            // Initialize meeting detector
            log::info!("Initializing meeting detector...");
            let app_for_detector = _app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let detector_state = app_for_detector.state::<meeting_detector::commands::MeetingDetectorState>();
                let mut detector = detector_state.write().await;

                // Initialize with saved settings
                if let Err(e) = detector.initialize(&app_for_detector).await {
                    log::error!("Failed to initialize meeting detector: {}", e);
                    return;
                }

                // Start the detector if enabled in settings — salvo que el
                // kill-switch global esté activo (meeting_detector::DETECTOR_KILL_SWITCH).
                let settings = detector.get_settings().await;
                if meeting_detector::detector::should_start(settings.enabled) {
                    if let Err(e) = detector.start(app_for_detector.clone()).await {
                        log::error!("Failed to start meeting detector: {}", e);
                    } else {
                        log::info!("Meeting detector started successfully");
                    }
                } else if meeting_detector::DETECTOR_KILL_SWITCH {
                    log::info!("[meeting-detector] deshabilitado por kill-switch; no se arranca");
                } else {
                    log::info!("Meeting detector is disabled in settings, not starting");
                }
            });

            // Initialize scheduled recording service (grabación programada por jornada)
            log::info!("Initializing scheduled recording service...");
            let app_for_scheduler = _app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let scheduler_state = app_for_scheduler
                    .state::<scheduled_recording::commands::ScheduledRecordingState>();
                let mut service = scheduler_state.write().await;

                // Load saved settings into shared state.
                if let Err(e) = service.initialize(&app_for_scheduler).await {
                    log::error!("Failed to initialize scheduled recording service: {}", e);
                    return;
                }

                // Start the background loop only if enabled in settings.
                let settings = service.get_settings().await;
                if settings.enabled {
                    if let Err(e) = service.start(app_for_scheduler.clone()).await {
                        log::error!("Failed to start scheduled recording service: {}", e);
                    } else {
                        log::info!("Scheduled recording service started successfully");
                    }
                } else {
                    log::info!("Scheduled recording is disabled in settings, not starting");
                }
            });

            // Burbuja de reunión (mic en uso): loop de 2 s que avisa al
            // coach-float cuando una app de reunión usa el micrófono. Es
            // independiente del detector viejo y de DETECTOR_KILL_SWITCH; tiene
            // su propio MEETING_BUBBLE_KILL_SWITCH y sus gates (preferencia,
            // sesión, registro) por tick. Estado en un singleton del módulo,
            // sin `manage`. Reglas: docs/REGLAS_AUDIO_GRABACION.md § Burbuja de
            // reunión (mic en uso).
            log::info!("Initializing meeting bubble service...");
            meeting_bubble::service::spawn(_app.handle().clone());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            audio::diarization::commands::get_diarization_status,
            audio::diarization::commands::start_diarization,
            audio::diarization::commands::cancel_diarization,
            audio::diarization::commands::get_diarization_result,
            audio::diarization::commands::rename_diarization_speaker,
            audio::diarization::commands::install_diarization_models,
            audio::diarization::commands::get_diarization_audio_path,
            start_recording,
            stop_recording,
            is_recording,
            get_transcription_status,
            read_audio_file,
            save_transcript,
            whisper_engine::commands::whisper_init,
            whisper_engine::commands::whisper_get_available_models,
            whisper_engine::commands::whisper_load_model,
            whisper_engine::commands::whisper_get_current_model,
            whisper_engine::commands::whisper_is_model_loaded,
            whisper_engine::commands::whisper_has_available_models,
            whisper_engine::commands::whisper_validate_model_ready,
            whisper_engine::commands::whisper_transcribe_audio,
            whisper_engine::commands::whisper_get_models_directory,
            whisper_engine::commands::whisper_download_model,
            whisper_engine::commands::whisper_cancel_download,
            whisper_engine::commands::whisper_delete_corrupted_model,
            // Parakeet engine commands
            parakeet_engine::commands::parakeet_init,
            parakeet_engine::commands::parakeet_get_available_models,
            parakeet_engine::commands::parakeet_load_model,
            parakeet_engine::commands::parakeet_get_current_model,
            parakeet_engine::commands::parakeet_is_model_loaded,
            parakeet_engine::commands::parakeet_has_available_models,
            parakeet_engine::commands::parakeet_validate_model_ready,
            parakeet_engine::commands::parakeet_transcribe_audio,
            parakeet_engine::commands::parakeet_get_models_directory,
            parakeet_engine::commands::parakeet_download_model,
            parakeet_engine::commands::parakeet_retry_download,
            parakeet_engine::commands::parakeet_cancel_download,
            parakeet_engine::commands::parakeet_delete_corrupted_model,
            parakeet_engine::commands::open_parakeet_models_folder,
            // Moonshine engine commands
            moonshine_engine::commands::moonshine_init,
            moonshine_engine::commands::moonshine_get_available_models,
            moonshine_engine::commands::moonshine_load_model,
            moonshine_engine::commands::moonshine_get_current_model,
            moonshine_engine::commands::moonshine_is_model_loaded,
            moonshine_engine::commands::moonshine_has_available_models,
            moonshine_engine::commands::moonshine_validate_model_ready,
            moonshine_engine::commands::moonshine_transcribe_audio,
            moonshine_engine::commands::moonshine_get_models_directory,
            moonshine_engine::commands::moonshine_download_model,
            moonshine_engine::commands::moonshine_retry_download,
            moonshine_engine::commands::moonshine_cancel_download,
            moonshine_engine::commands::moonshine_delete_corrupted_model,
            moonshine_engine::commands::open_moonshine_models_folder,
            // Canary engine commands (dev-only en UI; ver ConfigContext)
            canary_engine::commands::canary_init,
            canary_engine::commands::canary_get_available_models,
            canary_engine::commands::canary_load_model,
            canary_engine::commands::canary_get_current_model,
            canary_engine::commands::canary_is_model_loaded,
            canary_engine::commands::canary_unload_model,
            canary_engine::commands::canary_validate_model_ready,
            canary_engine::commands::canary_transcribe_audio,
            canary_engine::commands::canary_download_model,
            canary_engine::commands::canary_cancel_download,
            canary_engine::commands::canary_delete_model,
            get_audio_devices,
            snapshot_audio_devices,
            trigger_microphone_permission,
            start_recording_with_devices,
            start_recording_with_devices_and_meeting,
            start_audio_level_monitoring,
            stop_audio_level_monitoring,
            is_audio_level_monitoring,
            // Recording pause/resume commands
            audio::recording_lifecycle::pause_recording,
            audio::recording_lifecycle::resume_recording,
            audio::recording_commands::is_recording_paused,
            audio::recording_commands::get_recording_state,
            audio::recording_commands::get_meeting_folder_path,
            // Reload sync commands (retrieve transcript history and meeting name)
            audio::recording_commands::get_transcript_history,
            audio::recording_commands::get_recording_meeting_name,
            // Device monitoring commands (AirPods/Bluetooth disconnect/reconnect)
            audio::recording_commands::poll_audio_device_events,
            audio::recording_commands::switch_audio_device,
            // Transcription control commands (cancel pending during shutdown)
            audio::recording_commands::cancel_pending_transcription,
            // Playback device detection (Bluetooth warning)
            audio::recording_commands::get_active_audio_output,
            // Remediación de permisos de micrófono (Windows/macOS)
            audio::device_errors::open_microphone_privacy_settings,
            audio::device_errors::check_microphone_ready,
            // Transcripción por lote (F1): comando dev para medir WER/RTF
            audio::transcription::batch::transcriber::batch_transcribe_folder,
            // Audio recovery commands (for transcript recovery feature)
            audio::incremental_saver::recover_audio_from_checkpoints,
            audio::incremental_saver::cleanup_checkpoints,
            audio::incremental_saver::has_audio_checkpoints,
            console_utils::show_console,
            console_utils::hide_console,
            console_utils::toggle_console,
            ollama::get_ollama_models,
            ollama::pull_ollama_model,
            ollama::delete_ollama_model,
            ollama::get_ollama_model_context,
            api::api_get_meetings,
            api::api_resolve_local_meeting_id,
            api::api_get_meetings_overview,
            api::api_search_transcripts,
            api::api_get_profile,
            api::api_save_profile,
            api::api_update_profile,
            api::api_get_model_config,
            api::api_save_model_config,
            api::api_get_api_key,
            // api::api_get_auto_generate_setting,
            // api::api_save_auto_generate_setting,
            api::api_get_transcript_config,
            api::api_save_transcript_config,
            api::api_get_transcript_api_key,
            api::api_delete_meeting,
            api::api_get_meeting,
            api::api_get_meeting_metadata,
            api::api_get_meeting_transcripts,
            api::api_save_meeting_title,
            api::api_save_transcript,
            api::open_meeting_folder,
            api::test_backend_connection,
            api::debug_backend_connection,
            api::open_external_url,
            // Custom OpenAI commands
            api::api_save_custom_openai_config,
            api::api_get_custom_openai_config,
            api::api_test_custom_openai_connection,
            // Summary commands
            summary::api_process_transcript,
            summary::api_get_summary,
            summary::api_save_meeting_summary,
            summary::api_cancel_summary,
            // Template commands
            summary::api_list_templates,
            summary::api_get_template_details,
            summary::api_validate_template,
            // Built-in AI commands
            summary::summary_engine::builtin_ai_list_models,
            summary::summary_engine::builtin_ai_get_model_info,
            summary::summary_engine::builtin_ai_download_model,
            summary::summary_engine::builtin_ai_cancel_download,
            summary::summary_engine::builtin_ai_delete_model,
            summary::summary_engine::builtin_ai_is_model_ready,
            summary::summary_engine::builtin_ai_get_available_summary_model,
            summary::summary_engine::builtin_ai_get_recommended_model,
            builtin_ai::builtin_ai_get_models_directory,
            builtin_ai::open_builtin_models_folder,
            openrouter::get_openrouter_models,
            audio::recording_preferences::get_recording_preferences,
            audio::recording_preferences::set_recording_preferences,
            audio::recording_preferences::get_default_recordings_folder_path,
            audio::recording_preferences::open_recordings_folder,
            audio::recording_preferences::select_recording_folder,
            audio::recording_preferences::get_available_audio_backends,
            audio::recording_preferences::get_current_audio_backend,
            audio::recording_preferences::set_audio_backend,
            audio::recording_preferences::get_audio_backend_info,
            // Language preference commands
            get_language_preference,
            set_language_preference,
            audio::transcription::stt_corrections::set_stt_company_terms,
            audio::transcription::stt_corrections::set_stt_personal_terms,
            audio::transcription::stt_corrections::get_stt_personal_terms,
            // Notification system commands
            notifications::commands::get_notification_settings,
            notifications::commands::set_notification_settings,
            notifications::commands::request_notification_permission,
            notifications::commands::show_notification,
            notifications::commands::show_test_notification,
            notifications::commands::is_dnd_active,
            notifications::commands::get_system_dnd_status,
            notifications::commands::set_manual_dnd,
            notifications::commands::set_notification_consent,
            notifications::commands::clear_notifications,
            notifications::commands::is_notification_system_ready,
            notifications::commands::initialize_notification_manager_manual,
            notifications::commands::test_notification_with_auto_consent,
            notifications::commands::get_notification_stats,
            // System audio capture commands
            audio::system_audio_commands::start_system_audio_capture_command,
            audio::system_audio_commands::list_system_audio_devices_command,
            audio::system_audio_commands::check_system_audio_permissions_command,
            audio::system_audio_commands::start_system_audio_monitoring,
            audio::system_audio_commands::stop_system_audio_monitoring,
            audio::system_audio_commands::get_system_audio_monitoring_status,
            // Screen Recording permission commands
            audio::permissions::check_screen_recording_permission_command,
            audio::permissions::request_screen_recording_permission_command,
            audio::permissions::trigger_system_audio_permission_command,
            // Database import commands
            database::commands::check_first_launch,
            database::commands::select_legacy_database_path,
            database::commands::detect_legacy_database,
            database::commands::check_default_legacy_database,
            database::commands::check_homebrew_database,
            database::commands::import_and_initialize_database,
            database::commands::initialize_fresh_database,
            // Multi-account privacy: track current Supabase user in AppState
            database::commands::set_current_user,
            database::commands::clear_current_user,
            registration_status::set_registration_status,
            registration_status::get_registration_status,
            // Sesión ↔ ventana: login compacto estilo Steam + cleanup de logout
            set_main_window_auth_layout,
            logout_cleanup,
            // Sesión perdida a media grabación (#83, S5): guarda antes de soltar al usuario
            session_lost_cleanup,
            // auth.session_lost (#83, S4): solo pérdidas reales de sesión, vía outbox
            logging::telemetry::auth::telemetry_auth_session_lost,
            database::commands::reset_database,
            // Respaldo .bak del flujo rival (issue #64): consulta + restauracion desde el gate
            database::commands::get_db_backup_info,
            database::commands::restore_db_backup,
            // Database and Models path commands
            database::commands::log_recording_event,
            database::commands::get_recording_logs,
            database::commands::get_unsynced_recording_logs,
            database::commands::mark_recording_logs_synced,
            // Telemetria: contexto canonico (install_id + session de proceso + version)
            logging::telemetry::context::get_telemetry_context,
            // Analitica de producto de las ventanas aux -> outbox nativo (#23 de la auditoria)
            logging::telemetry::emit::log_analytics_event,
            database::commands::get_database_directory,
            database::commands::open_database_folder,
            database::commands::save_user_feedback,
            database::commands::api_get_or_create_meeting_idempotency_key,
            // Sync queue commands (offline-first cloud save)
            database::sync_queue_commands::sync_queue_enqueue,
            database::sync_queue_commands::sync_queue_get_ready_jobs,
            database::sync_queue_commands::sync_queue_claim_job,
            database::sync_queue_commands::sync_queue_heartbeat_job,
            database::sync_queue_commands::sync_queue_complete_job,
            database::sync_queue_commands::sync_queue_fail_job,
            database::sync_queue_commands::sync_queue_defer_job,
            database::sync_queue_commands::sync_queue_get_meeting_status,
            database::sync_queue_commands::sync_queue_get_all_statuses,
            database::sync_queue_commands::sync_queue_reset_stale,
            database::sync_queue_commands::sync_queue_get_dependency_result,
            database::sync_queue_commands::sync_queue_get_job,
            database::sync_queue_commands::sync_queue_cancel_meeting,
            database::sync_queue_commands::sync_queue_get_finalize_result,
            database::sync_queue_commands::sync_queue_retry_meeting,
            // Cola de transcripción por lote (F4): bloque "Transcripciones pendientes"
            database::batch_queue_commands::batch_queue_list_active,
            database::batch_queue_commands::batch_queue_retry,
            // Cloud sync: sesión Supabase viva en Rust (consumidor headless)
            cloud_sync::commands::cloud_sync_set_session,
            cloud_sync::commands::cloud_sync_clear_session,
            cloud_sync::commands::cloud_sync_nudge,
            whisper_engine::commands::open_models_folder,
            // Onboarding commands
            onboarding::get_onboarding_status,
            onboarding::save_onboarding_status_cmd,
            onboarding::reset_onboarding_status_cmd,
            onboarding::complete_onboarding,
            // Meeting detector commands
            meeting_detector::commands::get_meeting_detector_settings,
            meeting_detector::commands::set_meeting_detector_settings,
            meeting_detector::commands::start_meeting_detector,
            meeting_detector::commands::stop_meeting_detector,
            meeting_detector::commands::is_meeting_detector_running,
            meeting_detector::commands::get_active_meetings,
            meeting_detector::commands::check_for_meetings_now,
            meeting_detector::commands::respond_to_meeting_detection,
            meeting_detector::commands::set_meeting_app_action,
            meeting_detector::commands::set_meeting_app_monitoring,
            meeting_detector::commands::set_meeting_detector_enabled,
            meeting_detector::commands::set_meeting_auto_record,
            meeting_detector::commands::get_monitored_apps_status,
            // Burbuja de reunión (mic en uso) — meeting_bubble/
            meeting_bubble::commands::meeting_bubble_get_state,
            meeting_bubble::commands::meeting_bubble_start_recording,
            meeting_bubble::commands::meeting_bubble_dismiss,
            meeting_bubble::commands::meeting_bubble_keep_recording,
            // Scheduled recording commands (grabación programada por jornada)
            scheduled_recording::commands::get_scheduled_recording_settings,
            scheduled_recording::commands::set_scheduled_recording_settings,
            scheduled_recording::commands::set_scheduled_recording_enabled,
            scheduled_recording::commands::start_scheduled_recording_service,
            scheduled_recording::commands::stop_scheduled_recording_service,
            scheduled_recording::commands::is_scheduled_recording_service_running,
            scheduled_recording::commands::get_scheduled_recording_status,
            scheduled_recording::commands::check_schedule_now,
            // Logging commands
            logging::commands::get_log_info,
            logging::commands::export_logs,
            logging::commands::open_log_directory,
            logging::commands::reveal_in_folder,
            logging::commands::log_frontend_event,
            logging::commands::clear_old_logs,
            logging::commands::get_health_snapshot,
            logging::commands::get_device_profile,
            // Guardado de artefactos generados (.md/.pdf/.pptx) con dialogo nativo
            file_export::save_artifact_file,
            logging::incident::take_pending_incident,
            logging::incident::get_incident_preferences,
            logging::incident::set_incident_preferences,
            logging::incident::upload_incident_bundle,
            file_export::get_export_preferences,
            file_export::set_export_preferences,
            // Coach commands
            coach::setup::install_coach_if_needed,
            coach::setup::cancel_gguf_download,
            coach::commands::coach_suggest,
            coach::commands::coach_set_model_for_purpose,
            coach::commands::coach_get_models,
            coach::commands::coach_get_status,
            coach::commands::coach_evaluate_meeting,
            coach::commands::coach_list_gguf_models,
            coach::commands::coach_download_gguf_model,
            coach::commands::coach_switch_model,
            coach::commands::coach_delete_gguf_model,
            coach::commands::coach_get_session_tips,
            coach::live_feedback::coach_set_presentation_mode,
            coach::commands::open_floating_coach,
            coach::commands::close_floating_coach,
            coach::commands::floating_toggle_compact,
            // Coach-float como única ventana flotante (idle + grabando)
            coach::commands::is_coach_float_open,
            coach::commands::coach_float_get_visibility_pref,
            coach::commands::coach_float_set_visibility_pref,
            coach::commands::coach_float_request_start,
            coach::commands::coach_float_request_start_with_devices,
            coach::commands::open_device_picker,
            coach::commands::close_device_picker,
            coach::commands::device_picker_select,
            coach::commands::coach_float_stop_recording,
            coach::commands::coach_float_set_size,
            // Layout del coach-float por ancla abajo-centro: bar | drawer | meeting (burbuja de reunión)
            coach::commands::coach_float_set_layout,
            // Recording widget (mini ventana always-on-top con controles de grabación)
            audio::recording_widget::open_recording_widget,
            audio::recording_widget::close_recording_widget,
            audio::recording_widget::recording_widget_set_size,
            audio::recording_widget::recording_widget_get_visibility_pref,
            audio::recording_widget::recording_widget_set_visibility_pref,
            audio::recording_widget::is_recording_widget_open,
            audio::recording_widget::stop_recording_from_widget,
            audio::recording_widget::recording_widget_request_start,
            // Visibility helpers para el flujo autostart+widget (US-4)
            unminimize_and_focus_main,
            minimize_main_if_was_minimized,
            // Transporte único de toasts nativos (AUMID resuelto en runtime, ver toast.rs)
            send_native_notification,
            native_notification_target,
            is_production_build,
            coach::commands::coach_chat,
            coach::trigger::coach_analyze_trigger,
            coach::nudge_engine::coach_evaluate_nudge,
            // Recording pipeline commands
            recording_pipeline::get_available_pipelines,
            recording_pipeline::get_active_pipeline_id,
            recording_pipeline::set_active_pipeline,
            recording_pipeline::get_pipeline_config,
            // Health check
            health_check,
            // Deepgram proxy config commands
            audio::transcription::deepgram_commands::fetch_deepgram_proxy_config,
            audio::transcription::deepgram_commands::set_deepgram_proxy_config,
            audio::transcription::deepgram_commands::get_deepgram_proxy_config,
            audio::transcription::deepgram_commands::has_valid_deepgram_proxy_config,
            audio::transcription::deepgram_commands::clear_deepgram_proxy_config,
            // Conversations finalize (cloud evaluation)
            api::finalize::finalize_conversation_cloud,
            // Conversations regenerate meeting minutes (cloud)
            api::regenerate_minutes::regenerate_minutes_cloud,
            // Conversations retry analysis (cloud) — recupera el V4 de una
            // grabación que se quedó en quota_skipped tras un upgrade de plan
            api::retry_analysis::retry_analysis_cloud,
            // OAuth localhost server
            auth_server::start_oauth_server,
            auth_server::get_pending_auth_code,
            // System settings commands
            #[cfg(target_os = "macos")]
            utils::open_system_settings,
            // Deteccion de instalacion Microsoft Store (MSIX) — gatea el auto-updater
            utils::is_running_under_package_identity,
            // Updates del canal Store vía StoreContext (aviso + instalación con el diálogo de la Store)
            store_update::store_check_updates,
            store_update::store_install_updates,
            // "Cerrar Maity para actualizar" (Store): registra app.exit update/store_button y sale (#83, L3)
            logging::telemetry::lifecycle::exit_for_update,
            // Update del canal directo (NSIS): se niega con grabación o post-proceso y cierra DB/sidecar antes del instalador (B2)
            direct_update::direct_update_install,
            // Equivalente macOS: build de Mac App Store — gatea el auto-updater
            // (Apple prohibe la auto-actualizacion, guideline 2.4.5)
            utils::is_mac_app_store_build,
            // Deteccion/remocion de la instalacion rival (NSIS de descarga directa) cuando
            // Maity corre bajo MSIX/Store — evita la doble instalacion y el error de DB.
            rival_install::get_rival_install,
            rival_install::uninstall_rival,
            // StartupTask del canal Store/MSIX: estado + toggle del arranque con Windows
            // (el canal NSIS usa tauri-plugin-autostart; ver startup_task.rs)
            startup_task::startup_task_get_state,
            startup_task::startup_task_request_enable,
            startup_task::startup_task_disable,
            startup_task::open_startup_settings,
            // Estado real de autostart (canal directo: distingue "nunca configurado" de
            // "lo apagó Task Manager"; MSIX: delega en startup_task). Ver autostart_state.rs.
            autostart_state::autostart_get_state,
            // `autostart.changed` contra la línea base (#83 P2, AC-16): triggers
            // `settings_toggle`/`bootstrap` desde JS; `boot` lo dispara internamente
            // `lifecycle::emit_start`, nunca este comando.
            autostart_state::autostart_reconcile,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app_handle, event| match event {
            // Solo se anota el código (#83: `restart` / `app_exit` / `last_window_closed`);
            // sin `prevent_exit`: no cambia el comportamiento de la salida.
            tauri::RunEvent::ExitRequested { code, .. } => {
                logging::telemetry::lifecycle::note_exit_requested(code);
            }
            tauri::RunEvent::Exit => {
                log::info!("Application exiting, cleaning up resources...");
                // Marcador de ciclo de vida PRIMERO (#83): bloque `exit` durable con el
                // motivo. `None` si otra ruta (bandeja, rival) ya registró la salida.
                let exit_rec = logging::telemetry::lifecycle::begin_exit(None);
                let se = session_end::observed();
                log::info!(
                    "Application exiting (session_end={:?})",
                    se.map(|s| (s.kind.as_str(), s.critical, s.source))
                );
                // Fin de sesión de Windows (#83, B5): este brazo corre DENTRO del
                // WM_ENDSESSION de tao en el hilo principal y Windows mata el proceso
                // a los ~5 s. Rama acotada (< 5 s, sin graceful de 30 s, sin merge ni
                // finalize). Todas las demás salidas siguen por el camino de abajo.
                if session_end::is_session_end_exit(
                    se.is_some(),
                    exit_rec.as_ref().map(|r| r.reason.as_str()),
                ) {
                    run_session_end_exit(_app_handle, exit_rec.as_ref(), se);
                    return;
                }
                tauri::async_runtime::block_on(async {
                    // Fila `app.exit` en el outbox, acotada a 750 ms (best-effort: el
                    // marcador ya tiene el motivo; sube en el siguiente arranque).
                    if let Some(rec) = &exit_rec {
                        let _ = logging::telemetry::lifecycle::emit_exit_row(
                            _app_handle,
                            rec,
                            logging::telemetry::lifecycle::EXIT_ROW_TIMEOUT,
                        )
                        .await;
                    }

                    // Backstop de graceful shutdown: si la salida no vino del tray "quit"
                    // (que ya detiene y guarda), intentar stop+save aquí con presupuesto
                    // acotado. Si expira, los checkpoints de 30s siguen siendo el respaldo.
                    if tokio::time::timeout(
                        std::time::Duration::from_secs(30),
                        graceful_shutdown_before_exit(_app_handle),
                    )
                    .await
                    .is_err()
                    {
                        log::warn!("Graceful stop en exit excedió 30s; checkpoints quedan como respaldo");
                    }

                    // Clean up database connection and checkpoint WAL
                    if let Some(app_state) = _app_handle.try_state::<state::AppState>() {
                        log::info!("Starting database cleanup...");
                        if let Err(e) = app_state.db_manager.cleanup().await {
                            log::error!("Failed to cleanup database: {}", e);
                        } else {
                            log::info!("Database cleanup completed successfully");
                        }
                    } else {
                        log::warn!("AppState not available for database cleanup (likely first launch)");
                    }

                    // Clean up sidecar (Built-in AI). El coach reusa el mismo sidecar,
                    // así que esto cubre también la limpieza del motor del coach.
                    log::info!("Cleaning up sidecar...");
                    if let Err(e) = summary::summary_engine::force_shutdown_sidecar().await {
                        log::error!("Failed to force shutdown sidecar: {}", e);
                    }
                });
                logging::telemetry::lifecycle::finish_exit();
                log::info!("Application cleanup complete");
            }
            _ => {}
        });
}

/// Rama ACOTADA de `RunEvent::Exit` para el fin de sesión de Windows (#83, B5).
///
/// Corre síncrona en el hilo principal, DENTRO del WM_ENDSESSION de tao: sin reason
/// string Windows mata el proceso ~5 s después, así que todo va con presupuesto
/// (`session_end::*_BUDGET`, suma < 5 s con test de invariante) y cada paso que puede
/// bloquear corre en su propio `spawn` + timeout (los timeouts de tokio solo disparan
/// en un `.await`). Omitido A PROPÓSITO: el graceful de 30 s, la espera de
/// transcripción, merge, finalize, `mark_pending`, emits, getters de ventana, bandeja,
/// notificaciones y red (`flush_row`). La recuperación queda para el próximo arranque
/// (checkpoints + `transcripts.json`; ver `docs/REGLAS_AUDIO_GRABACION.md` § Fin de
/// sesión de Windows con grabación activa).
fn run_session_end_exit(
    app: &tauri::AppHandle,
    exit_rec: Option<&logging::telemetry::lifecycle::ExitRecord>,
    se: Option<session_end::SessionEndInfo>,
) {
    let started = std::time::Instant::now();
    // PRIMERO, sin locks: desde aquí ningún `StartGate::acquire()` arranca y el
    // scheduler no escribe rearme ni back-off. Irreversible: el proceso termina.
    audio::recording_phase::set_session_ending();
    scheduled_recording::service::mark_session_ending();
    let phase_at_entry = audio::recording_phase::current_phase();
    log::info!(
        "[session_end] rama acotada: kind={:?} reason={:?} fase={}",
        se.map(|s| s.kind.as_str()),
        exit_rec.map(|r| r.reason.as_str()),
        phase_at_entry.as_str()
    );

    tauri::async_runtime::block_on(async {
        // a. Retención de fin de sesión del scheduler (lock del RwLock acotado).
        if let Some(st) =
            app.try_state::<scheduled_recording::commands::ScheduledRecordingState>()
        {
            let st = st.inner().clone();
            let frozen = tokio::time::timeout(session_end::SCHED_FREEZE_BUDGET, async move {
                let service = st.read().await;
                service.begin_session_end().await;
            })
            .await;
            if frozen.is_err() {
                log::warn!("[session_end] el lock del scheduler no respondió; se sigue");
            }
        }

        // b. Fila `app.exit` en el outbox con el tope corto. Sin `flush_row`: nada
        //    de red en fin de sesión (sube en el siguiente arranque).
        if let Some(rec) = exit_rec {
            let _ = logging::telemetry::lifecycle::emit_exit_row(
                app,
                rec,
                logging::telemetry::lifecycle::EXIT_ROW_TIMEOUT_SESSION_END,
            )
            .await;
        }

        // c. Flush acotado de la grabación en un worker: el drop de streams cpal y el
        //    lock std de RECORDING_MANAGER no pueden alargar el hilo principal.
        let t0 = tokio::time::Instant::now();
        let flush = tauri::async_runtime::spawn(
            audio::recording_lifecycle::flush_recording_for_session_end(
                t0,
                session_end::budgets(),
            ),
        );
        match tokio::time::timeout_at(t0 + session_end::HARD_BUDGET, flush).await {
            Ok(Ok(report)) => log::info!(
                "[session_end] flush terminado: was_recording={} mode={} audio={:?} ({} ms)",
                report.was_recording,
                report.mode,
                report.audio,
                report.elapsed_ms
            ),
            Ok(Err(e)) => log::warn!("[session_end] el worker del flush falló: {}", e),
            Err(_) => log::warn!("[session_end] flush excedió el presupuesto"),
        }

        // d. DB: cerrar el pool (checkpoint del WAL) salvo que al entrar hubiera un
        //    stop/rotación con finalize en vuelo (fase Stopping): ese segmento queda
        //    para la recuperación del próximo arranque y no se le cierra el pool.
        if phase_at_entry != audio::recording_phase::RecordingPhase::Stopping {
            if let Some(app_state) = app.try_state::<state::AppState>() {
                let db = app_state.db_manager.clone();
                let h = tauri::async_runtime::spawn(async move { db.cleanup().await });
                match tokio::time::timeout(session_end::DB_CLEANUP_BUDGET, h).await {
                    Ok(Ok(Ok(()))) => log::info!("[session_end] database cleanup completado"),
                    Ok(Ok(Err(e))) => log::warn!("[session_end] database cleanup falló: {}", e),
                    Ok(Err(e)) => log::warn!("[session_end] worker de database cleanup falló: {}", e),
                    Err(_) => log::warn!("[session_end] database cleanup excedió el presupuesto"),
                }
            }
        } else {
            log::info!("[session_end] fase Stopping al entrar: el pool de la DB no se cierra");
        }

        // e. Sidecar (Built-in AI / coach), acotado.
        let h = tauri::async_runtime::spawn(summary::summary_engine::force_shutdown_sidecar());
        if tokio::time::timeout(session_end::SIDECAR_BUDGET, h).await.is_err() {
            log::warn!("[session_end] cierre del sidecar excedió el presupuesto");
        }
    });

    let elapsed = started.elapsed();
    if elapsed >= session_end::WINDOWS_SESSION_END_GRACE {
        log::warn!("[session_end] limpieza acotada tardó {} ms", elapsed.as_millis());
    } else {
        log::info!("[session_end] limpieza acotada en {} ms", elapsed.as_millis());
    }
    log::logger().flush();
    logging::telemetry::lifecycle::finish_exit();

    // Restart Manager SIN apagado del sistema: Windows NO mata el proceso y tao
    // quedaría en un loop `Destroyed` que entra en panic al salir de él. Terminar aquí.
    if matches!(se.map(|s| s.kind), Some(session_end::SessionEndKind::CloseApp)) {
        log::info!("[session_end] CloseApp sin apagado: terminando el proceso");
        log::logger().flush();
        app.cleanup_before_exit();
        std::process::exit(0);
    }
}

/// Detiene y guarda la grabación activa antes de salir de la app (graceful shutdown).
///
/// Prioridad: (1) segmento de jornada propio del scheduler → cierre con persistencia
/// nativa a SQLite (`finalize_segment_native`); (2) grabación manual → stop estándar
/// (flush + merge de checkpoints + transcripts.json en disco). Idempotente vía StopGate:
/// si otro actor ya detuvo, ambos caminos son no-op.
///
/// Toda ruta de salida (bandeja, `RunEvent::Exit`, logout, instalación rival) marca
/// PRIMERO la retención de fin de sesión de la jornada (J1, #83): el loop del scheduler
/// sigue haciendo ticks durante la salida y, sin ella, arrancaría una grabación en el
/// hueco o escribiría un rearme. Esa retención nunca suprime el día: se libera en cuanto
/// no hay sesión o al volver a entrar, así un logout+login reanuda la jornada.
pub async fn graceful_shutdown_before_exit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    // Bandera sin lock primero: un timeout del RwLock del servicio nunca la deja en false.
    scheduled_recording::service::mark_session_ending();
    if let Some(state) = app.try_state::<scheduled_recording::commands::ScheduledRecordingState>() {
        let state = state.inner().clone();
        let begun = tokio::time::timeout(std::time::Duration::from_millis(200), async move {
            let service = state.read().await;
            service.begin_session_end().await;
        })
        .await;
        if begun.is_err() {
            log::warn!(
                "begin_session_end: el lock del scheduler no respondió en 200 ms; se sigue con la salida"
            );
        }
    }

    if !is_recording().await {
        return;
    }

    if let Some(state) = app.try_state::<scheduled_recording::commands::ScheduledRecordingState>() {
        let service = state.read().await;
        if service.close_owned_segment_for_exit(app).await {
            log::info!("Segmento de jornada cerrado y guardado antes de salir");
            return;
        }
    }

    log::info!("Salida con grabación manual activa: deteniendo y guardando antes de exit");
    let save_path = app
        .path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join("exit-recording.wav").to_string_lossy().to_string())
        .unwrap_or_else(|| "exit-recording.wav".to_string());
    if let Err(e) = audio::recording_commands::stop_recording_reporting(
        app.clone(),
        audio::recording_commands::RecordingArgs { save_path },
    )
    .await
    {
        log::error!("Stop de grabación en exit falló: {}", e);
    }
}
