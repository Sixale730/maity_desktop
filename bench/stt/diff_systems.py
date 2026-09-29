"""Muestra lado a lado las hipótesis de varios sistemas en los chunks donde más difieren.

Uso: python diff_systems.py <sistema_a> <sistema_b> [más sistemas...] [--n 10]
"""
import argparse
import json
from pathlib import Path

import jiwer

from score import norm

HERE = Path(__file__).resolve().parent


def load(s):
    return {h["id"]: h["text"] for h in map(json.loads, (HERE / "out" / s / "hyps.jsonl").read_text(encoding="utf-8").splitlines())}


ap = argparse.ArgumentParser()
ap.add_argument("systems", nargs="+")
ap.add_argument("--n", type=int, default=10)
args = ap.parse_args()
hyps = [load(s) for s in args.systems]
ids = sorted(set.intersection(*(set(h) for h in hyps)))


def dist(i):
    a, b = norm(hyps[0][i]), norm(hyps[1][i])
    if not a and not b:
        return 0
    if not a or not b:
        return max(len(a.split()), len(b.split()))
    o = jiwer.process_words(a, b)
    return o.substitutions + o.deletions + o.insertions


for i in sorted(ids, key=dist, reverse=True)[: args.n]:
    print(f"--- {i}  (dif={dist(i)})")
    for s, h in zip(args.systems, hyps):
        print(f"  {s:14s} {h[i]}")
