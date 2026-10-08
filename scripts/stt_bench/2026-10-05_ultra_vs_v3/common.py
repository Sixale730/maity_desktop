"""Réplica en Python del camino de LOTE de la app (P1: Ultra contra v3 int8).

Qué replica y de dónde sale cada pieza (frontend/src-tauri/src/...):
- audio/transcription/batch/energy_gate.rs: bloques de 100 ms, DC + high-pass
  80 Hz por bloque (dsp.rs), piso de ruido con fuga 1.002, umbral 3x piso
  (mín. 0.006), prepad 2, hangover 5, merge 3, mín. 3 bloques con voz.
  Ojo: las muestras de la región salen YA filtradas (DC + HP), como en Rust.
- audio/transcription/batch/chunker.rs: regiones > 30 s se cortan en el bloque
  de menor RMS dentro de [10 s, 30 s], desempate hacia 20 s.
- batch/transcriber.rs: normalización de pico a -3 dB (0.707) por chunk.
- parakeet_engine/model.rs: mel nemo128 -> encoder -> decoder greedy
  (avanza 1 frame, tope 10 tokens por frame) y decode_tokens (regex de
  espacios) + text_cleanup.rs::clean_transcription.
- onnx_providers.rs: CPU EP, sin arena, sin memory pattern, Level3,
  secuencial. Hilos como el hotfix planeado (encoder 2, mel y decoder 1,
  spinning apagado); los hilos no cambian los tokens (medido el 2026-10-05).

No es bit-exacta: Rust filtra en f32 y aquí scipy en f64 sobre datos f32.
"""
import os
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
os.environ.setdefault("OMP_NUM_THREADS", "1")
import re
import json
import unicodedata

import numpy as np
import onnxruntime as ort
from scipy.signal import lfilter

HERE = os.path.dirname(os.path.abspath(__file__))
BENCH = os.path.dirname(HERE)
DATA = os.path.join(BENCH, "data")
MODELS = os.path.join(BENCH, "models")
WORK = os.path.join(DATA, "p1_work")          # audio preparado (no entra a git)
HYPS = os.path.join(DATA, "p1_hyps")          # salidas por celda (no entra a git)
RESULTS = os.path.join(HERE, "results")       # CSV crudos (sí entran a git)
# Codificar AAC: el ffmpeg que bundlea la app en macOS (8.1.2, LGPL, encoder aac nativo).
# Decodificar: ese binario no trae el filtro pan ni el muxer f32le (ver build-ffmpeg-macos.sh),
# así que se usa uno completo (imageio-ffmpeg 7.1). Mismo decoder AAC y mismo swresample.
FFMPEG_ENC = os.path.normpath(os.path.join(BENCH, "..", "..", "frontend", "src-tauri", "binaries",
                                           "ffmpeg-aarch64-apple-darwin"))
try:
    import imageio_ffmpeg
    FFMPEG = imageio_ffmpeg.get_ffmpeg_exe()
except ImportError:
    FFMPEG = "ffmpeg"
SR = 16000

# ----------------------------------------------------------------- modelos
# dir, sufijo de encoder/decoder. El mel (nemo128.onnx) y vocab son los de prod.
MODEL_DIRS = {
    "v3_int8": (os.path.join(MODELS, "v3_int8_app"), ".int8"),
    "v3_int8_reexp": (os.path.join(MODELS, "export", "v3"), ".int8"),
    "v3_fp32": (os.path.join(MODELS, "export", "v3"), ""),
    "ultra_int8": (os.path.join(MODELS, "export", "ultra"), ".int8"),
    "ultra_fp32": (os.path.join(MODELS, "export", "ultra"), ""),
}
MEL_PATH = os.path.join(MODELS, "v3_int8_app", "nemo128.onnx")
VOCAB_PATH = os.path.join(MODELS, "v3_int8_app", "vocab.txt")


def make_session(path, threads):
    so = ort.SessionOptions()
    so.enable_cpu_mem_arena = False
    so.enable_mem_pattern = False
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    so.intra_op_num_threads = int(threads)
    so.inter_op_num_threads = 1
    so.add_session_config_entry("session.intra_op.allow_spinning", "0")
    so.log_severity_level = 3
    return ort.InferenceSession(path, so, providers=["CPUExecutionProvider"])


def load_vocab():
    vocab = {}
    blank = None
    with open(VOCAB_PATH, encoding="utf-8") as f:
        for line in f:
            parts = line.rstrip().split(" ")
            if len(parts) >= 2 and parts[1].isdigit():
                i = int(parts[1])
                if parts[0] == "<blk>":
                    blank = i
                vocab[i] = parts[0].replace("▁", " ")
    n = max(vocab) + 1
    return [vocab.get(i, "") for i in range(n)], blank


class Model:
    def __init__(self, name, enc_threads=2):
        d, suf = MODEL_DIRS[name]
        self.name = name
        self.mel = make_session(MEL_PATH, 1)
        self.enc = make_session(os.path.join(d, f"encoder-model{suf}.onnx"), enc_threads)
        self.dec = make_session(os.path.join(d, f"decoder_joint-model{suf}.onnx"), 1)
        self.vocab, self.blank = load_vocab()
        self.V = len(self.vocab)
        ins = {i.name: i for i in self.dec.get_inputs()}
        self.s1_shape = (ins["input_states_1"].shape[0], 1, ins["input_states_1"].shape[2])
        self.s2_shape = (ins["input_states_2"].shape[0], 1, ins["input_states_2"].shape[2])
        self.t_dtype = np.int64 if "int64" in ins["targets"].type else np.int32
        self.l_dtype = np.int64 if "int64" in ins["target_length"].type else np.int32

    def encode(self, wav):
        feats, lens = self.mel.run(["features", "features_lens"], {
            "waveforms": wav[None, :].astype(np.float32),
            "waveforms_lens": np.array([len(wav)], dtype=np.int64)})
        out, out_lens = self.enc.run(["outputs", "encoded_lengths"],
                                     {"audio_signal": feats, "length": lens})
        return np.ascontiguousarray(out[0].T), int(out_lens[0])  # [T, D]

    def decode(self, enc, enc_len, algo):
        """algo='actual': como model.rs (t+=1 tras blank o 10 tokens).
        algo='tdt': salto por la duración predicha, tope 10 tokens por frame
        (NeMo/onnx-asr). Devuelve (tokens, llamadas al decoder)."""
        s1 = np.zeros(self.s1_shape, dtype=np.float32)
        s2 = np.zeros(self.s2_shape, dtype=np.float32)
        targets = np.full((1, 1), self.blank, dtype=self.t_dtype)
        feed = {"encoder_outputs": None, "targets": targets,
                "target_length": np.array([1], dtype=self.l_dtype),
                "input_states_1": s1, "input_states_2": s2}
        names = ["outputs", "output_states_1", "output_states_2"]
        V, blank, cap = self.V, self.blank, 10
        tdt = algo == "tdt"
        durations = (0, 1, 2, 3, 4)
        tokens = []
        t = emitted = calls = 0
        while t < enc_len:
            feed["encoder_outputs"] = enc[t][None, :, None]
            logits, n1, n2 = self.dec.run(names, feed)
            calls += 1
            flat = logits.reshape(-1)
            token = int(flat[:V].argmax())
            if token != blank:
                feed["input_states_1"] = n1
                feed["input_states_2"] = n2
                targets[0, 0] = token
                tokens.append(token)
                emitted += 1
            if tdt:
                skip = durations[int(flat[V:].argmax())]
                if skip == 0 and (token == blank or emitted >= cap):
                    skip = 1
                if skip > 0:
                    emitted = 0
                t += skip
            else:
                if token == blank or emitted == cap:
                    t += 1
                    emitted = 0
        return tokens, calls


# ------------------------------------------------- decode_tokens + cleanup
_DECODE_SPACE_RE = re.compile(r"\A\s|\s\B|(\s)\b")


def tokens_to_text(tokens, vocab):
    joined = "".join(vocab[i] for i in tokens if i < len(vocab))
    return _DECODE_SPACE_RE.sub(lambda m: " " if m.group(1) else "", joined)


SPECIAL_TOKENS = ["[blank]", "[pad]", "[unk]", "[music]", "[applause]", "[laughter]",
                  "[noise]", "[silence]", "<blank>", "<pad>", "<unk>", "<s>", "</s>",
                  "<|endoftext|>", "<|startoftranscript|>"]


def _strip_special(text):
    out = text.replace("▁", " ")
    for tok in SPECIAL_TOKENS:
        out = re.sub(re.escape(tok), "", out, flags=re.IGNORECASE)
    return out


def _dedupe_words(text):
    kept, run, prev = [], 0, None
    for w in text.split():
        lw = w.lower()
        if lw == prev:
            run += 1
            if run <= 2:
                kept.append(w)
        else:
            kept.append(w)
            run, prev = 1, lw
    return " ".join(kept)


def _dedupe_phrases(text):
    words = text.split()
    if len(words) < 4:
        return text
    res, i = [], 0
    while i < len(words):
        collapsed = False
        maxw = min(5, (len(words) - i) // 2)
        for w in range(maxw, 1, -1):
            ph = [x.lower() for x in words[i:i + w]]
            copies, j = 1, i + w
            while j + w <= len(words) and [x.lower() for x in words[j:j + w]] == ph:
                copies += 1
                j += w
            if copies > 2:
                res.extend(words[i:i + w])
                i = j
                collapsed = True
                break
        if not collapsed:
            res.append(words[i])
            i += 1
    return " ".join(res)


def clean_transcription(raw):
    t = " ".join(_dedupe_phrases(_dedupe_words(_strip_special(raw))).split())
    return t if any(not c.isspace() for c in t) else ""


# ------------------------------------------------------- compuerta + troceo
BLOCK = SR // 10
HANGOVER, PREPAD, MERGE_GAP = 5, 2, 3
CLOSE_AFTER = HANGOVER + MERGE_GAP
MIN_VOICED, MIN_THR, THR_F, LEAK, NF_INIT = 3, 0.006, 3.0, 1.002, 0.01
_RC = 1.0 / (2.0 * np.pi * 80.0)
_A = _RC / (_RC + 1.0 / SR)


def energy_gate(x):
    """x: f32 mono 16 kHz. Devuelve lista de (samples_filtrados, block_rms)."""
    x = np.asarray(x, dtype=np.float32)
    nblocks = len(x) // BLOCK  # el parcial final se descarta en finish()
    prev_in = prev_out = 0.0
    nf = NF_INIT
    prepad = []          # [(samples, rms)]
    cur = None           # dict(samples=list, rms=list, voiced, trailing)
    out = []

    def trim(region, n):
        trimmed = []
        for _ in range(n):
            if len(region["rms"]) <= 1:
                break
            trimmed.append((region["samples"].pop(), region["rms"].pop()))
            region["trailing"] = max(0, region["trailing"] - 1)
        trimmed.reverse()
        return trimmed

    for b in range(nblocks):
        blk = x[b * BLOCK:(b + 1) * BLOCK].copy()
        mean = np.float32(blk.sum(dtype=np.float32) / np.float32(BLOCK))
        if abs(mean) >= 1e-6:
            blk = blk - mean
        zi = [_A * prev_out - _A * prev_in]
        y, _ = lfilter([_A, -_A], [1.0, -_A], blk.astype(np.float64), zi=zi)
        prev_in = float(blk[-1])
        prev_out = float(y[-1])
        blk = y.astype(np.float32)
        rms = float(np.sqrt(np.mean(blk.astype(np.float64) ** 2)))
        nf = min(max(min(rms, nf * LEAK), 1e-5), 0.1)
        voiced = rms >= max(nf * THR_F, MIN_THR)
        if cur is None:
            if voiced:
                cur = {"samples": [p[0] for p in prepad] + [blk],
                       "rms": [p[1] for p in prepad] + [rms],
                       "voiced": 1, "trailing": 0}
                prepad = []
            else:
                prepad.append((blk, rms))
                prepad = prepad[-PREPAD:]
        else:
            cur["samples"].append(blk)
            cur["rms"].append(rms)
            if voiced:
                cur["voiced"] += 1
                cur["trailing"] = 0
            else:
                cur["trailing"] += 1
                if cur["trailing"] >= CLOSE_AFTER:
                    region, cur = cur, None
                    trimmed = trim(region, CLOSE_AFTER - HANGOVER)
                    prepad.extend(trimmed)
                    prepad = prepad[-PREPAD:]
                    if region["voiced"] >= MIN_VOICED:
                        out.append(region)
    if cur is not None:
        trim(cur, max(0, cur["trailing"] - HANGOVER))
        if cur["voiced"] >= MIN_VOICED:
            out.append(cur)
    return [(np.concatenate(r["samples"]), np.array(r["rms"], dtype=np.float32)) for r in out]


def chunk_region(samples, rms):
    total = len(rms)
    if total <= 300:
        return [samples]
    cuts, start = [], 0
    while total - start > 300:
        lo, hi, target = start + 100, min(start + 300, total - 1), start + 200
        best, best_score = lo, np.inf
        for b in range(lo, hi + 1):
            score = float(rms[b]) + abs(b - target) * 1e-6
            if score < best_score:
                best_score, best = score, b
        cuts.append(best)
        start = best
    chunks, prev = [], 0
    for c in cuts + [total]:
        chunks.append(samples[prev * BLOCK:c * BLOCK])
        prev = c
    return chunks


def peak_normalize(c):
    peak = float(np.abs(c).max()) if len(c) else 0.0
    if peak < 1e-4:
        return c
    gain = 0.707 / peak
    if abs(gain - 1.0) < 1e-3:
        return c
    return np.clip(c * np.float32(gain), -1.0, 1.0).astype(np.float32)


def app_chunks(x, use_gate=True):
    """Lo que la app le pasaría al motor. use_gate=False: el audio entero
    (sin compuerta ni troceo), solo para comprobar el arnés."""
    if not use_gate:
        return [peak_normalize(np.asarray(x, dtype=np.float32))]
    chunks = []
    for samples, rms in energy_gate(x):
        for c in chunk_region(samples, rms):
            chunks.append(peak_normalize(c))
    return chunks


# ---------------------------------------------------------- normalización
_UNITS = ["cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve",
          "diez", "once", "doce", "trece", "catorce", "quince", "dieciséis", "diecisiete",
          "dieciocho", "diecinueve", "veinte", "veintiuno", "veintidós", "veintitrés",
          "veinticuatro", "veinticinco", "veintiséis", "veintisiete", "veintiocho", "veintinueve"]
_TENS = {30: "treinta", 40: "cuarenta", 50: "cincuenta", 60: "sesenta", 70: "setenta",
         80: "ochenta", 90: "noventa"}
_HUND = {100: "cien", 200: "doscientos", 300: "trescientos", 400: "cuatrocientos",
         500: "quinientos", 600: "seiscientos", 700: "setecientos", 800: "ochocientos",
         900: "novecientos"}


def num_to_words(n):
    """Entero no negativo a palabras en español (cardinal, 'uno' sin apócope)."""
    if n < 30:
        return _UNITS[n]
    if n < 100:
        t, u = divmod(n, 10)
        return _TENS[t * 10] + ("" if u == 0 else " y " + _UNITS[u])
    if n < 1000:
        h, r = divmod(n, 100)
        head = "ciento" if h == 1 and r else _HUND[h * 100]
        return head + ("" if r == 0 else " " + num_to_words(r))
    if n < 1_000_000:
        k, r = divmod(n, 1000)
        head = "mil" if k == 1 else num_to_words(k) + " mil"
        return head + ("" if r == 0 else " " + num_to_words(r))
    if n < 1_000_000_000_000:
        m, r = divmod(n, 1_000_000)
        head = "un millón" if m == 1 else num_to_words(m) + " millones"
        return head + ("" if r == 0 else " " + num_to_words(r))
    return " ".join(_UNITS[int(d)] for d in str(n))


_NUM_RE = re.compile(r"\d+(?:[.,]\d+)*")


def _expand_numbers(text):
    def rep(m):
        s = m.group(0)
        # 1.000 / 1,000 / 10.000.000 -> separador de miles; 3,5 / 3.5 -> decimal
        if re.fullmatch(r"\d{1,3}(?:[.,]\d{3})+", s):
            return " " + num_to_words(int(re.sub(r"[.,]", "", s))) + " "
        parts = re.split(r"[.,]", s)
        if len(parts) == 2:
            return " " + num_to_words(int(parts[0])) + " punto " + \
                " ".join(num_to_words(int(d)) for d in parts[1]) + " "
        return " " + " ".join(num_to_words(int(p)) for p in parts) + " "
    return _NUM_RE.sub(rep, text)


def normalize(text):
    """Normalización declarada (igual para referencia e hipótesis):
    1) NFC y minúsculas; 2) '%' -> ' por ciento'; 3) números en cifras a
    palabras (miles con . o , de 3 dígitos; resto decimal 'punto'); 4) se
    quita toda puntuación/símbolo (incl. ¿¡ y guiones -> espacio); se
    CONSERVAN acentos, ñ y ü; 5) espacios colapsados."""
    t = unicodedata.normalize("NFC", text).lower()
    t = t.replace("%", " por ciento ")
    t = _expand_numbers(t)
    t = "".join(ch if (ch.isalnum() or ch.isspace()) else " " for ch in t)
    return " ".join(t.split())


def max_consecutive_repeat(words):
    best = cur = 0
    prev = None
    for w in words:
        cur = cur + 1 if w == prev else 1
        prev = w
        best = max(best, cur)
    return best


def read_jsonl(path):
    if not os.path.exists(path):
        return []
    with open(path, encoding="utf-8") as f:
        return [json.loads(l) for l in f if l.strip()]
