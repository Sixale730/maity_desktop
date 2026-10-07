//! Máquina de estados pura de la burbuja de reunión (sin E/S, `now` inyectado).
//!
//! Recibe las fuentes activas (apps con el micrófono en uso) en cada lectura y
//! decide qué debe mostrar la burbuja: anuncio único por sesión de reunión,
//! confirmación si ya se graba, aviso de fin con gracia y auto-stop SOLO de la
//! grabación que arrancó la propia burbuja (`owned`).

use serde::Serialize;

use super::classify::MeetingApp;
use crate::audio::recording_phase::RecordingPhase;

/// Lecturas consecutivas con fuente activa para confirmar una reunión de
/// escritorio (el mic en uso parpadea al abrir/cerrar la llamada).
pub const START_CONFIRM_TICKS: u32 = 2;
/// Un título de navegador con código de sala no parpadea: basta una lectura
/// (paridad con Wispr, que la anuncia en cuanto entras a la sala de espera).
pub const BROWSER_CONFIRM_TICKS: u32 = 1;
/// Ausencia continua de fuente que termina la sesión de reunión.
pub const SESSION_END_GRACE_MS: i64 = 60_000;
/// Ausencia que termina una sesión de navegador SIN grabación propia: al
/// re-entrar a la sala (misma pestaña) se vuelve a anunciar. Costo aceptado:
/// volver de otra pestaña tras ≥ 5 s también la muestra (se encoge sola).
pub const BROWSER_SESSION_END_MS: i64 = 5_000;
/// Tiempo que el aviso `detected` espera antes de encogerse.
pub const DETECTED_TIMEOUT_MS: i64 = 30_000;
/// Tiempo que se muestra "Grabando esta reunión".
pub const CONFIRM_SHOW_MS: i64 = 3_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Desktop,
    Browser,
}

impl SourceKind {
    fn as_str(&self) -> &'static str {
        match self {
            SourceKind::Desktop => "desktop",
            SourceKind::Browser => "browser",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub app: MeetingApp,
    pub kind: SourceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BubblePhase {
    Idle,
    Detected,
    RecordingConfirm,
    Ending,
}

/// Contrato del evento `meeting-bubble-state` y de `meeting_bubble_get_state`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BubbleState {
    pub phase: BubblePhase,
    pub app: Option<String>,
    pub source: Option<String>,
    pub ends_at_ms: Option<i64>,
    pub seq: u64,
}

impl BubbleState {
    fn idle() -> Self {
        Self {
            phase: BubblePhase::Idle,
            app: None,
            source: None,
            ends_at_ms: None,
            seq: 0,
        }
    }

    /// Igualdad ignorando `seq`.
    fn same_view(&self, other: &BubbleState) -> bool {
        self.phase == other.phase
            && self.app == other.app
            && self.source == other.source
            && self.ends_at_ms == other.ends_at_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnounceKind {
    Offered,
    Confirm,
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackerAction {
    Announced {
        app: MeetingApp,
        kind: SourceKind,
        bubble: AnnounceKind,
    },
    Timeout {
        app: MeetingApp,
    },
    AutoStop {
        app: MeetingApp,
    },
    SessionEnded {
        app: MeetingApp,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TickOutput {
    pub changed: bool,
    pub actions: Vec<TrackerAction>,
}

#[derive(Debug, Clone, Copy)]
struct Session {
    app: MeetingApp,
    kind: SourceKind,
    announced: bool,
    absent_since: Option<i64>,
}

#[derive(Debug)]
pub struct Tracker {
    state: BubbleState,
    consecutive: u32,
    session: Option<Session>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Desktop sobre Browser; a igual tipo, la primera en el orden recibido.
fn pick_source(sources: &[Source]) -> Option<Source> {
    sources
        .iter()
        .find(|s| s.kind == SourceKind::Desktop)
        .or_else(|| sources.first())
        .copied()
}

/// Lecturas consecutivas que pide cada tipo de fuente antes de anunciar.
fn confirm_ticks(kind: SourceKind) -> u32 {
    match kind {
        SourceKind::Desktop => START_CONFIRM_TICKS,
        SourceKind::Browser => BROWSER_CONFIRM_TICKS,
    }
}

impl Tracker {
    pub fn new() -> Self {
        Self {
            state: BubbleState::idle(),
            consecutive: 0,
            session: None,
        }
    }

    pub fn state(&self) -> &BubbleState {
        &self.state
    }

    pub fn reset(&mut self) {
        self.consecutive = 0;
        self.session = None;
        self.set_view(BubblePhase::Idle, None, None);
    }

    /// Cambia la vista y sube `seq` solo si algo cambió. Devuelve si cambió.
    fn set_view(
        &mut self,
        phase: BubblePhase,
        who: Option<(MeetingApp, SourceKind)>,
        ends_at_ms: Option<i64>,
    ) -> bool {
        let next = BubbleState {
            phase,
            app: who.map(|(a, _)| a.label().to_string()),
            source: who.map(|(_, k)| k.as_str().to_string()),
            ends_at_ms,
            seq: self.state.seq,
        };
        if next.same_view(&self.state) {
            return false;
        }
        self.state = BubbleState {
            seq: self.state.seq + 1,
            ..next
        };
        true
    }

    /// `dismiss`: solo en `detected`. La sesión queda anunciada, así que no
    /// se vuelve a ofrecer hasta que se cierre.
    pub fn dismiss(&mut self) -> bool {
        if self.state.phase != BubblePhase::Detected {
            return false;
        }
        self.set_view(BubblePhase::Idle, None, None)
    }

    /// `keep_recording`: solo en `ending`. El llamador pone `owned=false`.
    pub fn keep_recording(&mut self) -> bool {
        if self.state.phase != BubblePhase::Ending {
            return false;
        }
        self.set_view(BubblePhase::Idle, None, None)
    }

    /// Expiración y cancelación de `detected`/`recording_confirm`; vale con o
    /// sin fuente presente. Devuelve si la vista cambió.
    fn expire_notices(
        &mut self,
        app: MeetingApp,
        active: bool,
        now_ms: i64,
        actions: &mut Vec<TrackerAction>,
    ) -> bool {
        let due = self.state.ends_at_ms.is_some_and(|t| now_ms >= t);
        match self.state.phase {
            BubblePhase::Detected => {
                if active {
                    self.set_view(BubblePhase::Idle, None, None)
                } else if due {
                    actions.push(TrackerAction::Timeout { app });
                    self.set_view(BubblePhase::Idle, None, None)
                } else {
                    false
                }
            }
            BubblePhase::RecordingConfirm if due => self.set_view(BubblePhase::Idle, None, None),
            _ => false,
        }
    }

    pub fn tick(
        &mut self,
        sources: &[Source],
        phase: RecordingPhase,
        owned: bool,
        now_ms: i64,
    ) -> TickOutput {
        let mut changed = false;
        let mut actions = Vec::new();
        let active = phase.is_session_active();

        // 1. Presencia / confirmación de la sesión.
        if sources.is_empty() {
            self.consecutive = 0;
        } else {
            self.consecutive = self.consecutive.saturating_add(1);
            let consecutive = self.consecutive;
            match self.session.as_mut() {
                Some(sess) => sess.absent_since = None,
                None => {
                    if let Some(src) = pick_source(sources)
                        .filter(|s| consecutive >= confirm_ticks(s.kind))
                    {
                        self.session = Some(Session {
                            app: src.app,
                            kind: src.kind,
                            announced: false,
                            absent_since: None,
                        });
                    }
                }
            }
        }

        let Some(mut sess) = self.session else {
            // Sin sesión no hay nada que mostrar.
            if self.state.phase != BubblePhase::Idle {
                changed |= self.set_view(BubblePhase::Idle, None, None);
            }
            return TickOutput { changed, actions };
        };
        let who = Some((sess.app, sess.kind));

        // 2. Ausencia dentro de la sesión.
        if sources.is_empty() {
            let since = *sess.absent_since.get_or_insert(now_ms);
            // Navegador sin grabación propia: salir y volver a entrar (misma
            // pestaña) es reunión nueva a los 5 s, como Wispr. Con grabación
            // propia se conserva el `ending` de 60 s (protege el auto-stop).
            let grace = if sess.kind == SourceKind::Browser && !(owned && active) {
                BROWSER_SESSION_END_MS
            } else {
                SESSION_END_GRACE_MS
            };
            let deadline = since + grace;
            if now_ms >= deadline {
                if owned && active {
                    actions.push(TrackerAction::AutoStop { app: sess.app });
                } else {
                    actions.push(TrackerAction::SessionEnded { app: sess.app });
                }
                self.session = None;
                changed |= self.set_view(BubblePhase::Idle, None, None);
                return TickOutput { changed, actions };
            }
            if owned && active {
                changed |= self.set_view(BubblePhase::Ending, who, Some(deadline));
            } else if self.state.phase == BubblePhase::Ending {
                // Alguien detuvo a mano (o la grabación ya no es nuestra).
                changed |= self.set_view(BubblePhase::Idle, None, None);
            }
            // Los avisos vigentes también expiran con la fuente ausente.
            changed |= self.expire_notices(sess.app, active, now_ms, &mut actions);
            self.session = Some(sess);
            return TickOutput { changed, actions };
        }

        // 3. Fuente presente: la fuente volvió, termina el aviso de fin.
        if self.state.phase == BubblePhase::Ending {
            changed |= self.set_view(BubblePhase::Idle, None, None);
        }

        // 4. Expiración y cancelación de avisos vigentes.
        changed |= self.expire_notices(sess.app, active, now_ms, &mut actions);

        // 5. Anuncio único por sesión (se pospone en Starting/Stopping).
        if !sess.announced
            && self.consecutive >= confirm_ticks(sess.kind)
            && !matches!(phase, RecordingPhase::Starting | RecordingPhase::Stopping)
        {
            sess.announced = true;
            let bubble = if !active {
                changed |= self.set_view(
                    BubblePhase::Detected,
                    who,
                    Some(now_ms + DETECTED_TIMEOUT_MS),
                );
                AnnounceKind::Offered
            } else if !owned {
                changed |= self.set_view(
                    BubblePhase::RecordingConfirm,
                    who,
                    Some(now_ms + CONFIRM_SHOW_MS),
                );
                AnnounceKind::Confirm
            } else {
                AnnounceKind::Silent
            };
            actions.push(TrackerAction::Announced {
                app: sess.app,
                kind: sess.kind,
                bubble,
            });
        }

        self.session = Some(sess);
        TickOutput { changed, actions }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_000_000;

    fn zoom() -> Source {
        Source {
            app: MeetingApp::Zoom,
            kind: SourceKind::Desktop,
        }
    }

    fn meet() -> Source {
        Source {
            app: MeetingApp::GoogleMeet,
            kind: SourceKind::Browser,
        }
    }

    fn announced(out: &TickOutput) -> Option<AnnounceKind> {
        out.actions.iter().find_map(|a| match a {
            TrackerAction::Announced { bubble, .. } => Some(*bubble),
            _ => None,
        })
    }

    /// Tracker con sesión confirmada y anunciada en `detected` (fase Idle).
    fn detected_tracker() -> Tracker {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Idle, false, T0);
        t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 2_000);
        assert_eq!(t.state().phase, BubblePhase::Detected);
        t
    }

    /// Tracker con grabación propia y en `ending` (primera ausencia en `T0+4000`).
    fn ending_tracker() -> Tracker {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Recording, true, T0);
        t.tick(&[zoom()], RecordingPhase::Recording, true, T0 + 2_000);
        let out = t.tick(&[], RecordingPhase::Recording, true, T0 + 4_000);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Ending);
        t
    }

    #[test]
    fn confirms_after_two_ticks_not_one() {
        let mut t = Tracker::new();
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0);
        assert!(!out.changed);
        assert!(out.actions.is_empty());
        assert_eq!(t.state().phase, BubblePhase::Idle);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 2_000);
        assert!(out.changed);
        assert_eq!(announced(&out), Some(AnnounceKind::Offered));
        let st = t.state();
        assert_eq!(st.phase, BubblePhase::Detected);
        assert_eq!(st.app.as_deref(), Some("Zoom"));
        assert_eq!(st.source.as_deref(), Some("desktop"));
        assert_eq!(st.ends_at_ms, Some(T0 + 2_000 + DETECTED_TIMEOUT_MS));
        assert_eq!(st.seq, 1);
    }

    #[test]
    fn browser_title_announces_on_first_tick() {
        let mut t = Tracker::new();
        let out = t.tick(&[meet()], RecordingPhase::Idle, false, T0);
        assert!(out.changed);
        assert_eq!(announced(&out), Some(AnnounceKind::Offered));
        assert_eq!(t.state().app.as_deref(), Some("Google Meet"));
        assert_eq!(t.state().source.as_deref(), Some("browser"));
    }

    fn ended(out: &TickOutput) -> bool {
        out.actions
            .iter()
            .any(|a| matches!(a, TrackerAction::SessionEnded { .. }))
    }

    #[test]
    fn browser_reentry_after_5s_announces_again() {
        let mut t = Tracker::new();
        t.tick(&[meet()], RecordingPhase::Idle, false, T0);
        let out = t.tick(&[], RecordingPhase::Idle, false, T0 + 1_000);
        assert!(!ended(&out));
        let out = t.tick(&[], RecordingPhase::Idle, false, T0 + 1_000 + BROWSER_SESSION_END_MS);
        assert!(ended(&out));
        let out = t.tick(&[meet()], RecordingPhase::Idle, false, T0 + 7_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Offered));
    }

    #[test]
    fn browser_short_absence_does_not_reannounce() {
        let mut t = Tracker::new();
        t.tick(&[meet()], RecordingPhase::Idle, false, T0);
        t.tick(&[], RecordingPhase::Idle, false, T0 + 1_000);
        let out = t.tick(&[meet()], RecordingPhase::Idle, false, T0 + 4_000);
        assert_eq!(announced(&out), None);
    }

    #[test]
    fn browser_owned_recording_keeps_60s_ending() {
        let mut t = Tracker::new();
        t.tick(&[meet()], RecordingPhase::Recording, true, T0);
        t.tick(&[], RecordingPhase::Recording, true, T0 + 1_000);
        assert_eq!(t.state().phase, BubblePhase::Ending);
        assert_eq!(t.state().ends_at_ms, Some(T0 + 1_000 + SESSION_END_GRACE_MS));
        let out = t.tick(&[], RecordingPhase::Recording, true, T0 + 10_000);
        assert!(out.actions.is_empty());
        let out = t.tick(&[], RecordingPhase::Recording, true, T0 + 1_000 + SESSION_END_GRACE_MS);
        assert!(out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::AutoStop { .. })));
    }

    #[test]
    fn desktop_session_still_waits_60s_to_end() {
        let mut t = detected_tracker();
        let out = t.tick(&[], RecordingPhase::Idle, false, T0 + 4_000 + BROWSER_SESSION_END_MS);
        assert!(!ended(&out));
    }

    #[test]
    fn one_tick_blip_does_not_announce() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Idle, false, T0);
        t.tick(&[], RecordingPhase::Idle, false, T0 + 2_000);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 4_000);
        assert!(!out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn desktop_source_wins_over_browser() {
        let mut t = Tracker::new();
        t.tick(&[meet(), zoom()], RecordingPhase::Idle, false, T0);
        t.tick(&[meet(), zoom()], RecordingPhase::Idle, false, T0 + 2_000);
        assert_eq!(t.state().app.as_deref(), Some("Zoom"));
        assert_eq!(t.state().source.as_deref(), Some("desktop"));
    }

    #[test]
    fn announces_once_per_session_even_with_short_absence() {
        let mut t = detected_tracker();
        t.dismiss();
        // Ausencia de 30 s (< 60 s): no corta la sesión.
        t.tick(&[], RecordingPhase::Idle, false, T0 + 4_000);
        t.tick(&[], RecordingPhase::Idle, false, T0 + 34_000);
        t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 36_000);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 38_000);
        assert_eq!(announced(&out), None);
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn new_session_after_61_seconds_of_absence() {
        let mut t = detected_tracker();
        t.dismiss();
        t.tick(&[], RecordingPhase::Idle, false, T0 + 4_000);
        let out = t.tick(&[], RecordingPhase::Idle, false, T0 + 4_000 + 61_000);
        assert!(out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::SessionEnded { .. })));
        t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 70_000);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 72_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Offered));
        assert_eq!(t.state().phase, BubblePhase::Detected);
    }

    #[test]
    fn starting_and_stopping_postpone_announcement() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Starting, false, T0);
        let out = t.tick(&[zoom()], RecordingPhase::Starting, false, T0 + 2_000);
        assert_eq!(announced(&out), None);
        assert_eq!(t.state().phase, BubblePhase::Idle);
        let out = t.tick(&[zoom()], RecordingPhase::Stopping, false, T0 + 4_000);
        assert_eq!(announced(&out), None);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 6_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Offered));
    }

    #[test]
    fn detected_times_out_at_30_seconds() {
        let mut t = detected_tracker();
        let deadline = T0 + 2_000 + DETECTED_TIMEOUT_MS;
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, deadline - 1);
        assert!(!out.changed);
        assert_eq!(t.state().phase, BubblePhase::Detected);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, deadline);
        assert!(out.changed);
        assert!(out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::Timeout { app: MeetingApp::Zoom })));
        assert_eq!(t.state().phase, BubblePhase::Idle);
        // No se re-anuncia en la misma sesión.
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, deadline + 2_000);
        assert_eq!(announced(&out), None);
    }

    #[test]
    fn recording_confirm_for_3_seconds_when_already_recording() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Recording, false, T0);
        let out = t.tick(&[zoom()], RecordingPhase::Recording, false, T0 + 2_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Confirm));
        assert_eq!(t.state().phase, BubblePhase::RecordingConfirm);
        assert_eq!(t.state().ends_at_ms, Some(T0 + 2_000 + CONFIRM_SHOW_MS));
        let out = t.tick(&[zoom()], RecordingPhase::Recording, false, T0 + 5_000);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn paused_counts_as_recording_for_confirm() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Paused, false, T0);
        let out = t.tick(&[zoom()], RecordingPhase::Paused, false, T0 + 2_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Confirm));
    }

    #[test]
    fn owned_recording_announces_silently_and_stays_idle() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Recording, true, T0);
        let out = t.tick(&[zoom()], RecordingPhase::Recording, true, T0 + 2_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Silent));
        assert!(!out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn dismiss_suppresses_the_session() {
        let mut t = detected_tracker();
        assert!(t.dismiss());
        assert_eq!(t.state().phase, BubblePhase::Idle);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 4_000);
        assert_eq!(announced(&out), None);
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn dismiss_outside_detected_is_a_noop() {
        let mut t = Tracker::new();
        assert!(!t.dismiss());
        assert_eq!(t.state().seq, 0);
    }

    #[test]
    fn recording_started_elsewhere_clears_detected() {
        let mut t = detected_tracker();
        let out = t.tick(&[zoom()], RecordingPhase::Recording, false, T0 + 4_000);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
        assert!(out.actions.is_empty());
    }

    #[test]
    fn owned_recording_goes_to_ending_when_source_disappears() {
        let t = ending_tracker();
        assert_eq!(t.state().app.as_deref(), Some("Zoom"));
        assert_eq!(
            t.state().ends_at_ms,
            Some(T0 + 4_000 + SESSION_END_GRACE_MS)
        );
    }

    #[test]
    fn ending_emits_auto_stop_at_deadline() {
        let mut t = ending_tracker();
        let deadline = T0 + 4_000 + SESSION_END_GRACE_MS;
        let out = t.tick(&[], RecordingPhase::Recording, true, deadline - 1);
        assert!(out.actions.is_empty());
        assert_eq!(t.state().phase, BubblePhase::Ending);
        let out = t.tick(&[], RecordingPhase::Recording, true, deadline);
        assert!(out.changed);
        assert!(out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::AutoStop { app: MeetingApp::Zoom })));
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn ending_is_cancelled_if_source_returns() {
        let mut t = ending_tracker();
        let out = t.tick(&[zoom()], RecordingPhase::Recording, true, T0 + 20_000);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
        // Misma sesión: sin re-anuncio.
        let out = t.tick(&[zoom()], RecordingPhase::Recording, true, T0 + 22_000);
        assert_eq!(announced(&out), None);
    }

    #[test]
    fn keep_recording_cancels_and_session_ends_without_auto_stop() {
        let mut t = ending_tracker();
        assert!(t.keep_recording());
        assert_eq!(t.state().phase, BubblePhase::Idle);
        // El llamador pone owned=false; al vencer la gracia no hay AutoStop.
        let out = t.tick(
            &[],
            RecordingPhase::Recording,
            false,
            T0 + 4_000 + SESSION_END_GRACE_MS,
        );
        assert!(!out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::AutoStop { .. })));
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn keep_recording_outside_ending_is_a_noop() {
        let mut t = detected_tracker();
        assert!(!t.keep_recording());
        assert_eq!(t.state().phase, BubblePhase::Detected);
    }

    #[test]
    fn manual_stop_during_ending_returns_to_idle_without_auto_stop() {
        let mut t = ending_tracker();
        let out = t.tick(&[], RecordingPhase::Idle, false, T0 + 10_000);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
        assert!(!out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::AutoStop { .. })));
    }

    #[test]
    fn not_owned_recording_never_auto_stops() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Recording, false, T0);
        t.tick(&[zoom()], RecordingPhase::Recording, false, T0 + 2_000);
        t.tick(&[], RecordingPhase::Recording, false, T0 + 10_000);
        let out = t.tick(
            &[],
            RecordingPhase::Recording,
            false,
            T0 + 10_000 + SESSION_END_GRACE_MS,
        );
        assert!(!out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::AutoStop { .. })));
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn detected_times_out_even_if_source_is_absent() {
        let mut t = detected_tracker();
        let deadline = T0 + 2_000 + DETECTED_TIMEOUT_MS;
        t.tick(&[], RecordingPhase::Idle, false, T0 + 4_000);
        let out = t.tick(&[], RecordingPhase::Idle, false, deadline - 1);
        assert!(!out.changed);
        assert_eq!(t.state().phase, BubblePhase::Detected);
        let out = t.tick(&[], RecordingPhase::Idle, false, deadline);
        assert!(out.changed);
        assert!(out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::Timeout { app: MeetingApp::Zoom })));
        assert_eq!(t.state().phase, BubblePhase::Idle);
        // La sesión sigue viva (ausencia < 60 s): no hay SessionEnded aún.
        assert!(!out
            .actions
            .iter()
            .any(|a| matches!(a, TrackerAction::SessionEnded { .. })));
    }

    #[test]
    fn recording_confirm_expires_even_if_source_is_absent() {
        let mut t = Tracker::new();
        t.tick(&[zoom()], RecordingPhase::Recording, false, T0);
        t.tick(&[zoom()], RecordingPhase::Recording, false, T0 + 2_000);
        assert_eq!(t.state().phase, BubblePhase::RecordingConfirm);
        t.tick(&[], RecordingPhase::Recording, false, T0 + 3_000);
        let out = t.tick(&[], RecordingPhase::Recording, false, T0 + 2_000 + CONFIRM_SHOW_MS);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
    }

    #[test]
    fn detected_clears_if_recording_starts_elsewhere_while_source_absent() {
        let mut t = detected_tracker();
        let out = t.tick(&[], RecordingPhase::Recording, false, T0 + 4_000);
        assert!(out.changed);
        assert_eq!(t.state().phase, BubblePhase::Idle);
        assert!(out.actions.is_empty());
    }

    #[test]
    fn reset_returns_to_idle_and_forgets_session() {
        let mut t = detected_tracker();
        t.reset();
        assert_eq!(t.state().phase, BubblePhase::Idle);
        t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 10_000);
        let out = t.tick(&[zoom()], RecordingPhase::Idle, false, T0 + 12_000);
        assert_eq!(announced(&out), Some(AnnounceKind::Offered));
    }

    #[test]
    fn state_serializes_with_camel_case_and_snake_case_phase() {
        let t = detected_tracker();
        let v = serde_json::to_value(t.state()).unwrap();
        assert_eq!(v["phase"], "detected");
        assert_eq!(v["app"], "Zoom");
        assert_eq!(v["source"], "desktop");
        assert!(v.get("endsAtMs").is_some());
        let rc = serde_json::to_value(BubblePhase::RecordingConfirm).unwrap();
        assert_eq!(rc, "recording_confirm");
    }
}
