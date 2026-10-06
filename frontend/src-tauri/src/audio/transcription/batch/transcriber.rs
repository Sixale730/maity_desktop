// audio/transcription/batch/transcriber.rs
//
// Orquestador del lote: decodifica los dos canales del audio.mp4, filtra voz
// con la compuerta de energía, trocea en chunks de 10-30 s y transcribe con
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
use super::energy_gate::{EnergyGate, VoicedRegion};
use super::planner::GateBranch;
use super::presence;
use super::remote_config::{self, VadKind};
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
    match engine::ensure_stt_warm_parakeet(app, "batch").await? {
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
    let lang_pref = crate::get_language_preference_internal();
    let mut drafts: Vec<BatchSegmentDraft> = Vec::new();
    let mut audio_secs = 0f64;
    let mut voiced_secs = 0f64;
    let mut discarded = 0usize;

    for channel in [BatchChannel::Left, BatchChannel::Right] {
        let mut decoder = ChannelDecoder::spawn(ffmpeg.clone(), &audio_path, channel).await?;
        let mut gate = EnergyGate::new();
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
                    opts.branch,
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
                opts.branch,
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

    let metrics = BatchMetrics {
        audio_secs,
        voiced_secs,
        wall_ms,
        rtf,
        segments: count,
        words,
        discarded_hallucinations: discarded,
        output_file: folder.join(output_filename).to_string_lossy().to_string(),
    };
    info!(
        "[batch] job listo: {:.1}s audio, {:.1}s con voz, {} segmentos, {} palabras, RTF {:.2}",
        metrics.audio_secs, metrics.voiced_secs, metrics.segments, metrics.words, metrics.rtf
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
    branch: GateBranch,
) -> Result<(), BatchError> {
    *voiced_secs += region.duration_secs();
    for chunk in chunk_region(region) {
        if should_abort(branch, presence::input_idle()) {
            info!("[batch] la persona volvió: se aborta el job de ausencia entre chunks");
            return Err(BatchError::Aborted("user_returned"));
        }
        let start_secs = chunk.start_secs();
        let duration_secs = chunk.duration_secs();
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
    Ok(())
}

/// Inferencia de UN chunk en el blocking pool (#16). `Handle::block_on` es
/// legal en un hilo de `spawn_blocking` (no es worker del runtime), y el poll
/// del futuro ejecuta el cómputo ONNX ahí mismo.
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
    tokio::task::spawn_blocking(move || handle.block_on(engine.transcribe_audio(samples)))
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
    fn batch_error_string_es_fallo_y_display() {
        let e: BatchError = "decode roto".to_string().into();
        assert_eq!(e, BatchError::Failed("decode roto".into()));
        assert_eq!(e.to_string(), "decode roto");
        assert_eq!(BatchError::Aborted("user_returned").to_string(), "aborted: user_returned");
    }
}
