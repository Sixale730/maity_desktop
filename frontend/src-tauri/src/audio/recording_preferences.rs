use log::{info, warn};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

use anyhow::Result;
#[cfg(target_os = "macos")]
use log::error;

#[cfg(target_os = "macos")]
use crate::audio::capture::AudioCaptureBackend;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RecordingPreferences {
    pub save_folder: PathBuf,
    pub auto_save: bool,
    pub file_format: String,
    #[serde(default)]
    pub preferred_mic_device: Option<String>,
    #[serde(default)]
    pub preferred_system_device: Option<String>,
    #[cfg(target_os = "macos")]
    #[serde(default)]
    pub system_audio_backend: Option<String>,
    /// Gain multiplier for system audio (0.5 – 3.0, default 1.5).
    /// Higher values boost the captured system audio without changing OS volume.
    #[serde(default = "default_system_audio_gain")]
    pub system_audio_gain: f32,
    /// Días que se conserva el `audio.mp4` de una reunión ya sincronizada Y
    /// analizada antes de que `audio::audio_retention` lo libere. `0` = nunca
    /// borrar. Lo consume `audio_retention::sweep_once` vía
    /// `effective_retention_days`, que además impone un mínimo de 1 día.
    ///
    /// Vive AQUÍ y no en un store propio porque `RecordingSettings.tsx` ya
    /// cablea `get_recording_preferences`/`set_recording_preferences`: un store
    /// nuevo serían dos comandos más y una segunda fuente de verdad para el
    /// mismo panel. `#[serde(default = ...)]` es lo que hace el campo aditivo
    /// sobre los `recording_preferences.json` ya escritos (mismo patrón que
    /// `system_audio_gain`).
    #[serde(default = "default_audio_retention_days")]
    pub audio_retention_days: u32,
    /// Modo de transcripción (migración a lote, F3): `"streaming"` = en vivo
    /// durante la grabación (pipeline histórico); `"batch"` = solo checkpoints
    /// durante la grabación y transcripción por lote al cerrar el segmento
    /// (planner de `transcription/batch/`). Default `"batch"` desde F6; el
    /// toggle de UI (solo admins) llegó en F4 y hoy está oculto por
    /// `LIVE_TRANSCRIPTION_KILL_SWITCH`. Aditivo con `#[serde(default)]` como
    /// todo campo nuevo de este struct.
    #[serde(default = "default_transcription_mode")]
    pub transcription_mode: String,
    /// Burbuja de reunión (mic en uso): si `true`, el coach-float se expande al
    /// detectar que una app de llamadas usa el micrófono y ofrece grabar.
    /// ON por defecto; un JSON viejo sin el campo toma `true` (aditivo).
    /// Independiente del kill-switch compilado `MEETING_BUBBLE_KILL_SWITCH`.
    #[serde(default = "default_meeting_bubble_enabled")]
    pub meeting_bubble_enabled: bool,
}

fn default_meeting_bubble_enabled() -> bool {
    true
}

/// Kill-switch de la transcripción EN VIVO (2026-09-29, decisión de producto;
/// patrón de `meeting_detector::DETECTOR_KILL_SWITCH`).
///
/// Con `true`, TODA grabación (botón, tray, jornada, rotación) va por lote
/// para TODOS los usuarios, admins incluidos, sin importar lo que diga
/// `transcription_mode` en el JSON persistido — cambiar sólo el default no
/// basta: `set_recording_preferences` reescribe el objeto entero en cada
/// guardado, así que casi todos los usuarios ya tienen `"streaming"` escrito.
/// También ignora `auto_save=false`: el lote transcribe desde los checkpoints,
/// así que el audio se guarda siempre (`initialize_recording` lo fuerza) y la
/// retención (`audio_retention`) lo libera como a cualquier otro. La preferencia
/// guardada NO se reescribe: al apagar el switch cada usuario recupera la suya.
///
/// El pipeline streaming se conserva intacto detrás de este const. Reactivarlo
/// = `false` aquí Y en `LIVE_TRANSCRIPTION_DISABLED` de
/// `frontend/src/lib/transcriptionMode.ts` (el guard
/// `transcriptionMode.fitness.test.ts` exige que coincidan).
pub const LIVE_TRANSCRIPTION_KILL_SWITCH: bool = true;

fn default_transcription_mode() -> String {
    "batch".to_string()
}

/// Política pura del modo efectivo, parametrizada por el kill-switch para que
/// los tests cubran ambos valores. Sin el switch: lote sólo si la preferencia
/// dice `batch` Y hay `auto_save` (sin checkpoints no hay qué transcribir
/// después); cualquier otro valor cae a streaming.
fn resolve_effective_mode(live_disabled: bool, mode: &str, auto_save: bool) -> TranscriptionMode {
    TranscriptionMode::from_flag(live_disabled || (auto_save && mode == "batch"))
}

/// ¿La grabación que arranca va por lote? Política pura de
/// `recording_helpers::initialize_recording` (el embudo de todos los
/// arranques). `prefs` es `None` si no se pudieron leer: con el switch sigue
/// siendo lote (no existe otro modo); sin él cae a streaming, el histórico.
fn session_is_batch_with(
    live_disabled: bool,
    prefs: Option<&RecordingPreferences>,
    auto_save: bool,
) -> bool {
    live_disabled || (auto_save && prefs.is_some_and(|p| p.transcription_mode == "batch"))
}

/// Ver `session_is_batch_with`; usa el kill-switch vigente.
pub fn session_is_batch(prefs: Option<&RecordingPreferences>, auto_save: bool) -> bool {
    session_is_batch_with(LIVE_TRANSCRIPTION_KILL_SWITCH, prefs, auto_save)
}

/// Modo de transcripción EFECTIVO de una grabación (F5 de la migración a lote).
///
/// Es el tipo que viaja por `RecordingState` (sellado por sesión en
/// `initialize_recording`) y del que el coach deriva su fuente
/// (`coach::CoachSource::from_recording`): `Streaming` = coach por transcript
/// (pipeline histórico); `Batch` = coach por heurísticos de audio, sin LLM ni
/// sidecar. Los strings `as_str()` son el contrato con el frontend
/// (`recording-stopped.transcription_mode`, `get_recording_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptionMode {
    Streaming,
    Batch,
}

impl TranscriptionMode {
    /// Desde el booleano `batch_mode` que calcula `initialize_recording`
    /// (`session_is_batch`).
    pub fn from_flag(batch: bool) -> Self {
        if batch {
            Self::Batch
        } else {
            Self::Streaming
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Batch => "batch",
        }
    }
}

impl RecordingPreferences {
    /// ¿La preferencia pide lote? Con `LIVE_TRANSCRIPTION_KILL_SWITCH` siempre
    /// `true`; sin él, cualquier valor distinto de `"batch"` cae a streaming.
    pub fn is_batch_mode(&self) -> bool {
        LIVE_TRANSCRIPTION_KILL_SWITCH || self.transcription_mode == "batch"
    }

    /// Modo EFECTIVO con el que arrancaría una grabación ahora mismo: espejo
    /// exacto de la regla de `recording_helpers::initialize_recording`
    /// (`session_is_batch`). Con el kill-switch es siempre `Batch`; sin él,
    /// sin `auto_save` no hay checkpoints y la combinación cae a streaming.
    /// Lo consumen el warmup del sidecar (`lib.rs`), la precarga del STT
    /// (`engine::warm_skipped_by_batch`) y el fallback del scheduler.
    pub fn effective_mode(&self) -> TranscriptionMode {
        self.effective_mode_with(LIVE_TRANSCRIPTION_KILL_SWITCH)
    }

    /// `effective_mode` con el kill-switch como parámetro: lo usan las
    /// políticas puras de otros módulos para tabular ambos valores en tests.
    pub(crate) fn effective_mode_with(&self, live_disabled: bool) -> TranscriptionMode {
        resolve_effective_mode(live_disabled, &self.transcription_mode, self.auto_save)
    }
}

fn default_system_audio_gain() -> f32 {
    1.5
}

/// 30 días: cubre de sobra la ventana en la que alguien todavía abre la carpeta
/// de una reunión desde el Explorador (único consumidor real del audio: no hay
/// reproductor in-app — `useAudioPlayer.ts` es un hook huérfano sin un solo
/// importador).
fn default_audio_retention_days() -> u32 {
    30
}

impl Default for RecordingPreferences {
    fn default() -> Self {
        Self {
            save_folder: get_default_recordings_folder(),
            auto_save: true,
            file_format: "mp4".to_string(),
            preferred_mic_device: None,
            preferred_system_device: None,
            #[cfg(target_os = "macos")]
            system_audio_backend: Some("coreaudio".to_string()),
            system_audio_gain: default_system_audio_gain(),
            audio_retention_days: default_audio_retention_days(),
            transcription_mode: default_transcription_mode(),
            meeting_bubble_enabled: default_meeting_bubble_enabled(),
        }
    }
}

/// Resolve the recordings folder name inside a base directory, preserving
/// backward compatibility with the legacy `meetily-recordings` folder.
///
/// New installs use `maity-recordings`. Existing users who relied on the
/// default location (legacy `meetily-recordings`) keep seeing their previous
/// recordings: if the legacy folder exists and the new one does not yet, we
/// return the legacy path so nothing appears to be lost after the rebrand.
fn resolve_recordings_folder(base: PathBuf) -> PathBuf {
    let new_path = base.join("maity-recordings");
    let legacy_path = base.join("meetily-recordings");

    if !new_path.exists() && legacy_path.exists() {
        info!(
            "Using legacy recordings folder for backward compatibility: {:?}",
            legacy_path
        );
        return legacy_path;
    }

    new_path
}

/// Get the default recordings folder based on platform
pub fn get_default_recordings_folder() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        // Windows: %USERPROFILE%\Music\maity-recordings
        let base = dirs::audio_dir()
            .or_else(dirs::document_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        resolve_recordings_folder(base)
    }

    #[cfg(target_os = "macos")]
    {
        // macOS: ~/Movies/maity-recordings
        let base = dirs::video_dir()
            .or_else(dirs::document_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        resolve_recordings_folder(base)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        // Linux/Others: ~/Documents/maity-recordings
        let base = dirs::document_dir().unwrap_or_else(|| PathBuf::from("."));
        resolve_recordings_folder(base)
    }
}

/// Ensure the recordings directory exists
pub fn ensure_recordings_directory(path: &PathBuf) -> Result<()> {
    if !path.exists() {
        std::fs::create_dir_all(path)?;
        info!("Created recordings directory: {:?}", path);
    }
    Ok(())
}

/// Generate a unique filename for a recording
pub fn generate_recording_filename(format: &str) -> String {
    let now = chrono::Utc::now();
    let timestamp = now.format("%Y%m%d_%H%M%S");
    format!("recording_{}.{}", timestamp, format)
}

/// Load recording preferences from store
pub async fn load_recording_preferences<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<RecordingPreferences> {
    // Try to load from Tauri store
    let store = match app.store("recording_preferences.json") {
        Ok(store) => store,
        Err(e) => {
            warn!("Failed to access store: {}, using defaults", e);
            return Ok(RecordingPreferences::default());
        }
    };

    // Try to get the preferences from store
    let prefs = if let Some(value) = store.get("preferences") {
        match serde_json::from_value::<RecordingPreferences>(value.clone()) {
            #[allow(unused_mut)]  // mut needed on macOS for system_audio_backend update
            Ok(mut p) => {
                info!("Loaded recording preferences from store");
                // Update macOS backend to current value if needed
                #[cfg(target_os = "macos")]
                {
                    let backend = crate::audio::capture::get_current_backend();
                    p.system_audio_backend = Some(backend.to_string());
                }
                p
            }
            Err(e) => {
                warn!("Failed to deserialize preferences: {}, using defaults", e);
                RecordingPreferences::default()
            }
        }
    } else {
        info!("No stored preferences found, using defaults");
        RecordingPreferences::default()
    };

    info!("Loaded recording preferences: save_folder={:?}, auto_save={}, format={}, mic={:?}, system={:?}",
          prefs.save_folder, prefs.auto_save, prefs.file_format,
          prefs.preferred_mic_device, prefs.preferred_system_device);
    Ok(prefs)
}

/// Save recording preferences to store
pub async fn save_recording_preferences<R: Runtime>(
    app: &AppHandle<R>,
    preferences: &RecordingPreferences,
) -> Result<()> {
    info!("Saving recording preferences: save_folder={:?}, auto_save={}, format={}, mic={:?}, system={:?}",
          preferences.save_folder, preferences.auto_save, preferences.file_format,
          preferences.preferred_mic_device, preferences.preferred_system_device);

    // Get or create store
    let store = app
        .store("recording_preferences.json")
        .map_err(|e| anyhow::anyhow!("Failed to access store: {}", e))?;

    // Serialize preferences to JSON value
    let prefs_value = serde_json::to_value(preferences)
        .map_err(|e| anyhow::anyhow!("Failed to serialize preferences: {}", e))?;

    // Save to store
    store.set("preferences", prefs_value);

    // Persist to disk
    store
        .save()
        .map_err(|e| anyhow::anyhow!("Failed to save store to disk: {}", e))?;

    info!("Successfully persisted recording preferences to disk");

    // Save backend preference to global config
    #[cfg(target_os = "macos")]
    if let Some(backend_str) = &preferences.system_audio_backend {
        if let Some(backend) = AudioCaptureBackend::from_string(backend_str) {
            info!("Setting audio capture backend to: {:?}", backend);
            crate::audio::capture::set_current_backend(backend);
        }
    }

    // Ensure the directory exists
    ensure_recordings_directory(&preferences.save_folder)?;

    Ok(())
}

/// Tauri commands for recording preferences
#[tauri::command]
pub async fn get_recording_preferences<R: Runtime>(
    app: AppHandle<R>,
) -> Result<RecordingPreferences, String> {
    load_recording_preferences(&app)
        .await
        .map_err(|e| format!("Failed to load recording preferences: {}", e))
}

#[tauri::command]
pub async fn set_recording_preferences<R: Runtime>(
    app: AppHandle<R>,
    preferences: RecordingPreferences,
) -> Result<(), String> {
    save_recording_preferences(&app, &preferences)
        .await
        .map_err(|e| format!("Failed to save recording preferences: {}", e))
}

#[tauri::command]
pub async fn get_default_recordings_folder_path() -> Result<String, String> {
    let path = get_default_recordings_folder();
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn open_recordings_folder<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let preferences = load_recording_preferences(&app)
        .await
        .map_err(|e| format!("Failed to load preferences: {}", e))?;

    // Ensure directory exists before trying to open it
    ensure_recordings_directory(&preferences.save_folder)
        .map_err(|e| format!("Failed to create directory: {}", e))?;

    let folder_path = preferences.save_folder.to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&folder_path)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&folder_path)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&folder_path)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }

    info!("Opened recordings folder: {}", folder_path);
    Ok(())
}

#[tauri::command]
pub async fn select_recording_folder<R: Runtime>(
    _app: AppHandle<R>,
) -> Result<Option<String>, String> {
    // Use Tauri's dialog to select folder
    // For now, return None - this would need to be implemented with tauri-plugin-dialog
    // when it's available in the Cargo.toml
    warn!("Folder selection not yet implemented - using dialog plugin");
    Ok(None)
}

// Backend selection commands

/// Get available audio capture backends for the current platform
#[tauri::command]
pub async fn get_available_audio_backends() -> Result<Vec<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let backends = crate::audio::capture::get_available_backends();
        Ok(backends.iter().map(|b| b.to_string()).collect())
    }

    #[cfg(not(target_os = "macos"))]
    {
        // Only ScreenCaptureKit available on non-macOS
        Ok(vec!["screencapturekit".to_string()])
    }
}

/// Get current audio capture backend
#[tauri::command]
pub async fn get_current_audio_backend() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let backend = crate::audio::capture::get_current_backend();
        Ok(backend.to_string())
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok("screencapturekit".to_string())
    }
}

/// Set audio capture backend
#[tauri::command]
pub async fn set_audio_backend(backend: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use crate::audio::capture::AudioCaptureBackend;
        use crate::audio::permissions::{
            check_screen_recording_permission, request_screen_recording_permission,
        };

        let backend_enum = AudioCaptureBackend::from_string(&backend)
            .ok_or_else(|| format!("Invalid backend: {}", backend))?;

        // If switching to Core Audio, log information about Audio Capture permission
        if backend_enum == AudioCaptureBackend::CoreAudio {
            info!("🔐 Core Audio backend requires Audio Capture permission (macOS 14.4+)");
            info!("📍 Permission dialog will appear automatically when recording starts");

            // Check if permission is already granted (this is informational only)
            if !check_screen_recording_permission() {
                warn!("⚠️  Audio Capture permission may not be granted");

                // Attempt to open System Settings (opens System Settings)
                if let Err(e) = request_screen_recording_permission() {
                    error!("Failed to open System Settings: {}", e);
                }

                return Err(
                    "Core Audio requires Audio Capture permission. \
                    The permission dialog will appear when you start recording. \
                    If already denied, enable it in System Settings → Privacy & Security → Audio Capture, \
                    then restart the app.".to_string()
                );
            }

            info!(
                "✅ Core Audio backend selected - permission check will occur at recording start"
            );
        }

        info!("Setting audio backend to: {:?}", backend_enum);
        crate::audio::capture::set_current_backend(backend_enum);
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        if backend != "screencapturekit" {
            return Err(format!(
                "Backend {} not available on this platform",
                backend
            ));
        }
        Ok(())
    }
}

/// Get backend information (name and description)
#[derive(Serialize)]
pub struct BackendInfo {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[tauri::command]
pub async fn get_audio_backend_info() -> Result<Vec<BackendInfo>, String> {
    #[cfg(target_os = "macos")]
    {
        use crate::audio::capture::AudioCaptureBackend;

        let backends = vec![
            BackendInfo {
                id: AudioCaptureBackend::ScreenCaptureKit.to_string(),
                name: AudioCaptureBackend::ScreenCaptureKit.name().to_string(),
                description: AudioCaptureBackend::ScreenCaptureKit
                    .description()
                    .to_string(),
            },
            BackendInfo {
                id: AudioCaptureBackend::CoreAudio.to_string(),
                name: AudioCaptureBackend::CoreAudio.name().to_string(),
                description: AudioCaptureBackend::CoreAudio.description().to_string(),
            },
        ];
        Ok(backends)
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(vec![BackendInfo {
            id: "screencapturekit".to_string(),
            name: "ScreenCaptureKit".to_string(),
            description: "Default system audio capture".to_string(),
        }])
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(mode: &str, auto_save: bool) -> RecordingPreferences {
        RecordingPreferences {
            transcription_mode: mode.to_string(),
            auto_save,
            ..RecordingPreferences::default()
        }
    }

    /// Tabla switch × modo × auto_save de la política pura del modo efectivo.
    #[test]
    fn modo_efectivo_por_switch_modo_y_auto_save() {
        use TranscriptionMode::{Batch, Streaming};
        let cases: [(&str, bool, &str, bool, TranscriptionMode); 8] = [
            ("switch: streaming persistido → lote", true, "streaming", true, Batch),
            ("switch: lote sin auto_save → lote (se fuerza el guardado)", true, "batch", false, Batch),
            ("switch: modo desconocido → lote", true, "lo-que-sea", false, Batch),
            ("switch: lote → lote", true, "batch", true, Batch),
            ("sin switch: lote con auto_save → lote", false, "batch", true, Batch),
            ("sin switch: lote sin auto_save cae a streaming", false, "batch", false, Streaming),
            ("sin switch: streaming → streaming", false, "streaming", true, Streaming),
            ("sin switch: modo desconocido cae a streaming", false, "lo-que-sea", true, Streaming),
        ];
        for (name, live_disabled, mode, auto_save, expected) in cases {
            assert_eq!(resolve_effective_mode(live_disabled, mode, auto_save), expected, "{}", name);
        }
    }

    /// El embudo de arranque: con el switch es lote aunque las prefs no se
    /// puedan leer o digan streaming; sin él, el comportamiento histórico.
    #[test]
    fn sesion_en_lote_por_switch_y_prefs() {
        let streaming = prefs("streaming", true);
        let batch = prefs("batch", true);
        assert!(session_is_batch_with(true, None, true), "prefs ilegibles con switch → lote");
        assert!(session_is_batch_with(true, Some(&streaming), false), "streaming + sin auto_save con switch → lote");
        assert!(!session_is_batch_with(false, None, true), "prefs ilegibles sin switch → streaming");
        assert!(!session_is_batch_with(false, Some(&batch), false), "lote sin auto_save sin switch → streaming");
        assert!(session_is_batch_with(false, Some(&batch), true));
        assert!(!session_is_batch_with(false, Some(&streaming), true));
    }

    /// Las funciones públicas usan el switch vigente: mientras esté activo,
    /// ninguna combinación persistida puede volver a streaming.
    #[test]
    fn api_publica_respeta_el_switch_vigente() {
        let p = prefs("streaming", false);
        assert_eq!(p.is_batch_mode(), LIVE_TRANSCRIPTION_KILL_SWITCH);
        assert_eq!(p.effective_mode() == TranscriptionMode::Batch, LIVE_TRANSCRIPTION_KILL_SWITCH);
        assert_eq!(session_is_batch(None, false), LIVE_TRANSCRIPTION_KILL_SWITCH);
    }

    /// El default del campo es lote (flip de F6): un JSON sin el campo lo toma.
    #[test]
    fn default_de_transcription_mode_es_lote() {
        assert_eq!(RecordingPreferences::default().transcription_mode, "batch");
        let p: RecordingPreferences = serde_json::from_value(serde_json::json!({
            "save_folder": "/tmp",
            "auto_save": true,
            "file_format": "mp4",
        }))
        .expect("prefs mínimas");
        assert_eq!(p.transcription_mode, "batch");
    }

    /// Aditivo: un JSON viejo sin el campo deserializa a `true`; un `false`
    /// explícito se conserva.
    #[test]
    fn meeting_bubble_enabled_default_true_y_conserva_false() {
        assert!(RecordingPreferences::default().meeting_bubble_enabled);
        let viejo: RecordingPreferences = serde_json::from_value(serde_json::json!({
            "save_folder": "/tmp",
            "auto_save": true,
            "file_format": "mp4",
        }))
        .expect("prefs viejas sin el campo");
        assert!(viejo.meeting_bubble_enabled);
        let apagado: RecordingPreferences = serde_json::from_value(serde_json::json!({
            "save_folder": "/tmp",
            "auto_save": true,
            "file_format": "mp4",
            "meeting_bubble_enabled": false,
        }))
        .expect("prefs con false");
        assert!(!apagado.meeting_bubble_enabled);
    }
}
