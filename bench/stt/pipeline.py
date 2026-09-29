"""Port 1:1 del camino de LOTE de la app (Rust) para que el banco vea lo mismo
que Parakeet ve en producción. Fuentes (mantener sincronizado si cambian):

- decode por canal .......... audio/transcription/batch/decoder.rs  (ffmpeg pan + 16 kHz f32)
- compuerta de energía ...... audio/transcription/batch/energy_gate.rs
- DC + high-pass 80 Hz ...... audio/dsp.rs
- chunker 10-30 s ........... audio/transcription/batch/chunker.rs
- espacios entre tokens ..... parakeet_engine/model.rs (DECODE_SPACE_RE)
- limpieza de texto ......... parakeet_engine/text_cleanup.rs

Todo en float32 como en Rust. `tests_pipeline.py` fija los casos de los tests Rust.
"""
from __future__ import annotations

import math
import re
import subprocess
from collections import deque
from dataclasses import dataclass, field

import numpy as np

SAMPLE_RATE = 16_000

# ---------------------------------------------------------------- decoder.rs


def decode_channel(ffmpeg: str, audio_path: str, channel: str) -> np.ndarray:
    """PCM f32 mono 16 kHz de un canal (`L` = micrófono/usuario, `R` = sistema)."""
    pan = {"L": "pan=mono|c0=c0", "R": "pan=mono|c0=c1"}[channel]
    cmd = [
        ffmpeg, "-nostdin", "-hide_banner", "-nostats", "-loglevel", "error",
        "-i", audio_path, "-af", pan, "-ar", str(SAMPLE_RATE), "-f", "f32le", "-",
    ]
    raw = subprocess.run(cmd, check=True, capture_output=True).stdout
    return np.frombuffer(raw, dtype=np.float32).copy()


# ---------------------------------------------------------------- dsp.rs

HIGH_PASS_CUTOFF_HZ = 80.0


def dc_remove_blocks(blocks: np.ndarray) -> np.ndarray:
    """`dc_remove` por bloque de 100 ms (filas de `blocks`), vectorizado."""
    means = blocks.mean(axis=1, dtype=np.float32)
    means[np.abs(means) < 1e-6] = 0.0
    return blocks - means[:, None]


def high_pass_80hz(signal: np.ndarray, sample_rate: float) -> np.ndarray:
    """IIR de 1er orden y[n] = a*(y[n-1] + x[n] - x[n-1]) sobre la señal entera.

    En Rust el estado (prev_in/prev_out) persiste entre bloques, así que aplicarlo
    de corrido sobre la concatenación de bloques ya sin DC es la misma recurrencia.
    `lfilter` en float32; la diferencia con el f32 secuencial de Rust es de redondeo.
    """
    from scipy.signal import lfilter

    rc = 1.0 / (2.0 * math.pi * HIGH_PASS_CUTOFF_HZ)
    a = np.float32(rc / (rc + 1.0 / sample_rate))
    return lfilter(np.array([a, -a], np.float32), np.array([1.0, -a], np.float32), signal).astype(np.float32)


# ---------------------------------------------------------------- energy_gate.rs

BLOCK_SAMPLES = SAMPLE_RATE // 10
HANGOVER_BLOCKS = 5
PREPAD_BLOCKS = 2
MERGE_GAP_BLOCKS = 3
CLOSE_AFTER_BLOCKS = HANGOVER_BLOCKS + MERGE_GAP_BLOCKS
MIN_VOICED_BLOCKS = 3
MIN_THRESHOLD = np.float32(0.006)
THRESHOLD_FACTOR = np.float32(3.0)
NOISE_FLOOR_LEAK = np.float32(1.002)
NOISE_FLOOR_INIT = np.float32(0.01)


@dataclass
class VoicedRegion:
    start_sample_abs: int
    samples: np.ndarray
    block_rms: list[float]


@dataclass
class _Accum:
    start_block: int
    blocks: list[np.ndarray] = field(default_factory=list)
    block_rms: list[np.float32] = field(default_factory=list)
    voiced_blocks: int = 0
    trailing_silent: int = 0


def _trim_blocks(region: _Accum, trim: int) -> list[tuple[np.ndarray, np.float32]]:
    out = []
    for _ in range(trim):
        if len(region.block_rms) <= 1:
            break
        out.append((region.blocks.pop(), region.block_rms.pop()))
        region.trailing_silent = max(0, region.trailing_silent - 1)
    out.reverse()
    return out


def _into_region(region: _Accum) -> VoicedRegion:
    return VoicedRegion(
        start_sample_abs=region.start_block * BLOCK_SAMPLES,
        samples=np.concatenate(region.blocks),
        block_rms=[float(r) for r in region.block_rms],
    )


def energy_gate(samples: np.ndarray) -> list[VoicedRegion]:
    """Equivale a EnergyGate::push(todo) + take_closed + finish."""
    n_blocks = samples.size // BLOCK_SAMPLES  # el resto (<100 ms) se descarta
    blocks = dc_remove_blocks(samples[: n_blocks * BLOCK_SAMPLES].astype(np.float32).reshape(n_blocks, BLOCK_SAMPLES))
    blocks = high_pass_80hz(blocks.reshape(-1), SAMPLE_RATE).reshape(n_blocks, BLOCK_SAMPLES)
    all_rms = np.sqrt((blocks * blocks).mean(axis=1, dtype=np.float32)).astype(np.float32)

    noise_floor = NOISE_FLOOR_INIT
    prepad: deque = deque()
    current: _Accum | None = None
    closed: list[VoicedRegion] = []

    for idx in range(n_blocks):
        block, rms = blocks[idx], all_rms[idx]
        noise_floor = np.float32(min(max(min(rms, noise_floor * NOISE_FLOOR_LEAK), 1e-5), 0.1))
        threshold = max(noise_floor * THRESHOLD_FACTOR, MIN_THRESHOLD)
        voiced = rms >= threshold

        if current is None:
            if voiced:
                start_block = prepad[0][0] if prepad else idx
                current = _Accum(start_block=start_block)
                while prepad:
                    _, pad_samples, pad_rms = prepad.popleft()
                    current.blocks.append(pad_samples)
                    current.block_rms.append(pad_rms)
                current.blocks.append(block)
                current.block_rms.append(rms)
                current.voiced_blocks = 1
            else:
                prepad.append((idx, block, rms))
                while len(prepad) > PREPAD_BLOCKS:
                    prepad.popleft()
        else:
            current.blocks.append(block)
            current.block_rms.append(rms)
            if voiced:
                current.voiced_blocks += 1
                current.trailing_silent = 0
            else:
                current.trailing_silent += 1
                if current.trailing_silent >= CLOSE_AFTER_BLOCKS:
                    region, current = current, None
                    trimmed = _trim_blocks(region, CLOSE_AFTER_BLOCKS - HANGOVER_BLOCKS)
                    base_idx = region.start_block + len(region.block_rms)
                    for k, (pad_samples, pad_rms) in enumerate(trimmed):
                        prepad.append((base_idx + k, pad_samples, pad_rms))
                        while len(prepad) > PREPAD_BLOCKS:
                            prepad.popleft()
                    if region.voiced_blocks >= MIN_VOICED_BLOCKS:
                        closed.append(_into_region(region))

    if current is not None:
        _trim_blocks(current, max(0, current.trailing_silent - HANGOVER_BLOCKS))
        if current.voiced_blocks >= MIN_VOICED_BLOCKS:
            closed.append(_into_region(current))
    return closed


# ---------------------------------------------------------------- chunker.rs

TARGET_BLOCKS = 200
MIN_BLOCKS = 100
MAX_BLOCKS = 300


@dataclass
class AudioChunk:
    start_sample_abs: int
    samples: np.ndarray

    @property
    def start_secs(self) -> float:
        return self.start_sample_abs / SAMPLE_RATE

    @property
    def duration_secs(self) -> float:
        return self.samples.size / SAMPLE_RATE


def chunk_region(region: VoicedRegion) -> list[AudioChunk]:
    total = len(region.block_rms)
    if total <= MAX_BLOCKS:
        return [AudioChunk(region.start_sample_abs, region.samples)]
    cuts, start = [], 0
    while total - start > MAX_BLOCKS:
        lo, hi, target = start + MIN_BLOCKS, min(start + MAX_BLOCKS, total - 1), start + TARGET_BLOCKS
        best, best_score = lo, math.inf
        for b in range(lo, hi + 1):
            score = np.float32(region.block_rms[b]) + np.float32(abs(b - target)) * np.float32(1e-6)
            if score < best_score:
                best_score, best = score, b
        cuts.append(best)
        start = best
    chunks, prev = [], 0
    for cut in cuts + [total]:
        chunks.append(AudioChunk(
            region.start_sample_abs + prev * BLOCK_SAMPLES,
            region.samples[prev * BLOCK_SAMPLES:cut * BLOCK_SAMPLES],
        ))
        prev = cut
    return chunks


# ---------------------------------------------------------------- model.rs / text_cleanup.rs

# Rust: r"\A\s|\s\B|(\s)\b" — espacio inicial fuera, espacio antes de no-palabra fuera,
# espacio antes de palabra se conserva. `\b`/`\B` de Python con re.UNICODE coinciden
# con los de la crate regex para letras acentuadas.
_DECODE_SPACE_RE = re.compile(r"\A\s|\s\B|(\s)\b")


def join_tokens(tokens: list[str]) -> str:
    return _DECODE_SPACE_RE.sub(lambda m: " " if m.group(1) else "", "".join(tokens))


_SPECIAL_TOKENS = [
    "[blank]", "[pad]", "[unk]", "[music]", "[applause]", "[laughter]", "[noise]",
    "[silence]", "<blank>", "<pad>", "<unk>", "<s>", "</s>", "<|endoftext|>",
    "<|startoftranscript|>",
]
MAX_CONSECUTIVE_WORD_RUN = 2
MAX_CONSECUTIVE_PHRASE_RUN = 2
MAX_PHRASE_WINDOW = 5


def _strip_special_tokens(text: str) -> str:
    out = text.replace("▁", " ")
    for tok in _SPECIAL_TOKENS:
        out = re.sub(re.escape(tok), "", out, flags=re.IGNORECASE)
    return out


def _dedupe_words(text: str) -> str:
    kept, run, prev = [], 0, None
    for w in text.split():
        lw = w.lower()
        if lw == prev:
            run += 1
            if run <= MAX_CONSECUTIVE_WORD_RUN:
                kept.append(w)
        else:
            kept.append(w)
            run, prev = 1, lw
    return " ".join(kept)


def _dedupe_phrases(text: str) -> str:
    words = text.split()
    if len(words) < 4:
        return text
    result, i = [], 0
    while i < len(words):
        collapsed = False
        for w in range(min(MAX_PHRASE_WINDOW, (len(words) - i) // 2), 1, -1):
            phrase_lower = [s.lower() for s in words[i:i + w]]
            copies, j = 1, i + w
            while j + w <= len(words) and [s.lower() for s in words[j:j + w]] == phrase_lower:
                copies += 1
                j += w
            if copies > MAX_CONSECUTIVE_PHRASE_RUN:
                result.extend(words[i:i + w])
                i, collapsed = j, True
                break
        if not collapsed:
            result.append(words[i])
            i += 1
    return " ".join(result)


def clean_transcription(raw: str) -> str:
    out = " ".join(_dedupe_phrases(_dedupe_words(_strip_special_tokens(raw))).split())
    return out if any(not c.isspace() for c in out) else ""
