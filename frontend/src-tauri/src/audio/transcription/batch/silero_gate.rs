// audio/transcription/batch/silero_gate.rs
//
// Detector de voz Silero para el LOTE (hotfix 0.2.64, bloque D de la spec):
// la compuerta de energía marca como voz 4–8× más audio del que se habla y el
// vivo era barato precisamente por Silero. Este gate envuelve su PROPIO
// `ContinuousVadProcessor::new(16_000, 600)` (no toca el del vivo ni el crate
// vendorizado, regla #01) y produce las mismas `VoicedRegion` que la compuerta
// de energía, así el chunker y el transcriptor no cambian.
//
// Flujo por bloque de 100 ms (`BLOCK_SAMPLES`):
//   1. el bloque CRUDO va al VAD (de a un bloque: `process_audio` tiene un tope
//      defensivo de 5 s de buffer y una ventana de ~60 s del decoder entera
//      perdería 55 s);
//   2. el mismo bloque, con `dc_remove` + `high_pass_80hz` (estado del HP
//      continuo entre bloques, igual que `EnergyGate`), entra a un ring de audio
//      ya filtrado — de ahí salen las muestras y el RMS por bloque de cada región;
//   3. cada `SpeechSegment` se convierte a un span absoluto en muestras
//      (`ms × 16`) y se fusiona con el anterior si el hueco es ≤ 800 ms;
//   4. un span se cierra cuando el VAD ya cerró su último segmento por silencio
//      (`ended_by_silence`) y pasó el hueco de fusión + un margen de latencia, o
//      al `finish`. Al cerrar: < 300 ms de voz se descarta; si no, pre-pad 200 ms
//      + hangover 500 ms, inicio y fin alineados a `BLOCK_SAMPLES` (el
//      `debug_assert` del chunker exige `samples.len() == block_rms.len() * 1600`).
//
// El ring guarda al menos `RING_KEEP_SAMPLES` (5 s ≥ 3 s) y, con un span
// abierto, todo desde su inicio menos el pre-pad: la memoria queda acotada a la
// región abierta, igual que en `EnergyGate`.
//
// Las piezas de decisión (`merge_spans`, `pad_and_align`, `min_voiced_ok`,
// `build_region`) son puras y se prueban sin cargar Silero.

use std::collections::VecDeque;

use log::warn;

use crate::audio::dsp::{dc_remove, high_pass_80hz, HighPassState};
use crate::audio::vad::{ContinuousVadProcessor, SpeechSegment};

use super::decoder::SAMPLE_RATE;
use super::energy_gate::{VoiceGate, VoicedRegion, BLOCK_SAMPLES};

/// Muestras por milisegundo a 16 kHz.
const SAMPLES_PER_MS: u64 = SAMPLE_RATE as u64 / 1000;
/// `redemption_time` del procesador del LOTE (el del vivo no se toca).
const VAD_REDEMPTION_MS: u32 = 600;
/// Huecos de hasta 800 ms entre segmentos de Silero quedan dentro de la región.
const MAX_GAP_SAMPLES: u64 = 800 * SAMPLES_PER_MS;
/// Contexto antes de la voz (200 ms) para no cortar ataques.
const PREPAD_SAMPLES: u64 = 200 * SAMPLES_PER_MS;
/// Cola tras la última voz (500 ms).
const HANGOVER_SAMPLES: u64 = 500 * SAMPLES_PER_MS;
/// Regiones con menos voz que esto (300 ms) se descartan como ruido/click.
const MIN_VOICED_SAMPLES: u64 = 300 * SAMPLES_PER_MS;
/// Latencia máxima entre el inicio de un segmento y su entrega por el VAD
/// (force-cut a 2 s + redemption de 600 ms + chunks de 30 ms, redondeado). Un
/// span no se cierra hasta que el stream avanzó `MAX_GAP + CLOSE_MARGIN` más
/// allá de su fin: un segmento que llegue después ya no podría fusionarse.
const CLOSE_MARGIN_SAMPLES: u64 = 3 * SAMPLE_RATE as u64;
/// Audio filtrado que el ring conserva sin span abierto (≥ 3 s de la spec;
/// cubre la latencia de arriba + el pre-pad).
const RING_KEEP_SAMPLES: u64 = 5 * SAMPLE_RATE as u64;

const BLOCK: u64 = BLOCK_SAMPLES as u64;

/// Pura. ¿El span que empieza en `next_start` se fusiona con el que termina en
/// `prev_end`? Solapados o contiguos siempre; con hueco, si es ≤ `max_gap`.
fn merges(prev_end: u64, next_start: u64, max_gap: u64) -> bool {
    next_start <= prev_end.saturating_add(max_gap)
}

/// Pura. Fusiona spans `(start, end)` en muestras (ordenados por inicio) cuyo
/// hueco sea ≤ `max_gap_samples`. Misma regla que aplica el gate incremental.
pub(crate) fn merge_spans(spans: &[(u64, u64)], max_gap_samples: u64) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for &(s, e) in spans {
        if e <= s {
            continue;
        }
        match out.last_mut() {
            Some(last) if merges(last.1, s, max_gap_samples) => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// Pura. Aplica pre-pad y hangover a un span y alinea inicio (hacia abajo) y
/// fin (hacia arriba) a múltiplos de `block`, sin pasar de `stream_end` (lo
/// que el ring tiene hasta ahora): si el fin alineado lo excede, se alinea
/// hacia abajo. Devuelve `(start, end)` con `end >= start`.
pub(crate) fn pad_and_align(
    span: (u64, u64),
    prepad: u64,
    hangover: u64,
    block: u64,
    stream_end: u64,
) -> (u64, u64) {
    let block = block.max(1);
    let start = span.0.saturating_sub(prepad) / block * block;
    let end = span.1.saturating_add(hangover).min(stream_end);
    let mut end = end.div_ceil(block) * block;
    if end > stream_end {
        end = stream_end / block * block;
    }
    (start, end.max(start))
}

/// Pura. ¿La región trae voz suficiente para mandarla a Parakeet?
pub(crate) fn min_voiced_ok(voiced_samples: u64, min_samples: u64) -> bool {
    voiced_samples >= min_samples
}

/// Pura. Extrae del ring (audio YA filtrado con `dc_remove` + `high_pass_80hz`,
/// cuya primera muestra es `ring_start_abs`) la región `span` y calcula el RMS
/// por bloque de 100 ms. `span` se recorta a lo que el ring tiene y a bloques
/// completos; `None` si no queda ningún bloque. Garantiza el invariante del
/// chunker: `samples.len() == block_rms.len() * BLOCK_SAMPLES`.
pub(crate) fn build_region(
    span: (u64, u64),
    ring: &VecDeque<f32>,
    ring_start_abs: u64,
) -> Option<VoicedRegion> {
    let ring_end_abs = ring_start_abs + ring.len() as u64;
    // Inicio: dentro del ring y en frontera de bloque (relativa al ring, cuyo
    // inicio ya es múltiplo de bloque en el gate).
    let mut start = span.0.max(ring_start_abs);
    let rel = (start - ring_start_abs) % BLOCK;
    if rel != 0 {
        start += BLOCK - rel;
    }
    let end = span.1.min(ring_end_abs);
    if end <= start {
        return None;
    }
    let blocks = ((end - start) / BLOCK) as usize;
    if blocks == 0 {
        return None;
    }
    let from = (start - ring_start_abs) as usize;
    let to = from + blocks * BLOCK_SAMPLES;
    let samples: Vec<f32> = ring.range(from..to).copied().collect();
    let block_rms: Vec<f32> = samples
        .chunks_exact(BLOCK_SAMPLES)
        .map(|b| (b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32).sqrt())
        .collect();
    Some(VoicedRegion {
        start_sample_abs: start,
        samples,
        block_rms,
    })
}

/// Pura. Span absoluto `(start, end)` en muestras de un segmento de Silero
/// (timestamps en ms desde el inicio del canal, a 16 kHz).
fn segment_span(seg: &SpeechSegment) -> (u64, u64) {
    let to_samples = |ms: f64| (ms.max(0.0) * SAMPLES_PER_MS as f64).round() as u64;
    (to_samples(seg.start_timestamp_ms), to_samples(seg.end_timestamp_ms))
}

/// Span fusionado todavía abierto.
#[derive(Debug, Clone, Copy)]
struct PendingSpan {
    start: u64,
    end: u64,
    /// Muestras marcadas como voz por Silero (sin contar los huecos fusionados).
    voiced: u64,
    /// ¿El último segmento lo cerró el silencio? (`false` = force-cut, la voz
    /// sigue y el próximo segmento llegará contiguo).
    ended_by_silence: bool,
}

pub(crate) struct SileroGate {
    vad: ContinuousVadProcessor,
    hp: HighPassState,
    /// Muestras crudas que aún no completan un bloque de 100 ms.
    partial: Vec<f32>,
    /// Audio filtrado, solo bloques completos; su primera muestra es `ring_start_abs`.
    ring: VecDeque<f32>,
    ring_start_abs: u64,
    pending: Option<PendingSpan>,
    /// Fin de la última región emitida: la siguiente no la solapa (el
    /// redondeo a bloques podría duplicar hasta 100 ms de audio).
    last_region_end_abs: u64,
    vad_errors: u64,
    closed: Vec<VoicedRegion>,
}

impl SileroGate {
    /// Crea el procesador Silero del lote (16 kHz ⇒ sin resample, redemption
    /// 600 ms). Falla si la sesión ONNX no se puede crear: el transcriptor cae
    /// entonces a la compuerta de energía (`energy_fallback`).
    pub(crate) fn new() -> Result<Self, String> {
        let vad = ContinuousVadProcessor::new(SAMPLE_RATE, VAD_REDEMPTION_MS)
            .map_err(|e| format!("Silero del lote no disponible: {}", e))?;
        Ok(Self {
            vad,
            hp: HighPassState::new(),
            partial: Vec::with_capacity(BLOCK_SAMPLES),
            ring: VecDeque::with_capacity(RING_KEEP_SAMPLES as usize * 2),
            ring_start_abs: 0,
            pending: None,
            last_region_end_abs: 0,
            vad_errors: 0,
            closed: Vec::new(),
        })
    }

    fn ring_end_abs(&self) -> u64 {
        self.ring_start_abs + self.ring.len() as u64
    }

    fn process_block(&mut self, block: Vec<f32>) {
        let block_start = self.ring_end_abs();
        let block_end = block_start + block.len() as u64;

        // 1. VAD sobre el audio crudo, de a un bloque (ver cabecera).
        let (segments, vad_failed) = match self.vad.process_audio(&block) {
            Ok(segs) => (segs, false),
            Err(e) => {
                self.vad_errors += 1;
                if self.vad_errors == 1 || self.vad_errors % 100 == 0 {
                    warn!("[batch] Silero falló en un bloque (#{}): {}", self.vad_errors, e);
                }
                (Vec::new(), true)
            }
        };

        // 2. Ring de audio filtrado (mismo pre-filtro que la compuerta de energía).
        let mut filtered = block;
        dc_remove(&mut filtered);
        high_pass_80hz(&mut filtered, SAMPLE_RATE as f32, &mut self.hp);
        self.ring.extend(filtered);

        // 3. Spans nuevos. Fail-open: un bloque en el que el VAD falló cuenta
        // como voz (mejor transcribir de más que perder lo dicho).
        for seg in &segments {
            let (s, e) = segment_span(seg);
            self.add_span(s, e, seg.ended_by_silence);
        }
        if vad_failed {
            self.add_span(block_start, block_end, true);
        }
        self.maybe_close();
        self.trim_ring();
    }

    fn add_span(&mut self, s: u64, e: u64, ended_by_silence: bool) {
        if e <= s {
            return;
        }
        // La decisión de fusión es la función pura `merge_spans` (la que prueban
        // los tests), aplicada al span abierto + el nuevo.
        let merged = self
            .pending
            .map(|p| merge_spans(&[(p.start, p.end), (s, e)], MAX_GAP_SAMPLES));
        match (self.pending.as_mut(), merged.as_deref()) {
            (Some(p), Some(&[(_, end)])) => {
                p.voiced += e.saturating_sub(s.max(p.end));
                p.end = end;
                p.ended_by_silence = ended_by_silence;
            }
            _ => {
                if let Some(prev) = self.pending.take() {
                    self.close_span(prev);
                }
                self.pending = Some(PendingSpan {
                    start: s,
                    end: e,
                    voiced: e - s,
                    ended_by_silence,
                });
            }
        }
    }

    /// Cierra el span abierto si el VAD ya lo cerró por silencio y el stream
    /// avanzó lo suficiente como para que ningún segmento futuro se le fusione.
    fn maybe_close(&mut self) {
        let ring_end = self.ring_end_abs();
        if let Some(p) = self.pending {
            if p.ended_by_silence
                && ring_end >= p.end + MAX_GAP_SAMPLES + CLOSE_MARGIN_SAMPLES
            {
                self.pending = None;
                self.close_span(p);
            }
        }
    }

    fn close_span(&mut self, p: PendingSpan) {
        if !min_voiced_ok(p.voiced, MIN_VOICED_SAMPLES) {
            return;
        }
        let (start, end) = pad_and_align(
            (p.start, p.end),
            PREPAD_SAMPLES,
            HANGOVER_SAMPLES,
            BLOCK,
            self.ring_end_abs(),
        );
        // Sin solapar la región anterior (ambos bordes ya están en bloque).
        let start = start.max(self.last_region_end_abs);
        if let Some(region) = build_region((start, end), &self.ring, self.ring_start_abs) {
            self.last_region_end_abs =
                region.start_sample_abs + region.samples.len() as u64;
            self.closed.push(region);
        }
    }

    /// Suelta del ring lo que ya no puede formar parte de ninguna región.
    fn trim_ring(&mut self) {
        let ring_end = self.ring_end_abs();
        let mut keep_from = ring_end.saturating_sub(RING_KEEP_SAMPLES);
        if let Some(p) = self.pending {
            keep_from = keep_from.min(p.start.saturating_sub(PREPAD_SAMPLES));
        }
        // Mantener `ring_start_abs` en frontera de bloque.
        let keep_from = keep_from / BLOCK * BLOCK;
        if keep_from > self.ring_start_abs {
            let drop = (keep_from - self.ring_start_abs) as usize;
            self.ring.drain(..drop.min(self.ring.len()));
            self.ring_start_abs += drop as u64;
        }
    }
}

impl VoiceGate for SileroGate {
    fn push(&mut self, samples: &[f32]) {
        let mut offset = 0;
        while offset < samples.len() {
            let need = BLOCK_SAMPLES - self.partial.len();
            let take = need.min(samples.len() - offset);
            self.partial.extend_from_slice(&samples[offset..offset + take]);
            offset += take;
            if self.partial.len() == BLOCK_SAMPLES {
                let block =
                    std::mem::replace(&mut self.partial, Vec::with_capacity(BLOCK_SAMPLES));
                self.process_block(block);
            }
        }
    }

    fn take_closed(&mut self) -> Vec<VoicedRegion> {
        std::mem::take(&mut self.closed)
    }

    /// Fin del canal: vacía el VAD (`flush`) y cierra lo pendiente. El resto de
    /// `partial` (< 100 ms) se descarta, como en la compuerta de energía.
    fn finish(&mut self) -> Vec<VoicedRegion> {
        match self.vad.flush() {
            Ok(segs) => {
                for seg in &segs {
                    let (s, e) = segment_span(seg);
                    self.add_span(s, e, true);
                }
            }
            Err(e) => warn!("[batch] flush de Silero falló: {}", e),
        }
        if let Some(p) = self.pending.take() {
            self.close_span(p);
        }
        self.partial.clear();
        std::mem::take(&mut self.closed)
    }

    fn kind(&self) -> &'static str {
        "silero"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = SAMPLES_PER_MS;

    #[test]
    fn merge_spans_une_huecos_cortos_y_separa_largos() {
        let max_gap = 800 * MS;
        // Hueco de 700 ms ⇒ una sola región.
        let unidos = merge_spans(&[(0, 1000 * MS), (1700 * MS, 2500 * MS)], max_gap);
        assert_eq!(unidos, vec![(0, 2500 * MS)]);
        // Hueco de 900 ms ⇒ dos regiones.
        let separados = merge_spans(&[(0, 1000 * MS), (1900 * MS, 2500 * MS)], max_gap);
        assert_eq!(separados, vec![(0, 1000 * MS), (1900 * MS, 2500 * MS)]);
        // Contiguos (force-cuts de 2 s) y solapados se unen; spans vacíos se ignoran.
        let cadena = merge_spans(
            &[(0, 2000 * MS), (2000 * MS, 4000 * MS), (3900 * MS, 4500 * MS), (5000 * MS, 5000 * MS)],
            max_gap,
        );
        assert_eq!(cadena, vec![(0, 4500 * MS)]);
    }

    #[test]
    fn pad_and_align_a_bloques() {
        let b = BLOCK;
        // Span de 10_100..20_050: pre-pad 3200 ⇒ 6900 → 6400; hangover 8000 ⇒
        // 28_050 → 28_800 (múltiplos de 1600).
        let (s, e) = pad_and_align((10_100, 20_050), 3200, 8000, b, 1_000_000);
        assert_eq!((s, e), (6400, 28_800));
        assert_eq!(s % b, 0);
        assert_eq!(e % b, 0);
        // Pre-pad al inicio del stream no baja de 0.
        assert_eq!(pad_and_align((1000, 5000), 3200, 8000, b, 1_000_000).0, 0);
        // Recorte al final del stream: el hangover no pasa de lo que hay y el fin
        // alineado no lo excede (stream_end no alineado ⇒ hacia abajo).
        let (s2, e2) = pad_and_align((16_000, 30_000), 3200, 8000, b, 33_000);
        assert_eq!(s2, 12_800);
        assert_eq!(e2, 32_000);
        assert!(e2 <= 33_000);
        // Con stream_end alineado el hangover se recorta justo ahí.
        assert_eq!(pad_and_align((16_000, 30_000), 3200, 8000, b, 32_000).1, 32_000);
    }

    #[test]
    fn min_voiced_descarta_300ms() {
        assert!(!min_voiced_ok(299 * MS, MIN_VOICED_SAMPLES));
        assert!(min_voiced_ok(300 * MS, MIN_VOICED_SAMPLES));
        assert!(min_voiced_ok(2000 * MS, MIN_VOICED_SAMPLES));
        assert_eq!(MIN_VOICED_SAMPLES, 4800);
    }

    #[test]
    fn build_region_cumple_el_invariante_del_chunker() {
        // Ring con 20 bloques que arranca en el bloque 10.
        let ring_start = 10 * BLOCK;
        let ring: VecDeque<f32> = (0..20 * BLOCK_SAMPLES).map(|i| (i % 7) as f32 * 0.01).collect();
        let casos: &[(u64, u64)] = &[
            (ring_start, ring_start + 5 * BLOCK),            // alineado
            (ring_start + 100, ring_start + 7 * BLOCK + 13), // desalineado en ambos lados
            (0, u64::MAX),                                   // más grande que el ring
            (ring_start + 3 * BLOCK, ring_start + 4 * BLOCK),// un solo bloque
        ];
        for &(s, e) in casos {
            let r = build_region((s, e), &ring, ring_start).expect("región");
            assert_eq!(r.samples.len(), r.block_rms.len() * 1600, "span {s}..{e}");
            assert!(!r.block_rms.is_empty());
            assert_eq!(r.start_sample_abs % BLOCK, 0);
            assert!(r.start_sample_abs >= ring_start);
            assert!(r.start_sample_abs + r.samples.len() as u64 <= ring_start + ring.len() as u64);
        }
        // Menos de un bloque o fuera del ring ⇒ nada.
        assert!(build_region((ring_start, ring_start + 1599), &ring, ring_start).is_none());
        assert!(build_region((0, ring_start), &ring, ring_start).is_none());
    }

    #[test]
    fn build_region_toma_las_muestras_del_ring_y_su_rms() {
        let ring_start = 2 * BLOCK;
        let mut ring: VecDeque<f32> = VecDeque::new();
        ring.extend(std::iter::repeat(0.0).take(BLOCK_SAMPLES)); // bloque 2: silencio
        ring.extend(std::iter::repeat(0.5).take(BLOCK_SAMPLES)); // bloque 3: 0.5 constante
        let r = build_region((3 * BLOCK, 4 * BLOCK), &ring, ring_start).unwrap();
        assert_eq!(r.start_sample_abs, 3 * BLOCK);
        assert!(r.samples.iter().all(|&s| s == 0.5));
        assert!((r.block_rms[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn silero_sobre_silencio_no_produce_regiones() {
        let mut gate = match SileroGate::new() {
            Ok(g) => g,
            Err(e) => panic!("Silero embebido debe cargar en tests: {e}"),
        };
        assert_eq!(gate.kind(), "silero");
        // 30 s de silencio digital en ventanas grandes (como el decoder).
        let silencio = vec![0.0f32; 10 * SAMPLE_RATE as usize];
        for _ in 0..3 {
            gate.push(&silencio);
            assert!(gate.take_closed().is_empty());
        }
        assert!(gate.finish().is_empty());
        // El ring quedó acotado aunque el canal fue de 30 s.
        assert!(gate.ring.len() as u64 <= RING_KEEP_SAMPLES + BLOCK);
        assert_eq!(gate.ring_start_abs % BLOCK, 0);
    }

    #[test]
    fn spans_incrementales_cierran_con_margen_y_alinean() {
        // Ejercita add_span/maybe_close/close_span sin depender de que Silero
        // detecte voz: se inyectan spans como si los entregara el VAD.
        let mut gate = SileroGate::new().expect("silero");
        // Rellenar 20 s de ring (filtrado irrelevante: silencio).
        gate.push(&vec![0.0f32; 20 * SAMPLE_RATE as usize]);
        assert!(gate.take_closed().is_empty());
        let base = gate.ring_end_abs();
        // Simula: voz que empezó hace 2 s (force-cut 1 s + natural 0.5 s con hueco 0.7 s).
        let s1 = base - 2 * SAMPLE_RATE as u64;
        gate.add_span(s1, s1 + 1000 * MS, false);
        gate.add_span(s1 + 1700 * MS, s1 + 2000 * MS, true);
        // Aún no se cierra: falta margen.
        gate.maybe_close();
        assert!(gate.take_closed().is_empty());
        // Avanzar 5 s de stream: ahora sí cierra, una sola región (hueco 700 ms).
        gate.push(&vec![0.0f32; 5 * SAMPLE_RATE as usize]);
        let regions = gate.take_closed();
        assert_eq!(regions.len(), 1);
        let r = &regions[0];
        assert_eq!(r.samples.len(), r.block_rms.len() * BLOCK_SAMPLES);
        assert_eq!(r.start_sample_abs % BLOCK, 0);
        // Pre-pad de 200 ms y hangover de 500 ms (alineados a bloque).
        assert!(r.start_sample_abs <= s1 - PREPAD_SAMPLES);
        assert!(r.start_sample_abs + r.samples.len() as u64 >= s1 + 2000 * MS + HANGOVER_SAMPLES);
    }

    #[test]
    fn regiones_consecutivas_no_se_solapan() {
        let mut gate = SileroGate::new().expect("silero");
        gate.push(&vec![0.0f32; 10 * SAMPLE_RATE as usize]);
        let base = gate.ring_end_abs() - 4 * SAMPLE_RATE as u64;
        // Dos spans con hueco de 850 ms (> 800 ⇒ separados); pre-pad + hangover
        // (700 ms) + redondeo podrían solaparse.
        gate.add_span(base + 50, base + 1000 * MS + 50, true);
        gate.add_span(base + 1850 * MS + 50, base + 2900 * MS, true);
        let mut regions = gate.take_closed();
        regions.extend(gate.finish());
        assert_eq!(regions.len(), 2);
        let fin0 = regions[0].start_sample_abs + regions[0].samples.len() as u64;
        assert!(regions[1].start_sample_abs >= fin0, "la segunda no solapa la primera");
    }

    #[test]
    fn span_corto_se_descarta_al_cerrar() {
        let mut gate = SileroGate::new().expect("silero");
        gate.push(&vec![0.0f32; 5 * SAMPLE_RATE as usize]);
        let base = gate.ring_end_abs() - 2 * SAMPLE_RATE as u64;
        gate.add_span(base, base + 250 * MS, true);
        assert!(gate.finish().is_empty(), "250 ms de voz < 300 ms");
    }

    /// Medición local (no corre en CI): `MAITY_BENCH_AUDIO` = ruta a un archivo
    /// f32le mono 16 kHz (p. ej. `ffmpeg -i audio.mp4 -af "pan=mono|c0=c0" -ar
    /// 16000 -f f32le mic.f32`). Imprime los segundos con voz de Silero y de la
    /// compuerta de energía sobre el mismo audio. Sin la variable no hace nada.
    #[test]
    #[ignore]
    fn silero_real_sobre_audio_local() {
        let Ok(path) = std::env::var("MAITY_BENCH_AUDIO") else {
            return;
        };
        let bytes = std::fs::read(&path).expect("leer MAITY_BENCH_AUDIO");
        let audio: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let audio_secs = audio.len() as f64 / SAMPLE_RATE as f64;

        let run = |gate: &mut dyn VoiceGate| -> (usize, f64) {
            let mut regions = Vec::new();
            for window in audio.chunks(60 * SAMPLE_RATE as usize) {
                gate.push(window);
                regions.extend(gate.take_closed());
            }
            regions.extend(gate.finish());
            for r in &regions {
                assert_eq!(r.samples.len(), r.block_rms.len() * BLOCK_SAMPLES);
            }
            (regions.len(), regions.iter().map(|r| r.duration_secs()).sum())
        };
        let mut silero = SileroGate::new().expect("silero");
        let (n_s, v_s) = run(&mut silero);
        let mut energy = super::super::energy_gate::EnergyGate::new();
        let (n_e, v_e) = run(&mut energy);
        println!(
            "audio {audio_secs:.1}s | silero: {n_s} regiones, {v_s:.1}s con voz | energy: {n_e} regiones, {v_e:.1}s con voz | ratio {:.2}",
            if v_e > 0.0 { v_s / v_e } else { 0.0 }
        );
    }
}
