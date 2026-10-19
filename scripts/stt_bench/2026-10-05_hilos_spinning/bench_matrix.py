"""Matrices A, B y C. Una linea JSON por (celda, repeticion) en results_<X>.jsonl.
Uso: python bench_matrix.py <A|B|C> [--seconds N] [--reps K] [--rep0 I]
Las repeticiones van intercaladas (rep externa, celda interna) para repartir la
deriva termica/de carga de fondo entre celdas. Una medicion a la vez.
"""
import argparse
import gc
import json
import os
import time

import numpy as np

import pk

ENC_NPZ = os.path.join(pk.BENCH, "enc_out.npz")
LOGICAL = os.cpu_count() or 12
ACTUAL_INTRA = min(4, max(2, LOGICAL // 2))


def emit(part, row):
    row["ts"] = time.strftime("%H:%M:%S")
    with open(os.path.join(pk.BENCH, f"results_{part}.jsonl"), "a", encoding="utf-8") as f:
        f.write(json.dumps(row) + "\n")
    print(json.dumps(row), flush=True)


def run_A(chunks, audio_s, reps, rep0):
    cells = [(th, spin) for th in (1, 2, 4, 6) for spin in (True, False)]
    ref = None
    if os.path.exists(ENC_NPZ):
        z = np.load(ENC_NPZ)
        ref = [z[f"e{i}"] for i in range(int(z["n"]))]
        if len(ref) != len(chunks):
            ref = None
    for rep in range(rep0, rep0 + reps):
        order = cells if rep % 2 == 0 else cells[::-1]
        for th, spin in order:
            nemo = pk.make_session("nemo", 1, spin)
            a = time.perf_counter()
            enc = pk.make_session("encoder", th, spin)
            build_s = time.perf_counter() - a
            f, fl = pk.preprocess(nemo, chunks[0])
            pk.encode(enc, f, fl)  # calentamiento (no medido)
            outs = []
            prep_w = enc_w = 0.0
            with pk.Meter() as m:
                for c in chunks:
                    t0 = time.perf_counter()
                    f, fl = pk.preprocess(nemo, c)
                    t1 = time.perf_counter()
                    e, el = pk.encode(enc, f, fl)
                    t2 = time.perf_counter()
                    prep_w += t1 - t0
                    enc_w += t2 - t1
                    outs.append(e[0][: int(el[0])])
            maxdiff = None
            if th == 4 and spin and ref is None:
                ref = outs
                np.savez(ENC_NPZ, n=len(outs), **{f"e{i}": o for i, o in enumerate(outs)})
            if ref is not None:
                maxdiff = float(max(np.abs(o - r).max() for o, r in zip(outs, ref)))
            emit("A", {"part": "A", "rep": rep, "enc_threads": th, "spin": spin,
                       "audio_s": audio_s, "wall_s": round(m.wall, 3), "cpu_s": round(m.cpu, 3),
                       "cpu_pct": round(m.cpu_pct, 1), "rtf": round(m.wall / audio_s, 4),
                       "prep_wall_s": round(prep_w, 3), "enc_wall_s": round(enc_w, 3),
                       "bg_cores": round(m.bg_cores, 2), "enc_build_s": round(build_s, 2),
                       "frames": int(sum(len(o) for o in outs)),
                       "maxabs_vs_ref4T": maxdiff})
            del nemo, enc, outs
            gc.collect()
            time.sleep(0.5)


def run_B(audio_s, reps, rep0, vocab, blank):
    z = np.load(ENC_NPZ)
    encs = [z[f"e{i}"] for i in range(int(z["n"]))]
    frames = int(sum(len(e) for e in encs))
    cells = [(algo, th, spin) for algo in ("actual", "tdt") for th in (1, 4) for spin in (True, False)]
    toks_by_algo = {}
    stable = True
    for rep in range(rep0, rep0 + reps):
        order = cells if rep % 2 == 0 else cells[::-1]
        for algo, th, spin in order:
            sess = pk.make_session("decoder", th, spin)
            dec = pk.Decoder(sess, blank, len(vocab))
            dec.decode(encs[0], len(encs[0]), algo)  # calentamiento
            dec.calls = 0
            dec.run_time = 0.0
            toks = []
            with pk.Meter() as m:
                for e in encs:
                    toks.extend(dec.decode(e, len(e), algo))
            if algo in toks_by_algo:
                stable = stable and (toks_by_algo[algo] == toks)
            else:
                toks_by_algo[algo] = toks
            emit("B", {"part": "B", "rep": rep, "algo": algo, "dec_threads": th, "spin": spin,
                       "audio_s": audio_s, "frames": frames,
                       "wall_s": round(m.wall, 3), "cpu_s": round(m.cpu, 3),
                       "cpu_pct": round(m.cpu_pct, 1), "rtf": round(m.wall / audio_s, 4),
                       "calls": dec.calls, "tokens": len(toks),
                       "ort_run_s": round(dec.run_time, 3),
                       "ms_por_llamada": round(1000 * m.wall / max(1, dec.calls), 3),
                       "bg_cores": round(m.bg_cores, 2)})
            del dec, sess
            gc.collect()
            time.sleep(0.3)
    a, t = toks_by_algo["actual"], toks_by_algo["tdt"]
    wa, wt = pk.tokens_to_words(a, vocab), pk.tokens_to_words(t, vocab)
    emit("B", {"part": "B_texto", "tokens_estables_entre_hilos_y_spin": stable,
               "actual": pk.text_metrics(a, vocab), "tdt": pk.text_metrics(t, vocab),
               "coincidencia_palabras_crudas(a=actual,b=tdt)": pk.word_match(wa, wt),
               "coincidencia_palabras_norm(a=actual,b=tdt)": pk.word_match(pk.norm_words(wa), pk.norm_words(wt)),
               "tokens_identicos": a == t})


C_CONFIGS = {
    "C1_actual": {"encoder": ACTUAL_INTRA, "decoder": ACTUAL_INTRA, "nemo": ACTUAL_INTRA,
                  "spin": True, "algo": "actual"},
    "C2_hotfix": {"encoder": 2, "decoder": 1, "nemo": 1, "spin": False, "algo": "actual"},
    "C3_hotfix_tdt": {"encoder": 2, "decoder": 1, "nemo": 1, "spin": False, "algo": "tdt"},
}


def run_C(chunks, audio_s, reps, rep0, vocab, blank):
    names = list(C_CONFIGS)
    toks_by = {}
    for rep in range(rep0, rep0 + reps):
        order = names[rep % 3:] + names[:rep % 3]
        for name in order:
            cfg = C_CONFIGS[name]
            a = time.perf_counter()
            enc = pk.make_session("encoder", cfg["encoder"], cfg["spin"])
            dsess = pk.make_session("decoder", cfg["decoder"], cfg["spin"])
            nemo = pk.make_session("nemo", cfg["nemo"], cfg["spin"])
            build_s = time.perf_counter() - a
            dec = pk.Decoder(dsess, blank, len(vocab))
            f, fl = pk.preprocess(nemo, chunks[0])
            e, el = pk.encode(enc, f, fl)
            dec.decode(e[0], int(el[0]), cfg["algo"])  # calentamiento
            dec.calls = 0
            dec.run_time = 0.0
            w = [0.0, 0.0, 0.0]
            cpu = [0.0, 0.0, 0.0]
            toks = []
            frames = 0
            with pk.Meter() as m:
                for c in chunks:
                    t0 = time.perf_counter(); c0 = pk.proc_cpu()
                    f, fl = pk.preprocess(nemo, c)
                    t1 = time.perf_counter(); c1 = pk.proc_cpu()
                    e, el = pk.encode(enc, f, fl)
                    t2 = time.perf_counter(); c2 = pk.proc_cpu()
                    n = int(el[0])
                    toks.extend(dec.decode(e[0], n, cfg["algo"]))
                    t3 = time.perf_counter(); c3 = pk.proc_cpu()
                    frames += n
                    w[0] += t1 - t0; w[1] += t2 - t1; w[2] += t3 - t2
                    cpu[0] += c1 - c0; cpu[1] += c2 - c1; cpu[2] += c3 - c2
            toks_by.setdefault(name, toks)
            emit("C", {"part": "C", "rep": rep, "config": name, "threads": {k: cfg[k] for k in ("encoder", "decoder", "nemo")},
                       "spin": cfg["spin"], "algo": cfg["algo"], "audio_s": audio_s,
                       "wall_s": round(m.wall, 3), "cpu_s": round(m.cpu, 3),
                       "cpu_pct": round(m.cpu_pct, 1), "rtf": round(m.wall / audio_s, 4),
                       "prep_wall_s": round(w[0], 3), "enc_wall_s": round(w[1], 3), "dec_wall_s": round(w[2], 3),
                       "prep_cpu_s": round(cpu[0], 3), "enc_cpu_s": round(cpu[1], 3), "dec_cpu_s": round(cpu[2], 3),
                       "dec_frac_wall_pct": round(100 * w[2] / m.wall, 1),
                       "calls": dec.calls, "tokens": len(toks), "frames": frames,
                       "build3_s": round(build_s, 2), "bg_cores": round(m.bg_cores, 2)})
            del dec, enc, dsess, nemo
            gc.collect()
            time.sleep(0.5)
    if len(toks_by) == 3:
        w1 = pk.tokens_to_words(toks_by["C1_actual"], vocab)
        w2 = pk.tokens_to_words(toks_by["C2_hotfix"], vocab)
        w3 = pk.tokens_to_words(toks_by["C3_hotfix_tdt"], vocab)
        emit("C", {"part": "C_texto",
                   "C1": pk.text_metrics(toks_by["C1_actual"], vocab),
                   "C2": pk.text_metrics(toks_by["C2_hotfix"], vocab),
                   "C3": pk.text_metrics(toks_by["C3_hotfix_tdt"], vocab),
                   "tokens_identicos_C1_C2": toks_by["C1_actual"] == toks_by["C2_hotfix"],
                   "palabras_crudas_C1_vs_C2": pk.word_match(w1, w2),
                   "palabras_crudas_C1_vs_C3": pk.word_match(w1, w3),
                   "palabras_norm_C1_vs_C3": pk.word_match(pk.norm_words(w1), pk.norm_words(w3))})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("part", choices=["A", "B", "C"])
    ap.add_argument("--seconds", type=int, default=0)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--rep0", type=int, default=0)
    args = ap.parse_args()
    chunks, audio_s = pk.load_chunks(args.seconds or None)
    vocab, blank = pk.load_vocab()
    print(f"chunks={len(chunks)} audio_s={audio_s} vocab={len(vocab)} blank={blank} "
          f"logicos={LOGICAL} intra_actual={ACTUAL_INTRA} ort={pk.ort.__version__}", flush=True)
    t0 = time.perf_counter()
    if args.part == "A":
        run_A(chunks, audio_s, args.reps, args.rep0)
    elif args.part == "B":
        run_B(audio_s, args.reps, args.rep0, vocab, blank)
    else:
        run_C(chunks, audio_s, args.reps, args.rep0, vocab, blank)
    print(f"total_parte_s={time.perf_counter() - t0:.1f}", flush=True)


if __name__ == "__main__":
    main()
