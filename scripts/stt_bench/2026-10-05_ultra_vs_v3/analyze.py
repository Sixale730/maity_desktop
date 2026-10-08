"""Métricas de P1 a partir de data/p1_hyps. Escribe en results/:

- per_audio_<modelo>.csv   una fila por audio x decoder x celda (sin texto): errores S/D/I,
                           palabras de referencia, repetición máxima, tokens, llamadas.
- cells.csv                WER y desglose por celda.
- comparisons.csv          diferencias pareadas con IC 95 % por bootstrap (2000, semilla 1234).
- criteria.json            veredicto de los criterios de CRITERIOS.md.

Uso: python analyze.py
"""
import csv
import glob
import json
import os
from collections import defaultdict

import jiwer
import numpy as np

import common as C

B = 2000
SEED = 1234
MAIN_SETS = ["fleurs", "ciempiess", "cv_mx"]
NOISY = ["n10", "n5", "n10_aac", "n5_aac"]
CLEAN = ["clean", "clean_aac"]


def manifests():
    m = {}
    for d in glob.glob(os.path.join(C.WORK, "*", "manifest.jsonl")):
        for r in C.read_jsonl(d):
            m[r["id"]] = r
    return m


def score(ref, hyp):
    r, h = C.normalize(ref), C.normalize(hyp)
    rw = r.split()
    if not rw:
        return None
    if not h:
        return {"n_ref": len(rw), "S": 0, "D": len(rw), "I": 0}
    o = jiwer.process_words(r, h)
    return {"n_ref": len(rw), "S": o.substitutions, "D": o.deletions, "I": o.insertions}


def load_rows():
    man = manifests()
    rows = []
    for path in sorted(glob.glob(os.path.join(C.HYPS, "*", "*", "*.jsonl"))):
        model = path.split(os.sep)[-3]
        dataset = path.split(os.sep)[-2]
        stem = os.path.basename(path)[:-6]
        gate = not stem.endswith("_nogate")
        cond = stem.replace("_nogate", "")
        complete = os.path.exists(path + ".done")
        for r in C.read_jsonl(path):
            ref = man[r["id"]]["ref"]
            for dec in ("actual", "tdt"):
                if dec not in r:
                    continue
                s = score(ref, r[dec]["text"])
                if s is None:
                    continue
                raw_n = C.normalize(r[dec]["raw"]).split()
                clean_n = C.normalize(r[dec]["text"]).split()
                rows.append({"model": model, "decoder": dec, "dataset": dataset, "cond": cond,
                             "gate": int(gate), "complete": int(complete), "id": r["id"],
                             "dur": round(man[r["id"]]["dur"], 2), **s,
                             "maxrep_raw": C.max_consecutive_repeat(raw_n),
                             "maxrep_clean": C.max_consecutive_repeat(clean_n),
                             "n_tokens": r[dec]["n_tokens"], "calls": r[dec]["calls"],
                             "n_chunks": r["n_chunks"], "t_enc": r["t_enc"]})
    return rows


def write_csv(path, rows, fields=None):
    fields = fields or list(rows[0].keys())
    with open(path, "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=fields)
        w.writeheader()
        w.writerows(rows)


def cell_key(r):
    return (r["model"], r["decoder"], r["dataset"], r["cond"], r["gate"])


def summarize(rows):
    g = defaultdict(list)
    for r in rows:
        g[cell_key(r)].append(r)
    out = []
    for (model, dec, ds, cond, gate), rs in sorted(g.items()):
        n = sum(r["n_ref"] for r in rs)
        S, D, I = (sum(r[k] for r in rs) for k in "SDI")
        dur = sum(r["dur"] for r in rs)
        out.append({"model": model, "decoder": dec, "dataset": ds, "cond": cond, "gate": gate,
                    "complete": min(r["complete"] for r in rs), "n_audios": len(rs),
                    "horas": round(dur / 3600, 3), "palabras_ref": n,
                    "wer_pct": round(100 * (S + D + I) / n, 3),
                    "sub_pct": round(100 * S / n, 3), "del_pct": round(100 * D / n, 3),
                    "ins_pct": round(100 * I / n, 3),
                    "pct_audios_rep3_crudo": round(100 * np.mean([r["maxrep_raw"] >= 3 for r in rs]), 3),
                    "pct_audios_rep3_app": round(100 * np.mean([r["maxrep_clean"] >= 3 for r in rs]), 3),
                    "llamadas_decoder_por_s": round(sum(r["calls"] for r in rs) / dur, 2),
                    "tokens": sum(r["n_tokens"] for r in rs),
                    "t_enc_por_s_audio_referencia": round(sum(r["t_enc"] for r in rs) / dur, 4)})
    return out


def paired(rows, a, b, ds, cond, gate=1):
    """a, b = (model, decoder). Devuelve arrays alineados por id: err y n_ref."""
    ra = {r["id"]: r for r in rows if (r["model"], r["decoder"]) == a and r["dataset"] == ds
          and r["cond"] == cond and r["gate"] == gate}
    rb = {r["id"]: r for r in rows if (r["model"], r["decoder"]) == b and r["dataset"] == ds
          and r["cond"] == cond and r["gate"] == gate}
    ids = sorted(set(ra) & set(rb))
    if not ids:
        return None
    ea = np.array([ra[i]["S"] + ra[i]["D"] + ra[i]["I"] for i in ids], dtype=np.float64)
    eb = np.array([rb[i]["S"] + rb[i]["D"] + rb[i]["I"] for i in ids], dtype=np.float64)
    n = np.array([ra[i]["n_ref"] for i in ids], dtype=np.float64)
    ra3 = np.array([ra[i]["maxrep_raw"] >= 3 for i in ids], dtype=np.float64)
    rb3 = np.array([rb[i]["maxrep_raw"] >= 3 for i in ids], dtype=np.float64)
    return ids, ea, eb, n, ra3, rb3


def boot_idx(n, rng):
    return rng.integers(0, n, size=(B, n))


def compare(rows, a, b, ds, cond, gate=1, rng=None):
    p = paired(rows, a, b, ds, cond, gate)
    if p is None:
        return None, None
    ids, ea, eb, n, ra3, rb3 = p
    idx = boot_idx(len(ids), rng)
    N = n[idx].sum(1)
    wa, wb = ea[idx].sum(1) / N, eb[idx].sum(1) / N
    d, rel = wb - wa, (wb - wa) / wa
    WA, WB = ea.sum() / n.sum(), eb.sum() / n.sum()
    res = {"A": "/".join(a), "B": "/".join(b), "dataset": ds, "cond": cond, "gate": gate,
           "n_audios": len(ids), "wer_A_pct": round(100 * WA, 3), "wer_B_pct": round(100 * WB, 3),
           "dif_abs_pts": round(100 * (WB - WA), 3),
           "dif_abs_ic_lo": round(100 * np.percentile(d, 2.5), 3),
           "dif_abs_ic_hi": round(100 * np.percentile(d, 97.5), 3),
           "dif_rel_pct": round(100 * (WB - WA) / WA, 2),
           "dif_rel_ic_lo": round(100 * np.percentile(rel, 2.5), 2),
           "dif_rel_ic_hi": round(100 * np.percentile(rel, 97.5), 2),
           "rep3_A_pct": round(100 * ra3.mean(), 3), "rep3_B_pct": round(100 * rb3.mean(), 3)}
    return res, rel


def main():
    os.makedirs(C.RESULTS, exist_ok=True)
    rows = load_rows()
    by_model = defaultdict(list)
    for r in rows:
        by_model[r["model"]].append(r)
    for m, rs in by_model.items():
        write_csv(os.path.join(C.RESULTS, f"per_audio_{m}.csv"), rs)
    cells = summarize(rows)
    write_csv(os.path.join(C.RESULTS, "cells.csv"), cells)

    rng = np.random.default_rng(SEED)
    datasets = sorted({r["dataset"] for r in rows})
    conds = sorted({r["cond"] for r in rows})
    pairs = [(("v3_int8", "actual"), ("ultra_int8", "actual")),
             (("v3_int8", "actual"), ("v3_int8", "tdt")),
             (("ultra_int8", "actual"), ("ultra_int8", "tdt")),
             (("v3_int8", "actual"), ("v3_int8_reexp", "actual")),
             (("v3_fp32", "actual"), ("v3_int8_reexp", "actual")),
             (("ultra_fp32", "actual"), ("ultra_int8", "actual")),
             (("v3_fp32", "actual"), ("ultra_fp32", "actual"))]
    comps, rels = [], {}
    for a, b in pairs:
        for ds in datasets:
            for cond in conds:
                for gate in (1, 0):
                    res, rel = compare(rows, a, b, ds, cond, gate, rng)
                    if res:
                        comps.append(res)
                        rels[(a, b, ds, cond, gate)] = rel
    write_csv(os.path.join(C.RESULTS, "comparisons.csv"), comps)

    # ---------------- criterios
    crit = {}
    a, b = ("v3_int8", "actual"), ("ultra_int8", "actual")
    agg = {}
    for cond in CLEAN:
        reps = [rels.get((a, b, ds, cond, 1)) for ds in MAIN_SETS]
        if all(x is not None for x in reps):
            mean_rel = np.mean(np.stack(reps), axis=0)
            point = np.mean([next(c["dif_rel_pct"] for c in comps if c["A"] == "/".join(a) and c["B"] == "/".join(b)
                                  and c["dataset"] == ds and c["cond"] == cond and c["gate"] == 1)
                             for ds in MAIN_SETS])
            agg[cond] = {"dif_rel_pct_promedio_3_conjuntos": round(float(point), 2),
                         "ic_lo": round(100 * float(np.percentile(mean_rel, 2.5)), 2),
                         "ic_hi": round(100 * float(np.percentile(mean_rel, 97.5)), 2)}
    if len(agg) == 2:
        pooled = np.mean(np.stack([rels[(a, b, ds, c, 1)] for ds in MAIN_SETS for c in CLEAN]), axis=0)
        point = np.mean([v["dif_rel_pct_promedio_3_conjuntos"] for v in agg.values()])
        agg["limpio_original_y_aac"] = {"dif_rel_pct": round(float(point), 2),
                                        "ic_lo": round(100 * float(np.percentile(pooled, 2.5)), 2),
                                        "ic_hi": round(100 * float(np.percentile(pooled, 97.5)), 2)}
        g = agg["limpio_original_y_aac"]
        crit["ultra_c1_mejora_10pct"] = {
            **g, "cumple": bool(g["dif_rel_pct"] <= -10 and g["ic_hi"] < 0),
            "ic_entero_bajo_menos_10": bool(g["ic_hi"] < -10)}
    crit["ultra_c1_detalle_por_celda_limpia"] = agg
    worse = [c for c in comps if c["A"] == "/".join(a) and c["B"] == "/".join(b) and c["gate"] == 1
             and c["cond"] in NOISY and c["dif_abs_ic_lo"] > 0]
    noisy_seen = [c for c in comps if c["A"] == "/".join(a) and c["B"] == "/".join(b) and c["gate"] == 1
                  and c["cond"] in NOISY]
    crit["ultra_c2_no_empeora_con_ruido"] = {"celdas_con_ruido": len(noisy_seen),
                                             "celdas_peores_con_ic_fuera_de_cero": [(c["dataset"], c["cond"]) for c in worse],
                                             "cumple": bool(noisy_seen) and not worse}
    t = [c for c in comps if c["A"] == "v3_int8/actual" and c["B"] == "v3_int8/tdt" and c["gate"] == 1]
    tw = [(c["dataset"], c["cond"]) for c in t if c["dif_abs_ic_lo"] > 0]
    rep_a = sum(c["rep3_A_pct"] * c["n_audios"] for c in t) / max(1, sum(c["n_audios"] for c in t))
    rep_b = sum(c["rep3_B_pct"] * c["n_audios"] for c in t) / max(1, sum(c["n_audios"] for c in t))
    crit["tdt_c1_no_empeora_wer"] = {"celdas": len(t), "celdas_peores_con_ic_fuera_de_cero": tw, "cumple": bool(t) and not tw}
    crit["tdt_c2_reduce_repeticiones"] = {"pct_audios_rep3_actual": round(rep_a, 3),
                                          "pct_audios_rep3_tdt": round(rep_b, 3),
                                          "cumple": bool(t) and rep_b < rep_a}
    def _np(o):
        return o.item() if hasattr(o, "item") else str(o)
    json.dump(crit, open(os.path.join(C.RESULTS, "criteria.json"), "w"), indent=1, ensure_ascii=False, default=_np)
    print(json.dumps(crit, indent=1, ensure_ascii=False, default=_np))


if __name__ == "__main__":
    main()
