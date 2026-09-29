"""Corre UN modelo sobre el manifest en un proceso limpio y mide lo que decide el experimento.

Métricas (out/<system>/metrics.json):
  load_s          crear las 3 sesiones ORT (equivale a la carga de ensure_stt_warm)
  first_infer_s   primer chunk real (incluye inicializaciones perezosas de ORT)
  rss_base_mb     RSS del proceso antes de cargar (intérprete + numpy + ORT importado)
  rss_loaded_mb   RSS tras cargar las sesiones
  peak_mb         pico de working set del proceso (Windows peak_wset) al final
  model_peak_mb   peak_mb - rss_base_mb  → la cifra comparable entre modelos
  rtf             sum(inferencia) / sum(duración), + p50/p90 por chunk
Hipótesis: out/<system>/hyps.jsonl  {id, text, raw_text, secs}

Siempre de a uno (nunca dos modelos a la vez) y con la máquina en reposo: RTF y RAM
se contaminan con cualquier otra carga. `--repeat` para la mediana de arranque/RAM.

Uso: python run_model.py --system ultra-int8 --model-dir models/onnx/ultra [--decoder app|tdt]
                        [--ids data/gold_ids.txt] [--limit N]
"""
from __future__ import annotations

import argparse
import json
import os
import platform
import time
from pathlib import Path

import numpy as np
import psutil
import soundfile as sf

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"


def mb(x: int) -> float:
    return round(x / 2**20, 1)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--system", required=True, help="nombre del sistema en los resultados, p.ej. v3-int8")
    ap.add_argument("--model-dir", required=True)
    ap.add_argument("--decoder", choices=["app", "tdt"], default="app")
    ap.add_argument("--ids", type=Path, help="subconjunto de ids (p.ej. data/gold_ids.txt)")
    ap.add_argument("--limit", type=int)
    ap.add_argument("--intra-threads", type=int)
    ap.add_argument("--fp32", action="store_true", help="usar los .onnx sin cuantizar")
    args = ap.parse_args()

    proc = psutil.Process()
    rows = [json.loads(line) for line in (DATA / "manifest.jsonl").read_text(encoding="utf-8").splitlines()]
    if args.ids:
        keep = set(args.ids.read_text().split())
        rows = [r for r in rows if r["id"] in keep]
    rows = rows[: args.limit] if args.limit else rows

    from engine import ParakeetOnnx  # import aquí: ORT cuenta en rss_base

    rss_base = proc.memory_info().rss
    t0 = time.perf_counter()
    model = ParakeetOnnx(args.model_dir, quantized=not args.fp32, intra_threads=args.intra_threads)
    load_s = time.perf_counter() - t0
    rss_loaded = proc.memory_info().rss

    out_dir = HERE / "out" / args.system
    out_dir.mkdir(parents=True, exist_ok=True)
    secs, durs = [], []
    first_infer_s = None
    with (out_dir / "hyps.jsonl").open("w", encoding="utf-8") as fh:
        for i, r in enumerate(rows):
            samples, sr = sf.read(DATA / r["path"], dtype="float32")
            assert sr == 16000
            t = time.perf_counter()
            res = model.transcribe(samples, args.decoder)
            dt = time.perf_counter() - t
            if first_infer_s is None:
                first_infer_s = dt
            secs.append(dt)
            durs.append(r["dur"])
            fh.write(json.dumps({"id": r["id"], "text": res.text, "raw_text": res.raw_text,
                                 "secs": round(dt, 4)}, ensure_ascii=False) + "\n")
            if i % 50 == 0:
                print(f"{args.system}: {i}/{len(rows)} rtf~{sum(secs) / sum(durs):.3f}", flush=True)

    mem = proc.memory_info()
    peak = getattr(mem, "peak_wset", None) or mem.rss
    per_chunk_rtf = np.array(secs) / np.maximum(np.array(durs), 1e-3)
    metrics = {
        "system": args.system, "model_dir": str(args.model_dir), "decoder": args.decoder,
        "encoder_file": model.encoder_path.name, "decoder_file": model.decoder_path.name,
        "model_bytes": sum(p.stat().st_size for p in Path(args.model_dir).iterdir()
                           if p.name in {model.encoder_path.name, model.decoder_path.name, "nemo128.onnx"}
                           or p.name.startswith(model.encoder_path.name + ".")),
        "chunks": len(rows), "audio_s": round(sum(durs), 1),
        "load_s": round(load_s, 3), "first_infer_s": round(first_infer_s or 0, 3),
        "rss_base_mb": mb(rss_base), "rss_loaded_mb": mb(rss_loaded), "peak_mb": mb(peak),
        "model_peak_mb": mb(peak - rss_base),
        "rtf": round(sum(secs) / max(sum(durs), 1e-3), 4),
        "rtf_p50": round(float(np.percentile(per_chunk_rtf, 50)), 4) if secs else None,
        "rtf_p90": round(float(np.percentile(per_chunk_rtf, 90)), 4) if secs else None,
        "intra_threads": model.encoder.get_session_options().intra_op_num_threads,
        "cpu": platform.processor(), "cores": os.cpu_count(),
    }
    (out_dir / "metrics.json").write_text(json.dumps(metrics, indent=2))
    print(json.dumps(metrics, indent=2))


if __name__ == "__main__":
    main()
