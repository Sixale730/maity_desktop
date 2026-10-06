// audio/transcription/batch/presence.rs
//
// "¿Está la persona frente a la PC?" para el gate del lote en máquinas con
// poca memoria (sep-2026, piloto Dingler: laptops de 8 GB que viven con ~700 MB
// libres → presión `Elevated` casi todo el día → el gate normal difería TODO a
// fin de jornada). El lote es corto (RTF ~0.05-0.07: una hora de audio en ~4
// min con un pico de ~0.8-1.4 GB), así que lo que importa no es CUÁNTA memoria
// hay sino que el pico no caiga mientras alguien usa la máquina.
//
// Ausente = sin teclado/ratón ≥ `AWAY_AFTER` (GetLastInputInfo, sesión
// interactiva) Y sin voz en ningún canal de la grabación en curso ≥
// `AWAY_AFTER` (una llamada con la PC quieta NO es ausencia: el sistema tiene
// voz). Sin grabación activa no hay audio que mirar: basta la entrada.
//
// El silencio se mide con el reloj de AUDIO de la grabación (`session_ms`,
// VoiceActivityStats), comparando la voz acumulada entre despertares del
// planner (tick de 5 min): así no se toca el hilo de audio. Consecuencia: el
// silencio se confirma a partir del segundo despertar sin voz nueva.

use std::sync::Mutex;
use std::time::Duration;

use crate::audio::voice_activity::VoiceActivitySnapshot;

/// Sin entrada ni voz durante esto = la persona no está.
pub(crate) const AWAY_AFTER: Duration = Duration::from_secs(10 * 60);

/// Referencia del último cambio de voz observado por el planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SilenceRef {
    /// Voz acumulada (usuario + interlocutor) en la última observación.
    voiced_total_ms: u64,
    /// `session_ms` cuando la voz acumulada cambió por última vez.
    changed_at_session_ms: u64,
    /// `session_ms` de la última observación (detecta grabación nueva).
    last_session_ms: u64,
}

/// Pura. Avanza la referencia con un snapshot nuevo y devuelve los ms de audio
/// sin voz. Una grabación nueva (el reloj o la voz retroceden) reinicia la
/// referencia; la primera observación no puede afirmar silencio (devuelve 0).
pub(crate) fn observe_silence(prev: Option<SilenceRef>, snap: &VoiceActivitySnapshot) -> (SilenceRef, u64) {
    let total = snap.user_voiced_ms + snap.interlocutor_voiced_ms;
    let fresh = SilenceRef {
        voiced_total_ms: total,
        changed_at_session_ms: snap.session_ms,
        last_session_ms: snap.session_ms,
    };
    let Some(p) = prev else { return (fresh, 0) };
    if snap.session_ms < p.last_session_ms || total != p.voiced_total_ms {
        return (fresh, 0);
    }
    let r = SilenceRef { last_session_ms: snap.session_ms, ..p };
    (r, snap.session_ms.saturating_sub(p.changed_at_session_ms))
}

/// Pura. ¿Ausente? `input_idle = None` (no se pudo leer / no Windows) nunca es
/// ausencia: sin saber si alguien usa la máquina, no se le carga el pico.
///
/// `voice_silence_ms = None` significa "no hay dato de voz". Sin grabación
/// activa eso es lo normal y basta la entrada; CON grabación activa (fase
/// distinta de `Idle`) NO es ausencia: pasa durante el `take()` de una
/// rotación, cuando `RECORDING_MANAGER` está vacío aunque se siga grabando
/// (hotfix 0.2.64) — sin saber si hay voz, no se carga el modelo.
pub(crate) fn is_away(
    input_idle: Option<Duration>,
    voice_silence_ms: Option<u64>,
    recording_active: bool,
) -> bool {
    let away_ms = AWAY_AFTER.as_millis() as u64;
    let input_away = input_idle.is_some_and(|d| d >= AWAY_AFTER);
    let voice_away = voice_silence_ms.map_or(!recording_active, |ms| ms >= away_ms);
    input_away && voice_away
}

static SILENCE: Mutex<Option<SilenceRef>> = Mutex::new(None);

/// Ms de audio sin voz de la grabación en curso; `None` sin grabación activa.
fn voice_silence_ms() -> Option<u64> {
    let snap = {
        let guard = crate::audio::recording_lifecycle::RECORDING_MANAGER.lock().ok()?;
        guard.as_ref()?.get_state().voice_activity().snapshot()
    };
    let mut slot = SILENCE.lock().ok()?;
    let (next, silence) = observe_silence(*slot, &snap);
    *slot = Some(next);
    Some(silence)
}

/// Tiempo desde la última entrada de teclado/ratón de la sesión. `pub(crate)`:
/// además del gate lo consulta el transcriptor entre chunks (aborto por
/// regreso, hotfix 0.2.64).
#[cfg(target_os = "windows")]
pub(crate) fn input_idle() -> Option<Duration> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: estructura local con cbSize correcto; sin punteros retenidos.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return None;
    }
    // Ambos en el mismo reloj de 32 bits: wrapping_sub cubre el desborde de 49.7 días.
    let now = unsafe { GetTickCount() };
    Some(Duration::from_millis(now.wrapping_sub(info.dwTime) as u64))
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn input_idle() -> Option<Duration> {
    None
}

/// Lectura real para el gate del planner. `recording_active` = fase de
/// grabación distinta de `Idle` (la misma lectura que `GateInputs`).
pub(crate) fn user_away(recording_active: bool) -> bool {
    is_away(input_idle(), voice_silence_ms(), recording_active)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(voiced: u64, session: u64) -> VoiceActivitySnapshot {
        VoiceActivitySnapshot { user_voiced_ms: voiced, session_ms: session, ..Default::default() }
    }

    #[test]
    fn la_primera_observacion_no_afirma_silencio() {
        assert_eq!(observe_silence(None, &snap(0, 3_600_000)).1, 0);
    }

    #[test]
    fn sin_voz_nueva_el_silencio_crece_con_el_reloj_de_audio() {
        let (r, _) = observe_silence(None, &snap(5_000, 60_000));
        let (r, s) = observe_silence(Some(r), &snap(5_000, 360_000));
        assert_eq!(s, 300_000);
        let (_, s) = observe_silence(Some(r), &snap(5_000, 660_000));
        assert_eq!(s, 600_000);
    }

    #[test]
    fn voz_nueva_reinicia_el_silencio() {
        let (r, _) = observe_silence(None, &snap(5_000, 60_000));
        let (r, _) = observe_silence(Some(r), &snap(5_000, 360_000));
        let (_, s) = observe_silence(Some(r), &snap(5_400, 660_000));
        assert_eq!(s, 0);
    }

    #[test]
    fn una_grabacion_nueva_reinicia_la_referencia() {
        let (r, _) = observe_silence(None, &snap(5_000, 3_600_000));
        let (_, s) = observe_silence(Some(r), &snap(5_000, 120_000));
        assert_eq!(s, 0, "el reloj retrocedió: es otra grabación");
    }

    #[test]
    fn ausente_exige_entrada_quieta_y_silencio() {
        let ten = AWAY_AFTER;
        let ten_ms = ten.as_millis() as u64;
        assert!(is_away(Some(ten), Some(ten_ms), true));
        assert!(is_away(Some(ten), None, false), "sin grabación basta la entrada");
        assert!(!is_away(Some(ten), Some(ten_ms - 1), true), "llamada con la PC quieta");
        assert!(!is_away(Some(ten - Duration::from_secs(1)), Some(ten_ms), true));
        assert!(!is_away(None, Some(ten_ms), true), "sin poder leer la entrada nunca es ausencia");
        assert!(!is_away(None, None, false), "sin entrada legible, tampoco sin grabación");
    }

    #[test]
    fn grabacion_activa_sin_dato_de_voz_no_es_ausencia() {
        // Durante el `take()` de una rotación `RECORDING_MANAGER` está vacío
        // (voice_silence_ms = None) aunque la fase no sea Idle.
        let ten = AWAY_AFTER;
        assert!(!is_away(Some(ten), None, true), "grabando sin dato de voz: no es ausencia");
        assert!(!is_away(Some(ten * 3), None, true), "ni con la entrada quieta horas");
        assert!(is_away(Some(ten), None, false), "sin grabación sí basta la entrada");
        assert!(
            is_away(Some(ten), Some(ten.as_millis() as u64), true),
            "grabando con silencio medido ≥ 10 min sí es ausencia"
        );
    }
}
