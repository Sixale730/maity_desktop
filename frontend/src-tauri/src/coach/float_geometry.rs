//! Geometría PURA del coach-float (spec burbuja-reunion, AC-8).
//!
//! Sin E/S ni tipos de Tauri: el comando (`coach/commands.rs`) traduce los
//! monitores de Tauri a [`MonitorArea`], lee/escribe el ancla en
//! `widget-preferences.json` y aplica la [`Placement`] que sale de aquí.
//!
//! Reglas:
//! - El coach-float se coloca por un **ancla** = (centro horizontal, borde
//!   inferior) de la ventana, en píxeles FÍSICOS del escritorio virtual (los
//!   mismos que usa el SO para posicionar entre monitores con DPI distinto).
//! - Ancla por defecto: centro horizontal del `work_area` del monitor primario
//!   (no del monitor completo: la barra de tareas queda fuera) con el borde
//!   inferior [`BOTTOM_MARGIN_LOGICAL`] px lógicos sobre el área de trabajo.
//! - Todo cambio de tamaño conserva el ancla: la ventana crece HACIA ARRIBA
//!   (el drawer se despliega sobre la barra, no por debajo).
//! - Un ancla guardada (arrastre del usuario) se respeta si su punto cae
//!   dentro de algún monitor; si no (monitor desconectado), ancla por defecto.
//! - Siempre se hace clamp dentro del área de trabajo del monitor elegido.
//! - Los movimientos programáticos NO deben sobrescribir el ancla guardada:
//!   [`MoveGuard`] distingue el `Moved` que provocamos nosotros del arrastre.

use serde::{Deserialize, Serialize};

// ─── Tamaños lógicos de los layouts ──────────────────────────────────────────
//
// La regla de ancho de la barra (352, contenido fijo, sin texto variable) está
// documentada junto a las constantes de `coach/commands.rs`, que derivan de
// éstas.

/// Barra compacta: 352×76.
pub const BAR_W: f64 = 352.0;
pub const BAR_H: f64 = 76.0;
/// Barra + drawer: 352×420 (76 de barra + 344 de panel).
pub const DRAWER_H: f64 = 420.0;
/// Estado de reunión de la burbuja: 440×76. Más ancho que la barra porque
/// lleva texto de ancho variable ("Reunión detectada · Microsoft Teams").
pub const MEETING_W: f64 = 440.0;
pub const MEETING_H: f64 = 76.0;
/// Legacy expanded (apertura no compacta). El ancho efectivo es el de la barra
/// porque `min_inner_size` es `BAR_W`.
pub const EXPANDED_W: f64 = 320.0;
pub const EXPANDED_H: f64 = 540.0;

/// Separación entre el borde inferior de la ventana y el del área de trabajo.
pub const BOTTOM_MARGIN_LOGICAL: f64 = 12.0;

/// Ventana durante la cual un `Moved` posterior a una colocación programática
/// se atribuye a ella (el SO puede emitir varios, p. ej. por cambio de DPI).
pub const PROGRAMMATIC_MOVE_GRACE_MS: u64 = 750;

/// Clave del ancla arrastrada en `widget-preferences.json`.
pub const ANCHOR_PREF_KEY: &str = "coach_float_anchor";

// ─── Tipos ───────────────────────────────────────────────────────────────────

/// Rectángulo en píxeles físicos del escritorio virtual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Un monitor visto por la geometría: límites completos, área de trabajo y
/// factor de escala.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorArea {
    pub bounds: PhysRect,
    pub work: PhysRect,
    pub scale: f64,
}

/// Ancla del coach-float: centro horizontal y borde inferior, en físicos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatAnchor {
    pub cx: i32,
    pub bottom: i32,
}

/// Posición y tamaño final de la ventana, en físicos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Layouts del coach-float que pide el frontend (`coach_float_set_layout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatLayout {
    Bar,
    Drawer,
    Meeting,
}

impl FloatLayout {
    /// `"bar" | "drawer" | "meeting"`; cualquier otro valor → `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bar" => Some(Self::Bar),
            "drawer" => Some(Self::Drawer),
            "meeting" => Some(Self::Meeting),
            _ => None,
        }
    }

    /// Envoltura compatible de `coach_float_set_size { drawer }`.
    pub fn from_drawer(drawer: bool) -> Self {
        if drawer {
            Self::Drawer
        } else {
            Self::Bar
        }
    }

    /// Tamaño lógico (ancho, alto).
    pub fn logical_size(self) -> (f64, f64) {
        match self {
            Self::Bar => (BAR_W, BAR_H),
            Self::Drawer => (BAR_W, DRAWER_H),
            Self::Meeting => (MEETING_W, MEETING_H),
        }
    }
}

/// Tamaño lógico con el que se construye la ventana al abrirla.
pub fn initial_open_size(compact: bool) -> (f64, f64) {
    if compact {
        FloatLayout::Bar.logical_size()
    } else {
        (EXPANDED_W.max(BAR_W), EXPANDED_H)
    }
}

// ─── Funciones puras ─────────────────────────────────────────────────────────

fn to_physical(logical: f64, scale: f64) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (logical * scale).round().max(0.0) as u32
}

fn contains(r: &PhysRect, x: i32, y: i32) -> bool {
    let (x, y) = (x as i64, y as i64);
    let (rx, ry) = (r.x as i64, r.y as i64);
    x >= rx && x < rx + r.w as i64 && y >= ry && y < ry + r.h as i64
}

/// Ancla por defecto sobre el área de trabajo de `m`.
pub fn default_anchor(m: &MonitorArea) -> FloatAnchor {
    let margin = to_physical(BOTTOM_MARGIN_LOGICAL, m.scale) as i32;
    FloatAnchor {
        cx: m.work.x + (m.work.w / 2) as i32,
        bottom: m.work.y + m.work.h as i32 - margin,
    }
}

/// Monitor cuyo rectángulo completo contiene el punto del ancla (el píxel
/// justo encima del borde inferior, que es exclusivo).
pub fn monitor_for_anchor(anchor: FloatAnchor, monitors: &[MonitorArea]) -> Option<&MonitorArea> {
    monitors
        .iter()
        .find(|m| contains(&m.bounds, anchor.cx, anchor.bottom.saturating_sub(1)))
}

/// Coloca una ventana de `logical_size` con su ancla en `anchor`, con clamp
/// dentro del área de trabajo de `m`. Si la ventana no cabe, se pega al
/// origen del área de trabajo.
pub fn place(anchor: FloatAnchor, logical_size: (f64, f64), m: &MonitorArea) -> Placement {
    let w = to_physical(logical_size.0, m.scale);
    let h = to_physical(logical_size.1, m.scale);
    let x = clamp_axis(anchor.cx - (w / 2) as i32, m.work.x, m.work.w, w);
    let y = clamp_axis(anchor.bottom - h as i32, m.work.y, m.work.h, h);
    Placement { x, y, w, h }
}

fn clamp_axis(pos: i32, start: i32, span: u32, size: u32) -> i32 {
    let max = start as i64 + span as i64 - size as i64;
    if max < start as i64 {
        return start;
    }
    (pos as i64).clamp(start as i64, max) as i32
}

/// Decide dónde va la ventana: ancla guardada si cae en algún monitor; si no,
/// ancla por defecto del primario (o del primer monitor). `None` si no hay
/// monitores (el llamador solo cambia el tamaño).
pub fn resolve_placement(
    saved: Option<FloatAnchor>,
    monitors: &[MonitorArea],
    primary: Option<&MonitorArea>,
    logical_size: (f64, f64),
) -> Option<Placement> {
    if let Some(anchor) = saved {
        if let Some(m) = monitor_for_anchor(anchor, monitors) {
            return Some(place(anchor, logical_size, m));
        }
    }
    let m = primary.or_else(|| monitors.first())?;
    Some(place(default_anchor(m), logical_size, m))
}

/// Ancla de una ventana a partir de su posición y tamaño exteriores.
pub fn anchor_from_outer(x: i32, y: i32, w: u32, h: u32) -> FloatAnchor {
    FloatAnchor {
        cx: x + (w / 2) as i32,
        bottom: y + h as i32,
    }
}

/// Lee el ancla guardada en el store; cualquier forma inválida → `None`.
pub fn parse_anchor(value: &serde_json::Value) -> Option<FloatAnchor> {
    serde_json::from_value(value.clone()).ok()
}

/// Distingue los `Moved` provocados por una colocación programática de los
/// del arrastre del usuario. `now_ms` es un reloj monótono inyectado.
#[derive(Debug, Default, Clone, Copy)]
pub struct MoveGuard {
    last_programmatic_ms: Option<u64>,
}

impl MoveGuard {
    /// Registrar ANTES de mover/redimensionar la ventana desde Rust.
    pub fn mark_programmatic(&mut self, now_ms: u64) {
        self.last_programmatic_ms = Some(now_ms);
    }

    /// `true` si un `Moved` recibido en `now_ms` es del usuario (arrastre).
    pub fn is_user_move(&self, now_ms: u64) -> bool {
        match self.last_programmatic_ms {
            None => true,
            Some(at) => now_ms.saturating_sub(at) >= PROGRAMMATIC_MOVE_GRACE_MS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1920×1080 a escala 1 con barra de tareas de 48 px abajo.
    fn primary_1080() -> MonitorArea {
        MonitorArea {
            bounds: PhysRect { x: 0, y: 0, w: 1920, h: 1080 },
            work: PhysRect { x: 0, y: 0, w: 1920, h: 1032 },
            scale: 1.0,
        }
    }

    /// Segundo monitor a la derecha, 2560×1440 a escala 1.5, barra de 60 px.
    fn second_1440() -> MonitorArea {
        MonitorArea {
            bounds: PhysRect { x: 1920, y: 0, w: 2560, h: 1440 },
            work: PhysRect { x: 1920, y: 0, w: 2560, h: 1380 },
            scale: 1.5,
        }
    }

    #[test]
    fn layout_parse_acepta_los_tres_y_rechaza_el_resto() {
        assert_eq!(FloatLayout::parse("bar"), Some(FloatLayout::Bar));
        assert_eq!(FloatLayout::parse("drawer"), Some(FloatLayout::Drawer));
        assert_eq!(FloatLayout::parse("meeting"), Some(FloatLayout::Meeting));
        assert_eq!(FloatLayout::parse("expanded"), None);
        assert_eq!(FloatLayout::parse(""), None);
        assert_eq!(FloatLayout::parse("Meeting"), None);
    }

    #[test]
    fn layout_tamanos_logicos() {
        assert_eq!(FloatLayout::Bar.logical_size(), (352.0, 76.0));
        assert_eq!(FloatLayout::Drawer.logical_size(), (352.0, 420.0));
        assert_eq!(FloatLayout::Meeting.logical_size(), (440.0, 76.0));
    }

    #[test]
    fn set_size_drawer_es_envoltura_de_layout() {
        assert_eq!(FloatLayout::from_drawer(true), FloatLayout::Drawer);
        assert_eq!(FloatLayout::from_drawer(false), FloatLayout::Bar);
    }

    #[test]
    fn apertura_compacta_es_la_barra_y_la_otra_respeta_el_ancho_minimo() {
        assert_eq!(initial_open_size(true), (352.0, 76.0));
        // 320 < min_inner_size (352): Tauri la ensancharía; la geometría usa el ancho real.
        assert_eq!(initial_open_size(false), (352.0, 540.0));
    }

    #[test]
    fn ancla_por_defecto_es_abajo_al_centro_del_area_de_trabajo() {
        let a = default_anchor(&primary_1080());
        assert_eq!(a, FloatAnchor { cx: 960, bottom: 1032 - 12 });
    }

    #[test]
    fn ancla_por_defecto_usa_el_area_de_trabajo_y_la_escala() {
        // Barra de tareas a la izquierda (work desplazado) y escala 1.5:
        // 12 lógicos = 18 físicos.
        let m = MonitorArea {
            bounds: PhysRect { x: 0, y: 0, w: 2880, h: 1620 },
            work: PhysRect { x: 72, y: 0, w: 2808, h: 1620 },
            scale: 1.5,
        };
        let a = default_anchor(&m);
        assert_eq!(a, FloatAnchor { cx: 72 + 1404, bottom: 1620 - 18 });
    }

    #[test]
    fn barra_en_el_ancla_por_defecto_queda_centrada_y_12_px_sobre_la_barra_de_tareas() {
        let m = primary_1080();
        let p = place(default_anchor(&m), FloatLayout::Bar.logical_size(), &m);
        assert_eq!(p, Placement { x: 960 - 176, y: 1020 - 76, w: 352, h: 76 });
    }

    #[test]
    fn el_drawer_crece_hacia_arriba_sin_mover_el_ancla() {
        let m = primary_1080();
        let anchor = default_anchor(&m);
        let bar = place(anchor, FloatLayout::Bar.logical_size(), &m);
        let drawer = place(anchor, FloatLayout::Drawer.logical_size(), &m);
        // Mismo borde inferior y mismo centro horizontal.
        assert_eq!(bar.y + bar.h as i32, drawer.y + drawer.h as i32);
        assert_eq!(bar.x + bar.w as i32 / 2, drawer.x + drawer.w as i32 / 2);
        // El drawer empieza MÁS ARRIBA.
        assert!(drawer.y < bar.y);
        assert_eq!(drawer.y, 1020 - 420);
    }

    #[test]
    fn layout_meeting_es_440x76_centrado_en_el_mismo_ancla() {
        let m = primary_1080();
        let anchor = default_anchor(&m);
        let p = place(anchor, FloatLayout::Meeting.logical_size(), &m);
        assert_eq!(p, Placement { x: 960 - 220, y: 1020 - 76, w: 440, h: 76 });
    }

    #[test]
    fn place_escala_el_tamano_logico_a_fisico() {
        let m = second_1440();
        let anchor = default_anchor(&m);
        let p = place(anchor, FloatLayout::Bar.logical_size(), &m);
        assert_eq!((p.w, p.h), (528, 114));
        assert_eq!(p.x + p.w as i32 / 2, anchor.cx);
        assert_eq!(p.y + p.h as i32, anchor.bottom);
    }

    #[test]
    fn clamp_dentro_del_area_de_trabajo() {
        let m = primary_1080();
        // Ancla pegada a la esquina superior izquierda: el drawer no cabe hacia
        // arriba ni hacia la izquierda → se queda dentro del área de trabajo.
        let p = place(FloatAnchor { cx: 10, bottom: 100 }, FloatLayout::Drawer.logical_size(), &m);
        assert_eq!((p.x, p.y), (0, 0));
        // Ancla más allá del borde derecho e inferior (sobre la barra de tareas).
        let p = place(FloatAnchor { cx: 1915, bottom: 1079 }, FloatLayout::Bar.logical_size(), &m);
        assert_eq!((p.x, p.y), (1920 - 352, 1032 - 76));
    }

    #[test]
    fn ventana_mas_grande_que_el_area_se_pega_al_origen() {
        let m = MonitorArea {
            bounds: PhysRect { x: 0, y: 0, w: 300, h: 300 },
            work: PhysRect { x: 0, y: 0, w: 300, h: 300 },
            scale: 1.0,
        };
        let p = place(default_anchor(&m), FloatLayout::Drawer.logical_size(), &m);
        assert_eq!((p.x, p.y), (0, 0));
    }

    #[test]
    fn monitor_para_ancla_por_limites_completos() {
        let mons = [primary_1080(), second_1440()];
        assert_eq!(monitor_for_anchor(FloatAnchor { cx: 500, bottom: 900 }, &mons), Some(&mons[0]));
        assert_eq!(monitor_for_anchor(FloatAnchor { cx: 3000, bottom: 1400 }, &mons), Some(&mons[1]));
        // Sobre la barra de tareas: sigue dentro del monitor (el clamp la sube).
        assert_eq!(monitor_for_anchor(FloatAnchor { cx: 500, bottom: 1080 }, &mons), Some(&mons[0]));
        // Fuera de todo.
        assert_eq!(monitor_for_anchor(FloatAnchor { cx: -50, bottom: 500 }, &mons), None);
        assert_eq!(monitor_for_anchor(FloatAnchor { cx: 500, bottom: 5000 }, &mons), None);
    }

    #[test]
    fn sin_ancla_guardada_se_usa_la_por_defecto_del_primario() {
        let mons = [second_1440(), primary_1080()];
        let p = resolve_placement(None, &mons, Some(&mons[1]), FloatLayout::Bar.logical_size());
        assert_eq!(p, Some(Placement { x: 784, y: 944, w: 352, h: 76 }));
    }

    #[test]
    fn ancla_arrastrada_dentro_de_un_monitor_se_respeta() {
        let mons = [primary_1080(), second_1440()];
        let saved = FloatAnchor { cx: 3000, bottom: 800 };
        let p = resolve_placement(Some(saved), &mons, Some(&mons[0]), FloatLayout::Bar.logical_size())
            .expect("hay monitores");
        // Escala del monitor 2 (1.5) y centrado en el ancla guardada.
        assert_eq!(p, Placement { x: 3000 - 264, y: 800 - 114, w: 528, h: 114 });
    }

    #[test]
    fn ancla_arrastrada_crece_hacia_arriba_tambien() {
        let mons = [primary_1080()];
        let saved = FloatAnchor { cx: 400, bottom: 900 };
        let bar = resolve_placement(Some(saved), &mons, Some(&mons[0]), FloatLayout::Bar.logical_size()).unwrap();
        let drawer =
            resolve_placement(Some(saved), &mons, Some(&mons[0]), FloatLayout::Drawer.logical_size()).unwrap();
        assert_eq!(bar.y + bar.h as i32, 900);
        assert_eq!(drawer.y + drawer.h as i32, 900);
        assert_eq!(drawer.x, bar.x);
    }

    #[test]
    fn ancla_arrastrada_fuera_de_todo_monitor_cae_a_la_por_defecto() {
        let mons = [primary_1080()];
        // Monitor desconectado: el ancla quedó en x=3000.
        let saved = FloatAnchor { cx: 3000, bottom: 800 };
        let p = resolve_placement(Some(saved), &mons, Some(&mons[0]), FloatLayout::Bar.logical_size());
        assert_eq!(p, Some(Placement { x: 784, y: 944, w: 352, h: 76 }));
    }

    #[test]
    fn sin_primario_usa_el_primer_monitor_y_sin_monitores_none() {
        let mons = [primary_1080()];
        let p = resolve_placement(None, &mons, None, FloatLayout::Bar.logical_size());
        assert_eq!(p, Some(Placement { x: 784, y: 944, w: 352, h: 76 }));
        assert_eq!(resolve_placement(None, &[], None, FloatLayout::Bar.logical_size()), None);
    }

    #[test]
    fn ancla_desde_posicion_exterior_es_inversa_de_place() {
        let m = primary_1080();
        let anchor = FloatAnchor { cx: 700, bottom: 600 };
        let p = place(anchor, FloatLayout::Meeting.logical_size(), &m);
        assert_eq!(anchor_from_outer(p.x, p.y, p.w, p.h), anchor);
        assert_eq!(anchor_from_outer(100, 200, 352, 76), FloatAnchor { cx: 276, bottom: 276 });
    }

    #[test]
    fn ancla_se_lee_del_store_y_rechaza_formas_invalidas() {
        let ok = serde_json::json!({ "cx": 960, "bottom": 1020 });
        assert_eq!(parse_anchor(&ok), Some(FloatAnchor { cx: 960, bottom: 1020 }));
        let roundtrip = serde_json::to_value(FloatAnchor { cx: -100, bottom: 50 }).unwrap();
        assert_eq!(parse_anchor(&roundtrip), Some(FloatAnchor { cx: -100, bottom: 50 }));
        assert_eq!(parse_anchor(&serde_json::json!(null)), None);
        assert_eq!(parse_anchor(&serde_json::json!({ "cx": 1 })), None);
        assert_eq!(parse_anchor(&serde_json::json!({ "cx": "a", "bottom": 2 })), None);
        assert_eq!(parse_anchor(&serde_json::json!(true)), None);
    }

    #[test]
    fn movimiento_programatico_no_cuenta_como_arrastre() {
        let mut g = MoveGuard::default();
        // Sin colocaciones previas, todo Moved es del usuario.
        assert!(g.is_user_move(10));
        g.mark_programmatic(1_000);
        assert!(!g.is_user_move(1_000));
        assert!(!g.is_user_move(1_000 + PROGRAMMATIC_MOVE_GRACE_MS - 1));
        assert!(g.is_user_move(1_000 + PROGRAMMATIC_MOVE_GRACE_MS));
        // Una nueva colocación reabre la ventana de gracia.
        g.mark_programmatic(5_000);
        assert!(!g.is_user_move(5_100));
        assert!(g.is_user_move(6_000));
    }

    #[test]
    fn la_clave_del_store_es_la_de_la_spec() {
        assert_eq!(ANCHOR_PREF_KEY, "coach_float_anchor");
        assert_eq!(BOTTOM_MARGIN_LOGICAL, 12.0);
    }
}
