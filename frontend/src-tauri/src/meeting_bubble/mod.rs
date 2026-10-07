//! Burbuja de reunión (oct-2026).
//!
//! La señal es **qué app usa el micrófono AHORA** (ConsentStore en Windows,
//! process objects de CoreAudio en macOS >= 14), nunca "procesos abiertos".
//! Por eso NO se reusa `meeting_detector::ProcessMonitor`: detectar procesos
//! abiertos fue justo el bug que obligó a apagar el detector viejo.
//!
//! Este módulo es independiente de `meeting_detector/` (que sigue apagado).
//!
//! Piezas: `classify` (allow-list pura), `tracker` (máquina de estados pura),
//! `signal` (lectura por SO), `ownership` (¿la grabación actual la arrancó la
//! burbuja?), `service` (loop de 2 s con gates, `emit_to("coach-float", …)` y
//! auto-stop) y `commands` (get_state / start / dismiss / keep_recording).

pub mod classify;
pub mod commands;
pub mod ownership;
pub mod service;
pub mod signal;
#[cfg(target_os = "windows")]
mod title_hook_windows;
pub mod tracker;

/// Kill-switch compilado de la burbuja de reunión.
///
/// Independiente de la preferencia `meeting_bubble_enabled` del JSON en disco
/// (como `DETECTOR_KILL_SWITCH`): permite apagar la función sin un release de
/// datos si vuelve a haber falsos positivos. `false` = la burbuja está activa.
pub const MEETING_BUBBLE_KILL_SWITCH: bool = false;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_switch_is_off() {
        assert!(!MEETING_BUBBLE_KILL_SWITCH);
    }
}
