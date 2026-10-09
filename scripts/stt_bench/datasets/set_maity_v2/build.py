"""Set Maity v2: el v1 ampliado para decidir con intervalos de confianza.

Qué agrega sobre el v1 (que se queda igual, `../set_maity_v1/`):
- 3 versiones de cada tipo de sesión, con hablantes y ruidos distintos (el v1
  tenía una sola muestra por tipo).
- Cuarto callado: micrófono con piso de ruido de -58 a -62 dBFS (y zumbido de
  60 Hz en una versión) y voz esporádica. Es el caso que rompió a Silero en una
  jornada real y que el v1 no reproducía.
- Micrófono casero: Common Voice 17 es, acento México (espejo de terceros CC0,
  el mismo que usó P1).
- Junta con gente hablando encima.
- Ruido MUSAN (noise/) a 10 y 5 dB, como P1, además de DEMAND.
- Una jornada larga de 45 min con bloques de silencio, llamada, junta y música.

Reusa las piezas del v1 (fuentes, niveles, banda telefónica, sala, música). Mismo
formato de salida: audio.mp4 estéreo AAC 64k + truth.json por sesión.

Uso (desde la raíz del repo):
    python scripts/stt_bench/datasets/set_maity_v2/build.py
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import importlib.util
import io
import json
import subprocess
import sys
import tarfile
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("v1", HERE.parent / "set_maity_v1" / "build.py")
v1 = importlib.util.module_from_spec(_spec)
sys.modules["v1"] = v1  # las dataclasses del v1 buscan su módulo en sys.modules
_spec.loader.exec_module(v1)

SR = v1.SR
SEED = 20261009
OUT = v1.DATA / "set_maity_v2"
SPEECH = v1.SPEECH_DBFS


# ───────────────────────────── fuentes nuevas ─────────────────────────────


def load_cv_mexico(max_utts: int = 400) -> list[v1.Utt]:
    """Common Voice 17.0 es test, acento México (espejo fsicoli, CC0)."""
    tsv = v1.hf("fsicoli/common_voice_17_0", "transcript/es/test.tsv")
    rows = list(csv.DictReader(open(tsv, encoding="utf-8"), delimiter="\t", quoting=csv.QUOTE_NONE))
    mx = {r["path"]: r for r in rows if "méxico" in (r.get("accents") or "").lower()}
    dest = v1.SOURCES / "cv17_es_mx"
    dest.mkdir(parents=True, exist_ok=True)
    have = {p.name for p in dest.glob("*.mp3")}
    if len(have) < min(len(mx), max_utts):
        tar_p = v1.hf("fsicoli/common_voice_17_0", "audio/es/test/es_test_0.tar")
        print(f"  extrayendo Common Voice México ({len(mx)} frases con acento México)")
        with tarfile.open(tar_p) as tf:
            for m in tf:
                name = Path(m.name).name
                if m.isfile() and name in mx and name not in have:
                    (dest / name).write_bytes(tf.extractfile(m).read())
    out = []
    for name in sorted(mx)[:max_utts]:
        p = dest / name
        if not p.exists():
            continue
        a, sr = sf.read(p, dtype="float64")
        a = v1.trim_silence(v1.to_mono16k(a, sr))
        r = mx[name]
        out.append(v1.Utt(Path(name).stem, r["client_id"][:12], r.get("gender") or "", r["sentence"].strip(), a, "cv17_es_test_mx"))
    print(f"  Common Voice México: {len(out)} frases, {len({u.speaker for u in out})} voces")
    return out


def load_musan_noise(n: int = 8) -> list[np.ndarray]:
    """MUSAN noise/free-sound (CC BY 4.0): ruidos sin voz, elegidos por semilla."""
    from huggingface_hub import HfApi

    files = sorted(f for f in HfApi().list_repo_files("FluidInference/musan", repo_type="dataset")
                   if f.startswith("noise/free-sound/") and f.endswith(".wav"))
    rng = np.random.default_rng(SEED)
    pick = [files[i] for i in rng.choice(len(files), size=n, replace=False)]
    out = []
    for f in pick:
        a, sr = sf.read(v1.hf("FluidInference/musan", f), dtype="float64")
        out.append(v1.to_mono16k(a, sr))
    return out


def pink(n: int, rng: np.random.Generator) -> np.ndarray:
    """Ruido rosa (1/f), el piso típico de un micrófono de laptop en un cuarto callado."""
    w = np.fft.rfft(rng.standard_normal(n))
    f = np.fft.rfftfreq(n, 1 / SR)
    f[0] = f[1]
    x = np.fft.irfft(w / np.sqrt(f), n)
    return x / np.sqrt(np.mean(x**2))


def hum(n: int) -> np.ndarray:
    """Zumbido de red de 60 Hz (México) con armónicos."""
    t = np.arange(n) / SR
    x = sum(a * np.sin(2 * np.pi * 60 * k * t) for k, a in ((1, 1.0), (2, 0.5), (3, 0.3), (5, 0.15)))
    return x / np.sqrt(np.mean(x**2))


# ───────────────────────────── armado ─────────────────────────────


class Speakers:
    """Cursor por hablante: ninguna sesión repite enunciados de otra."""

    def __init__(self, by_spk: dict[str, list[v1.Utt]]):
        self.by = by_spk
        self.cur = {k: 0 for k in by_spk}

    def pick(self, rng, genders: list[str]) -> list[str]:
        out = []
        for g in genders:
            cands = sorted(k for k, v in self.by.items()
                           if v[0].gender.lower().startswith(g) and k not in out and self.cur[k] < len(v) - 20)
            # Prioriza a quien menos se ha usado: reparte las voces entre sesiones.
            cands.sort(key=lambda k: (self.cur[k], k))
            out.append(cands[int(rng.integers(0, min(3, len(cands))))])
        return out

    def next(self, k: str) -> v1.Utt | None:
        if self.cur[k] >= len(self.by[k]):
            return None
        u = self.by[k][self.cur[k]]
        self.cur[k] += 1
        return u


def converse(chs, spk: Speakers, keys, gains, t0, t1, rng, fx=None, chan_of=None,
             turn_gap=(0.4, 1.5), utt_gap=(0.2, 0.6), utts_per_turn=(1, 3), overlap_p=0.0):
    """Turnos alternados en [t0, t1). Con `overlap_p`, un turno arranca encima del anterior."""
    t = t0 + 0.5
    k = 0
    while True:
        s = k % len(keys)
        k += 1
        if overlap_p and k > 1 and rng.random() < overlap_p:
            t = max(t0, t - float(rng.uniform(0.6, 1.8)))
        for _ in range(int(rng.integers(utts_per_turn[0], utts_per_turn[1] + 1))):
            u = spk.next(keys[s])
            if u is None or t + len(u.audio) / SR > t1 - 0.5:
                return t
            x = v1.set_level(u.audio, SPEECH + gains[s])
            if fx is not None:
                x = fx(s, x)
            ch = chs[chan_of(s) if chan_of else 0]
            t = ch.place(u, t, x, note=f"gain {gains[s]:+.0f} dB" if gains[s] else "") + float(rng.uniform(*utt_gap))
        t += float(rng.uniform(*turn_gap))


def read_list(chs, utts: list[v1.Utt], t0, t1, rng, gap=(1.0, 3.0), gain=0.0):
    t = t0 + 0.5
    for u in utts:
        if t + len(u.audio) / SR > t1 - 0.5:
            break
        t = chs.place(u, t, v1.set_level(u.audio, SPEECH + gain)) + float(rng.uniform(*gap))


def bed(ch: v1.Channel, noise: np.ndarray, dbfs: float, rng, t0: float = 0.0, t1: float | None = None) -> None:
    a = int(t0 * SR)
    b = ch.n if t1 is None else int(t1 * SR)
    x = v1.tile(noise, b - a, rng)
    ch.sig[a:b] += x * (10 ** (dbfs / 20) / max(np.sqrt(np.mean(x**2)), 1e-9))


def snr_bed(ch: v1.Channel, noise: np.ndarray, snr_db: float, rng) -> None:
    """Ruido a una SNR medida contra la voz del canal (RMS de los tramos con voz)."""
    act = np.concatenate([ch.sig[int(s["start"] * SR):int(s["end"] * SR)] for s in ch.truth]) if ch.truth else ch.sig
    level = 20 * np.log10(max(v1.active_rms(act), 1e-9))
    bed(ch, noise, level - snr_db, rng)


def build(only: str | None) -> list[dict]:
    root = np.random.default_rng(SEED)
    print("Fuentes:")
    spk = Speakers(v1.load_ciempiess())
    fleurs = v1.load_fleurs()
    cv = load_cv_mexico()
    office, cafe, meeting = v1.load_demand("OOFFICE"), v1.load_demand("PCAFETER"), v1.load_demand("OMEETING")
    music = v1.load_musan_music()
    noises = load_musan_noise()
    vocal = [m for m in music if m[2]] or music
    inst = [m for m in music if not m[2]] or music
    sessions = []

    def new(minutes):
        n = int(minutes * 60 * SR)
        return np.random.default_rng(root.integers(1 << 31)), v1.Channel(n), v1.Channel(n)

    def playlist(rng, n, total):
        tracks = [(vocal if i % 2 == 0 else inst)[int(rng.integers(0, len(vocal if i % 2 == 0 else inst)))] for i in range(n)]
        return v1.tile(np.concatenate([v1.set_level(m[1], SPEECH - 3) for m in tracks]), total, rng), [m[0] for m in tracks]

    for i in range(1, 4):
        # A — llamada: remoto en banda telefónica; ruido tenue distinto en el micrófono.
        rng, L, R = new(8)
        keys = spk.pick(rng, ["f", "m"] if i != 2 else ["m", "f"])
        converse([L, R], spk, keys, [0, 0], 0, L.n / SR, rng, fx=lambda s, x: v1.phone(x) if s == 1 else x, chan_of=lambda s: s)
        bed(L, [office, cafe, meeting][i - 1], SPEECH - 30, rng)
        sessions.append((f"A{i}_llamada", "Llamada: voz en los dos canales; el remoto en banda telefónica", L, R, {}))

        # B — junta presencial con gente hablando encima.
        rng, L, R = new(8)
        keys = spk.pick(rng, ["f", "m", "f", "m"])
        converse([L], spk, keys, [0, -5, -10, -14], 0, L.n / SR, rng,
                 fx=lambda s, x, r=rng: v1.room(x, 0.3 + 0.1 * s, r), overlap_p=0.25)
        bed(L, meeting, SPEECH - 20, rng)
        sessions.append((f"B{i}_junta_presencial", "Junta presencial: 4 hablantes a 0/-5/-10/-14 dB, sala, 25 % de turnos encimados", L, R, {}))

        # C — silencios largos con ruido de oficina audible.
        rng, L, R = new(8)
        keys = spk.pick(rng, ["m" if i % 2 else "f"])
        converse([L], spk, keys, [0], 0, L.n / SR, rng, turn_gap=(25, 75), utt_gap=(0.3, 0.8), utts_per_turn=(1, 2))
        bed(L, office, SPEECH - 15, rng)
        sessions.append((f"C{i}_silencios_largos", "Frases sueltas cada 25-75 s con oficina a -15 dB", L, R, {}))

        # D — voz baja.
        rng, L, R = new(6)
        keys = spk.pick(rng, ["f" if i % 2 else "m"])
        converse([L], spk, keys, [-18], 0, L.n / SR, rng, turn_gap=(1.0, 4.0))
        bed(L, [office, cafe, office][i - 1], SPEECH - 18 - 5, rng)
        sessions.append((f"D{i}_voz_baja", "Voz a -18 dB con SNR ~5 dB", L, R, {}))

        # E — ruido: cafetería DEMAND a 5 dB, MUSAN a 10 dB, MUSAN a 5 dB.
        rng, L, R = new(6)
        keys = spk.pick(rng, ["m", "f"])
        converse([L], spk, keys, [0, -3], 0, L.n / SR, rng)
        noise, snr, src = [(cafe, 5, "DEMAND PCAFETER"), (noises[0], 10, "MUSAN"), (noises[1], 5, "MUSAN")][i - 1]
        snr_bed(L, noise, snr, rng)
        sessions.append((f"E{i}_ruido", f"2 hablantes con {src} a SNR {snr} dB", L, R, {}))

        # F — música en el sistema y su eco en el micrófono.
        rng, L, R = new(8)
        keys = spk.pick(rng, ["f" if i != 2 else "m"])
        converse([L], spk, keys, [0], 0, L.n / SR, rng, turn_gap=(3, 20), utts_per_turn=(1, 2))
        mus, ids = playlist(rng, 6, R.n)
        R.sig += mus
        L.sig += mus * 10 ** (-20 / 20)
        sessions.append((f"F{i}_musica_fondo", "Música (con y sin voz cantada) en el sistema; cantar no cuenta como voz", L, R, {"music_tracks": ids}))

        # G — cuarto callado: piso de micrófono muy bajo y voz esporádica.
        rng, L, R = new(10)
        keys = spk.pick(rng, ["m" if i % 2 else "f"])
        converse([L], spk, keys, [0], 0, L.n / SR, rng, turn_gap=(60, 150), utt_gap=(0.3, 0.8), utts_per_turn=(1, 2))
        if i == 1:
            bed(L, pink(L.n, rng), -58, rng)
            floor = "ruido rosa a -58 dBFS"
        elif i == 2:
            bed(L, office, -60, rng)
            floor = "oficina DEMAND a -60 dBFS"
        else:
            bed(L, pink(L.n, rng), -62, rng)
            bed(L, hum(L.n), -62, rng)
            floor = "ruido rosa y zumbido de 60 Hz a -62 dBFS"
        sessions.append((f"G{i}_cuarto_callado", f"Cuarto callado: {floor}, voz cada 60-150 s", L, R, {}))

        # H — micrófono casero (Common Voice México).
        rng, L, R = new(6)
        chunk = cv[(i - 1) * len(cv) // 3: i * len(cv) // 3]
        read_list(L, chunk, 0, L.n / SR, rng)
        sessions.append((f"H{i}_microfono_casero", "Common Voice México: voces y micrófonos caseros variados", L, R, {}))

    # I — lectura FLEURS (control del arnés; comparable con P1).
    rng, L, R = new(9)
    read_list(L, [fleurs[k] for k in rng.permutation(len(fleurs))], 0, L.n / SR, rng, gap=(0.5, 2.0))
    sessions.append(("I1_lectura_fleurs", "FLEURS es_419 leído, limpio (control del arnés)", L, R, {}))

    # J — jornada larga de 45 min por bloques.
    rng, L, R = new(45)
    m = 60.0
    quiet = pink(L.n, rng)
    bed(L, quiet, -60, rng)
    (k1,) = spk.pick(rng, ["f"])
    converse([L], spk, [k1], [0], 0, 10 * m, rng, turn_gap=(60, 150), utts_per_turn=(1, 2))
    ka, kb = spk.pick(rng, ["m", "f"])
    converse([L, R], spk, [ka, kb], [0, 0], 10 * m, 18 * m, rng, fx=lambda s, x: v1.phone(x) if s == 1 else x, chan_of=lambda s: s)
    converse([L], spk, [ka], [0], 18 * m, 25 * m, rng, turn_gap=(60, 150), utts_per_turn=(1, 2))
    keys = spk.pick(rng, ["f", "m", "m"])
    converse([L], spk, keys, [0, -6, -10], 25 * m, 33 * m, rng, fx=lambda s, x, r=rng: v1.room(x, 0.4, r), overlap_p=0.2)
    bed(L, meeting, SPEECH - 20, rng, 25 * m, 33 * m)
    converse([L], spk, [k1], [0], 33 * m, 39 * m, rng, turn_gap=(3, 20), utts_per_turn=(1, 2))
    mus, ids = playlist(rng, 4, int(6 * m * SR))
    R.sig[int(33 * m * SR):int(39 * m * SR)] += mus
    L.sig[int(33 * m * SR):int(39 * m * SR)] += mus * 0.1
    converse([L], spk, [kb], [0], 39 * m, 45 * m, rng, turn_gap=(60, 150), utts_per_turn=(1, 2))
    sessions.append(("J1_jornada_larga", "45 min: callado 10, llamada 8, callado 7, junta 8, música 6, callado 6", L, R, {"music_tracks": ids}))

    # G4 — micrófono casi mudo (agregada al final para no mover la semilla de las demás).
    # Las jornadas reales de la PC de desarrollo tienen el piso del micrófono entre
    # -110 y -180 dBFS (silencio digital con el ruido del AAC): mucho más bajo que G1-G3.
    rng, L, R = new(10)
    keys = spk.pick(rng, ["f"])
    converse([L], spk, keys, [0], 0, L.n / SR, rng, turn_gap=(60, 150), utt_gap=(0.3, 0.8), utts_per_turn=(1, 2))
    bed(L, pink(L.n, rng), -120, rng)
    sessions.append(("G4_microfono_mudo", "Micrófono casi mudo: ruido rosa a -120 dBFS, voz cada 60-150 s", L, R, {}))

    rows = []
    OUT.mkdir(parents=True, exist_ok=True)
    for sid, desc, L, R, extra in sessions:
        if only and not sid.startswith(only):
            continue
        d = OUT / sid
        d.mkdir(parents=True, exist_ok=True)
        st = np.stack([L.sig, R.sig], axis=1)
        peak = np.abs(st).max()
        if peak > 0.98:
            st *= 0.98 / peak
        pcm = (np.clip(st, -1, 1) * 32767).astype("<i2")
        sha = hashlib.sha256(pcm.tobytes()).hexdigest()
        wav = d / "source.wav"
        sf.write(wav, pcm, SR, subtype="PCM_16")
        subprocess.run([str(v1.FFMPEG), "-hide_banner", "-loglevel", "error", "-y", "-i", str(wav), "-ar", "48000", "-ac", "2",
                        "-c:a", "aac", "-b:a", "64k", "-profile:a", "aac_low", "-threads", "1", "-movflags", "+faststart",
                        str(d / "audio.mp4")], check=True)
        wav.unlink()
        speech = lambda ch: round(sum(s["end"] - s["start"] for s in ch.truth), 2)
        truth = {"session": sid, "category": sid[0], "description": desc, "duration_s": L.n / SR, "pcm_sha256": sha,
                 "channels": {"L": {"role": "user", "segments": L.truth}, "R": {"role": "interlocutor", "segments": R.truth}}, **extra}
        (d / "truth.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1), encoding="utf-8")
        rows.append({"session": sid, "category": sid[0], "duration_s": round(L.n / SR, 1), "speech_L_s": speech(L),
                     "speech_R_s": speech(R), "utts": len(L.truth) + len(R.truth),
                     "words_ref": sum(len(s["text"].split()) for s in L.truth + R.truth), "pcm_sha256": sha, "description": desc})
        print(f"  {sid}: {L.n / SR:.0f} s, voz L {speech(L):.0f} s / R {speech(R):.0f} s")
    return rows


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--only")
    args = ap.parse_args()
    rows = build(args.only)
    if not args.only:
        with open(HERE / "manifest.csv", "w", newline="", encoding="utf-8") as f:
            w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
            w.writeheader()
            w.writerows(rows)
        total = sum(r["duration_s"] for r in rows) / 3600
        print(f"manifest.csv escrito: {len(rows)} sesiones, {total:.2f} h")


if __name__ == "__main__":
    main()
