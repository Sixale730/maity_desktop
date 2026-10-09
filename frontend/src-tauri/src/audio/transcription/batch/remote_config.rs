// audio/transcription/batch/remote_config.rs
//
// Tuning del lote (hotfix 0.2.64, bloque B). La garantía de memoria viene
// COMPILADA (`EffectiveTuning::default()`); la fila `desktop_batch_tuning` de
// `system_config` solo la afina. Orden de resolución: defaults ← `global` ←
// `tiers[tier]`. Un valor fuera de rango cae al default del campo (con
// `warn!`), un JSON ilegible es `None`, y `current()` jamás falla: sin red ni
// caché devuelve la garantía compilada.
//
// Este módulo es puro + estado + caché local (tauri store `batch_tuning.json`)
// + lectura por red (`refresh`, B2): la fila por PostgREST (`Accept-Profile:
// maity`, la tabla vive en ese schema) y el modo por persona por el RPC
// `public.get_desktop_batch_mode`. Regla de oro: un fallo de red NUNCA regresa
// a defaults si hubo un valor conocido (`resolve_after_fetch`). El modo por
// persona NO va en `system_config` (su RLS es `USING (TRUE)` para
// `authenticated`: cualquiera lee todas las filas).

use std::collections::BTreeMap;
use std::sync::RwLock;
use std::time::Duration;

use log::{debug, info, warn};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_store::StoreExt;

use crate::cloud_sync::session::get_valid_token;
use crate::cloud_sync::CloudSyncState;

const STORE_FILE: &str = "batch_tuning.json";
const TUNING_KEY: &str = "tuning";
const PERSON_MODE_KEY: &str = "person_mode";
const FETCHED_AT_KEY: &str = "fetched_at";
/// Clave de la fila en `maity.system_config`.
const TUNING_ROW_KEY: &str = "desktop_batch_tuning";
/// RPC (schema `public`) del modo por persona; puede no existir aún (404).
const PERSON_MODE_RPC: &str = "get_desktop_batch_mode";
/// Tope de cada lectura: el refresh corre fuera de la pasada, pero no debe
/// quedarse colgado indefinidamente con la red mala.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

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
            // CM-1 (2026-10-08, scripts/stt_bench/2026-10-08_silero_lote): Silero
            // falló — sin ahorro en jornadas reales, 32× más audio en una jornada
            // casi en silencio y WER peor en llamada y silencios largos. Queda
            // como opción remota (`"vad":"silero"`) hasta que se mida un arreglo.
            vad: VadKind::Energy,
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
    vad: VadKind::Energy,
    low_ram_gb: 12,
    short_segment_secs: 30.0,
});
static PERSON_MODE: RwLock<Option<BatchMode>> = RwLock::new(None);
/// Último documento conocido (caché o red): el `prev` de `resolve_after_fetch`.
static LAST_KNOWN: RwLock<Option<BatchTuning>> = RwLock::new(None);

fn last_known() -> Option<BatchTuning> {
    LAST_KNOWN.read().ok().and_then(|g| g.clone())
}

fn set_last_known(tuning: Option<BatchTuning>) {
    if let Ok(mut g) = LAST_KNOWN.write() {
        *g = tuning;
    }
}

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
    set_last_known(tuning.clone());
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
    write_store(app, Some(tuning), Some(person_mode))
}

/// Escribe SOLO las claves recibidas (`None` = no tocar): un refresh que trajo
/// el modo por persona pero no la fila no debe pisar el tuning cacheado.
/// `fetched_at` marca la última lectura exitosa de la fila.
fn write_store<R: Runtime>(
    app: &AppHandle<R>,
    tuning: Option<&BatchTuning>,
    person_mode: Option<Option<BatchMode>>,
) -> Result<(), String> {
    if tuning.is_none() && person_mode.is_none() {
        return Ok(());
    }
    let store = app
        .store(STORE_FILE)
        .map_err(|e| format!("Failed to access store: {}", e))?;
    if let Some(t) = tuning {
        let v = serde_json::to_value(t).map_err(|e| format!("Failed to serialize: {}", e))?;
        store.set(TUNING_KEY, v);
        store.set(
            FETCHED_AT_KEY,
            serde_json::Value::String(chrono::Utc::now().to_rfc3339()),
        );
    }
    if let Some(pm) = person_mode {
        let v = serde_json::to_value(pm).map_err(|e| format!("Failed to serialize: {}", e))?;
        store.set(PERSON_MODE_KEY, v);
    }
    store
        .save()
        .map_err(|e| format!("Failed to persist store: {}", e))
}

// ────────────────────────────────────────────────────────────────────────────
// Lectura remota (B2)
// ────────────────────────────────────────────────────────────────────────────

/// Resultado de leer la fila `desktop_batch_tuning`.
#[derive(Debug, Clone)]
pub enum FetchResult {
    /// 200 con la fila y un JSON legible.
    Found(BatchTuning),
    /// 200 sin fila (`[]`): nadie la ha creado.
    Missing,
    /// Red, sin sesión, 401/403/5xx o JSON ilegible.
    Failed(String),
}

/// Política pura del último valor conocido (AC-9): solo una fila legible
/// reemplaza lo que había; sin fila o con fallo se conserva `prev`. Nunca
/// regresa a defaults por un fallo si hubo un valor previo.
pub fn resolve_after_fetch(prev: Option<BatchTuning>, fetched: FetchResult) -> Option<BatchTuning> {
    match fetched {
        FetchResult::Found(t) => Some(t),
        FetchResult::Missing | FetchResult::Failed(_) => prev,
    }
}

/// Interpreta la respuesta de `GET /rest/v1/system_config?select=value&key=eq…`.
/// La columna `value` es TEXT (llega como string con el JSON adentro); si un
/// día se migrara a JSONB llegaría como objeto: ambos se aceptan.
pub fn parse_tuning_response(status: u16, body: &str) -> FetchResult {
    if status != 200 {
        return FetchResult::Failed(format!("http {}", status));
    }
    let rows: Vec<serde_json::Value> = match serde_json::from_str(body) {
        Ok(r) => r,
        Err(_) => return FetchResult::Failed("json".to_string()),
    };
    let Some(row) = rows.into_iter().next() else {
        return FetchResult::Missing;
    };
    let parsed = match row.get("value") {
        Some(serde_json::Value::String(s)) => parse(s),
        Some(v @ serde_json::Value::Object(_)) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    };
    match parsed {
        Some(t) => FetchResult::Found(t),
        None => FetchResult::Failed("json".to_string()),
    }
}

/// Interpreta la respuesta del RPC `get_desktop_batch_mode` (AC-10).
/// - 200 con `"normal" | "away_only" | "off"` ⇒ `Ok(Some(modo))`.
/// - 200 con `null` (sin modo asignado) ⇒ `Ok(None)`: manda el tier.
/// - 404 (la función aún no existe: la migración vive en el repo web) ⇒
///   `Ok(None)`.
/// - 200 con otra cosa, o cualquier otro status ⇒ `Err`.
pub fn parse_person_mode(status: u16, body: &str) -> Result<Option<BatchMode>, String> {
    match status {
        200 => {
            let v: serde_json::Value =
                serde_json::from_str(body).map_err(|_| "json".to_string())?;
            if v.is_null() {
                return Ok(None);
            }
            serde_json::from_value::<BatchMode>(v)
                .map(Some)
                .map_err(|_| "modo desconocido".to_string())
        }
        404 => Ok(None),
        s => Err(format!("http {}", s)),
    }
}

/// Sesión + token vigentes. Sin `CloudSyncState` o sin sesión ⇒ `Err` con el
/// prefijo `auth:no_session` (sin sesión no hay lectura; manda la caché).
async fn session_and_token<R: Runtime>(app: &AppHandle<R>) -> Result<(String, String, String), String> {
    let session = match app.try_state::<CloudSyncState>() {
        Some(cloud) => cloud.snapshot().await,
        None => None,
    };
    let Some(session) = session else {
        return Err(crate::cloud_sync::session::ERR_NO_SESSION.to_string());
    };
    let token = get_valid_token(app).await?;
    Ok((
        session.supabase_url.trim_end_matches('/').to_string(),
        session.anon_key,
        token,
    ))
}

/// Lee la fila `desktop_batch_tuning` de `maity.system_config` por PostgREST.
pub async fn fetch_tuning<R: Runtime>(app: &AppHandle<R>) -> FetchResult {
    let (base, anon_key, token) = match session_and_token(app).await {
        Ok(t) => t,
        Err(e) => return FetchResult::Failed(e),
    };
    let url = format!(
        "{}/rest/v1/system_config?select=value&key=eq.{}",
        base, TUNING_ROW_KEY
    );
    let response = match crate::api::HTTP
        .get(&url)
        .header("apikey", &anon_key)
        .header("Authorization", format!("Bearer {}", token))
        // Tabla del schema `maity`: al LEER por PostgREST el header es
        // `Accept-Profile` (al escribir sería `Content-Profile`).
        .header("Accept-Profile", "maity")
        .header("Accept", "application/json")
        .timeout(FETCH_TIMEOUT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return FetchResult::Failed(format!("network: {}", e)),
    };
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    parse_tuning_response(status, &body)
}

async fn fetch_person_mode_raw<R: Runtime>(app: &AppHandle<R>) -> Result<Option<BatchMode>, String> {
    let (base, anon_key, token) = session_and_token(app).await?;
    // El RPC vive en `public` (perímetro mediado): sin profile.
    let url = format!("{}/rest/v1/rpc/{}", base, PERSON_MODE_RPC);
    let response = crate::api::HTTP
        .post(&url)
        .header("apikey", &anon_key)
        .header("Authorization", format!("Bearer {}", token))
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({}))
        .timeout(FETCH_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("network: {}", e))?;
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    parse_person_mode(status, &body)
}

/// Modo por persona. 404 (RPC inexistente) o cualquier error ⇒ `None`: manda
/// el modo del tier.
pub async fn fetch_person_mode<R: Runtime>(app: &AppHandle<R>) -> Option<BatchMode> {
    fetch_person_mode_raw(app).await.ok().flatten()
}

/// Lee la fila y el modo por persona, aplica y cachea lo exitoso. Nunca
/// falla ni regresa a defaults por un error: el último valor conocido manda.
/// Lo llama el planner tras `STARTUP_DELAY` y cada 60 min, en una task aparte
/// (una red lenta no bloquea ninguna pasada).
pub async fn refresh<R: Runtime>(app: &AppHandle<R>) {
    let fetched = fetch_tuning(app).await;
    let fetched_label = match &fetched {
        FetchResult::Found(_) => "found".to_string(),
        FetchResult::Missing => "missing".to_string(),
        FetchResult::Failed(e) => format!("failed({})", e),
    };
    let found = match &fetched {
        FetchResult::Found(t) => Some(t.clone()),
        _ => None,
    };
    if let FetchResult::Failed(e) = &fetched {
        if e.starts_with(crate::cloud_sync::session::ERR_NO_SESSION) {
            debug!("[batch-tuning] sin sesión: se conserva el último valor conocido");
        } else {
            warn!("[batch-tuning] lectura de {} falló: {}; se conserva el último valor conocido", TUNING_ROW_KEY, e);
        }
    }
    let next = resolve_after_fetch(last_known(), fetched);
    let tier = current_tier();
    apply(next.as_ref(), tier);
    set_last_known(next);

    let person = fetch_person_mode_raw(app).await;
    let person_cache = match &person {
        Ok(m) => Some(*m),
        Err(e) => {
            debug!("[batch-tuning] modo por persona no disponible: {}", e);
            None
        }
    };
    // AC-10: 404 o cualquier error ⇒ `None` (manda el modo del tier).
    let person_mode = person.ok().flatten();
    set_person_mode(person_mode);

    if let Err(e) = write_store(app, found.as_ref(), person_cache) {
        warn!("[batch-tuning] no se pudo cachear: {}", e);
    }

    let eff = current();
    info!(
        "[batch-tuning] refresh: fila={} tier={} modo_efectivo={:?} (persona={:?}) floor={} away_floor={} vad={:?}",
        fetched_label,
        tier,
        person_mode.unwrap_or(eff.mode),
        person_mode,
        eff.floor_mb,
        eff.away_floor_mb,
        eff.vad
    );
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
        assert_eq!(d.vad, VadKind::Energy);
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

    fn doc(floor: u64) -> BatchTuning {
        parse(&format!(r#"{{"global":{{"floor_mb":{}}}}}"#, floor)).unwrap()
    }

    #[test]
    fn resolve_after_fetch_tabla() {
        // Found ⇒ el nuevo.
        let r = resolve_after_fetch(Some(doc(600)), FetchResult::Found(doc(700)));
        assert_eq!(r.unwrap().global.floor_mb, Some(700));
        // Missing (sin fila) ⇒ prev.
        let r = resolve_after_fetch(Some(doc(600)), FetchResult::Missing);
        assert_eq!(r.unwrap().global.floor_mb, Some(600));
        // Failed (red, 401/403, JSON malo) ⇒ prev: nunca defaults por fallo.
        let r = resolve_after_fetch(Some(doc(600)), FetchResult::Failed("http 403".into()));
        assert_eq!(r.unwrap().global.floor_mb, Some(600));
        // Failed sin prev ⇒ None (rige la garantía compilada).
        assert!(resolve_after_fetch(None, FetchResult::Failed("network".into())).is_none());
        assert!(resolve_after_fetch(None, FetchResult::Missing).is_none());
    }

    #[test]
    fn parse_tuning_response_tabla() {
        let ok = r#"[{"value":"{\"global\":{\"floor_mb\":640}}"}]"#;
        match parse_tuning_response(200, ok) {
            FetchResult::Found(t) => assert_eq!(t.global.floor_mb, Some(640)),
            other => panic!("esperaba Found, fue {:?}", other),
        }
        // value como objeto (JSONB) también vale.
        match parse_tuning_response(200, r#"[{"value":{"global":{"vad":"energy"}}}]"#) {
            FetchResult::Found(t) => assert_eq!(t.global.vad, Some(VadKind::Energy)),
            other => panic!("esperaba Found, fue {:?}", other),
        }
        assert!(matches!(parse_tuning_response(200, "[]"), FetchResult::Missing));
        assert!(matches!(
            parse_tuning_response(200, r#"[{"value":"no es json"}]"#),
            FetchResult::Failed(_)
        ));
        assert!(matches!(parse_tuning_response(200, r#"[{"value":null}]"#), FetchResult::Failed(_)));
        assert!(matches!(parse_tuning_response(200, "<html>"), FetchResult::Failed(_)));
        assert!(matches!(parse_tuning_response(401, "[]"), FetchResult::Failed(_)));
        assert!(matches!(parse_tuning_response(403, "[]"), FetchResult::Failed(_)));
        assert!(matches!(parse_tuning_response(500, ""), FetchResult::Failed(_)));
    }

    #[test]
    fn parse_person_mode_tabla() {
        assert_eq!(parse_person_mode(200, r#""off""#), Ok(Some(BatchMode::Off)));
        assert_eq!(parse_person_mode(200, r#""away_only""#), Ok(Some(BatchMode::AwayOnly)));
        assert_eq!(parse_person_mode(200, r#""normal""#), Ok(Some(BatchMode::Normal)));
        assert_eq!(parse_person_mode(200, "null"), Ok(None), "sin modo asignado manda el tier");
        assert!(parse_person_mode(200, r#""basura""#).is_err());
        assert!(parse_person_mode(200, "basura").is_err());
        assert_eq!(parse_person_mode(404, r#"{"code":"PGRST202"}"#), Ok(None), "RPC inexistente");
        assert!(parse_person_mode(500, "").is_err());
        assert!(parse_person_mode(401, "").is_err());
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
