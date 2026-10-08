"""Paquete de verificación: 200 frases fijas de FLEURS es_419 test con la salida de cada
configuración en la Mac mini, para confirmar en Windows x86 que las salidas coinciden.

  python verif_pack.py build                 # (Mac) escribe results/verif_200.jsonl
  python verif_pack.py check --model v3_int8 # (cualquier máquina) repite y compara

Las 200 frases: los primeros 200 ids de FLEURS es_419 test en orden alfabético del nombre
de archivo. Camino de la app (compuerta + troceo + pico -3 dB), audio limpio original.
`check` lee los .wav de FLEURS directamente de data/fleurs/test/ (ver la skill para bajarlos)
y necesita los modelos en models/ (v3_int8_app/ y export/<modelo>/).
El texto es de un dataset público (CC BY 4.0), por eso puede ir al repo.
"""
import argparse
import json
import os

import numpy as np
import soundfile as sf

import common as C

PACK = os.path.join(C.RESULTS, "verif_200.jsonl")
CONFIGS = [("v3_int8", "actual"), ("v3_int8", "tdt"), ("ultra_int8", "actual"), ("ultra_int8", "tdt")]


def ids200():
    man = C.read_jsonl(os.path.join(C.WORK, "fleurs", "manifest.jsonl"))
    return sorted(r["id"] for r in man)[:200], {r["id"]: r for r in man}


def build():
    ids, man = ids200()
    hyps = {}
    for m, d in CONFIGS:
        rs = {r["id"]: r for r in C.read_jsonl(os.path.join(C.HYPS, m, "fleurs", "clean.jsonl"))}
        hyps[(m, d)] = {i: rs[i][d] for i in ids}
    with open(PACK, "w", encoding="utf-8") as f:
        for i in ids:
            row = {"id": i, "file": i.split("/")[1] + ".wav", "ref": man[i]["ref"]}
            for m, d in CONFIGS:
                h = hyps[(m, d)][i]
                row[f"{m}/{d}"] = {"text": h["text"], "n_tokens": h["n_tokens"], "calls": h["calls"]}
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    print("escrito", PACK)


def check(model):
    rows = C.read_jsonl(PACK)
    M = C.Model(model, enc_threads=2)
    same = {d: 0 for d in ("actual", "tdt")}
    for r in rows:
        x, sr = sf.read(os.path.join(C.DATA, "fleurs", "test", r["file"]), dtype="float32", always_2d=True)
        assert sr == C.SR
        x = x.mean(axis=1).astype(np.float32)
        for d in ("actual", "tdt"):
            texts = []
            for c in C.app_chunks(x):
                enc, n = M.encode(c)
                toks, _ = M.decode(enc, n, d)
                t = C.clean_transcription(C.tokens_to_text(toks, M.vocab))
                if t:
                    texts.append(t)
            got = " ".join(texts)
            exp = r[f"{model}/{d}"]["text"]
            if got == exp:
                same[d] += 1
            else:
                print(f"DISTINTO {r['id']} [{d}]\n  mac: {exp}\n  aquí: {got}")
    print({d: f"{v}/{len(rows)} idénticas" for d, v in same.items()})


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["build", "check"])
    ap.add_argument("--model", default="v3_int8")
    a = ap.parse_args()
    build() if a.cmd == "build" else check(a.model)
