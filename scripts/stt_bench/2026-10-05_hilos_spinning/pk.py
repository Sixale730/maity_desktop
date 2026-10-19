"""Replica en Python del pipeline Parakeet TDT de parakeet_engine/model.rs.
Nunca imprime texto transcrito: solo se exponen conteos y metricas.
"""
import difflib
import os
# numpy/OpenBLAS reserva ~32 MB de commit por hilo (12 hilos = ~390 MB de bytes
# privados que NO son de ORT); con 1 hilo la linea base de memoria queda limpia.
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
import re
import threading
import time
import wave

import numpy as np
import onnxruntime as ort
import psutil

BENCH = os.path.dirname(os.path.abspath(__file__))
MODEL_DIR = os.path.join(os.environ["APPDATA"], "com.maity.ai", "models", "parakeet",
                         "parakeet-tdt-0.6b-v3-int8")
FILES = {
    "encoder": "encoder-model.int8.onnx",
    "decoder": "decoder_joint-model.int8.onnx",
    "nemo": "nemo128.onnx",
}
SR = 16000
CHUNK_S = 20
PEAK_TARGET = 10 ** (-3.0 / 20.0)
DURATIONS = [0, 1, 2, 3, 4]
PROC = psutil.Process()


def make_session(which, threads, spinning):
    """Mismo plan que onnx_providers.rs: CPU EP sin arena, mem pattern off,
    Level3 (ORT_ENABLE_ALL), secuencial, intra acotado."""
    so = ort.SessionOptions()
    so.enable_cpu_mem_arena = False
    so.enable_mem_pattern = False
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    so.intra_op_num_threads = int(threads)
    so.add_session_config_entry("session.intra_op.allow_spinning", "1" if spinning else "0")
    return ort.InferenceSession(os.path.join(MODEL_DIR, FILES[which]), so,
                                providers=["CPUExecutionProvider"])


def load_vocab():
    vocab = {}
    blank = None
    with open(os.path.join(MODEL_DIR, "vocab.txt"), encoding="utf-8") as f:
        for line in f:
            parts = line.rstrip().split(" ")
            if len(parts) >= 2 and parts[1].isdigit():
                i = int(parts[1])
                if parts[0] == "<blk>":
                    blank = i
                vocab[i] = parts[0].replace("▁", " ")
    n = max(vocab) + 1
    return [vocab.get(i, "") for i in range(n)], blank


def load_chunks(seconds=None):
    with wave.open(os.path.join(BENCH, "clip.wav"), "rb") as w:
        assert w.getframerate() == SR and w.getnchannels() == 1
        pcm = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16)
    x = pcm.astype(np.float32) / 32768.0
    if seconds:
        x = x[: int(seconds) * SR]
    chunks = []
    step = CHUNK_S * SR
    for i in range(0, len(x), step):
        c = x[i:i + step].copy()
        if len(c) < SR:  # cola < 1 s: se descarta
            continue
        peak = float(np.abs(c).max())
        if peak >= 1e-4:
            gain = PEAK_TARGET / peak
            if abs(gain - 1.0) >= 1e-3:
                c = np.clip(c * gain, -1.0, 1.0).astype(np.float32)
        chunks.append(c)
    return chunks, len(x) / SR


def preprocess(nemo, wav):
    feats, lens = nemo.run(["features", "features_lens"],
                           {"waveforms": wav[None, :], "waveforms_lens": np.array([len(wav)], dtype=np.int64)})
    return feats, lens


def encode(enc, feats, lens):
    out, out_lens = enc.run(["outputs", "encoded_lengths"], {"audio_signal": feats, "length": lens})
    out = np.ascontiguousarray(np.transpose(out, (0, 2, 1)))  # [B, T, D]
    return out, out_lens


class Decoder:
    def __init__(self, sess, blank, vocab_size):
        self.sess = sess
        self.blank = blank
        self.vocab_size = vocab_size
        ins = {i.name: i for i in sess.get_inputs()}
        self.s1_shape = (ins["input_states_1"].shape[0], 1, ins["input_states_1"].shape[2])
        self.s2_shape = (ins["input_states_2"].shape[0], 1, ins["input_states_2"].shape[2])
        self.t_dtype = np.int64 if "int64" in ins["targets"].type else np.int32
        self.l_dtype = np.int64 if "int64" in ins["target_length"].type else np.int32
        self.out_names = ["outputs", "output_states_1", "output_states_2"]
        self.calls = 0
        self.run_time = 0.0

    def decode(self, enc, enc_len, algo):
        """enc: [T, D]. algo='actual' (t+=1, tope 10) | 'tdt' (salto por duracion, tope 3)."""
        s1 = np.zeros(self.s1_shape, dtype=np.float32)
        s2 = np.zeros(self.s2_shape, dtype=np.float32)
        tokens = []
        targets = np.full((1, 1), self.blank, dtype=self.t_dtype)
        tlen = np.array([1], dtype=self.l_dtype)
        feed = {"encoder_outputs": None, "targets": targets, "target_length": tlen,
                "input_states_1": s1, "input_states_2": s2}
        V = self.vocab_size
        blank = self.blank
        run = self.sess.run
        names = self.out_names
        pc = time.perf_counter
        cap = 10 if algo == "actual" else 3
        tdt = algo == "tdt"
        t = 0
        emitted = 0
        calls = 0
        rt = 0.0
        while t < enc_len:
            feed["encoder_outputs"] = enc[t][None, :, None]
            a = pc()
            logits, n1, n2 = run(names, feed)
            rt += pc() - a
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
                skip = DURATIONS[int(flat[V:].argmax())]
                if skip == 0 and (token == blank or emitted >= cap):
                    skip = 1
                if skip > 0:
                    emitted = 0
                t += skip
            else:
                if token == blank or emitted == cap:
                    t += 1
                    emitted = 0
        self.calls += calls
        self.run_time += rt
        return tokens


_PUNCT = re.compile(r"[^\w\s]", re.UNICODE)


def tokens_to_words(tokens, vocab):
    text = "".join(vocab[i] for i in tokens if i < len(vocab))
    return text.split()


def norm_words(words):
    out = []
    for w in words:
        w = _PUNCT.sub("", w.lower())
        if w:
            out.append(w)
    return out


def max_consecutive_repeat(words):
    best = cur = 0
    prev = None
    for w in words:
        cur = cur + 1 if w == prev else 1
        prev = w
        best = max(best, cur)
    return best


def word_match(a, b):
    """% de palabras de `a` alineadas identicas en `b` (difflib, sin autojunk)."""
    sm = difflib.SequenceMatcher(None, a, b, autojunk=False)
    m = sum(blk.size for blk in sm.get_matching_blocks())
    return {
        "palabras_a": len(a), "palabras_b": len(b), "coinciden": m,
        "pct_sobre_a": round(100.0 * m / max(1, len(a)), 2),
        "pct_sobre_b": round(100.0 * m / max(1, len(b)), 2),
        "ratio_difflib": round(100.0 * sm.ratio(), 2),
    }


def text_metrics(tokens, vocab):
    raw = tokens_to_words(tokens, vocab)
    nw = norm_words(raw)
    return {"tokens": len(tokens), "palabras": len(raw),
            "max_rep_consecutiva_cruda": max_consecutive_repeat(raw),
            "max_rep_consecutiva_norm": max_consecutive_repeat(nw)}


class Meter:
    """Tiempo de pared, CPU del proceso (user+system) y CPU del resto del sistema."""

    def __enter__(self):
        ct = PROC.cpu_times()
        st = psutil.cpu_times()
        self._c0 = ct.user + ct.system
        self._s0 = st.user + st.system
        self._w0 = time.perf_counter()
        return self

    def __exit__(self, *a):
        self.wall = time.perf_counter() - self._w0
        ct = PROC.cpu_times()
        st = psutil.cpu_times()
        self.cpu = (ct.user + ct.system) - self._c0
        sys_busy = (st.user + st.system) - self._s0
        self.bg_cores = max(0.0, (sys_busy - self.cpu) / self.wall) if self.wall > 0 else 0.0
        self.cpu_pct = 100.0 * self.cpu / self.wall if self.wall > 0 else 0.0


def proc_cpu():
    ct = PROC.cpu_times()
    return ct.user + ct.system


class RssSampler:
    def __init__(self, interval=0.05):
        self.interval = interval
        self.samples = []  # (t, rss, private)
        self._stop = threading.Event()
        self._t0 = time.perf_counter()
        self._th = threading.Thread(target=self._loop, daemon=True)

    def _loop(self):
        while not self._stop.is_set():
            mi = PROC.memory_info()
            self.samples.append((time.perf_counter() - self._t0, mi.rss, getattr(mi, "private", mi.vms)))
            self._stop.wait(self.interval)

    def start(self):
        self._th.start()
        return self

    def now(self):
        return time.perf_counter() - self._t0

    def peak(self, t_from, t_to):
        sel = [(r, p) for (t, r, p) in self.samples if t_from <= t <= t_to]
        if not sel:
            return None, None
        return max(r for r, _ in sel), max(p for _, p in sel)

    def stop(self):
        self._stop.set()
        self._th.join()


def mem_now():
    mi = PROC.memory_info()
    return mi.rss, getattr(mi, "private", mi.vms)


MB = 1024 * 1024
