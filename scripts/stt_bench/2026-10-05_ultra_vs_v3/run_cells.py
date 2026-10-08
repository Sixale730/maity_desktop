"""Corre celdas (modelo x conjunto x condición) con el camino de la app.

Por audio: encoder una vez por chunk y los dos decoders sobre la misma salida del
encoder (actual y TDT tope 10). Guarda una línea por audio en
data/p1_hyps/<modelo>/<conjunto>/<condición>[_nogate].jsonl (append; al reanudar
salta los ids ya hechos) y crea <...>.done al terminar la celda.

Uso:
  python run_cells.py --model v3_int8 --cells fleurs:clean --nogate        # comprobación del arnés
  python run_cells.py --model ultra_int8 --cells all --workers 4
  python run_cells.py --model v3_fp32 --cells fleurs:clean,ciempiess:clean
"""
import argparse
import json
import os
import sys
import time
from multiprocessing import get_context

import numpy as np

import common as C

MAIN_SETS = ["fleurs", "ciempiess", "cv_mx"]
CONCAT_SETS = [f"{b}_c{n}" for b in MAIN_SETS for n in (25, 45)]
MAIN_CONDS = ["clean", "n10", "n5", "clean_aac", "n10_aac", "n5_aac"]
CONCAT_CONDS = ["clean", "clean_aac"]


def all_cells():
    cells = [(d, c) for d in MAIN_SETS for c in MAIN_CONDS]
    cells += [(d, c) for d in CONCAT_SETS for c in CONCAT_CONDS]
    return cells


_M = None


def _init(model, enc_threads):
    global _M
    _M = C.Model(model, enc_threads=enc_threads)


def _work(args):
    item_id, audio, use_gate, decoders = args
    t0 = time.perf_counter()
    chunks = C.app_chunks(audio, use_gate=use_gate)
    t_enc = t_dec = 0.0
    res = {d: {"tokens": [], "calls": 0} for d in decoders}
    for c in chunks:
        a = time.perf_counter()
        enc, n = _M.encode(c)
        t_enc += time.perf_counter() - a
        for d in decoders:
            a = time.perf_counter()
            toks, calls = _M.decode(enc, n, d)
            t_dec += time.perf_counter() - a
            res[d]["tokens"].append(toks)
            res[d]["calls"] += calls
    out = {"id": item_id, "n_chunks": len(chunks),
           "chunk_secs": [round(len(c) / C.SR, 2) for c in chunks],
           "t_enc": round(t_enc, 3), "t_dec": round(t_dec, 3),
           "t_total": round(time.perf_counter() - t0, 3)}
    for d in decoders:
        # El texto de cada chunk pasa por decode_tokens + clean_transcription
        # (como model.rs) y la app une los chunks con espacio.
        raw = [C.tokens_to_text(t, _M.vocab) for t in res[d]["tokens"]]
        out[d] = {"raw": " ".join(r.strip() for r in raw if r.strip()),
                  "text": " ".join(x for x in (C.clean_transcription(r) for r in raw) if x),
                  "n_tokens": sum(len(t) for t in res[d]["tokens"]),
                  "calls": res[d]["calls"]}
    return out


def run_cell(pool, model, dataset, cond, use_gate, decoders, limit):
    from prep_data import read_cond
    outdir = os.path.join(C.HYPS, model, dataset)
    os.makedirs(outdir, exist_ok=True)
    stem = cond + ("" if use_gate else "_nogate")
    path = os.path.join(outdir, stem + ".jsonl")
    if os.path.exists(path + ".done"):
        print(f"[skip] {model} {dataset}:{stem} ya terminada", flush=True)
        return
    idx, mm = read_cond(dataset, cond)
    ids = list(idx)[:limit] if limit else list(idx)
    done = {r["id"] for r in C.read_jsonl(path)}
    todo = [i for i in ids if i not in done]
    print(f"[run] {model} {dataset}:{stem} — {len(todo)} de {len(ids)} pendientes", flush=True)
    t0 = time.perf_counter()
    audio_s = 0.0
    jobs = ((i, np.array(mm[idx[i][0]:idx[i][0] + idx[i][1]]), use_gate, decoders) for i in todo)
    with open(path, "a", encoding="utf-8") as f:
        for k, r in enumerate(pool.imap_unordered(_work, jobs, chunksize=2)):
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
            audio_s += idx[r["id"]][1] / C.SR
            if (k + 1) % 200 == 0:
                f.flush()
                el = time.perf_counter() - t0
                print(f"   {k + 1}/{len(todo)}  {audio_s / 3600:.2f} h de audio en {el / 60:.1f} min",
                      flush=True)
    if not limit:
        open(path + ".done", "w").write(time.strftime("%Y-%m-%dT%H:%M:%S"))
    el = time.perf_counter() - t0
    print(f"[ok] {model} {dataset}:{stem} {audio_s / 3600:.2f} h en {el / 60:.1f} min", flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--cells", default="all")
    ap.add_argument("--nogate", action="store_true")
    ap.add_argument("--decoders", default="actual,tdt")
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--enc-threads", type=int, default=2)
    ap.add_argument("--limit", type=int, default=0)
    a = ap.parse_args()
    if a.cells == "all":
        cells = all_cells()
    else:
        cells = [tuple(x.split(":")) for x in a.cells.split(",")]
    decoders = a.decoders.split(",")
    ctx = get_context("spawn")
    with ctx.Pool(a.workers, initializer=_init, initargs=(a.model, a.enc_threads)) as pool:
        for d, c in cells:
            if not os.path.exists(os.path.join(C.WORK, d, c + ".idx.json")):
                print(f"[falta audio] {d}:{c}", flush=True)
                continue
            run_cell(pool, a.model, d, c, not a.nogate, decoders, a.limit)


if __name__ == "__main__":
    sys.exit(main())
