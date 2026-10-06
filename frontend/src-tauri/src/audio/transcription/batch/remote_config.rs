// audio/transcription/batch/remote_config.rs
//
// Tuning del lote (hotfix 0.2.64, bloque B). La garantía de memoria viene
// COMPILADA (`EffectiveTuning::default()`); la fila `desktop_batch_tuning` de
// `system_config` solo la afina. Orden de resolución: defaults ← `global` ←
// `tiers[tier]`. Un valor fuera de rango cae al default del campo (con
// `warn!`), un JSON ilegible es `None`, y `current()` jamás falla: sin red ni
// caché devuelve la garantía compilada.
//
// Este módulo es puro + estado + caché local (tauri store `batch_tuning.json`).
// La lectura por red (`refresh`) y el modo por persona (RPC) llegan en B2.

use std::collections::BTreeMap;
use std::sync::RwLock;

use log::{info, warn};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

const STORE_FILE: &str = "batch_tuning.json";
const TUNING_KEY: &str = "tuning";
const PERSON_MODE_KEY: &str = "person_mode";
const FETCHED_AT_KEY: &str = "fetched_at";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchMode {
    Normal,
    AwayOnly,
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VadKind {
    Silero,
    Energy,
}

/// Una capa de overrides (global o de un tier). Todo opcional.
#[derive(Default, Deserialize, Serialize, Clone, Debug)]
#[serde(default)]
pub struct TierTuning {
    pub mode: Option<BatchMode>,
    pub floor_mb: Option<u64>,
    pub footprint_mb: Option<u64>,
    pub away_floor_mb: Option<u64>,
    pub startup_wait_s: Option<u64>,
    pub stale_sample_s: Option<u64>,
    pub cpu_max_pct: Option<f32>,
    pub max_jobs_per_pass: Option<usize>,
    pub encoder_threads: Option<usize>,
    pub small_threads: Option<usize>,
    pub allow_spinning: Option<bool>,
    pub vad: Option<VadKind>,
    pub low_ram_gb: Option<u8>,
    pub short_segment_secs: Option<f64>,
}

/// Documento completo de `desktop_batch_tuning`.
#[derive(Default, Deserialize, Serialize, Clone, Debug)]
#[serde(default)]
pub struct BatchTuning {
    pub v: Option<u32>,
    pub global: TierTuning,
    pub tiers: BTreeMap<String, TierTuning>,
}

/// Valores ya resueltos y validados que consume el resto del lote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectiveTuning {
    pub mode: BatchMode,
    pub floor_mb: u64,
    pub footprint_mb: u64,
    pub away_floor_mb: u64,
    pub startup_wait_s: u64,
    pub stale_sample_s: u64,
    pub cpu_max_pct: f32,
    pub max_jobs_per_pass: usize,
    pub encoder_threads: Option<usize>,
    pub small_threads: usize,
    pub allow_spinning: bool,
    pub vad: VadKind,
    pub low_ram_gb: u8,
    pub short_segment_secs: f64,
}

impl Default for EffectiveTuning {
    /// La garantía compilada: lo que rige sin red, sin caché y sin fila.
    fn default() -> Self {
        Self {
            mode: BatchMode::Normal,
            floor_mb: 512,
            footprint_mb: 900,
            away_floor_mb: 900,
            startup_wait_s: 600,
            stale_sample_s: 120,
            cpu_max_pct: 80.0,
            max_jobs_per_pass: 2,
            encoder_threads: None,
            small_threads: 1,
            allow_spinning: false,
            vad: VadKind::Silero,
            low_ram_gb: 12,
            short_segment_secs: 30.0,
        }
    }
}

/// Aplica un campo opcional validado: `None` ⇒ no toca; fuera de rango ⇒
/// `warn!` y no toca (queda lo que había: default o capa anterior).
fn pick<T: Copy + std::fmt::Debug>(
    name: &str,
    value: Option<T>,
    valid: impl Fn(T) -> bool,
    target: &mut T,
) {
    if let Some(v) = value {
        if valid(v) {
            *target = v;
        } else {
            warn!(
                "[batch-tuning] {}={:?} fuera de rango; se usa el valor por defecto",
                name, v
            );
        }
    }
}

fn layer(eff: &mut EffectiveTuning, t: &TierTuning) {
    if let Some(m) = t.mode {
        eff.mode = m;
    }
    if let Some(v) = t.vad {
        eff.vad = v;
    }
    if let Some(b) = t.allow_spinning {
        eff.allow_spinning = b;
    }
    pick("floor_mb", t.floor_mb, |v| v >= 128, &mut eff.floor_mb);
    pick(
        "footprint_mb",
        t.footprint_mb,
        |v| (128..=4096).contains(&v),
        &mut eff.footprint_mb,
    );
    pick(
        "away_floor_mb",
        t.away_floor_mb,
        |v| v >= 128,
        &mut eff.away_floor_mb,
    );
    pick(
        "startup_wait_s",
        t.startup_wait_s,
        |v| v <= 3600,
        &mut eff.startup_wait_s,
    );
    pick(
        "stale_sample_s",
        t.stale_sample_s,
        |v| (30..=900).contains(&v),
        &mut eff.stale_sample_s,
    );
    pick(
        "cpu_max_pct",
        t.cpu_max_pct,
        |v| v.is_finite() && (10.0..=100.0).contains(&v),
        &mut eff.cpu_max_pct,
    );
    pick(
        "max_jobs_per_pass",
        t.max_jobs_per_pass,
        |v| (1..=20).contains(&v),
        &mut eff.max_jobs_per_pass,
    );
    pick(
        "small_threads",
        t.small_threads,
        |v| (1..=4).contains(&v),
        &mut eff.small_threads,
    );
    pick(
        "low_ram_gb",
        t.low_ram_gb,
        |v| (4..=64).contains(&v),
        &mut eff.low_ram_gb,
    );
    pick(
        "short_segment_secs",
        t.short_segment_secs,
        |v| v.is_finite() && (0.0..=120.0).contains(&v),
        &mut eff.short_segment_secs,
    );
    if let Some(n) = t.encoder_threads {
        if (1..=8).contains(&n) {
            eff.encoder_threads = Some(n);
        } else {
            warn!(
                "[batch-tuning] encoder_threads={} fuera de rango; se usa el valor por defecto",
                n
            );
        }
    }
}

/// defaults ← `global` ← `tiers[tier]`, validando cada campo.
pub fn resolve(tuning: Option<&BatchTuning>, tier: &str) -> EffectiveTuning {
    let mut eff = EffectiveTuning::default();
    if let Some(t) = tuning {
        layer(&mut eff, &t.global);
        if let Some(tt) = t.tiers.get(tier) {
            layer(&mut eff, tt);
        }
    }
    eff
}

/// JSON ilegible ⇒ `None`; campos desconocidos se ignoran (serde default).
pub fn parse(json: &str) -> Option<BatchTuning> {
    serde_json::from_str(json).ok()
}

static CURRENT: RwLock<EffectiveTuning> = RwLock::new(EffectiveTuning {
    mode: BatchMode::Normal,
    floor_mb: 512,
    footprint_mb: 900,
    away_floor_mb: 900,
    startup_wait_s: 600,
    stale_sample_s: 120,
    cpu_max_pct: 80.0,
    max_jobs_per_pass: 2,
    encoder_threads: None,
    small_threads: 1,
    allow_spinning: false,
    vad: VadKind::Silero,
    low_ram_gb: 12,
    short_segment_secs: 30.0,
});
static PERSON_MODE: RwLock<Option<BatchMode>> = RwLock::new(None);

/// Tuning vigente. Lock envenenado ⇒ la garantía compilada.
pub fn current() -> EffectiveTuning {
    CURRENT.read().map(|g| *g).unwrap_or_default()
}

/// Modo por persona (RPC); `None` = manda el del tier.
pub fn person_mode() -> Option<BatchMode> {
    PERSON_MODE.read().map(|g| *g).unwrap_or(None)
}

pub fn apply(tuning: Option<&BatchTuning>, tier: &str) {
    let eff = resolve(tuning, tier);
    if let Ok(mut g) = CURRENT.write() {
        *g = eff;
    }
}

pub fn set_person_mode(mode: Option<BatchMode>) {
    if let Ok(mut g) = PERSON_MODE.write() {
        *g = mode;
    }
}

fn current_tier() -> &'static str {
    crate::audio::hardware_detector::HardwareProfile::detect()
        .performance_tier
        .as_str()
}

/// Lee la caché local y aplica. Sin caché (o ilegible) quedan los defaults.
pub fn init_from_store<R: Runtime>(app: &AppHandle<R>) {
    let store = match app.store(STORE_FILE) {
        Ok(s) => s,
        Err(e) => {
            warn!("[batch-tuning] no se pudo abrir {}: {}", STORE_FILE, e);
            return;
        }
    };
    let tuning: Option<BatchTuning> = store
        .get(TUNING_KEY)
        .and_then(|v| serde_json::from_value(v).ok());
    let person: Option<BatchMode> = store
        .get(PERSON_MODE_KEY)
        .and_then(|v| serde_json::from_value(v).ok());
    apply(tuning.as_ref(), current_tier());
    set_person_mode(person);
    info!(
        "[batch-tuning] caché local: tuning={} person_mode={:?}",
        tuning.is_some(),
        person
    );
}

/// Guarda el último valor conocido para el siguiente arranque / modo offline.
pub fn persist<R: Runtime>(
    app: &AppHandle<R>,
    tuning: &BatchTuning,
    person_mode: Option<BatchMode>,
) -> Result<(), String> {
    let store = app
        .store(STORE_FILE)
        .map_err(|e| format!("Failed to access store: {}", e))?;
    let t = serde_json::to_value(tuning).map_err(|e| format!("Failed to serialize: {}", e))?;
    store.set(TUNING_KEY, t);
    let pm = serde_json::to_value(person_mode).map_err(|e| format!("Failed to serialize: {}", e))?;
    store.set(PERSON_MODE_KEY, pm);
    store.set(
        FETCHED_AT_KEY,
        serde_json::Value::String(chrono::Utc::now().to_rfc3339()),
    );
    store
        .save()
        .map_err(|e| format!("Failed to persist store: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_son_la_garantia() {
        let d = EffectiveTuning::default();
        assert_eq!(d.mode, BatchMode::Normal);
        assert_eq!(d.floor_mb, 512);
        assert_eq!(d.footprint_mb, 900);
        assert_eq!(d.away_floor_mb, 900);
        assert_eq!(d.startup_wait_s, 600);
        assert_eq!(d.stale_sample_s, 120);
        assert_eq!(d.cpu_max_pct, 80.0);
        assert_eq!(d.max_jobs_per_pass, 2);
        assert_eq!(d.encoder_threads, None);
        assert_eq!(d.small_threads, 1);
        assert!(!d.allow_spinning);
        assert_eq!(d.vad, VadKind::Silero);
        assert_eq!(d.low_ram_gb, 12);
        assert_eq!(d.short_segment_secs, 30.0);
        assert_eq!(resolve(None, "low"), d);
        // El static de arranque coincide con el Default.
        assert_eq!(current(), d);
    }

    #[test]
    fn tier_gana_a_global_y_global_a_default() {
        let t = parse(
            r#"{"global":{"floor_mb":600,"max_jobs_per_pass":3},
                "tiers":{"low":{"floor_mb":700,"mode":"away_only"}}}"#,
        )
        .unwrap();
        let low = resolve(Some(&t), "low");
        assert_eq!(low.floor_mb, 700);
        assert_eq!(low.mode, BatchMode::AwayOnly);
        assert_eq!(low.max_jobs_per_pass, 3);
        let high = resolve(Some(&t), "high");
        assert_eq!(high.floor_mb, 600);
        assert_eq!(high.mode, BatchMode::Normal);
        assert_eq!(high.footprint_mb, 900);
    }

    #[test]
    fn json_parcial_y_campos_desconocidos() {
        let t = parse(r#"{"global":{"vad":"energy","futuro":123},"otra":true}"#).unwrap();
        let e = resolve(Some(&t), "medium");
        assert_eq!(e.vad, VadKind::Energy);
        assert_eq!(e.floor_mb, 512);
        assert!(parse("{}").is_some());
    }

    #[test]
    fn json_invalido_da_none() {
        assert!(parse("no es json").is_none());
        assert!(parse("").is_none());
        assert!(parse(r#"{"global":{"mode":"inexistente"}}"#).is_none());
        assert!(parse(r#"{"global":{"floor_mb":"x"}}"#).is_none());
    }

    #[test]
    fn rango_invalido_cae_al_default() {
        let t = parse(
            r#"{"global":{"encoder_threads":0,"floor_mb":10,"small_threads":9,
                "cpu_max_pct":5,"max_jobs_per_pass":0,"low_ram_gb":2,
                "short_segment_secs":500,"startup_wait_s":99999,
                "stale_sample_s":1,"footprint_mb":10,"away_floor_mb":1}}"#,
        )
        .unwrap();
        assert_eq!(resolve(Some(&t), "low"), EffectiveTuning::default());
        let t = parse(r#"{"global":{"encoder_threads":9}}"#).unwrap();
        assert_eq!(resolve(Some(&t), "low").encoder_threads, None);
        let t = parse(r#"{"global":{"encoder_threads":4}}"#).unwrap();
        assert_eq!(resolve(Some(&t), "low").encoder_threads, Some(4));
    }

    #[test]
    fn invalido_en_tier_conserva_valor_global() {
        let t = parse(
            r#"{"global":{"floor_mb":600},"tiers":{"low":{"floor_mb":5}}}"#,
        )
        .unwrap();
        assert_eq!(resolve(Some(&t), "low").floor_mb, 600);
    }

    #[test]
    fn mode_y_vad_en_snake_case() {
        let t = parse(r#"{"global":{"mode":"away_only","vad":"silero"}}"#).unwrap();
        let e = resolve(Some(&t), "x");
        assert_eq!(e.mode, BatchMode::AwayOnly);
        assert_eq!(e.vad, VadKind::Silero);
        assert_eq!(serde_json::to_string(&BatchMode::Off).unwrap(), "\"off\"");
        assert_eq!(
            serde_json::to_string(&VadKind::Energy).unwrap(),
            "\"energy\""
        );
    }
}
