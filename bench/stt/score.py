"""Scoring de los dos experimentos contra referencia de ORO (decide) o PLATA (solo tendencia).

  python score.py --ref gold  --systems v3-int8 ultra-int8 redux-nbits4 [--baseline v3-int8]
  python score.py --ref silver:ultra-fp32 --systems ...

Referencias: data/refs/gold.jsonl ({id, text, bucket?}); plata = out/<sistema>/hyps.jsonl de otro sistema.

Normalización para WER en español: minúsculas, sin puntuación, espacios colapsados.
Se reportan DOS variantes: `wer` (acentos cuentan: "está" != "esta") y `wer_na` (sin acentos).

Buckets (Experimento 2), salvo que el humano lo fije en gold.jsonl (`bucket`):
  noisy  si snr_db < SNR_NOISY  o  overlap > OVERLAP_NOISY  o  (canal L y xtalk_corr > XTALK_NOISY)
  clean  en otro caso

Intervalos: bootstrap por GRABACIÓN (los chunks de una misma llamada no son independientes),
emparejado entre sistemas (mismo remuestreo para baseline y candidato).
"""
from __future__ import annotations

import argparse
import json
import re
import unicodedata
from collections import defaultdict
from pathlib import Path

import jiwer
import numpy as np

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"

SNR_NOISY = 15.0
OVERLAP_NOISY = 0.2
XTALK_NOISY = 0.5
N_BOOT = 2000

# Criterios de decisión fijados ANTES de ver datos (README § Cortes).
EXP1_MIN_REL_GAIN = 0.10      # Ultra: >=10% relativo de mejora de WER-es sobre v3-int8
EXP1_MAX_RAM_GROWTH = 0.05    # "sin crecer": tolerancia de ruido de medición
EXP1_MAX_LOAD_GROWTH = 0.10
EXP2_MAX_TALKSHARE_PP = 2.0   # Redux rompe si sube el error de reparto de habla > 2 pp (bucket noisy)
EXP2_MAX_PHANTOM_REL = 0.25   # ...o las palabras fantasma en el micrófono suben > 25% relativo

_PUNCT = re.compile(r"[^\w\s]", re.UNICODE)

# Deriva al inglés: v3 no recibe idioma e infiere el suyo; en LATAM a veces "traduce" tramos
# enteros al inglés (auditoría jul-2026, causa #1). Heurística por stopwords, suficiente para
# chunks de 10-30 s; se cuenta solo cuando la referencia está en español.
_EN_STOP = set("the and of to is that it was for with you this are be have not but they we on at by "
               "from or an will would there their what which about".split())
_ES_STOP = set("el la de que y en los las un una por con para es no se lo del al como pero más "
               "este esta sí ya o le su me te nos".split())


def is_english(text: str) -> bool:
    words = norm(text, accents=False).split()
    en = sum(w in _EN_STOP for w in words)
    es = sum(w in _ES_STOP for w in words)
    return en >= 3 and en > es


def norm(text: str, accents: bool = True) -> str:
    t = text.lower()
    if not accents:
        t = "".join(c for c in unicodedata.normalize("NFD", t) if unicodedata.category(c) != "Mn")
    t = _PUNCT.sub(" ", t).replace("_", " ")
    return " ".join(t.split())


def load_jsonl(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def bucket_of(row: dict, ref: dict | None) -> str:
    if ref and ref.get("bucket") in ("clean", "noisy"):
        return ref["bucket"]
    noisy = (row["snr_db"] < SNR_NOISY or row["overlap"] > OVERLAP_NOISY
             or (row["channel"] == "L" and row["xtalk_corr"] > XTALK_NOISY))
    return "noisy" if noisy else "clean"


def counts(ref: str, hyp: str) -> tuple[int, int, int, int]:
    """(sust, borr, ins, n_ref). Maneja referencia vacía (todo son inserciones)."""
    if not ref:
        return 0, 0, len(hyp.split()), 0
    if not hyp:
        return 0, len(ref.split()), 0, len(ref.split())
    o = jiwer.process_words(ref, hyp)
    return o.substitutions, o.deletions, o.insertions, o.substitutions + o.deletions + o.hits


def wer_of(items: list[tuple]) -> float:
    s = sum(i[0] + i[1] + i[2] for i in items)
    n = sum(i[3] for i in items)
    return s / n if n else float("nan")


def talk_share(per_rec: dict, key: str) -> dict[str, float]:
    out = {}
    for rec, ch in per_rec.items():
        l, r = ch["L"][key], ch["R"][key]
        if l + r:
            out[rec] = 100.0 * l / (l + r)
    return out


def evaluate(system: str, rows: list[dict], refs: dict, hyps: dict) -> dict:
    """Conteos por chunk para un sistema; se agregan después (y en el bootstrap)."""
    per_chunk = []
    for r in rows:
        if r["id"] not in refs or r["id"] not in hyps:
            continue
        ref = refs[r["id"]]
        hyp = hyps[r["id"]]
        per_chunk.append({
            "id": r["id"], "rec": r["rec"], "channel": r["channel"], "bucket": bucket_of(r, ref),
            "c": counts(norm(ref["text"]), norm(hyp["text"])),
            "c_na": counts(norm(ref["text"], False), norm(hyp["text"], False)),
            "ref_words": len(norm(ref["text"]).split()), "hyp_words": len(norm(hyp["text"]).split()),
            "drift_en": (not is_english(ref["text"])) and is_english(hyp["text"]),
        })
    return {"system": system, "chunks": per_chunk}


def aggregate(ev: dict, filt=lambda c: True) -> dict:
    ch = [c for c in ev["chunks"] if filt(c)]
    mic_empty_ref = [c for c in ch if c["channel"] == "L" and c["ref_words"] == 0]
    mic = [c for c in ch if c["channel"] == "L"]
    return {
        "n_chunks": len(ch),
        "ref_words": sum(c["ref_words"] for c in ch),
        "wer": wer_of([c["c"] for c in ch]),
        "wer_na": wer_of([c["c_na"] for c in ch]),
        "ins_rate_mic": (sum(c["c"][2] for c in mic) / max(sum(c["c"][3] for c in mic), 1)) if mic else float("nan"),
        "phantom_words_mic": sum(c["hyp_words"] for c in mic_empty_ref),
        "drift_en_pct": 100.0 * sum(c["drift_en"] for c in ch) / max(len(ch), 1),
    }


def talk_share_mae(ev: dict, filt=lambda c: True) -> float:
    per_rec = defaultdict(lambda: {"L": {"ref": 0, "hyp": 0}, "R": {"ref": 0, "hyp": 0}})
    for c in ev["chunks"]:
        if filt(c):
            per_rec[c["rec"]][c["channel"]]["ref"] += c["ref_words"]
            per_rec[c["rec"]][c["channel"]]["hyp"] += c["hyp_words"]
    ref, hyp = talk_share(per_rec, "ref"), talk_share(per_rec, "hyp")
    errs = [abs(hyp[k] - ref[k]) for k in ref if k in hyp]
    return float(np.mean(errs)) if errs else float("nan")


def paired_bootstrap(base: dict, cand: dict, filt=lambda c: True, key: str = "c", seed: int = 0):
    """IC 95% de (WER_cand - WER_base) / WER_base remuestreando grabaciones."""
    def by_rec(ev):
        d = defaultdict(list)
        for c in ev["chunks"]:
            if filt(c):
                d[c["rec"]].append(c[key])
        return d
    b, k = by_rec(base), by_rec(cand)
    recs = sorted(set(b) & set(k))
    if len(recs) < 2:
        return float("nan"), float("nan")
    rng = np.random.default_rng(seed)
    rels = []
    for _ in range(N_BOOT):
        sample = rng.choice(recs, size=len(recs), replace=True)
        wb = wer_of([x for r in sample for x in b[r]])
        wk = wer_of([x for r in sample for x in k[r]])
        if wb > 0:
            rels.append((wk - wb) / wb)
    return float(np.percentile(rels, 2.5)), float(np.percentile(rels, 97.5))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--ref", default="gold", help="gold | silver:<sistema>")
    ap.add_argument("--systems", nargs="+", required=True)
    ap.add_argument("--baseline", default="v3-int8")
    args = ap.parse_args()

    rows = load_jsonl(DATA / "manifest.jsonl")
    if args.ref == "gold":
        refs = {r["id"]: r for r in load_jsonl(DATA / "refs" / "gold.jsonl") if r.get("bucket") != "unusable"}
    else:
        refs = {r["id"]: r for r in load_jsonl(HERE / "out" / args.ref.split(":", 1)[1] / "hyps.jsonl")}
    evs = {s: evaluate(s, rows, refs, {h["id"]: h for h in load_jsonl(HERE / "out" / s / "hyps.jsonl")})
           for s in args.systems}
    metrics = {s: json.loads((HERE / "out" / s / "metrics.json").read_text()) for s in args.systems}

    slices = {
        "todo": lambda c: True,
        "L (usuario)": lambda c: c["channel"] == "L",
        "R (interlocutor)": lambda c: c["channel"] == "R",
        "clean": lambda c: c["bucket"] == "clean",
        "noisy": lambda c: c["bucket"] == "noisy",
        "noisy L": lambda c: c["bucket"] == "noisy" and c["channel"] == "L",
    }
    report = {"ref": args.ref, "baseline": args.baseline, "systems": {}}
    print(f"\nReferencia: {args.ref}  ({'DECIDE' if args.ref == 'gold' else 'solo tendencia'})\n")
    for s, ev in evs.items():
        report["systems"][s] = {"metrics": metrics[s], "slices": {}}
        m = metrics[s]
        print(f"== {s}  load={m['load_s']}s  peak={m['model_peak_mb']}MB  rtf={m['rtf']}  "
              f"bytes={m['model_bytes'] / 1e6:.0f}MB")
        for name, f in slices.items():
            a = aggregate(ev, f)
            a["talk_share_mae_pp"] = talk_share_mae(ev, f)
            if s != args.baseline and args.baseline in evs:
                a["rel_ci95"] = paired_bootstrap(evs[args.baseline], ev, f)
            report["systems"][s]["slices"][name] = a
            ci = a.get("rel_ci95")
            print(f"   {name:18s} n={a['n_chunks']:4d} WER={a['wer'] * 100:6.2f}  sin-acentos={a['wer_na'] * 100:6.2f}"
                  f"  ins_mic={a['ins_rate_mic'] * 100:5.2f}  fantasma_mic={a['phantom_words_mic']:4d}"
                  f"  reparto_MAE={a['talk_share_mae_pp']:5.2f}pp  →inglés={a['drift_en_pct']:4.1f}%"
                  + (f"  Δrel IC95=[{ci[0] * 100:+.1f}%, {ci[1] * 100:+.1f}%]" if ci else ""))

    if args.ref == "gold" and args.baseline in evs:
        print("\n== Cortes (README § Cortes)")
        base = report["systems"][args.baseline]
        for s, rep in report["systems"].items():
            if s == args.baseline:
                continue
            b, c = base["slices"]["todo"], rep["slices"]["todo"]
            rel = (c["wer"] - b["wer"]) / b["wer"]
            ram = rep["metrics"]["model_peak_mb"] / base["metrics"]["model_peak_mb"] - 1
            load = rep["metrics"]["load_s"] / base["metrics"]["load_s"] - 1
            exp1 = rel <= -EXP1_MIN_REL_GAIN and ram <= EXP1_MAX_RAM_GROWTH and load <= EXP1_MAX_LOAD_GROWTH
            print(f"   [Exp1] {s}: ΔWER rel={rel * 100:+.1f}% (IC95 {c['rel_ci95'][0] * 100:+.1f}..{c['rel_ci95'][1] * 100:+.1f}), "
                  f"RAM {ram * 100:+.1f}%, arranque {load * 100:+.1f}% → {'CAMBIA DEFAULT' if exp1 else 'no cambia'}")
            bn, cn = base["slices"]["noisy"], rep["slices"]["noisy"]
            dts = cn["talk_share_mae_pp"] - bn["talk_share_mae_pp"]
            ph = (cn["phantom_words_mic"] - bn["phantom_words_mic"]) / max(bn["phantom_words_mic"], 1)
            breaks = dts > EXP2_MAX_TALKSHARE_PP or ph > EXP2_MAX_PHANTOM_REL
            deg_clean = (rep["slices"]["clean"]["wer"] / base["slices"]["clean"]["wer"] - 1) * 100
            deg_noisy = (cn["wer"] / bn["wer"] - 1) * 100
            print(f"   [Exp2] {s}: WER rel limpio {deg_clean:+.1f}% / ruido {deg_noisy:+.1f}%, "
                  f"Δreparto {dts:+.2f}pp, Δfantasma mic {ph * 100:+.0f}% → "
                  f"{'ROMPE: solo tier poca RAM + aviso' if breaks else 'no rompe: candidato a perfil de instalación'}")

    (HERE / "out" / f"report_{args.ref.replace(':', '_')}.json").write_text(json.dumps(report, indent=2, default=str))


if __name__ == "__main__":
    main()
