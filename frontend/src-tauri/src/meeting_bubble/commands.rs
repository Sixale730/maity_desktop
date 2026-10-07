//! Comandos de la burbuja de reunión (AC-6). Los registra `lib.rs` (B4).
//!
//! - `meeting_bubble_get_state`: estado actual (el hook del coach-float lo lee
//!   al montar, por si se perdió un `meeting-bubble-state`).
//! - `meeting_bubble_start_recording`: NO arranca la grabación desde Rust. La
//!   pide a main con `WIDGET_REQUEST_START_RECORDING` (igual que el
//!   coach-float), para pasar por `useRecordingStart` (motor listo, modo,
//!   gates). El trigger `meeting_bubble` es el que marca la grabación como
//!   propia (`ownership`) en el embudo de `recording_helpers`.
//! - `meeting_bubble_dismiss`: la X; suprime el aviso solo para esta reunión.
//! - `meeting_bubble_keep_recording`: "Seguir grabando"; la grabación deja de
//!   ser de la burbuja (`owned=false`), así que ya no se auto-detiene.

use log::info;
use tauri::{AppHandle, Emitter, Runtime};

use super::ownership;
use super::service::{self, emit_state};
use super::tracker::BubbleState;
use crate::audio::recording_phase::{self, RecordingPhase};
use crate::events;

/// Payload de `WIDGET_REQUEST_START_RECORDING` que manda la burbuja (claves
/// camelCase, las que lee `RecordingWidgetListener`).
pub fn start_payload(meeting_name: &str) -> serde_json::Value {
    serde_json::json!({
        "trigger": ownership::MEETING_BUBBLE_TRIGGER,
        "meetingName": meeting_name,
    })
}

#[tauri::command]
pub async fn meeting_bubble_get_state() -> Result<BubbleState, String> {
    service::service().state()
}

#[tauri::command]
pub async fn meeting_bubble_start_recording<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if !crate::state::has_session(&app).await {
        return Err("Inicia sesión para grabar la reunión.".to_string());
    }
    if !crate::state::registration_completed(&app).await {
        return Err("Termina tu registro para poder grabar.".to_string());
    }
    if recording_phase::current_phase() != RecordingPhase::Idle {
        return Err("Ya hay una grabación en curso.".to_string());
    }

    let name = service::meeting_name(service::service().last_announced_app());
    app.emit_to("main", events::WIDGET_REQUEST_START_RECORDING, start_payload(&name))
        .map_err(|e| format!("No se pudo pedir la grabación a la ventana principal: {}", e))?;
    info!("meeting_bubble: grabación pedida a main ({})", name);
    service::emit_bubble_action(&app, "start", None).await;
    // El estado no se toca aquí: el tracker pasa a idle al ver la fase Recording.
    Ok(())
}

#[tauri::command]
pub async fn meeting_bubble_dismiss<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if let Some(state) = service::service().dismiss()? {
        emit_state(&app, &state);
        info!("meeting_bubble: aviso descartado por el usuario");
        service::emit_bubble_action(&app, "dismiss", None).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn meeting_bubble_keep_recording<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    ownership::set_owned(false);
    if let Some(state) = service::service().keep_recording()? {
        emit_state(&app, &state);
        service::emit_bubble_action(&app, "keep_recording", None).await;
    }
    info!("meeting_bubble: el usuario sigue grabando; la grabación deja de ser de la burbuja");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_payload_uses_camel_case_and_bubble_trigger() {
        let v = start_payload("Reunión de Zoom");
        assert_eq!(v["trigger"], "meeting_bubble");
        assert_eq!(v["meetingName"], "Reunión de Zoom");
        assert!(v.get("meeting_name").is_none());
        // No debe empezar con "scheduler" (la cola del lote lo marcaría rotation).
        assert!(!v["trigger"].as_str().unwrap().starts_with("scheduler"));
    }
}
