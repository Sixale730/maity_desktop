// audio/transcription/batch/transcriber.rs
//
// Orquestador del lote: decodifica los dos canales del audio.mp4, filtra voz
// con el detector elegido (`VoiceGate`: compuerta de energía por defecto desde
// CM-1 del 2026-10-08; Silero como opción remota), trocea en chunks de 10-30 s y transcribe con
// Parakeet, reconstruyendo timestamps y escribiendo el mismo transcripts.json
// del streaming (vía writer.rs).
//
// El proveedor del lote es SIEMPRE Parakeet local (decisión de producto de la
// migración): `ensure_stt_warm_parakeet` ignora el provider configurado.
// Mientras corre, el lease `BatchSttLease` impide que logout/reposo descarguen
// el motor a mitad de un job.
//
// #16 (auditoría): la inferencia de cada chunk corre en `spawn_blocking` — el
// cómputo ONNX no bloquea un worker del runtime async ni en lote.
//
// Aborto por regreso (hotfix 0.2.64, decisión 1 de la spec): un job que corre
// en la rama `Away` del gate (piso de memoria relajado) se corta ENTRE chunks
// si la persona vuelve a usar la PC (`should_abort`). El job regresa a
// `pending` sin gastar intento y el planner descarga el modelo. `Normal` y
// `Drain` nunca abortan: su piso ya es el estricto.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{info, warn};
use serde::Serialize;
use tauri::{AppHandle, Runtime};

use super::chunker::{chunk_region, AudioChunk};
use super::decoder::{BatchChannel, ChannelDecoder, SAMPLE_RATE};
use super::energy_gate::{EnergyFallbackGate, EnergyGate, VoiceGate, VoicedRegion};
use super::planner::GateBranch;
use super::presence;
use super::remote_config::{self, VadKind};
use super::silero_gate::SileroGate;
use super::thread_priority::{chunk_priority, ChunkPriority, LowestPriorityGuard};
use super::writer::{build_segments, write_transcripts, BatchSegmentDraft};
use crate::audio::transcription::engine::{self, WarmOutcome};
use crate::audio::transcription::spanish_postprocess;

/// Opciones de un job de lote: la rama del gate que lo autorizó (decide si
/// puede abortar por regreso) y el detector de voz.
#[derive(Debug, Clone, Copy)]
pub(crate) struct JobOptions {
    pub branch: GateBranch,
    pub vad: VadKind,
}

impl Default for JobOptions {
    /// `Normal` (nunca aborta) y el VAD del tuning vigente. Lo usa el comando dev.
    fn default() -> Self {
        Self {
            branch: GateBranch::Normal,
            vad: remote_config::current().vad,
        }
    }
}

/// Resultado no exitoso de un job de lote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BatchError {
    /// Corte voluntario (p. ej. `"user_returned"`): NO es un fallo — el
    /// planner hace `requeue` sin quemar intento y descarga el modelo.
    Aborted(&'static str),
    /// Fallo real (decode, carga del motor, inferencia, escritura): camino de
    /// `fail` con intento, como antes.
    Failed(String),
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BatchError::Aborted(reason) => write!(f, "aborted: {}", reason),
            BatchError::Failed(e) => f.write_str(e),
        }
    }
}

impl From<String> for BatchError {
    fn from(e: String) -> Self {
        BatchError::Failed(e)
    }
}

/// Pura. ¿Cortar el job antes del siguiente chunk? Solo en la rama `Away` y
/// solo si hubo entrada de teclado/ratón hace menos de `AWAY_AFTER` (la
/// persona volvió). `None` (no se pudo leer / no Windows) no aborta: el gate ya
/// exigió ausencia para entrar a esta rama.
pub(crate) fn should_abort(branch: GateBranch, input_idle: Option<Duration>) -> bool {
    branch == GateBranch::Away && input_idle.is_some_and(|d| d < presence::AWAY_AFTER)
}

/// Construye el detector de voz de UN canal según `vad` (AC-17). Silero crea
/// su propio procesador (no el del vivo); si su sesión ONNX no carga, el canal
/// sigue con la compuerta de energía y se reporta `"energy_fallback"`. Devuelve
/// el gate y su `kind()`.
fn make_gate(vad: VadKind) -> (Box<dyn VoiceGate>, &'static str) {
    let gate: Box<dyn VoiceGate> = match vad {
        VadKind::Energy => Box::new(EnergyGate::new()),
        VadKind::Silero => match SileroGate::new() {
            Ok(g) => Box::new(g),
            Err(e) => {
                warn!("[batch] {}; se usa la compuerta de energía como respaldo", e);
                Box::new(EnergyFallbackGate::new())
            }
        },
    };
    let kind = gate.kind();
    (gate, kind)
}

/// Pura. Detector reportado por job a partir del de cada canal: si alguno cayó
/// al respaldo, el job es `energy_fallback` (es lo que la telemetría debe ver).
fn job_vad_kind(previous: Option<&'static str>, channel: &'static str) -> &'static str {
    match previous {
        Some("energy_fallback") => "energy_fallback",
        _ => channel,
    }
}

/// Métricas de un job de lote — el instrumento de la F1 para decidir el flip:
/// WER se compara contra el transcripts.json del streaming; RTF y pico de RAM
/// calibran el planner de la F2.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchMetrics {
    /// Duración del audio decodificado (max de ambos canales), en segundos.
    pub audio_secs: f64,
    /// Suma de regiones habladas de ambos canales, en segundos.
    pub voiced_secs: f64,
    pub wall_ms: u64,
    /// `wall / audio`: <1.0 = más rápido que tiempo real.
    pub rtf: f64,
    pub segments: usize,
    pub words: usize,
    pub discarded_hallucinations: usize,
    pub output_file: String,
    /// Detector de voz con el que corrió el job: `silero|energy|energy_fallback`.
    pub vad: &'static str,
    /// Milisegundos que tardó `ensure_stt_warm_parakeet` en ESTE job (0 si el
    /// modelo ya estaba residente).
    pub load_ms: u64,
    /// Mínimo de `last_sys_avail_mb()` observado antes de cada chunk y al
    /// terminar (RAM libre del sistema en su peor momento del job).
    pub min_sys_avail_mb: Option<u64>,
    /// CPU propia del proceso durante el job (user + kernel, `GetProcessTimes`);
    /// `None` fuera de Windows o si la lectura falla.
    pub proc_cpu_ms: Option<u64>,
    /// `proc_cpu_ms * 100 / wall_ms` (100 % = un core), calculado por la pura
    /// `utils::proc_cpu_pct_avg`.
    pub proc_cpu_pct_avg: Option<f64>,
    /// Hilos del encoder con los que se cargó la sesión (configuración efectiva).
    pub encoder_threads: usize,
    /// Hilos de las sesiones chicas (decoder_joint y preprocesador).
    pub small_threads: usize,
    /// Espera activa de ORT permitida en las sesiones de Parakeet.
    pub spinning: bool,
}

/// Pura. Mínimo corrido de la RAM libre del sistema: ignora lecturas ausentes y
/// conserva el menor valor visto.
fn fold_min_avail(current: Option<u64>, sample: Option<u64>) -> Option<u64> {
    match (current, sample) {
        (Some(c), Some(s)) => Some(c.min(s)),
        (None, s) => s,
        (c, None) => c,
    }
}

/// Configuración de hilos/spinning con la que cargan las sesiones de Parakeet
/// ahora mismo: la misma función pura que usa `init_session`, con el perfil de
/// hardware y el tuning vigente. Devuelve `(encoder_threads, small_threads, spinning)`.
fn session_config_for_metrics() -> (usize, usize, bool) {
    let hw = crate::audio::hardware_detector::HardwareProfile::detect();
    let cfg = remote_config::current();
    let enc = crate::parakeet_engine::model::parakeet_session_tuning(
        "encoder-model",
        hw.physical_cores,
        hw.cpu_cores,
        &cfg,
    );
    let small = crate::parakeet_engine::model::parakeet_session_tuning(
        "decoder_joint-model",
        hw.physical_cores,
        hw.cpu_cores,
        &cfg,
    );
    (
        enc.intra_threads.unwrap_or(1),
        small.intra_threads.unwrap_or(1),
        cfg.allow_spinning,
    )
}

/// Comando DEV (F1 del plan de lote, sin UI): corre el pipeline por lote sobre
/// una carpeta de grabación existente y escribe `transcripts.batch.json` AL
/// LADO del `transcripts.json` de streaming — nunca lo pisa. Se invoca desde
/// la consola de DevTools para medir WER sobre AAC 64k y RTF real:
/// `await __TAURI__.core.invoke('batch_transcribe_folder', { folderPath: '...' })`
#[tauri::command]
pub async fn batch_transcribe_folder<R: Runtime>(
    app: AppHandle<R>,
    folder_path: String,
) -> Result<BatchMetrics, String> {
    transcribe_folder(
        &app,
        Path::new(&folder_path),
        "transcripts.batch.json",
        &JobOptions::default(),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Corre el lote completo sobre una carpeta de grabación (`audio.mp4` dentro).
/// Escribe los segmentos a `output_filename` en la misma carpeta. Con
/// `opts.branch == Away` puede devolver `BatchError::Aborted("user_returned")`
/// entre chunks (sin escribir `output_filename`); el lease se suelta por Drop
/// y el decoder mata a ffmpeg al soltarse (`kill_on_drop`).
pub(crate) async fn transcribe_folder<R: Runtime>(
    app: &AppHandle<R>,
    folder: &Path,
    output_filename: &str,
    opts: &JobOptions,
) -> Result<BatchMetrics, BatchError> {
    let _inference_permit = crate::audio::diarization::control::acquire_asr().await;
    let audio_path = folder.join("audio.mp4");
    if !audio_path.exists() {
        return Err(BatchError::Failed(format!("No existe {}", audio_path.display())));
    }
    let ffmpeg = crate::audio::ffmpeg::find_ffmpeg_path()
        .ok_or_else(|| "ffmpeg no disponible para el decode por lote".to_string())?;

    // Lease ANTES de calentar: desde aquí ni el logout ni el reposo de tier
    // Low descargan el motor a mitad del job (se suelta al salir por Drop,
    // también en error).
    let _lease = engine::BatchSttLease::acquire();

    // Evidencia del pico de carga en modo lote (calibra BATCH_HEADROOM_MB, F0c).
    crate::logging::mem_sampler::snapshot_now("batch-load");
    let load_started = Instant::now();
    let warm = engine::ensure_stt_warm_parakeet(app, "batch").await?;
    // 0 si el modelo ya estaba residente: la carga es parte del costo del job
    // solo cuando este job la pagó.
    let load_ms = match &warm {
        WarmOutcome::Loaded { .. } => load_started.elapsed().as_millis() as u64,
        _ => 0,
    };
    match warm {
        WarmOutcome::SkippedNoSession => {
            return Err(BatchError::Failed(
                "Sin sesión: el lote no transcribe (mismo gate que la grabación)".into(),
            ))
        }
        WarmOutcome::SkippedRegistration => {
            return Err(BatchError::Failed(
                "Registro incompleto: el lote no transcribe".into(),
            ))
        }
        _ => {}
    }
    let engine_arc = parakeet_engine()?;
    info!(
        "[batch] job en rama {} (vad pedido {:?})",
        opts.branch.as_str(),
        opts.vad
    );

    let start = Instant::now();
    // CPU propia al inicio del trabajo de inferencia (el delta con la lectura
    // final es el costo del job; la carga del modelo queda fuera a propósito).
    let cpu_start_ms = crate::utils::process_cpu_time_ms();
    let mut min_avail: Option<u64> = None;
    let lang_pref = crate::get_language_preference_internal();
    let mut drafts: Vec<BatchSegmentDraft> = Vec::new();
    let mut audio_secs = 0f64;
    let mut voiced_secs = 0f64;
    let mut discarded = 0usize;
    let mut vad_used: Option<&'static str> = None;

    for channel in [BatchChannel::Left, BatchChannel::Right] {
        let mut decoder = ChannelDecoder::spawn(ffmpeg.clone(), &audio_path, channel).await?;
        let (mut gate, gate_kind) = make_gate(opts.vad);
        vad_used = Some(job_vad_kind(vad_used, gate_kind));
        let mut channel_samples = 0usize;

        // Un canal completo a la vez: ventana → gate → regiones cerradas →
        // chunks → inferencia. Nada retiene el canal entero en RAM.
        while let Some(window) = decoder.next_window().await? {
            channel_samples += window.len();
            gate.push(&window);
            for region in gate.take_closed() {
                process_region(
                    &engine_arc,
                    region,
                    channel,
                    lang_pref.as_deref(),
                    &mut drafts,
                    &mut voiced_secs,
                    &mut discarded,
                    &mut min_avail,
                    opts.branch,
                    None,
                )
                .await?;
            }
        }
        for region in gate.finish() {
            process_region(
                &engine_arc,
                region,
                channel,
                lang_pref.as_deref(),
                &mut drafts,
                &mut voiced_secs,
                &mut discarded,
                &mut min_avail,
                opts.branch,
                None,
            )
            .await?;
        }
        decoder.finish().await?;

        audio_secs = audio_secs.max(channel_samples as f64 / SAMPLE_RATE as f64);
        info!(
            "[batch] canal {:?} listo: {:.1}s de audio, {} borradores acumulados",
            channel,
            channel_samples as f64 / SAMPLE_RATE as f64,
            drafts.len()
        );
    }

    let segments = build_segments(drafts);
    let words: usize = segments
        .iter()
        .map(|s| s.text.split_whitespace().count())
        .sum();
    let count = write_transcripts(folder, output_filename, &segments)?;

    let wall_ms = start.elapsed().as_millis() as u64;
    let rtf = if audio_secs > 0.0 {
        (wall_ms as f64 / 1000.0) / audio_secs
    } else {
        0.0
    };
    crate::logging::mem_sampler::snapshot_now("batch-done");
    min_avail = fold_min_avail(min_avail, crate::logging::mem_sampler::last_sys_avail_mb());
    let proc_cpu_ms = match (cpu_start_ms, crate::utils::process_cpu_time_ms()) {
        (Some(a), Some(b)) => Some(b.saturating_sub(a)),
        _ => None,
    };
    let (encoder_threads, small_threads, spinning) = session_config_for_metrics();

    let metrics = BatchMetrics {
        audio_secs,
        voiced_secs,
        wall_ms,
        rtf,
        segments: count,
        words,
        discarded_hallucinations: discarded,
        output_file: folder.join(output_filename).to_string_lossy().to_string(),
        vad: vad_used.unwrap_or("energy"),
        load_ms,
        min_sys_avail_mb: min_avail,
        proc_cpu_ms,
        proc_cpu_pct_avg: crate::utils::proc_cpu_pct_avg(proc_cpu_ms, wall_ms),
        encoder_threads,
        small_threads,
        spinning,
    };
    info!(
        "[batch] job listo: {:.1}s audio, {:.1}s con voz ({}), {} segmentos, {} palabras, RTF {:.2}",
        metrics.audio_secs,
        metrics.voiced_secs,
        metrics.vad,
        metrics.segments,
        metrics.words,
        metrics.rtf
    );
    Ok(metrics)
}

/// Trocea una región y transcribe sus chunks, acumulando borradores con el
/// mismo post-procesado que el worker de streaming (anti-hallucination +
/// enhance). Antes de CADA chunk evalúa el aborto por regreso (`should_abort`):
/// un job de ausencia se corta en ≤ 1 chunk (≤ 30 s de audio) al volver la
/// persona.
#[allow(clippy::too_many_arguments)]
async fn process_region(
    engine: &Arc<crate::parakeet_engine::ParakeetEngine>,
    region: VoicedRegion,
    channel: BatchChannel,
    lang_pref: Option<&str>,
    drafts: &mut Vec<BatchSegmentDraft>,
    voiced_secs: &mut f64,
    discarded: &mut usize,
    min_avail: &mut Option<u64>,
    branch: GateBranch,
    chunk_floor: Option<f32>,
) -> Result<f64, BatchError> {
    *voiced_secs += region.duration_secs();
    // Segundos que de verdad llegaron a Parakeet (el piso puede saltar chunks).
    let mut sent_secs = 0f64;
    for chunk in chunk_region(region) {
        if should_abort(branch, presence::input_idle()) {
            info!("[batch] la persona volvió: se aborta el job de ausencia entre chunks");
            return Err(BatchError::Aborted("user_returned"));
        }
        // Piso de energía por chunk (el `NOISE_ENERGY_THRESHOLD` del vivo,
        // worker.rs): un chunk casi sin señal no se manda a Parakeet. `None` en
        // producción hoy; lo mide P11 (scripts/stt_bench/2026-10-09_silero_variantes).
        if chunk_floor.is_some_and(|floor| chunk_energy(&chunk.samples) < floor) {
            continue;
        }
        *min_avail = fold_min_avail(*min_avail, crate::logging::mem_sampler::last_sys_avail_mb());
        let start_secs = chunk.start_secs();
        let duration_secs = chunk.duration_secs();
        sent_secs += duration_secs;
        let raw = transcribe_chunk(engine, chunk).await?;
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        if spanish_postprocess::is_hallucination(raw, lang_pref) {
            *discarded += 1;
            info!("[batch] hallucination descartada: '{}'", raw);
            continue;
        }
        drafts.push(BatchSegmentDraft {
            // Orden obligado: is_hallucination → enhance → apply (correcciones
            // de términos al final para que el casing del canonical mande).
            text: crate::audio::transcription::stt_corrections::apply(
                &spanish_postprocess::enhance(raw, "es"),
            ),
            start_secs,
            duration_secs,
            source_type: channel.source_type(),
        });
    }
    Ok(sent_secs)
}

/// Pura. Energía media (media de cuadrados) de un chunk, la misma medida que el
/// piso del vivo (`worker.rs`, `NOISE_ENERGY_THRESHOLD = 2.5e-4`).
pub(crate) fn chunk_energy(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().map(|&x| x * x).sum::<f32>() / samples.len() as f32
}

/// Inferencia de UN chunk en el blocking pool (#16). `Handle::block_on` es
/// legal en un hilo de `spawn_blocking` (no es worker del runtime), y el poll
/// del futuro ejecuta el cómputo ONNX ahí mismo.
///
/// Prioridad (hotfix 0.2.64, D4): con la persona presente, ese hilo baja a
/// `THREAD_PRIORITY_LOWEST` mientras dura el chunk. El guard se crea DENTRO del
/// closure (es el hilo que computa) y restaura la prioridad previa al soltarse,
/// antes de que el hilo vuelva al pool.
async fn transcribe_chunk(
    engine: &Arc<crate::parakeet_engine::ParakeetEngine>,
    chunk: AudioChunk,
) -> Result<String, String> {
    let mut samples = chunk.samples;
    // El gate ya aplicó DC + high-pass; la normalización de pico va por chunk
    // (por bloque de 100 ms bombearía el ruido de fondo).
    crate::audio::dsp::peak_normalize_minus3db(&mut samples);

    let engine = engine.clone();
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let _priority = match chunk_priority(presence::input_idle()) {
            ChunkPriority::Lowest => LowestPriorityGuard::enter(),
            ChunkPriority::Normal => None,
        };
        handle.block_on(engine.transcribe_audio(samples))
    })
    .await
    .map_err(|e| format!("batch transcribe join: {}", e))?
    .map_err(|e| {
        warn!("[batch] inferencia falló: {}", e);
        e.to_string()
    })
}

fn parakeet_engine() -> Result<Arc<crate::parakeet_engine::ParakeetEngine>, String> {
    let guard = crate::parakeet_engine::commands::PARAKEET_ENGINE
        .lock()
        .map_err(|e| format!("Parakeet engine mutex poisoned: {}", e))?;
    guard
        .as_ref()
        .cloned()
        .ok_or_else(|| "Parakeet sin inicializar tras ensure_stt_warm_parakeet".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_abort_tabla() {
        let s30 = Some(Duration::from_secs(30));
        let m11 = Some(Duration::from_secs(11 * 60));
        let casos: &[(GateBranch, Option<Duration>, bool, &str)] = &[
            (GateBranch::Away, s30, true, "ausencia + entrada hace 30 s ⇒ volvió"),
            (GateBranch::Away, m11, false, "ausencia + 11 min quieta ⇒ sigue fuera"),
            (GateBranch::Away, None, false, "ausencia + sin lectura ⇒ no aborta"),
            (GateBranch::Normal, s30, false, "normal nunca aborta"),
            (GateBranch::Drain, s30, false, "drenaje nunca aborta"),
        ];
        for (branch, idle, esperado, caso) in casos {
            assert_eq!(should_abort(*branch, *idle), *esperado, "{}", caso);
        }
    }

    #[test]
    fn should_abort_en_el_borde_de_away_after() {
        // Justo en AWAY_AFTER la persona sigue ausente (misma frontera que `is_away`).
        assert!(!should_abort(GateBranch::Away, Some(presence::AWAY_AFTER)));
        assert!(should_abort(
            GateBranch::Away,
            Some(presence::AWAY_AFTER - Duration::from_millis(1))
        ));
    }

    #[test]
    fn job_options_default_es_normal_y_no_aborta() {
        let o = JobOptions::default();
        assert_eq!(o.branch, GateBranch::Normal);
        assert_eq!(o.vad, remote_config::current().vad);
        assert!(!should_abort(o.branch, Some(Duration::ZERO)));
    }

    #[test]
    fn job_vad_kind_tabla() {
        assert_eq!(job_vad_kind(None, "silero"), "silero");
        assert_eq!(job_vad_kind(Some("silero"), "silero"), "silero");
        assert_eq!(job_vad_kind(Some("silero"), "energy_fallback"), "energy_fallback");
        assert_eq!(job_vad_kind(Some("energy_fallback"), "silero"), "energy_fallback");
        assert_eq!(job_vad_kind(None, "energy"), "energy");
    }

    #[test]
    fn make_gate_respeta_el_vad_pedido() {
        let (gate, kind) = make_gate(VadKind::Energy);
        assert_eq!(kind, "energy");
        assert_eq!(gate.kind(), "energy");
        // Silero embebido carga en tests; si no, el respaldo debe reportarse.
        let (gate, kind) = make_gate(VadKind::Silero);
        assert_eq!(gate.kind(), kind);
        assert!(kind == "silero" || kind == "energy_fallback", "kind {kind}");
    }

    #[test]
    fn fold_min_avail_tabla() {
        assert_eq!(fold_min_avail(None, None), None);
        assert_eq!(fold_min_avail(None, Some(900)), Some(900));
        assert_eq!(fold_min_avail(Some(900), None), Some(900));
        assert_eq!(fold_min_avail(Some(900), Some(600)), Some(600));
        assert_eq!(fold_min_avail(Some(600), Some(900)), Some(600));
    }

    /// Span absoluto `(inicio, fin)` en muestras de una región.
    fn region_span(r: &VoicedRegion) -> (u64, u64) {
        (r.start_sample_abs, r.start_sample_abs + r.samples.len() as u64)
    }

    fn region_json(r: &VoicedRegion, channel: BatchChannel) -> serde_json::Value {
        serde_json::json!({
            "channel": channel.source_type(),
            "start": r.start_sample_abs as f64 / SAMPLE_RATE as f64,
            "dur": r.duration_secs(),
        })
    }

    /// Recorta cada región de Silero a los tramos donde la compuerta de energía
    /// también marcó voz (variante `intersect` de P11). Los cortes se alinean a
    /// bloques de 100 ms (invariante del chunker) y se descartan pedazos de menos
    /// de 300 ms, el mismo mínimo de voz que usa el gate de Silero.
    fn intersect_regions(silero: Vec<VoicedRegion>, energy: &[(u64, u64)]) -> Vec<VoicedRegion> {
        use super::super::energy_gate::BLOCK_SAMPLES;
        let block = BLOCK_SAMPLES as u64;
        let mut out = Vec::new();
        for r in silero {
            let (s0, s1) = region_span(&r);
            for &(a, b) in energy {
                let (lo, hi) = (a.max(s0), b.min(s1));
                if hi <= lo {
                    continue;
                }
                let from = (lo - s0) / block;
                let to = (hi - s0).div_ceil(block).min(r.block_rms.len() as u64);
                if to < from + 3 {
                    continue;
                }
                let (fs, ts) = ((from * block) as usize, (to * block) as usize);
                out.push(VoicedRegion {
                    start_sample_abs: s0 + from * block,
                    samples: r.samples[fs..ts].to_vec(),
                    block_rms: r.block_rms[from as usize..to as usize].to_vec(),
                });
            }
        }
        out.sort_by_key(|r| r.start_sample_abs);
        out
    }

    #[test]
    fn intersect_regions_recorta_a_bloques_y_descarta_pedazos_cortos() {
        let b = 1600u64;
        let region = |start_block: u64, blocks: usize| VoicedRegion {
            start_sample_abs: start_block * b,
            samples: (0..blocks * 1600).map(|i| i as f32).collect(),
            block_rms: vec![0.1; blocks],
        };
        // Silero: bloques 10..30. Energía: 15.5..20 (corta a 15..20) y 28..28.2 (< 3 bloques).
        let got = intersect_regions(vec![region(10, 20)], &[(15 * b + 800, 20 * b), (28 * b, 28 * b + 300)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].start_sample_abs, 15 * b);
        assert_eq!(got[0].block_rms.len(), 5);
        assert_eq!(got[0].samples.len(), 5 * 1600);
        assert_eq!(got[0].samples[0], (5 * 1600) as f32, "las muestras salen del offset correcto");
        // Sin solape no queda nada.
        assert!(intersect_regions(vec![region(10, 20)], &[(0, 5 * b)]).is_empty());
    }

    #[test]
    fn chunk_energy_es_media_de_cuadrados() {
        assert_eq!(chunk_energy(&[]), 0.0);
        assert!((chunk_energy(&[0.5, -0.5]) - 0.25).abs() < 1e-6);
        assert!(chunk_energy(&[0.01; 100]) < 2.5e-4, "−40 dBFS queda bajo el piso del vivo");
    }

    /// Banco de STT (CM-1, `/stt-bench`; no corre en CI). Recorre las sesiones
    /// de `MAITY_BENCH_SET` (carpetas con `audio.mp4`, p. ej. el Set Maity v1 o
    /// grabaciones reales) y corre cada una con `vad=energy` y `vad=silero` por
    /// la MISMA ruta que `transcribe_folder`: `ChannelDecoder` → `make_gate` →
    /// `process_region` (troceo, normalización, Parakeet, anti-alucinación y
    /// post-proceso). Lo único distinto es que el motor se carga directo desde
    /// `MAITY_BENCH_MODELS` (sin AppHandle ni gates de sesión) y que además de
    /// los segmentos guarda las regiones que el detector mandó a Parakeet.
    /// Escribe `result_<vad>.json` junto a cada `audio.mp4`; si ya existe, lo
    /// salta (se puede reanudar). Opcional: `MAITY_BENCH_ONLY` = prefijo de la
    /// carpeta; `MAITY_BENCH_FFMPEG` = ruta a ffmpeg.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore]
    async fn bench_vad_sobre_sesiones() {
        let Ok(set_dir) = std::env::var("MAITY_BENCH_SET") else {
            return;
        };
        let models = std::env::var("MAITY_BENCH_MODELS").expect("MAITY_BENCH_MODELS");
        let only = std::env::var("MAITY_BENCH_ONLY").ok();
        let ffmpeg = std::env::var("MAITY_BENCH_FFMPEG")
            .map(std::path::PathBuf::from)
            .ok()
            .or_else(crate::audio::ffmpeg::find_ffmpeg_path)
            .expect("ffmpeg (MAITY_BENCH_FFMPEG)");

        let engine = crate::parakeet_engine::ParakeetEngine::new_with_models_dir(Some(models.into()))
            .expect("engine");
        engine.discover_models().await.expect("discover");
        engine
            .load_model("parakeet-tdt-0.6b-v3-int8")
            .await
            .expect("load parakeet");
        let engine = Arc::new(engine);

        let mut dirs: Vec<_> = std::fs::read_dir(&set_dir)
            .expect("set dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("audio.mp4").exists())
            .filter(|p| {
                only.as_deref().map_or(true, |o| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(o))
                })
            })
            .collect();
        dirs.sort();

        // Variantes (P11): energy | silero | silero_floor | intersect.
        let variants: Vec<String> = std::env::var("MAITY_BENCH_VARIANTS")
            .unwrap_or_else(|_| "energy,silero".into())
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        for dir in dirs {
            for tag in variants.iter().map(String::as_str) {
                let (vad, floor, intersect) = match tag {
                    "energy" => (VadKind::Energy, None, false),
                    "silero" => (VadKind::Silero, None, false),
                    "silero_floor" => (VadKind::Silero, Some(2.5e-4f32), false),
                    "silero_floor_low" => (VadKind::Silero, Some(3.2e-6f32), false),
                    "intersect" => (VadKind::Silero, None, true),
                    other => panic!("variante desconocida: {other}"),
                };
                let out = dir.join(format!("result_{tag}.json"));
                if out.exists() {
                    continue;
                }
                let audio = dir.join("audio.mp4");
                let started = Instant::now();
                let cpu0 = crate::utils::process_cpu_time_ms();
                let mut drafts: Vec<BatchSegmentDraft> = Vec::new();
                let mut regions: Vec<serde_json::Value> = Vec::new();
                let (mut voiced, mut discarded, mut min_avail) = (0f64, 0usize, None);
                let mut sent = 0f64;
                let mut kind: &'static str = match tag {
                    "energy" => "energy",
                    _ => "silero",
                };
                for channel in [BatchChannel::Left, BatchChannel::Right] {
                    let mut dec = ChannelDecoder::spawn(ffmpeg.clone(), &audio, channel)
                        .await
                        .expect("decoder");
                    let (mut gate, k) = make_gate(vad);
                    kind = job_vad_kind(Some(kind), k);
                    // `intersect`: además corre la compuerta de energía sobre las mismas
                    // ventanas y, al cerrar el canal, recorta las regiones de Silero a los
                    // tramos que la compuerta también marcó. Retiene el audio con voz del
                    // canal: sirve para medir, no es la implementación de producción.
                    let mut energy_gate = intersect.then(EnergyGate::new);
                    let mut energy_spans: Vec<(u64, u64)> = Vec::new();
                    let mut held: Vec<VoicedRegion> = Vec::new();
                    let mut ready: Vec<VoicedRegion> = Vec::new();
                    while let Some(w) = dec.next_window().await.expect("window") {
                        gate.push(&w);
                        ready.extend(gate.take_closed());
                        if let Some(eg) = energy_gate.as_mut() {
                            eg.push(&w);
                            energy_spans.extend(eg.take_closed().iter().map(region_span));
                            held.append(&mut ready);
                            continue;
                        }
                        for r in ready.drain(..) {
                            regions.push(region_json(&r, channel));
                            sent += process_region(&engine, r, channel, Some("es"), &mut drafts,
                                &mut voiced, &mut discarded, &mut min_avail, GateBranch::Normal, floor)
                                .await
                                .expect("region");
                        }
                    }
                    ready.extend(gate.finish());
                    if let Some(eg) = energy_gate.as_mut() {
                        energy_spans.extend(eg.finish().iter().map(region_span));
                        held.append(&mut ready);
                        ready = intersect_regions(held, &energy_spans);
                    }
                    for r in ready {
                        regions.push(region_json(&r, channel));
                        sent += process_region(&engine, r, channel, Some("es"), &mut drafts,
                            &mut voiced, &mut discarded, &mut min_avail, GateBranch::Normal, floor)
                            .await
                            .expect("region");
                    }
                    dec.finish().await.expect("decoder finish");
                }
                let cpu_ms = match (cpu0, crate::utils::process_cpu_time_ms()) {
                    (Some(a), Some(b)) => Some(b.saturating_sub(a)),
                    _ => None,
                };
                let segments: Vec<_> = drafts
                    .iter()
                    .map(|d| serde_json::json!({
                        "channel": d.source_type,
                        "start": d.start_secs,
                        "dur": d.duration_secs,
                        "text": d.text,
                    }))
                    .collect();
                let doc = serde_json::json!({
                    "variant": tag,
                    "vad": kind,
                    "voiced_secs": voiced,
                    "sent_secs": sent,
                    "wall_ms": started.elapsed().as_millis() as u64,
                    "proc_cpu_ms": cpu_ms,
                    "discarded_hallucinations": discarded,
                    "regions": regions,
                    "segments": segments,
                });
                std::fs::write(&out, serde_json::to_string_pretty(&doc).unwrap()).expect("write");
                println!(
                    "{} {}: {:.1}s con voz, {} regiones, {} segmentos, {} ms",
                    dir.display(),
                    kind,
                    voiced,
                    doc["regions"].as_array().map_or(0, |a| a.len()),
                    drafts.len(),
                    doc["wall_ms"]
                );
            }
        }
    }

    #[test]
    fn batch_error_string_es_fallo_y_display() {
        let e: BatchError = "decode roto".to_string().into();
        assert_eq!(e, BatchError::Failed("decode roto".into()));
        assert_eq!(e.to_string(), "decode roto");
        assert_eq!(BatchError::Aborted("user_returned").to_string(), "aborted: user_returned");
    }
}
