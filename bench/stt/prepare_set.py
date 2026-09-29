"""Arma el set de evaluación a partir de grabaciones estéreo de Maity (L = micrófono/usuario,
R = sistema/interlocutor), con el MISMO troceo del lote (compuerta de energía + chunker 10-30 s).

Salida en data/ (gitignored — audio real de llamadas, nunca se commitea):
  data/chunks/<rec>/<L|R>_<inicio_ms>.wav    16 kHz mono PCM16 (ya con DC + HP, lo que ve Parakeet)
  data/manifest.jsonl                        un chunk por línea (ver CHUNK_FIELDS)
  data/recordings.json                       rec_id -> ruta original (solo local)
  data/gold_ids.txt                          chunks elegidos para corrección humana (--gold-min)

Señales por chunk para los buckets del Experimento 2 (los umbrales viven en score.py):
  snr_db       20*log10(p90 RMS del chunk / piso de ruido del canal (p10 de bloques))
  xtalk_corr   correlación de la envolvente (RMS por bloque de 100 ms) con el OTRO canal
               en el mismo tramo: alta en L = la voz del interlocutor se cuela al micrófono
  overlap      fracción de bloques del tramo donde ambos canales superan su umbral de voz

Uso:
  python prepare_set.py --recordings lista.txt [--gold-min 45] [--max-hours-per-rec 1.5]
"""
from __future__ import annotations

import argparse
import hashlib
import json
import random
from pathlib import Path

import numpy as np
import soundfile as sf

from pipeline import (BLOCK_SAMPLES, SAMPLE_RATE, chunk_region, dc_remove_blocks,
                      decode_channel, energy_gate, high_pass_80hz)

FFMPEG = r"C:\maity_desktop\frontend\src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe"
DATA = Path(__file__).resolve().parent / "data"
CHUNK_FIELDS = ["id", "rec", "channel", "start", "dur", "path", "snr_db", "xtalk_corr", "overlap"]


def rec_id(path: str) -> str:
    return hashlib.sha1(path.encode("utf-8")).hexdigest()[:10]


def block_rms(samples: np.ndarray) -> np.ndarray:
    n = samples.size // BLOCK_SAMPLES
    blocks = dc_remove_blocks(samples[: n * BLOCK_SAMPLES].reshape(n, BLOCK_SAMPLES))
    blocks = high_pass_80hz(blocks.reshape(-1), SAMPLE_RATE).reshape(n, BLOCK_SAMPLES)
    return np.sqrt((blocks * blocks).mean(axis=1))


def voiced_mask(rms: np.ndarray) -> np.ndarray:
    # Aproximación estática del umbral adaptativo de la compuerta: 3x el piso (p10), mínimo 0.006.
    return rms >= max(3.0 * np.percentile(rms, 10), 0.006)


def chunk_signals(rms_self, rms_other, voiced_self, voiced_other, b0: int, b1: int) -> dict:
    seg, other = rms_self[b0:b1], rms_other[b0:b1]
    # Piso = p10 de los bloques NO digitalmente mudos: el canal de sistema pasa mucho tiempo
    # en silencio digital (RMS ~0) y hundía el piso → SNR de 55-80 dB sin sentido.
    live = rms_self[rms_self > 1e-4]
    floor = max(float(np.percentile(live, 10)) if live.size else 1e-4, 1e-4)
    snr = 20 * np.log10(max(float(np.percentile(seg, 90)), 1e-5) / floor)
    corr = float(np.corrcoef(seg, other)[0, 1]) if seg.size > 2 and other.std() > 0 and seg.std() > 0 else 0.0
    overlap = float((voiced_self[b0:b1] & voiced_other[b0:b1]).mean()) if b1 > b0 else 0.0
    return {"snr_db": round(snr, 1), "xtalk_corr": round(corr, 3), "overlap": round(overlap, 3)}


def process_recording(path: str, max_secs: float) -> list[dict]:
    rid = rec_id(path)
    out_dir = DATA / "chunks" / rid
    out_dir.mkdir(parents=True, exist_ok=True)
    chans = {ch: decode_channel(FFMPEG, path, ch)[: int(max_secs * SAMPLE_RATE)] for ch in ("L", "R")}
    n = min(c.size for c in chans.values())
    chans = {ch: c[:n] for ch, c in chans.items()}
    rms = {ch: block_rms(c) for ch, c in chans.items()}
    voiced = {ch: voiced_mask(r) for ch, r in rms.items()}

    rows = []
    for ch, other in (("L", "R"), ("R", "L")):
        for region in energy_gate(chans[ch]):
            for chunk in chunk_region(region):
                start_ms = int(round(chunk.start_secs * 1000))
                wav = out_dir / f"{ch}_{start_ms:09d}.wav"
                sf.write(wav, np.clip(chunk.samples, -1, 1), SAMPLE_RATE, subtype="PCM_16")
                b0 = chunk.start_sample_abs // BLOCK_SAMPLES
                b1 = b0 + chunk.samples.size // BLOCK_SAMPLES
                rows.append({
                    "id": f"{rid}/{ch}_{start_ms:09d}", "rec": rid, "channel": ch,
                    "start": round(chunk.start_secs, 2), "dur": round(chunk.duration_secs, 2),
                    "path": str(wav.relative_to(DATA)).replace("\\", "/"),
                    **chunk_signals(rms[ch], rms[other], voiced[ch], voiced[other], b0, b1),
                })
    return rows


def pick_gold(rows: list[dict], minutes: float, seed: int = 7) -> list[str]:
    """Estratificado: mitad de tiempo en chunks 'difíciles' (SNR bajo, crosstalk u overlap)
    y mitad en el resto; balanceado por canal y repartido entre grabaciones."""
    rng = random.Random(seed)
    hard = lambda r: r["snr_db"] < 15 or r["overlap"] > 0.2 or (r["channel"] == "L" and r["xtalk_corr"] > 0.5)
    budget = minutes * 60 / 4  # 4 estratos: {limpio, difícil} x {L, R}
    chosen = []
    for is_hard in (False, True):
        for ch in ("L", "R"):
            pool = [r for r in rows if r["channel"] == ch and hard(r) == is_hard and 3 <= r["dur"]]
            by_rec: dict[str, list] = {}
            for r in pool:
                by_rec.setdefault(r["rec"], []).append(r)
            for lst in by_rec.values():
                rng.shuffle(lst)
            acc, recs = 0.0, list(by_rec)
            rng.shuffle(recs)
            while acc < budget and any(by_rec.values()):
                for rec in recs:  # round-robin entre grabaciones
                    if by_rec[rec] and acc < budget:
                        r = by_rec[rec].pop()
                        chosen.append(r["id"])
                        acc += r["dur"]
    return sorted(chosen)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--recordings", type=Path, required=True, help="txt con una ruta de audio.mp4 por línea")
    ap.add_argument("--max-hours-per-rec", type=float, default=1.5)
    ap.add_argument("--gold-min", type=float, default=45)
    args = ap.parse_args()

    DATA.mkdir(exist_ok=True)
    paths = [p.strip() for p in args.recordings.read_text(encoding="utf-8").splitlines() if p.strip()]
    recs_file = DATA / "recordings.json"
    recs = json.loads(recs_file.read_text()) if recs_file.exists() else {}
    rows = []
    for p in paths:
        print("procesando", p, flush=True)
        rows += process_recording(p, args.max_hours_per_rec * 3600)
        recs[rec_id(p)] = p
    recs_file.write_text(json.dumps(recs, indent=2, ensure_ascii=False))
    with (DATA / "manifest.jsonl").open("w", encoding="utf-8") as fh:
        for r in rows:
            fh.write(json.dumps(r, ensure_ascii=False) + "\n")
    gold = pick_gold(rows, args.gold_min)
    (DATA / "gold_ids.txt").write_text("\n".join(gold) + "\n")

    tot = sum(r["dur"] for r in rows) / 3600
    gdur = sum(r["dur"] for r in rows if r["id"] in set(gold)) / 60
    print(f"{len(rows)} chunks, {tot:.2f} h de voz; oro: {len(gold)} chunks, {gdur:.1f} min")


if __name__ == "__main__":
    main()
