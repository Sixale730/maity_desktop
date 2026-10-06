//! Propiedad de la grabación actual (AC-7).
//!
//! La burbuja SOLO puede auto-detener una grabación que ELLA arrancó. Nunca
//! una de jornada, del tray ni un arranque manual: ante la duda, `owned=false`.
//!
//! Quién escribe:
//! - `audio::recording_helpers::initialize_recording` (el embudo común de
//!   todos los arranques) fija el valor en TODO arranque exitoso con
//!   [`owned_by_trigger`]: `true` solo si el trigger es exactamente
//!   [`MEETING_BUBBLE_TRIGGER`]. Así cualquier otro origen pisa un `true`
//!   viejo con `false`.
//! - El servicio de la burbuja lo baja a `false` al ver la fase `Idle`, y el
//!   comando "Seguir grabando" también (la grabación deja de ser suya).
//!
//! Es un `AtomicBool` y no estado del tracker porque lo escribe el embudo de
//! grabación (otro hilo, sin acceso al servicio) y lo lee el loop del servicio.

use std::sync::atomic::{AtomicBool, Ordering};

/// Trigger con el que la burbuja pide el arranque a main
/// (`WIDGET_REQUEST_START_RECORDING` → `useRecordingStart` →
/// `start_recording_with_devices_and_meeting`). NO debe empezar con
/// `scheduler`: el `trigger_kind` de la cola del lote quedaría en `rotation` y
/// aplicaría `MIN_SEGMENT_WORDS` a una grabación que el usuario pidió.
pub const MEETING_BUBBLE_TRIGGER: &str = "meeting_bubble";

/// Bandera atómica de propiedad. Tipo propio para poder probarla con
/// instancias locales sin compartir el estático global entre tests paralelos.
pub struct OwnershipFlag(AtomicBool);

impl OwnershipFlag {
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    pub fn set(&self, owned: bool) {
        self.0.store(owned, Ordering::SeqCst);
    }

    pub fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Default for OwnershipFlag {
    fn default() -> Self {
        Self::new()
    }
}

/// Propiedad de la grabación del proceso. Nace en `false`.
static OWNED: OwnershipFlag = OwnershipFlag::new();

/// ¿La grabación que arranca con este trigger es de la burbuja?
/// Igualdad exacta: `None`, `"manual"`, `"scheduler…"`, `"tray"` o cualquier
/// variante (`"meeting_bubble_x"`, mayúsculas) dan `false`.
pub fn owned_by_trigger(trigger: Option<&str>) -> bool {
    trigger == Some(MEETING_BUBBLE_TRIGGER)
}

/// Fija la propiedad de la grabación actual.
pub fn set_owned(owned: bool) {
    OWNED.set(owned);
}

/// ¿La grabación actual la arrancó la burbuja?
pub fn is_owned() -> bool {
    OWNED.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_bandera_nace_en_false() {
        let flag = OwnershipFlag::new();
        assert!(!flag.get());
        assert!(!OwnershipFlag::default().get());
    }

    #[test]
    fn set_y_get_son_simetricos() {
        let flag = OwnershipFlag::new();
        flag.set(true);
        assert!(flag.get());
        flag.set(false);
        assert!(!flag.get());
    }

    #[test]
    fn solo_el_trigger_exacto_de_la_burbuja_es_propio() {
        assert!(owned_by_trigger(Some("meeting_bubble")));
        assert!(owned_by_trigger(Some(MEETING_BUBBLE_TRIGGER)));
    }

    #[test]
    fn jornada_tray_manual_y_sin_trigger_no_son_propios() {
        for t in [
            None,
            Some("manual"),
            Some("scheduler"),
            Some("scheduler:rotation"),
            Some("tray"),
            Some("command"),
            Some(""),
            Some("Meeting_Bubble"),
            Some("meeting_bubble_extra"),
            Some(" meeting_bubble"),
        ] {
            assert!(!owned_by_trigger(t), "{:?} no debe ser propio de la burbuja", t);
        }
    }

    #[test]
    fn el_trigger_de_la_burbuja_no_empieza_con_scheduler() {
        // Si empezara con "scheduler", la cola del lote lo marcaría "rotation".
        assert!(!MEETING_BUBBLE_TRIGGER.starts_with("scheduler"));
    }

    /// Único test que toca el estático global (los demás usan instancias
    /// locales), así no compite con otros tests en paralelo.
    #[test]
    fn el_global_sigue_al_ultimo_arranque() {
        set_owned(owned_by_trigger(Some(MEETING_BUBBLE_TRIGGER)));
        assert!(is_owned());
        // Un arranque de jornada después pisa el true viejo.
        set_owned(owned_by_trigger(Some("scheduler")));
        assert!(!is_owned());
        set_owned(true);
        set_owned(false);
        assert!(!is_owned());
    }
}
