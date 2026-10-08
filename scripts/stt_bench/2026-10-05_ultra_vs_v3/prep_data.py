"""Prepara el audio de P1. Todo queda en scripts/stt_bench/data/p1_work (fuera de git).

Conjuntos (manifest.jsonl por conjunto: id, ref, dur):
- fleurs:     FLEURS es_419 test (google/fleurs @70bb2e8), 908 audios, ref = columna
              'transcription' (con mayúsculas y puntuación; se normaliza igual que la hipótesis).
- ciempiess:  CIEMPIESS Test (ciempiess/ciempiess_test @c134fff), uno de cada dos de los 3558 audios
              en orden de audio_id (1779, ~4 h), ref = normalized_text.
- cv_mx:      Common Voice 17.0 español, split test, filtrado a acento México. Espejo de
              terceros fsicoli/common_voice_17_0 @8262c16 (CC0; la fuente oficial, Mozilla
              Data Collective, exige cuenta). Acento: algún elemento de 'accents' (separado por
              comas) es exactamente México / Mexico / Cdmx / North Mexico / Mexican-American.
- <base>_c25 / <base>_c45: frases consecutivas recortadas en los bordes (umbral -40 dB del
              pico por ventanas de 10 ms, margen 150 ms) y unidas con 0.5 s de silencio hasta
              20-30 s / 40-50 s. fleurs: una grabación por frase (la primera). ciempiess: en
              orden de audio_id, un grupo de cada k para quedar en <= 150 / 100 grupos.

Condiciones (un .f32 + .idx.json por conjunto y condición):
- clean: original a 16 kHz mono f32.
- n10 / n5: + ruido MUSAN (carpeta noise/, free-sound + sound-bible) a 10 / 5 dB de SNR,
  potencia medida sobre el audio entero; mismo archivo y offset de ruido para 10 y 5 dB
  (semilla = sha1 del id). Los conjuntos concatenados no llevan ruido.
- *_aac: lo anterior pasado por el camino de la app: estéreo con L = audio de prueba y
  R = el audio del siguiente elemento del conjunto (el canal del interlocutor nunca va vacío
  en una junta real), remuestreo a 48 kHz, AAC-LC 64k (-c:a aac -b:a 64k -profile:a aac_low
  -threads 1, mp4) y decodificado de vuelta como batch/decoder.rs (pan=mono|c0=c0, -ar 16000).

Uso: python prep_data.py [conjunto ...]   (sin argumentos: todos)
"""
import csv
import hashlib
import json
import os
import random
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor

import numpy as np
import soundfile as sf

from common import DATA, FFMPEG, FFMPEG_ENC, SR, WORK

N_PROC = 8


def ffmpeg_decode(path):
    out = subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-nostdin", "-i", path,
                          "-f", "f32le", "-ar", str(SR), "-ac", "1", "-"],
                         check=True, capture_output=True).stdout
    return np.frombuffer(out, dtype=np.float32).copy()


def load_audio(path):
    if path.endswith((".wav", ".flac")):
        x, sr = sf.read(path, dtype="float32", always_2d=True)
        if sr == SR:
            return x.mean(axis=1).astype(np.float32)
    return ffmpeg_decode(path)


# ------------------------------------------------------------- manifiestos
def items_fleurs():
    d = os.path.join(DATA, "fleurs")
    out = []
    with open(os.path.join(d, "test.tsv"), encoding="utf-8") as f:
        for row in csv.reader(f, delimiter="\t", quoting=csv.QUOTE_NONE):
            out.append({"id": "fleurs/" + row[1][:-4], "src": os.path.join(d, "test", row[1]),
                        "ref": row[2], "sent_id": row[0]})
    return out


def items_ciempiess():
    d = os.path.join(DATA, "ciempiess")
    paths = {}
    for root, _, files in os.walk(os.path.join(d, "test")):
        for fn in files:
            if fn.endswith(".flac"):
                paths[fn[:-5]] = os.path.join(root, fn)
    out = []
    with open(os.path.join(d, "metadata_test.tsv"), encoding="utf-8") as f:
        for row in csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE):
            out.append({"id": "ciempiess/" + row["audio_id"], "src": paths[row["audio_id"]],
                        "ref": row["normalized_text"]})
    out.sort(key=lambda r: r["id"])
    # Uno de cada dos audios (en orden de audio_id): ~4 h de 8 h, para que la matriz
    # completa quepa en la Mac mini. Mismo subconjunto para todos los modelos y condiciones.
    return out[::2]


MX = {"méxico", "mexico", "cdmx", "north mexico", "mexican-american"}


def items_cv_mx():
    d = os.path.join(DATA, "cv17")
    paths = {}
    for root, _, files in os.walk(d):
        for fn in files:
            if fn.endswith(".mp3"):
                paths[fn] = os.path.join(root, fn)
    out = []
    with open(os.path.join(d, "test.tsv"), encoding="utf-8") as f:
        for row in csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE):
            acc = {a.strip().lower() for a in (row["accents"] or "").split(",")}
            if acc & MX:
                out.append({"id": "cv_mx/" + row["path"][:-4], "src": paths[row["path"]],
                            "ref": row["sentence"]})
    return out


BASES = {"fleurs": items_fleurs, "ciempiess": items_ciempiess, "cv_mx": items_cv_mx}


# ------------------------------------------------------------------ helpers
def trim_edges(x, margin=0.15):
    w = SR // 100
    n = len(x) // w
    if n == 0:
        return x
    e = np.sqrt((x[:n * w].reshape(n, w).astype(np.float64) ** 2).mean(axis=1) + 1e-12)
    thr = e.max() * 10 ** (-40 / 20)
    on = np.nonzero(e >= thr)[0]
    if len(on) == 0:
        return x
    a = max(0, on[0] * w - int(margin * SR))
    b = min(len(x), (on[-1] + 1) * w + int(margin * SR))
    return x[a:b]


_NOISE = None


def noise_files():
    global _NOISE
    if _NOISE is None:
        root = os.path.join(DATA, "musan", "musan", "noise")
        _NOISE = sorted(os.path.join(r, f) for r, _, fs in os.walk(root) for f in fs if f.endswith(".wav"))
        assert len(_NOISE) > 500, f"MUSAN noise incompleto: {len(_NOISE)}"
    return _NOISE


def noise_for(item_id, n):
    rng = random.Random(int(hashlib.sha1(item_id.encode()).hexdigest()[:12], 16))
    files = noise_files()
    out = np.zeros(0, dtype=np.float32)
    while len(out) < n:
        x, sr = sf.read(rng.choice(files), dtype="float32", always_2d=True)
        x = x.mean(axis=1)
        assert sr == SR
        if len(x) > n - len(out):
            off = rng.randrange(0, len(x) - (n - len(out)) + 1)
            x = x[off:off + n - len(out)]
        out = np.concatenate([out, x])
    return out


def mix(x, item_id, snr_db):
    nz = noise_for(item_id, len(x))
    ps = float(np.mean(x.astype(np.float64) ** 2))
    pn = float(np.mean(nz.astype(np.float64) ** 2)) + 1e-12
    g = np.sqrt(ps / (pn * 10 ** (snr_db / 10)))
    return (x + g * nz).astype(np.float32)


def aac_roundtrip(left, right):
    n = max(len(left), len(right))
    st = np.zeros((n, 2), dtype=np.float32)
    st[:len(left), 0] = left
    st[:len(right), 1] = right[:n]
    with tempfile.TemporaryDirectory() as td:
        mp4 = os.path.join(td, "a.mp4")
        subprocess.run([FFMPEG_ENC, "-hide_banner", "-loglevel", "error", "-nostats",
                        "-f", "f32le", "-ar", str(SR), "-ac", "2", "-i", "pipe:0",
                        "-ar", "48000",
                        "-c:a", "aac", "-b:a", "64k", "-profile:a", "aac_low", "-threads", "1",
                        "-movflags", "+faststart", "-f", "mp4", mp4],
                       input=st.tobytes(), check=True, capture_output=True)
        out = subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-nostats", "-nostdin",
                              "-i", mp4, "-af", "pan=mono|c0=c0", "-f", "f32le",
                              "-ar", str(SR), "-ac", "1", "-"],
                             check=True, capture_output=True).stdout
    return np.frombuffer(out, dtype=np.float32).copy()


def write_cond(dirpath, cond, ids, arrays):
    off, idx = 0, {}
    with open(os.path.join(dirpath, cond + ".f32.tmp"), "wb") as f:
        for i, a in zip(ids, arrays):
            a = np.asarray(a, dtype=np.float32)
            f.write(a.tobytes())
            idx[i] = [off, len(a)]
            off += len(a)
    os.replace(os.path.join(dirpath, cond + ".f32.tmp"), os.path.join(dirpath, cond + ".f32"))
    with open(os.path.join(dirpath, cond + ".idx.json"), "w") as f:
        json.dump(idx, f)


def read_cond(dataset, cond):
    d = os.path.join(WORK, dataset)
    idx = json.load(open(os.path.join(d, cond + ".idx.json")))
    mm = np.memmap(os.path.join(d, cond + ".f32"), dtype=np.float32, mode="r")
    return idx, mm


def _aac_job(args):
    return aac_roundtrip(*args)


def _mix_job(args):
    return mix(*args)


# -------------------------------------------------------------- por conjunto
def build_base(name):
    d = os.path.join(WORK, name)
    os.makedirs(d, exist_ok=True)
    items = BASES[name]()
    if not os.path.exists(os.path.join(d, "clean.idx.json")):
        with ProcessPoolExecutor(N_PROC) as ex:
            audios = list(ex.map(load_audio, [it["src"] for it in items], chunksize=16))
        write_cond(d, "clean", [it["id"] for it in items], audios)
    with open(os.path.join(d, "manifest.jsonl"), "w", encoding="utf-8") as f:
        idx, _ = read_cond(name, "clean")
        for it in items:
            f.write(json.dumps({"id": it["id"], "ref": it["ref"], "dur": idx[it["id"]][1] / SR,
                                **({"sent_id": it["sent_id"]} if "sent_id" in it else {})},
                               ensure_ascii=False) + "\n")
    build_conditions(name, noisy=True)


def build_conditions(name, noisy):
    d = os.path.join(WORK, name)
    idx, mm = read_cond(name, "clean")
    ids = list(idx)
    clean = [np.array(mm[o:o + n]) for o, n in idx.values()]
    conds = {"clean": clean}
    musan_ok = os.path.exists(os.path.join(DATA, "musan", "noise_ready"))
    if noisy and not musan_ok:
        print(name, ": MUSAN aún no está; se omiten n10/n5 (volver a correr)")
    if noisy and musan_ok:
        for snr in (10, 5):
            c = f"n{snr}"
            if not os.path.exists(os.path.join(d, c + ".idx.json")):
                with ProcessPoolExecutor(N_PROC) as ex:
                    arr = list(ex.map(_mix_job, [(x, i, snr) for x, i in zip(clean, ids)], chunksize=16))
                write_cond(d, c, ids, arr)
            ci, cm = read_cond(name, c)
            conds[c] = [np.array(cm[o:o + n]) for o, n in ci.values()]
    for c, arr in conds.items():
        ca = c + "_aac"
        if os.path.exists(os.path.join(d, ca + ".idx.json")):
            continue
        rights = clean[1:] + clean[:1]   # R = el siguiente elemento, limpio
        with ProcessPoolExecutor(N_PROC) as ex:
            out = list(ex.map(_aac_job, list(zip(arr, rights)), chunksize=8))
        write_cond(d, ca, ids, out)
    print(name, "listo:", sorted(f for f in os.listdir(d) if f.endswith(".idx.json")))


def build_concat(base, lo, hi, cap):
    name = f"{base}_c{(lo + hi) // 2}"
    d = os.path.join(WORK, name)
    os.makedirs(d, exist_ok=True)
    items = [json.loads(l) for l in open(os.path.join(WORK, base, "manifest.jsonl"), encoding="utf-8")]
    if base == "fleurs":
        seen, uniq = set(), []
        for it in items:
            if it["sent_id"] not in seen:
                seen.add(it["sent_id"])
                uniq.append(it)
        items = uniq
    idx, mm = read_cond(base, "clean")
    gap = np.zeros(SR // 2, dtype=np.float32)
    groups, cur, cur_dur = [], [], 0.0
    for it in items:
        o, n = idx[it["id"]]
        x = trim_edges(np.array(mm[o:o + n]))
        add = len(x) / SR + (0.5 if cur else 0.0)
        cur.append((it, x))
        cur_dur += add
        if cur_dur >= lo:
            if cur_dur <= hi:
                groups.append(cur)
            cur, cur_dur = [], 0.0
    if len(groups) > cap:
        k = len(groups) / cap
        groups = [groups[int(i * k)] for i in range(cap)]
    ids, arrays, man = [], [], []
    for g in groups:
        gid = f"{name}/" + "+".join(it["id"].split("/")[1] for it, _ in g[:1]) + f"_n{len(g)}"
        parts = []
        for j, (_, x) in enumerate(g):
            if j:
                parts.append(gap)
            parts.append(x)
        a = np.concatenate(parts)
        ids.append(gid)
        arrays.append(a)
        man.append({"id": gid, "ref": " ".join(it["ref"] for it, _ in g), "dur": len(a) / SR,
                    "members": [it["id"] for it, _ in g]})
    if not os.path.exists(os.path.join(d, "clean.idx.json")):
        write_cond(d, "clean", ids, arrays)
    with open(os.path.join(d, "manifest.jsonl"), "w", encoding="utf-8") as f:
        for m in man:
            f.write(json.dumps(m, ensure_ascii=False) + "\n")
    build_conditions(name, noisy=False)


if __name__ == "__main__":
    want = sys.argv[1:] or list(BASES)
    for b in want:
        if b in BASES:
            build_base(b)
            build_concat(b, 20, 30, 150)
            build_concat(b, 40, 50, 100)
