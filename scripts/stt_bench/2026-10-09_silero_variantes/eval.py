"""P11: evalúa las variantes de Silero contra `energy` con los criterios V1-V3
de README.md (fijados antes de correr).

Entrada: `result_<variante>.json` (test `bench_vad_sobre_sesiones`) junto a cada
`audio.mp4`, y `truth.json` en el Set Maity v2. Salida: `results_sessions.csv`,
`results_categories.csv` y el veredicto por pantalla. Solo métricas.

Uso:
    python eval.py <dir_set_v2> <dir_reales>
"""

from __future__ import annotations

import csv
import importlib.util
import json
import sys
from collections import defaultdict
from pathlib import Path

import jiwer
import numpy as np

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("cm1", HERE.parent / "2026-10-08_silero_lote" / "eval.py")
cm1 = importlib.util.module_from_spec(_spec)
sys.modules["cm1"] = cm1
_spec.loader.exec_module(cm1)  # trae norm (P1), merge, total, overlap, regions_by_ch

VARIANTS = ["energy", "silero", "silero_floor", "intersect", "silero_floor_low"]
CANDIDATES = ["silero", "silero_floor", "intersect", "silero_floor_low"]
V1_CATEGORIES = "ABCDEFGH"
RECALL_MIN = 0.97
WER_DELTA_MAX = 0.005
SENT_MAX_RATIO = 2.0
WINDOW_S = 60.0
BOOT = 2000
SEED = 20261009


def load(d: Path, tag: str) -> dict | None:
    p = d / f"result_{tag}.json"
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else None


def sent(res: dict) -> float:
    return res.get("sent_secs", res["voiced_secs"])


def windows_ref(truth: dict) -> dict[int, list[str]]:
    w = defaultdict(list)
    for ch in ("L", "R"):
        for s in sorted(truth["channels"][ch]["segments"], key=lambda s: s["start"]):
            w[int((s["start"] + s["end"]) / 2 // WINDOW_S)].extend(cm1.norm(s["text"]).split())
    return w


def windows_hyp(res: dict) -> dict[int, list[str]]:
    w = defaultdict(list)
    for s in sorted(res["segments"], key=lambda s: (s["channel"], s["start"])):
        words = cm1.norm(s["text"]).split()
        for i, word in enumerate(words):
            t = s["start"] + (i + 0.5) / len(words) * s["dur"]
            w[int(t // WINDOW_S)].append(word)
    return w


def window_errors(ref_w, hyp_w) -> list[tuple[int, int]]:
    """(errores, palabras de referencia) por ventana de 60 s."""
    out = []
    for k in sorted(set(ref_w) | set(hyp_w)):
        ref, hyp = " ".join(ref_w.get(k, [])), " ".join(hyp_w.get(k, []))
        if not ref:
            out.append((len(hyp.split()), 0))
        elif not hyp:
            out.append((len(ref.split()), len(ref.split())))
        else:
            o = jiwer.process_words(ref, hyp)
            out.append((o.substitutions + o.deletions + o.insertions, len(ref.split())))
    return out


def session_metrics(d: Path, res: dict, truth: dict) -> dict:
    tch = {k: cm1.merge([(s["start"], s["end"]) for s in v["segments"]]) for k, v in truth["channels"].items()}
    speech = cm1.total(tch["L"]) + cm1.total(tch["R"])
    reg = cm1.regions_by_ch(res)
    ov = cm1.overlap(tch["L"], reg["L"]) + cm1.overlap(tch["R"], reg["R"])
    ref = cm1.norm(" ".join(" ".join(s["text"] for s in sorted(truth["channels"][c]["segments"], key=lambda s: s["start"]))
                            for c in ("L", "R")))
    hyp = cm1.hyp_text(res)
    o = jiwer.process_words(ref, hyp) if hyp else None
    errors = (o.substitutions + o.deletions + o.insertions) if o else len(ref.split())
    return {"speech": speech, "overlap": ov, "errors": errors, "ref_words": len(ref.split()),
            "win": window_errors(windows_ref(truth), windows_hyp(res))}


def main() -> None:
    set_dir, real_dir = Path(sys.argv[1]), Path(sys.argv[2])
    rows, per_cat = [], defaultdict(lambda: defaultdict(lambda: {"speech": 0, "overlap": 0, "errors": 0, "ref_words": 0, "win": []}))
    cpu = defaultdict(float)
    sent_ratio_fail = defaultdict(list)
    missing = []
    for base, kind in ((set_dir, "set"), (real_dir, "real")):
        for d in sorted(p for p in base.iterdir() if p.is_dir()):
            res = {v: load(d, v) for v in VARIANTS}
            if any(r is None for r in res.values()):
                missing.append(d.name)
                continue
            truth = json.loads((d / "truth.json").read_text(encoding="utf-8")) if (d / "truth.json").exists() else None
            for v in VARIANTS:
                r = res[v]
                cpu[v] += (r.get("proc_cpu_ms") or 0) / 1000
                row = {"kind": kind, "session": d.name, "variant": v, "voiced_s": round(r["voiced_secs"], 1),
                       "sent_s": round(sent(r), 1), "cpu_s": round((r.get("proc_cpu_ms") or 0) / 1000, 1),
                       "wall_s": round(r["wall_ms"] / 1000, 1)}
                if truth:
                    m = session_metrics(d, r, truth)
                    cat = d.name[0]
                    agg = per_cat[cat][v]
                    for k in ("speech", "overlap", "errors", "ref_words"):
                        agg[k] += m[k]
                    agg["win"].extend(m["win"])
                    row.update({"recall": round(m["overlap"] / m["speech"], 4) if m["speech"] else None,
                                "wer": round(m["errors"] / m["ref_words"], 4) if m["ref_words"] else None})
                if v != "energy" and (kind == "real" or d.name.startswith("G")):
                    base_sent = sent(res["energy"])
                    ratio = sent(r) / base_sent if base_sent else (0.0 if sent(r) == 0 else float("inf"))
                    row["sent_ratio_vs_energy"] = round(ratio, 2)
                    if ratio > SENT_MAX_RATIO:
                        sent_ratio_fail[v].append(f"{d.name} {ratio:.1f}×")
                rows.append(row)

    keys = sorted({k for r in rows for k in r}, key=lambda k: list(rows[0]).index(k) if k in rows[0] else 99)
    with open(HERE / "results_sessions.csv", "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=keys)
        w.writeheader()
        w.writerows(rows)

    rng = np.random.default_rng(SEED)
    cat_rows, verdict = [], {v: [] for v in CANDIDATES}
    tot = {v: {"errors": 0, "ref_words": 0} for v in VARIANTS}
    for cat in sorted(per_cat):
        e = per_cat[cat]["energy"]
        we = np.array(e["win"])
        for v in VARIANTS:
            a = per_cat[cat][v]
            tot[v]["errors"] += a["errors"]
            tot[v]["ref_words"] += a["ref_words"]
            recall = a["overlap"] / a["speech"] if a["speech"] else None
            wer = a["errors"] / a["ref_words"] if a["ref_words"] else None
            row = {"category": cat, "variant": v, "recall": round(recall, 4) if recall is not None else None,
                   "wer": round(wer, 4) if wer is not None else None}
            if v != "energy":
                wv = np.array(a["win"])
                n = min(len(we), len(wv))
                diffs = []
                if n:
                    for _ in range(BOOT):
                        idx = rng.integers(0, n, n)
                        den = we[idx, 1].sum()
                        if den:
                            diffs.append((wv[idx, 0].sum() - we[idx, 0].sum()) / den)
                lo, hi = (np.percentile(diffs, [2.5, 97.5]) if diffs else (np.nan, np.nan))
                row.update({"wer_delta_pp": round((wer - e["errors"] / e["ref_words"]) * 100, 2) if wer is not None else None,
                            "ci95_pp": f"[{lo * 100:.2f}, {hi * 100:.2f}]"})
                if cat in V1_CATEGORIES and recall is not None and recall < RECALL_MIN:
                    verdict[v].append(f"V1 {cat} recall {recall:.3f}")
                if lo > 0:
                    verdict[v].append(f"V2 {cat} IC entero > 0 ({lo * 100:.2f} pp)")
            cat_rows.append(row)
    with open(HERE / "results_categories.csv", "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=["category", "variant", "recall", "wer", "wer_delta_pp", "ci95_pp"])
        w.writeheader()
        w.writerows(cat_rows)

    print("Por categoría (recall / WER / Δ WER contra energy, IC 95 %):")
    for r in cat_rows:
        print(f"  {r['category']} {r['variant']:13} recall {r['recall']}  WER {r['wer']}  Δ {r.get('wer_delta_pp', '')} {r.get('ci95_pp', '')}")
    print("\nCPU total (set + reales), s:", {v: round(c) for v, c in cpu.items()})
    base_wer = tot["energy"]["errors"] / tot["energy"]["ref_words"]
    for v in CANDIDATES:
        d = tot[v]["errors"] / tot[v]["ref_words"] - base_wer
        if d > WER_DELTA_MAX:
            verdict[v].append(f"V2 agregado +{d * 100:.2f} pp")
        if cpu[v] > cpu["energy"]:
            verdict[v].append(f"V3 CPU {cpu[v]:.0f} s > {cpu['energy']:.0f} s")
        verdict[v].extend(f"V3 manda más del doble: {x}" for x in sent_ratio_fail[v])
        print(f"\n{v}: Δ WER agregado {d * 100:+.2f} pp →", "PASA" if not verdict[v] else "FALLA: " + "; ".join(verdict[v]))
    if missing:
        print("\nSin las 4 variantes (no evaluadas):", ", ".join(missing))


if __name__ == "__main__":
    main()
