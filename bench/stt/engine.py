"""Motor Parakeet en layout istupakov/onnx-asr (el que descarga la app):

    nemo128.onnx                  waveforms[B,N] f32, waveforms_lens[B] i64 -> features[B,128,T]
    encoder-model[.int8].onnx     audio_signal[B,128,T], length[B] i64 -> outputs[B,1024,T'], encoded_lengths
    decoder_joint-model[.int8].onnx  encoder_outputs[B,1024,1], targets[B,1] i32, target_length[B] i32,
                                     input_states_{1,2}[2,B,640] -> outputs[B,1,1,V+D], output_states_{1,2}
    vocab.txt                     "<token> <id>" por línea, incluye <blk>

Opciones de sesión = `onnx_providers.rs` en CPU: Level3, secuencial,
intra_threads = clamp(cores/2, 2, 4), arena de CPU off + memory pattern off.

Dos decodificadores:
- `app`: port exacto de `parakeet_engine/model.rs::decode_sequence` — greedy estilo RNN-T
  que IGNORA la cabeza de duraciones del TDT (avanza 1 frame por blank, tope 10 tokens/frame).
- `tdt`: greedy TDT de NeMo (usa la duración predicha para saltar frames).
"""
from __future__ import annotations

import os
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import onnxruntime as ort

from pipeline import clean_transcription, join_tokens

MAX_TOKENS_PER_STEP = 10
TDT_DURATIONS = [0, 1, 2, 3, 4]


def app_session_options(intra_threads: int | None = None) -> ort.SessionOptions:
    so = ort.SessionOptions()
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    so.intra_op_num_threads = intra_threads or min(max((os.cpu_count() or 4) // 2, 2), 4)
    so.enable_cpu_mem_arena = False
    so.enable_mem_pattern = False
    return so


def _pick(model_dir: Path, name: str, quantized: bool) -> Path:
    q = model_dir / f"{name}.int8.onnx"
    if quantized and q.exists():
        return q
    return model_dir / f"{name}.onnx"


@dataclass
class Result:
    text: str
    raw_text: str
    tokens: list[int]
    frames: list[int]


class ParakeetOnnx:
    def __init__(self, model_dir: str | Path, quantized: bool = True, intra_threads: int | None = None):
        model_dir = Path(model_dir)
        so = app_session_options(intra_threads)
        cpu = ["CPUExecutionProvider"]
        self.encoder_path = _pick(model_dir, "encoder-model", quantized)
        self.decoder_path = _pick(model_dir, "decoder_joint-model", quantized)
        self.encoder = ort.InferenceSession(str(self.encoder_path), so, providers=cpu)
        self.decoder = ort.InferenceSession(str(self.decoder_path), so, providers=cpu)
        self.preprocessor = ort.InferenceSession(str(model_dir / "nemo128.onnx"), so, providers=cpu)

        vocab: dict[int, str] = {}
        blank = None
        for line in (model_dir / "vocab.txt").read_text(encoding="utf-8").splitlines():
            parts = line.rstrip().split(" ")
            if len(parts) >= 2 and parts[1].isdigit():
                vocab[int(parts[1])] = parts[0]
                if parts[0] == "<blk>":
                    blank = int(parts[1])
        if blank is None:
            raise ValueError("vocab.txt sin <blk>")
        self.vocab = [vocab.get(i, "").replace("▁", " ") for i in range(max(vocab) + 1)]
        self.vocab_size = len(self.vocab)
        self.blank = blank

        shape = {i.name: i.shape for i in self.decoder.get_inputs()}["input_states_1"]
        self.state_layers, self.state_dim = shape[0], shape[2]

    # ------------------------------------------------------------------ pasos

    def features(self, samples: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        feats, lens = self.preprocessor.run(None, {
            "waveforms": samples[None, :].astype(np.float32),
            "waveforms_lens": np.array([samples.size], dtype=np.int64),
        })
        return feats, lens

    def encode(self, feats: np.ndarray, lens: np.ndarray) -> tuple[np.ndarray, int]:
        out, out_lens = self.encoder.run(None, {"audio_signal": feats, "length": lens})
        return out[0].T, int(out_lens[0])  # [T', 1024]

    def _zero_state(self) -> tuple[np.ndarray, np.ndarray]:
        z = np.zeros((self.state_layers, 1, self.state_dim), dtype=np.float32)
        return z, z.copy()

    def _step(self, frame: np.ndarray, token: int, state):
        logits, _, s1, s2 = self.decoder.run(None, {
            "encoder_outputs": frame[None, :, None].astype(np.float32),
            "targets": np.array([[token]], dtype=np.int32),
            "target_length": np.array([1], dtype=np.int32),
            "input_states_1": state[0],
            "input_states_2": state[1],
        })
        return logits.reshape(-1), (s1, s2)

    # ------------------------------------------------------------------ decodificadores

    def decode_app(self, enc: np.ndarray, enc_len: int) -> tuple[list[int], list[int]]:
        state = self._zero_state()
        tokens, frames = [], []
        t = emitted = 0
        while t < enc_len:
            prev = tokens[-1] if tokens else self.blank
            logits, new_state = self._step(enc[t], prev, state)
            token = int(np.argmax(logits[: self.vocab_size]))
            if token != self.blank:
                state = new_state
                tokens.append(token)
                frames.append(t)
                emitted += 1
            if token == self.blank or emitted == MAX_TOKENS_PER_STEP:
                t += 1
                emitted = 0
        return tokens, frames

    def decode_tdt(self, enc: np.ndarray, enc_len: int) -> tuple[list[int], list[int]]:
        state = self._zero_state()
        tokens, frames = [], []
        t = 0
        while t < enc_len:
            symbols = 0
            need_loop = True
            while need_loop and symbols < MAX_TOKENS_PER_STEP:
                prev = tokens[-1] if tokens else self.blank
                logits, new_state = self._step(enc[t], prev, state)
                token = int(np.argmax(logits[: self.vocab_size]))
                skip = TDT_DURATIONS[int(np.argmax(logits[self.vocab_size:]))]
                if token != self.blank:
                    state = new_state
                    tokens.append(token)
                    frames.append(t)
                elif skip == 0:
                    skip = 1
                symbols += 1
                t += skip
                need_loop = skip == 0
                if t >= enc_len:
                    break
            if symbols == MAX_TOKENS_PER_STEP and need_loop:
                t += 1
        return tokens, frames

    # ------------------------------------------------------------------ API

    def transcribe(self, samples: np.ndarray, decoder: str = "app") -> Result:
        feats, lens = self.features(samples)
        enc, enc_len = self.encode(feats, lens)
        decode = self.decode_app if decoder == "app" else self.decode_tdt
        tokens, frames = decode(enc, enc_len)
        raw = join_tokens([self.vocab[i] for i in tokens if i < self.vocab_size])
        return Result(text=clean_transcription(raw), raw_text=raw, tokens=tokens, frames=frames)
