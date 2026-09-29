use crate::events;
use tauri::{
    Emitter,
    menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager, Runtime,
};

#[derive(Debug, Clone)]
pub enum RecordingState {
    Stopped,
    Starting,
    Recording,
    Pausing,
    Paused,
    Resuming,
    Stopping,
}

pub fn create_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    // Start with default menu, will update with actual state after initialization
    // Pass can_record=true initially, will be updated by update_tray_menu immediately
    let menu = build_menu(app, RecordingState::Stopped, true)?;

    let mut tray_builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("Maity")
        .on_menu_event(|app, event| handle_menu_event(app, event.id.as_ref()));

    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    } else {
        log::warn!("No default window icon found for tray, using default");
    }

    tray_builder.build(app)?;

    // Update tray menu with actual recording state after creation
    update_tray_menu(app);

    Ok(())
}

fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, item_id: &str) {
    match item_id {
        "toggle_recording" => toggle_recording_handler(app),
        "pause_recording" => pause_recording_handler(app),
        "resume_recording" => resume_recording_handler(app),
        "stop_recording" => stop_recording_handler(app),
        "open_coach_float" => open_coach_float_handler(app),
        "toggle_recording_widget" => toggle_recording_widget_handler(app),
        "open_window" => focus_main_window(app),
        "settings" => {
            focus_main_window(app);
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.eval("window.location.assign('/settings')");
            }
        }
        "check_updates" => check_updates_handler(app),
        "quit" => {
            // Graceful shutdown: detener y guardar la grabación activa (jornada o manual)
            // antes de salir. Sin esto, salir con grabación viva deja solo checkpoints
            // huérfanos (pérdida de la reunión hasta el próximo recovery manual).
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                // Marcador de ciclo de vida (#83): `app.exit` con `tray_quit` ANTES del
                // stop (el marcador es la fuente de verdad; la fila es best-effort, ≤750 ms).
                let exit_id = match crate::logging::telemetry::lifecycle::begin_exit(Some(
                    crate::logging::telemetry::lifecycle::ExitHint::TrayQuit,
                )) {
                    Some(rec) => {
                        crate::logging::telemetry::lifecycle::emit_exit_row(
                            &app_clone,
                            &rec,
                            crate::logging::telemetry::lifecycle::EXIT_ROW_TIMEOUT,
                        )
                        .await
                    }
                    None => None,
                };
                set_tray_state(&app_clone, RecordingState::Stopping);
                if tokio::time::timeout(
                    std::time::Duration::from_secs(60),
                    crate::graceful_shutdown_before_exit(&app_clone),
                )
                .await
                .is_err()
                {
                    log::warn!("Graceful stop desde tray quit excedió 60s; saliendo igual");
                }
                // Subir la fila `app.exit` DESPUÉS del stop (no retrasa el guardado de
                // la grabación); acotado a 3 s y sin refrescar token.
                if let Some(id) = exit_id {
                    let _ = crate::logging::telemetry::drain::flush_row(
                        &app_clone,
                        id,
                        std::time::Duration::from_secs(3),
                    )
                    .await;
                }
                app_clone.exit(0);
            });
        }
        _ => {}
    }
}
fn toggle_recording_handler<R: Runtime>(app: &AppHandle<R>) {
    focus_main_window(app);
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        if crate::is_recording().await {
            // Immediately show stopping state
            set_tray_state(&app_clone, RecordingState::Stopping);

            log::info!("Tray toggle: Stopping recording...");

            // Generate save path (same as RecordingControls.tsx)
            let data_dir = match app_clone.path().app_data_dir() {
                Ok(dir) => dir,
                Err(e) => {
                    log::error!("Failed to get app data dir: {}", e);
                    update_tray_menu_async(&app_clone).await;
                    return;
                }
            };

            let timestamp = chrono::Local::now().format("%Y-%m-%dT%H-%M-%S").to_string();
            let save_path = data_dir.join(format!("recording-{}.wav", timestamp));

            // Call Rust stop_recording command (like pause/resume pattern).
            // Variante *_reporting: `won` = si ESTE stop adquirió el StopGate. El payload del
            // evento es el flag `callApi`; con `won=false` el frontend omite el guardado y solo
            // resetea la UI (evita la reunión duplicada de la race inversa, issue #56).
            let stop_result = crate::audio::recording_commands::stop_recording_reporting(
                app_clone.clone(),
                crate::audio::recording_commands::RecordingArgs {
                    save_path: save_path.to_string_lossy().to_string(),
                },
            )
            .await;

            // Handle result
            match stop_result {
                Ok(won) => {
                    log::info!("Tray toggle: Recording stopped successfully (won={})", won);

                    // Trigger frontend post-processing via event (works from any page)
                    // (SQLite save, navigation, analytics)
                    if let Err(e) = app_clone.emit(events::RECORDING_STOP_COMPLETE, won) {
                        log::error!("Tray toggle: Failed to emit recording-stop-complete event: {}", e);
                    }
                }
                Err(e) => {
                    log::error!("Tray toggle: Failed to stop recording: {}", e);
                    // Revert tray state on error
                    update_tray_menu_async(&app_clone).await;
                }
            }
        } else {
            // Sin sesión no se graba: la ventana ya quedó enfocada por el
            // focus_main_window del inicio del handler, así que el usuario
            // aterriza en el login. La rama de STOP no se gatea — detener
            // siempre debe ser posible.
            if !crate::state::has_session(&app_clone).await {
                log::info!("Tray toggle: sin sesión — enfocando login en vez de grabar");
                update_tray_menu_async(&app_clone).await;
                return;
            }
            // Gate de registro (#66): la ventana ya quedó enfocada y el
            // AppContent la tiene en /registration; no grabar.
            if !crate::state::registration_completed(&app_clone).await {
                log::info!("Tray toggle: registro incompleto — enfocando la app en vez de grabar");
                update_tray_menu_async(&app_clone).await;
                return;
            }

            // UX-007: Start recording directly via native Rust call, bypassing the
            // webview entirely. The old approach (eval sessionStorage + location.assign)
            // broke when the window was minimized because Chromium suspends JS in
            // off-screen webviews.
            set_tray_state(&app_clone, RecordingState::Starting);
            log::info!("Tray toggle: Starting recording directly via native start_recording_with_meeting_name (no eval)");

            match crate::audio::recording_commands::start_recording_with_meeting_name(
                app_clone.clone(),
                None, // meeting_name: uses default "Meeting DD/MM HH:MM"
                Some("tray".to_string()),
            )
            .await
            {
                Ok(_) => {
                    log::info!("Tray toggle: Recording started successfully (native path)");

                    // Notify frontend so it updates the UI when the window is restored
                    if let Err(e) = app_clone.emit(events::RECORDING_START_COMPLETE, true) {
                        log::warn!("Tray toggle: failed to emit recording-start-complete: {}", e);
                    }

                    // Analytics: notify frontend of tray-triggered start so the dual-emit
                    // to platform_logs captures the correct trigger source.
                    if let Err(e) = app_clone.emit(events::TRAY_RECORDING_STARTED, ()) {
                        log::warn!("Tray toggle: failed to emit tray-recording-started: {}", e);
                    }

                    // Show system notification (best-effort, no-op on failure)
                    let notif_state = app_clone.state::<crate::NotificationManagerState<R>>();
                    if let Err(e) =
                        crate::notifications::commands::show_recording_started_notification(
                            &app_clone,
                            &notif_state,
                            None,
                        )
                        .await
                    {
                        log::warn!("Tray toggle: notification failed: {}", e);
                    }
                }
                Err(e) => {
                    log::error!("Tray toggle: Failed to start recording (native): {}", e);
                    update_tray_menu_async(&app_clone).await;
                }
            }
        }
    });
}

fn pause_recording_handler<R: Runtime>(app: &AppHandle<R>) {
    // Immediately show pausing state
    set_tray_state(app, RecordingState::Pausing);

    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = crate::audio::recording_commands::pause_recording(app_clone.clone()).await {
            log::error!("Failed to pause recording from tray: {}", e);
            // Revert to current state on error
            update_tray_menu_async(&app_clone).await;
        } else {
            log::info!("Recording paused from tray");
            // The pause_recording function will call update_tray_menu, so no need to call it here
        }
    });
}

fn resume_recording_handler<R: Runtime>(app: &AppHandle<R>) {
    // Immediately show resuming state
    set_tray_state(app, RecordingState::Resuming);

    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = crate::audio::recording_commands::resume_recording(app_clone.clone()).await
        {
            log::error!("Failed to resume recording from tray: {}", e);
            // Revert to current state on error
            update_tray_menu_async(&app_clone).await;
        } else {
            log::info!("Recording resumed from tray");
            // The resume_recording function will call update_tray_menu, so no need to call it here
        }
    });
}

fn stop_recording_handler<R: Runtime>(app: &AppHandle<R>) {
    // Immediately show stopping state
    set_tray_state(app, RecordingState::Stopping);

    focus_main_window(app);
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        log::info!("Tray: Stopping recording...");

        // Generate save path (same as RecordingControls.tsx)
        let data_dir = match app_clone.path().app_data_dir() {
            Ok(dir) => dir,
            Err(e) => {
                log::error!("Failed to get app data dir: {}", e);
                update_tray_menu_async(&app_clone).await;
                return;
            }
        };

        let timestamp = chrono::Local::now().format("%Y-%m-%dT%H-%M-%S").to_string();
        let save_path = data_dir.join(format!("recording-{}.wav", timestamp));

        // Call Rust stop_recording command (like pause/resume pattern).
        // Variante *_reporting: `won` = si ESTE stop adquirió el StopGate. El payload del evento
        // es el flag `callApi`; con `won=false` el frontend omite el guardado y solo resetea la
        // UI (evita la reunión duplicada de la race inversa, issue #56).
        let stop_result = crate::audio::recording_commands::stop_recording_reporting(
            app_clone.clone(),
            crate::audio::recording_commands::RecordingArgs {
                save_path: save_path.to_string_lossy().to_string(),
            },
        )
        .await;

        // Handle result
        match stop_result {
            Ok(won) => {
                log::info!("Tray: Recording stopped successfully (won={})", won);

                // Trigger frontend post-processing via event (works from any page)
                // (SQLite save, navigation, analytics)
                if let Err(e) = app_clone.emit(events::RECORDING_STOP_COMPLETE, won) {
                    log::error!("Tray: Failed to emit recording-stop-complete event: {}", e);
                }
            }
            Err(e) => {
                log::error!("Tray: Failed to stop recording: {}", e);
                // Revert tray state on error
                update_tray_menu_async(&app_clone).await;
            }
        }
    });
}

fn open_coach_float_handler<R: Runtime>(app: &AppHandle<R>) {
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = crate::coach::commands::open_floating_coach(app_clone, None).await {
            log::warn!("Tray: Failed to open coach float: {}", e);
        }
    });
}

/// Toggle del coach-float flotante (única ventana flotante de la app):
/// lee preferencia, flippea, persiste y abre/cierra la ventana en
/// consecuencia. Al abrir desde el tray, arranca en modo compact (idle)
/// porque el usuario lo invoca cuando no está grabando.
///
/// NOTA: este handler aún se llama `toggle_recording_widget_handler` y
/// se dispara con el item_id `toggle_recording_widget` por compatibilidad
/// con menús/permisos previos — internamente ya apunta al coach-float.
fn toggle_recording_widget_handler<R: Runtime>(app: &AppHandle<R>) {
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        // Sin sesión el coach-float no existe: no flipear la pref (dejaría el
        // toggle desincronizado) — enfocar el login y salir.
        if !crate::state::has_session(&app_clone).await {
            log::info!("Tray: toggle coach-float sin sesión — enfocando login");
            focus_main_window(&app_clone);
            return;
        }
        let currently_visible =
            crate::coach::commands::coach_float_get_visibility_pref(app_clone.clone()).await;
        let new_visible = !currently_visible;
        if let Err(e) = crate::coach::commands::coach_float_set_visibility_pref(
            app_clone.clone(),
            new_visible,
            Some(true), // start_compact = true (vista idle)
        )
        .await
        {
            log::warn!("Tray: Failed to toggle coach-float: {}", e);
        } else {
            log::info!("Tray: Coach-float toggled to visible={}", new_visible);
            update_tray_menu_async(&app_clone).await;
        }
    });
}

/// También lo usa `store_update.rs` para poner al frente un update OBLIGATORIO al abrir.
pub(crate) fn check_updates_handler<R: Runtime>(app: &AppHandle<R>) {
    focus_main_window(app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.eval(
            "window.dispatchEvent(new CustomEvent('check-updates-from-tray'))"
        );
    }
}

pub fn update_tray_menu<R: Runtime>(app: &AppHandle<R>) {
    // For sync update, spawn async task to get current state
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        // Small delay to ensure recording state has been updated
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        update_tray_menu_async(&app_clone).await;
    });
}

/// UX-002: Build a tooltip string that reflects the current recording state.
/// Visible when the user hovers the tray icon — gives clear feedback even when
/// the main window is minimized/hidden, without needing dynamic icon swapping.
fn tooltip_for_state(state: &RecordingState) -> &'static str {
    match state {
        RecordingState::Stopped => "Maity",
        RecordingState::Starting => "Maity \u{2022} \u{1f504} iniciando grabaci\u{f3}n...",
        RecordingState::Recording => "Maity \u{2022} \u{1f534} GRABANDO",
        RecordingState::Pausing => "Maity \u{2022} \u{23f8} pausando...",
        RecordingState::Paused => "Maity \u{2022} \u{23f8} PAUSADO",
        RecordingState::Resuming => "Maity \u{2022} \u{25b6} reanudando...",
        RecordingState::Stopping => "Maity \u{2022} \u{23f9} deteniendo...",
    }
}

pub fn set_tray_state<R: Runtime>(app: &AppHandle<R>, state: RecordingState) {
    log::info!("Tray: Setting intermediate state: {:?}", state);
    // UX-002: update tooltip too so user gets immediate visual feedback
    let tooltip = tooltip_for_state(&state);
    // During recording state transitions, we assume recording is allowed (we're already recording)
    if let Ok(menu) = build_menu(app, state, true) {
        if let Some(tray) = app.tray_by_id("main-tray") {
            let result = tray.set_menu(Some(menu));
            // UX-002: set_tooltip is best-effort — log on failure but don't break
            if let Err(e) = tray.set_tooltip(Some(tooltip)) {
                log::warn!("Tray: failed to set tooltip: {}", e);
            }
            log::info!("Tray: Intermediate state menu update result: {:?}", result);
        } else {
            log::warn!("Tray: Could not find tray with id 'main-tray'");
        }
    } else {
        log::error!("Tray: Failed to build menu for intermediate state");
    }
}

/// Mapeo directo desde la máquina de fases — elimina la derivación a mano desde
/// dos booleanos. Bonus: el tray ahora refleja Starting/Stopping reales aunque
/// el trigger venga del scheduler o del widget. `Pausing`/`Resuming` siguen
/// siendo feedback UI transitorio vía `set_tray_state`.
async fn get_current_recording_state() -> RecordingState {
    use crate::audio::recording_phase::{current_phase, RecordingPhase};

    let phase = current_phase();
    log::info!("Tray: get_current_recording_state - phase: {:?}", phase);
    match phase {
        RecordingPhase::Idle => RecordingState::Stopped,
        RecordingPhase::Starting => RecordingState::Starting,
        RecordingPhase::Recording => RecordingState::Recording,
        RecordingPhase::Paused => RecordingState::Paused,
        RecordingPhase::Stopping => RecordingState::Stopping,
    }
}

/// Check if recording is allowed based on onboarding status and transcription model availability
/// Returns true if:
/// - Onboarding is complete (user may prefer Whisper later), OR
/// - Parakeet transcription model is ready (downloaded)
async fn check_can_record<R: Runtime>(app: &AppHandle<R>) -> bool {
    // First check if onboarding is complete
    let onboarding_complete = match crate::onboarding::load_onboarding_status(app).await {
        Ok(status) => status.completed,
        Err(e) => {
            log::warn!("Tray: Failed to load onboarding status: {}, assuming complete", e);
            true // Assume complete if we can't check (safe default)
        }
    };

    // If onboarding is complete, always allow recording
    // (user may prefer Whisper or have their own transcription setup)
    if onboarding_complete {
        return true;
    }

    // During onboarding, check if Parakeet transcription model is ready
    match crate::parakeet_engine::commands::parakeet_has_available_models().await {
        Ok(has_models) => has_models,
        Err(e) => {
            log::warn!("Tray: Failed to check Parakeet models: {}, assuming not ready", e);
            false
        }
    }
}

pub async fn update_tray_menu_async<R: Runtime>(app: &AppHandle<R>) {
    log::info!("Tray: update_tray_menu_async called");
    // Get the current recording state
    let recording_state = get_current_recording_state().await;
    log::info!("Tray: Current recording state: {:?}", recording_state);

    // UX-002: tooltip refleja estado actual
    let tooltip = tooltip_for_state(&recording_state);

    // Determine if recording should be allowed
    // Only block recording during incomplete onboarding when no transcription model is ready
    let can_record = check_can_record(app).await;
    log::info!("Tray: can_record: {}", can_record);

    if let Ok(menu) = build_menu(app, recording_state, can_record) {
        if let Some(tray) = app.tray_by_id("main-tray") {
            let result = tray.set_menu(Some(menu));
            // UX-002: set_tooltip best-effort
            if let Err(e) = tray.set_tooltip(Some(tooltip)) {
                log::warn!("Tray: failed to set tooltip: {}", e);
            }
            log::info!("Tray: Menu update result: {:?}", result);
        } else {
            log::warn!("Tray: Could not find tray with id 'main-tray'");
        }
    } else {
        log::error!("Tray: Failed to build menu");
    }
}

fn build_menu<R: Runtime>(
    app: &AppHandle<R>,
    state: RecordingState,
    can_record: bool, // True if recording is allowed (onboarding complete OR transcription model ready)
) -> tauri::Result<tauri::menu::Menu<R>> {
    let mut builder = MenuBuilder::new(app);

    // If recording is not allowed (during onboarding, no transcription model), show disabled message
    if !can_record {
        builder = builder.item(
            &MenuItemBuilder::new("⏳ Downloading transcription model...")
                .enabled(false)
                .build(app)?,
        );
    } else {
        match state {
            RecordingState::Stopped => {
                builder = builder
                    .item(&MenuItemBuilder::with_id("toggle_recording", "Start Recording").build(app)?);
            }
            RecordingState::Starting => {
                builder = builder.item(
                    &MenuItemBuilder::new("🔄 Starting Recording...")
                        .enabled(false)
                        .build(app)?,
                );
            }
            RecordingState::Recording => {
                builder = builder
                    .item(&MenuItemBuilder::with_id("pause_recording", "⏸ Pause Recording").build(app)?)
                    .item(&MenuItemBuilder::with_id("stop_recording", "⏹ Stop Recording").build(app)?)
                    .item(&MenuItemBuilder::with_id("open_coach_float", "🎙 Abrir Coach Flotante").build(app)?);
            }
            RecordingState::Pausing => {
                builder = builder
                    .item(
                        &MenuItemBuilder::new("⏸ Pausing...")
                            .enabled(false)
                            .build(app)?,
                    )
                    .item(&MenuItemBuilder::with_id("stop_recording", "⏹ Stop Recording").build(app)?);
            }
            RecordingState::Paused => {
                builder = builder
                    .item(
                        &MenuItemBuilder::with_id("resume_recording", "▶ Resume Recording")
                            .build(app)?,
                    )
                    .item(&MenuItemBuilder::with_id("stop_recording", "⏹ Stop Recording").build(app)?)
                    .item(&MenuItemBuilder::with_id("open_coach_float", "🎙 Abrir Coach Flotante").build(app)?);
            }
            RecordingState::Resuming => {
                builder = builder
                    .item(
                        &MenuItemBuilder::new("▶ Resuming...")
                            .enabled(false)
                            .build(app)?,
                    )
                    .item(&MenuItemBuilder::with_id("stop_recording", "⏹ Stop Recording").build(app)?);
            }
            RecordingState::Stopping => {
                builder = builder.item(
                    &MenuItemBuilder::new("⏹ Stopping...")
                        .enabled(false)
                        .build(app)?,
                );
            }
        }
    }

    builder
        .item(&PredefinedMenuItem::separator(app)?)
        .item(&MenuItemBuilder::with_id("open_window", "Open Main Window").build(app)?)
        .item(
            &MenuItemBuilder::with_id(
                "toggle_recording_widget",
                "🎙 Mostrar/Ocultar coach flotante",
            )
            .build(app)?,
        )
        .item(&MenuItemBuilder::with_id("settings", "Settings").build(app)?)
        .item(&MenuItemBuilder::with_id("check_updates", "Check for Updates").build(app)?)
        .item(&PredefinedMenuItem::separator(app)?)
        .item(&MenuItemBuilder::with_id("quit", "Quit").build(app)?)
        .build()
}

fn focus_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        let _ = window.eval("window.focus()");
    } else {
        log::warn!("Could not find main window");
    }
}
