"""CM-1: evalúa Silero contra la compuerta de energía sobre el Set Maity v1 y
grabaciones reales, con los criterios fijados en README.md ANTES de correr.

Entrada: carpetas con result_energy.json y result_silero.json (los escribe el
test `bench_vad_sobre_sesiones` de transcriber.rs) y, en el set, truth.json.
Salida: results.csv en esta carpeta y un resumen por pantalla. En los
resultados solo van métricas: nunca texto transcrito de audio propio.

Uso:
    python eval.py <dir_set> [<dir_reales>]
"""

from __future__ import annotations

import csv
import json
import re
import sys
import unicodedata
from collections import Counter
from pathlib import Path

import jiwer

HERE = Path(__file__).resolve().parent
CH = {"user": "L", "interlocutor": "R"}

# Criterios (README.md § Criterios; NO se ajustan después de ver resultados).
RECALL_MIN = 0.97
WER_DELTA_MAX = 0.005
RETAINED_MIN = 0.97
SAVINGS_MAX_RATIO = 0.5
SAVINGS_SESSIONS = ("S03", "S06")


def _norm_cm1(text: str) -> str:
    """Normalización con la que se corrió CM-1 (sin conversión de números)."""
    t = unicodedata.normalize("NFC", text.lower())
    t = "".join(" " if unicodedata.category(c).startswith("P") else c for c in t)
    return re.sub(r"\s+", " ", t).strip()


def _norm_p1():
    """`normalize` del arnés de P1 (números a palabras, % → por ciento), para que
    los WER se comparen con los de P1. `common.py` importa onnxruntime al cargar
    pero `normalize` no lo usa: se cubre con un módulo vacío si no está instalado."""
    import importlib
    import types

    sys.modules.setdefault("onnxruntime", types.ModuleType("onnxruntime"))
    sys.path.insert(0, str(HERE.parent / "2026-10-05_ultra_vs_v3"))
    return importlib.import_module("common").normalize


# MAITY_EVAL_NORM=cm1 reproduce la evaluación original de CM-1.
norm = _norm_cm1 if __import__("os").environ.get("MAITY_EVAL_NORM") == "cm1" else _norm_p1()


def merge(iv: list[tuple[float, float]]) -> list[tuple[float, float]]:
    out: list[list[float]] = []
    for a, b in sorted(iv):
        if out and a <= out[-1][1]:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return [(a, b) for a, b in out]


def total(iv) -> float:
    return sum(b - a for a, b in iv)


def overlap(x, y) -> float:
    i = j = 0
    s = 0.0
    while i < len(x) and j < len(y):
        a, b = max(x[i][0], y[j][0]), min(x[i][1], y[j][1])
        if b > a:
            s += b - a
        if x[i][1] < y[j][1]:
            i += 1
        else:
            j += 1
    return s


def regions_by_ch(res: dict) -> dict[str, list]:
    out = {"L": [], "R": []}
    for r in res["regions"]:
        out[CH[r["channel"]]].append((r["start"], r["start"] + r["dur"]))
    return {k: merge(v) for k, v in out.items()}


def hyp_text(res: dict) -> str:
    parts = []
    for ch in ("user", "interlocutor"):
        segs = sorted((s for s in res["segments"] if s["channel"] == ch), key=lambda s: s["start"])
        parts.append(" ".join(s["text"] for s in segs))
    return norm(" ".join(parts))


def retained(silero: str, energy: str) -> float:
    e = Counter(energy.split())
    s = Counter(silero.split())
    n = sum(e.values())
    return sum((e & s).values()) / n if n else 1.0


def evaluate(dir_: Path, kind: str) -> dict | None:
    pe, ps = dir_ / "result_energy.json", dir_ / "result_silero.json"
    if not (pe.exists() and ps.exists()):
        return None
    re_, rs = json.loads(pe.read_text(encoding="utf-8")), json.loads(ps.read_text(encoding="utf-8"))
    he, hs = hyp_text(re_), hyp_text(rs)
    row = {
        "kind": kind,
        "session": dir_.name,
        "vad_silero_real": rs["vad"],
        "voiced_energy_s": round(re_["voiced_secs"], 1),
        "voiced_silero_s": round(rs["voiced_secs"], 1),
        "ratio_voiced": round(rs["voiced_secs"] / re_["voiced_secs"], 3) if re_["voiced_secs"] else None,
        "wall_energy_s": round(re_["wall_ms"] / 1000, 1),
        "wall_silero_s": round(rs["wall_ms"] / 1000, 1),
        "cpu_energy_s": round((re_["proc_cpu_ms"] or 0) / 1000, 1),
        "cpu_silero_s": round((rs["proc_cpu_ms"] or 0) / 1000, 1),
        "words_energy": len(he.split()),
        "words_silero": len(hs.split()),
        "retained": round(retained(hs, he), 4),
    }
    truth_p = dir_ / "truth.json"
    if truth_p.exists():
        truth = json.loads(truth_p.read_text(encoding="utf-8"))
        tch = {k: merge([(s["start"], s["end"]) for s in v["segments"]]) for k, v in truth["channels"].items()}
        speech = total(tch["L"]) + total(tch["R"])
        ref = norm(" ".join(
            " ".join(s["text"] for s in sorted(truth["channels"][c]["segments"], key=lambda s: s["start"]))
            for c in ("L", "R")))
        row["duration_s"] = truth["duration_s"]
        row["speech_truth_s"] = round(speech, 1)
        for tag, res, hyp in (("energy", re_, he), ("silero", rs, hs)):
            reg = regions_by_ch(res)
            ov = overlap(tch["L"], reg["L"]) + overlap(tch["R"], reg["R"])
            row[f"recall_{tag}"] = round(ov / speech, 4) if speech else None
            row[f"nonspeech_sent_{tag}_s"] = round(total(reg["L"]) + total(reg["R"]) - ov, 1)
            o = jiwer.process_words(ref, hyp) if hyp else None
            row[f"wer_{tag}"] = round(o.wer, 4) if o else 1.0
            row[f"del_{tag}"] = o.deletions if o else len(ref.split())
            row[f"ins_{tag}"] = o.insertions if o else 0
            row[f"sub_{tag}"] = o.substitutions if o else 0
        row["words_ref"] = len(ref.split())
    return row


def verdict(row: dict) -> list[str]:
    fails = []
    if row["retained"] < RETAINED_MIN:
        fails.append(f"C3 retenidas {row['retained']:.3f} < {RETAINED_MIN}")
    if row["kind"] == "set":
        if row["recall_silero"] is not None and row["recall_silero"] < RECALL_MIN:
            fails.append(f"C1 recall {row['recall_silero']:.3f} < {RECALL_MIN}")
        if row["wer_silero"] - row["wer_energy"] > WER_DELTA_MAX:
            fails.append(f"C2 WER +{(row['wer_silero'] - row['wer_energy']) * 100:.2f} pp")
    if (row["kind"] == "real" or row["session"].startswith(SAVINGS_SESSIONS)) and row["ratio_voiced"] is not None:
        if row["ratio_voiced"] > SAVINGS_MAX_RATIO:
            fails.append(f"C4 ratio {row['ratio_voiced']:.2f} > {SAVINGS_MAX_RATIO}")
    return fails


def main() -> None:
    rows = []
    for arg, kind in zip(sys.argv[1:], ("set", "real")):
        for d in sorted(Path(arg).iterdir()):
            if d.is_dir():
                r = evaluate(d, kind)
                if r:
                    r["fails"] = "; ".join(verdict(r)) or "ok"
                    rows.append(r)
    if not rows:
        sys.exit("sin resultados")
    keys = sorted({k for r in rows for k in r}, key=lambda k: list(rows[0].keys()).index(k) if k in rows[0] else 999)
    with open(HERE / "results.csv", "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=keys)
        w.writeheader()
        w.writerows(rows)
    for r in rows:
        line = f"{r['kind']:4} {r['session']:28} ratio {r['ratio_voiced']} retenidas {r['retained']}"
        if r["kind"] == "set":
            line += (f" recall e/s {r['recall_energy']}/{r['recall_silero']}"
                     f" WER e/s {r['wer_energy']:.3f}/{r['wer_silero']:.3f}"
                     f" no-voz e/s {r['nonspeech_sent_energy_s']}/{r['nonspeech_sent_silero_s']}")
        print(line, "=>", r["fails"])
    bad = [r for r in rows if r["fails"] != "ok"]
    print("\nVEREDICTO:", "PASA" if not bad else f"FALLA en {len(bad)} de {len(rows)}")


if __name__ == "__main__":
    main()
