"""Set Maity v1: baja las fuentes públicas y arma las sesiones del banco de STT.

Cada sesión es una "grabación" de Maity: audio.mp4 estéreo (L = micrófono /
usuario, R = sistema / interlocutor) codificado igual que la app (48 kHz, AAC-LC
64k), más truth.json con la verdad por canal: en qué segundos hay voz y qué se
dijo (texto de referencia verificado a mano por los autores de cada dataset).

Todo es determinista: misma semilla y mismas fuentes => mismas sesiones. El
audio vive en scripts/stt_bench/data/ (ignorado por git); en git solo van este
script, README.md y manifest.csv (con el hash de cada pista PCM generada).

Uso (desde la raíz del repo):
    python scripts/stt_bench/datasets/set_maity_v1/build.py            # baja y arma
    python scripts/stt_bench/datasets/set_maity_v1/build.py --only S03  # una sesión
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import json
import shutil
import subprocess
import sys
import tarfile
import zipfile
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
import requests
import soundfile as sf
from scipy.signal import butter, fftconvolve, resample_poly, sosfilt

SR = 16_000
SEED = 20261008
REPO = Path(__file__).resolve().parents[4]
HERE = Path(__file__).resolve().parent
DATA = REPO / "scripts" / "stt_bench" / "data"
SOURCES = DATA / "sources"
OUT = DATA / "set_maity_v1"
FFMPEG = REPO / "frontend" / "src-tauri" / "binaries" / "ffmpeg-x86_64-pc-windows-msvc.exe"

# Nivel de referencia de la voz "normal" (RMS de los tramos activos).
SPEECH_DBFS = -23.0

# ───────────────────────────── fuentes ─────────────────────────────


def download(url: str, dest: Path) -> Path:
    if dest.exists() and dest.stat().st_size > 0:
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    print(f"  bajando {url}")
    with requests.get(url, stream=True, timeout=120) as r:
        r.raise_for_status()
        with open(tmp, "wb") as f:
            for chunk in r.iter_content(1 << 20):
                f.write(chunk)
    tmp.replace(dest)
    return dest


def hf(repo: str, filename: str) -> Path:
    from huggingface_hub import hf_hub_download

    return Path(hf_hub_download(repo, filename, repo_type="dataset", cache_dir=str(SOURCES / "hf")))


def to_mono16k(audio: np.ndarray, sr: int) -> np.ndarray:
    if audio.ndim > 1:
        audio = audio.mean(axis=1)
    audio = audio.astype(np.float64)
    if sr != SR:
        g = np.gcd(sr, SR)
        audio = resample_poly(audio, SR // g, sr // g)
    return audio


@dataclass
class Utt:
    uid: str
    speaker: str
    gender: str
    text: str
    audio: np.ndarray  # mono 16 kHz, recortada a la voz
    source: str


def trim_silence(x: np.ndarray, floor_db: float = -35.0, margin_s: float = 0.05) -> np.ndarray:
    """Recorta silencio al inicio y al final (tramos 35 dB bajo el pico de RMS)."""
    hop = int(0.01 * SR)
    n = len(x) // hop
    if n == 0:
        return x
    rms = np.sqrt(np.mean(x[: n * hop].reshape(n, hop) ** 2, axis=1) + 1e-12)
    thr = rms.max() * 10 ** (floor_db / 20)
    idx = np.nonzero(rms > thr)[0]
    if len(idx) == 0:
        return x
    m = int(margin_s * SR)
    a = max(0, idx[0] * hop - m)
    b = min(len(x), (idx[-1] + 1) * hop + m)
    return x[a:b]


def active_rms(x: np.ndarray) -> float:
    hop = int(0.02 * SR)
    n = len(x) // hop
    if n == 0:
        return float(np.sqrt(np.mean(x**2) + 1e-12))
    rms = np.sqrt(np.mean(x[: n * hop].reshape(n, hop) ** 2, axis=1) + 1e-12)
    thr = rms.max() * 10 ** (-30 / 20)
    act = rms[rms > thr]
    return float(np.sqrt(np.mean(act**2))) if len(act) else float(rms.mean())


def set_level(x: np.ndarray, dbfs: float) -> np.ndarray:
    return x * (10 ** (dbfs / 20) / max(active_rms(x), 1e-9))


def load_ciempiess() -> dict[str, list[Utt]]:
    """CIEMPIESS Test (UNAM, CC BY-SA 4.0): radio mexicana espontánea, texto verificado a mano."""
    meta_p = hf("ciempiess/ciempiess_test", "corpus/files/metadata_test.tsv")
    tar_p = hf("ciempiess/ciempiess_test", "corpus/speech/test.tar.gz")
    ext = SOURCES / "ciempiess_test"
    if not (ext / ".done").exists():
        print("  extrayendo CIEMPIESS Test")
        with tarfile.open(tar_p) as tf:
            tf.extractall(ext)
        (ext / ".done").write_text("ok")
    files = {p.stem: p for p in ext.rglob("*") if p.suffix.lower() in (".flac", ".wav", ".mp3")}
    raw = meta_p.read_bytes()
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        text = raw.decode("latin-1")
    by_spk: dict[str, list[Utt]] = {}
    rows = list(csv.DictReader(io.StringIO(text), delimiter="\t"))
    for row in rows:
        p = files.get(row["audio_id"])
        if p is None:
            continue
        a, sr = sf.read(p, dtype="float64")
        a = trim_silence(to_mono16k(a, sr))
        u = Utt(row["audio_id"], row["speaker_id"], row["gender"], row["normalized_text"].strip(), a, "ciempiess_test")
        by_spk.setdefault(u.speaker, []).append(u)
    for v in by_spk.values():
        v.sort(key=lambda u: u.uid)
    print(f"  CIEMPIESS: {sum(len(v) for v in by_spk.values())} enunciados, {len(by_spk)} hablantes")
    return by_spk


def load_fleurs() -> list[Utt]:
    """FLEURS es_419 test (Google, CC BY 4.0): frases leídas en español latinoamericano."""
    import pyarrow.parquet as pq

    p = hf("google/fleurs", "parquet-data/es_419/test-00000-of-00001.parquet")
    t = pq.read_table(p, columns=["id", "audio", "transcription", "gender"]).to_pylist()
    out, seen = [], set()
    for r in t:
        # FLEURS repite la misma frase leída por varias personas: una por id.
        if r["id"] in seen:
            continue
        seen.add(r["id"])
        a, sr = sf.read(io.BytesIO(r["audio"]["bytes"]), dtype="float64")
        a = trim_silence(to_mono16k(a, sr))
        out.append(Utt(f"fleurs_{r['id']}", f"fleurs_{r['id']}", str(r["gender"]), r["transcription"].strip(), a, "fleurs_es_419_test"))
    out.sort(key=lambda u: int(u.uid.split("_")[1]))
    print(f"  FLEURS: {len(out)} frases distintas")
    return out


def load_demand(env: str) -> np.ndarray:
    """DEMAND (CC BY-SA 3.0): ruido real de 5 min; se usa el canal 1."""
    z = download(f"https://zenodo.org/records/1227121/files/{env}_16k.zip?download=1", SOURCES / "demand" / f"{env}_16k.zip")
    with zipfile.ZipFile(z) as zf:
        name = next(n for n in zf.namelist() if n.endswith("ch01.wav"))
        a, sr = sf.read(io.BytesIO(zf.read(name)), dtype="float64")
    return to_mono16k(a, sr)


def load_musan_music(n_files: int = 40) -> list[tuple[str, np.ndarray, bool]]:
    """MUSAN música (CC BY 4.0 / dominio público, solo uso comercial permitido).

    El tar oficial pesa 11 GB pero empieza por music/fma: se lee en streaming y se
    corta al juntar `n_files` pistas. Las anotaciones (¿tiene voz cantada?) vienen
    del espejo de Hugging Face.
    """
    dest = SOURCES / "musan_music"
    dest.mkdir(parents=True, exist_ok=True)
    have = sorted(dest.glob("music-fma-*.wav"))
    if len(have) < n_files:
        print(f"  leyendo el inicio del tar de MUSAN ({n_files} pistas de music/fma)")
        url = "https://www.openslr.org/resources/17/musan.tar.gz"
        got = 0
        with requests.get(url, stream=True, timeout=120) as r:
            r.raise_for_status()
            tf = tarfile.open(fileobj=r.raw, mode="r|gz")
            for m in tf:
                if m.isfile() and m.name.startswith("musan/music/fma/") and m.name.endswith(".wav"):
                    f = tf.extractfile(m)
                    (dest / Path(m.name).name).write_bytes(f.read())
                    got += 1
                    if got >= n_files:
                        break
        have = sorted(dest.glob("music-fma-*.wav"))
    ann = hf("FluidInference/musan", "music/fma/ANNOTATIONS").read_text(encoding="utf-8", errors="replace")
    vocals = {}
    for line in ann.splitlines():
        parts = line.split()
        if len(parts) >= 3 and parts[0].startswith("music-fma-"):
            vocals[parts[0]] = parts[2].upper() == "Y"
    out = []
    for p in have[:n_files]:
        a, sr = sf.read(p, dtype="float64")
        out.append((p.stem, to_mono16k(a, sr), vocals.get(p.stem, False)))
    return out


# ───────────────────────────── armado ─────────────────────────────


@dataclass
class Channel:
    n: int
    sig: np.ndarray = field(init=False)
    truth: list[dict] = field(default_factory=list)

    def __post_init__(self):
        self.sig = np.zeros(self.n)

    def place(self, u: Utt, t: float, x: np.ndarray, note: str = "") -> float:
        a = int(round(t * SR))
        b = min(self.n, a + len(x))
        if b <= a:
            return t
        self.sig[a:b] += x[: b - a]
        seg = {"start": round(a / SR, 3), "end": round(b / SR, 3), "text": u.text, "id": u.uid, "speaker": u.speaker, "source": u.source}
        if note:
            seg["note"] = note
        self.truth.append(seg)
        return b / SR


def tile(noise: np.ndarray, n: int, rng: np.random.Generator) -> np.ndarray:
    start = int(rng.integers(0, len(noise)))
    reps = int(np.ceil((n + start) / len(noise))) + 1
    return np.tile(noise, reps)[start : start + n]


def add_bed(ch: Channel, noise: np.ndarray, dbfs: float, rng: np.random.Generator) -> None:
    bed = tile(noise, ch.n, rng)
    bed = bed * (10 ** (dbfs / 20) / max(np.sqrt(np.mean(bed**2)), 1e-9))
    ch.sig += bed


def phone(x: np.ndarray) -> np.ndarray:
    """Banda telefónica 300–3400 Hz (lado remoto de una llamada)."""
    sos = butter(4, [300, 3400], btype="bandpass", fs=SR, output="sos")
    return sosfilt(sos, x)


def room(x: np.ndarray, rt60: float, rng: np.random.Generator) -> np.ndarray:
    """Reverberación sintética: camino directo + cola exponencial (RT60)."""
    n = int(rt60 * SR)
    t = np.arange(n) / SR
    tail = rng.standard_normal(n) * np.exp(-6.9 * t / rt60) * 0.25
    tail[0] = 1.0
    y = fftconvolve(x, tail)[: len(x)]
    return y * (active_rms(x) / max(active_rms(y), 1e-9))


def conversation(chs: list[Channel], speakers: list[list[Utt]], gains_db: list[float], total_s: float,
                 rng: np.random.Generator, fx=None, chan_of=None, turn_gap=(0.4, 1.5), utt_gap=(0.2, 0.6),
                 utts_per_turn=(1, 3)) -> None:
    """Turnos alternados entre hablantes hasta llenar `total_s`."""
    idx = [0] * len(speakers)
    t = 1.0
    k = 0
    while True:
        s = k % len(speakers)
        k += 1
        for _ in range(int(rng.integers(utts_per_turn[0], utts_per_turn[1] + 1))):
            if idx[s] >= len(speakers[s]):
                return
            u = speakers[s][idx[s]]
            idx[s] += 1
            if t + len(u.audio) / SR > total_s - 1.0:
                return
            x = set_level(u.audio, SPEECH_DBFS + gains_db[s])
            if fx is not None:
                x = fx(s, x)
            ch = chs[chan_of(s) if chan_of else 0]
            t = ch.place(u, t, x, note=f"gain {gains_db[s]:+.0f} dB" if gains_db[s] else "")
            t += float(rng.uniform(*utt_gap))
        t += float(rng.uniform(*turn_gap))


def pick_speakers(by_spk: dict[str, list[Utt]], rng: np.random.Generator, genders: list[str], used: set[str]) -> list[list[Utt]]:
    out = []
    for g in genders:
        cands = sorted(k for k, v in by_spk.items() if v[0].gender.lower().startswith(g) and k not in used)
        k = cands[int(rng.integers(0, len(cands)))]
        used.add(k)
        out.append(by_spk[k])
    return out


def build_sessions(only: str | None) -> list[dict]:
    rng_master = np.random.default_rng(SEED)
    print("Fuentes:")
    cie = load_ciempiess()
    fleurs = load_fleurs()
    office = load_demand("OOFFICE")
    cafe = load_demand("PCAFETER")
    meeting = load_demand("OMEETING")
    music = load_musan_music()
    used: set[str] = set()
    sessions = []

    def new(sid: str, minutes: float):
        n = int(minutes * 60 * SR)
        return np.random.default_rng(rng_master.integers(1 << 31)), Channel(n), Channel(n)

    # S01 — Llamada: A en el micrófono (L) con oficina tenue; B en el sistema (R) en banda telefónica.
    rng, L, R = new("S01", 8)
    a, b = pick_speakers(cie, rng, ["f", "m"], used)
    conversation([L, R], [a, b], [0, 0], L.n / SR, rng, fx=lambda s, x: phone(x) if s == 1 else x, chan_of=lambda s: s)
    add_bed(L, office, SPEECH_DBFS - 30, rng)
    sessions.append(("S01_llamada", "Llamada: voz en los dos canales; el remoto en banda telefónica", L, R))

    # S02 — Junta presencial: 4 personas en un solo micrófono, a distintas distancias, con sala.
    rng, L, R = new("S02", 8)
    spk = pick_speakers(cie, rng, ["f", "m", "f", "m"], used)
    conversation([L], spk, [0, -5, -10, -14], L.n / SR, rng, fx=lambda s, x: room(x, 0.3 + 0.1 * s, rng))
    add_bed(L, meeting, SPEECH_DBFS - 20, rng)
    sessions.append(("S02_junta_presencial", "Junta presencial: 4 hablantes en el micrófono a 0/-5/-10/-14 dB, reverberación y ruido de sala de juntas", L, R))

    # S03 — Silencios largos: pocas frases separadas por 25–75 s de ruido de oficina.
    rng, L, R = new("S03", 8)
    (s1,) = pick_speakers(cie, rng, ["m"], used)
    conversation([L], [s1], [0], L.n / SR, rng, turn_gap=(25, 75), utt_gap=(0.3, 0.8), utts_per_turn=(1, 2))
    add_bed(L, office, SPEECH_DBFS - 15, rng)
    sessions.append(("S03_silencios_largos", "Jornada con silencios largos: frases sueltas separadas por 25-75 s de ruido de oficina", L, R))

    # S04 — Voz baja: 18 dB más baja que lo normal, SNR ~5 dB contra la oficina.
    rng, L, R = new("S04", 6)
    (s1,) = pick_speakers(cie, rng, ["f"], used)
    conversation([L], [s1], [-18], L.n / SR, rng, turn_gap=(1.0, 4.0))
    add_bed(L, office, SPEECH_DBFS - 18 - 5, rng)
    sessions.append(("S04_voz_baja", "Voz baja o lejos del micrófono: -18 dB, SNR ~5 dB contra ruido de oficina", L, R))

    # S05 — Oficina ruidosa: conversación cerca del micrófono con cafetería a SNR 5 dB.
    rng, L, R = new("S05", 8)
    spk = pick_speakers(cie, rng, ["m", "f"], used)
    conversation([L], spk, [0, -3], L.n / SR, rng)
    add_bed(L, cafe, SPEECH_DBFS - 5, rng)
    sessions.append(("S05_oficina_ruidosa", "Oficina ruidosa: 2 hablantes con ruido de cafetería (charla de fondo) a SNR 5 dB", L, R))

    # S06 — Música de fondo: el sistema reproduce música (con y sin voz cantada) todo el tiempo;
    # la persona habla de vez en cuando y el micrófono capta la música más baja.
    rng, L, R = new("S06", 8)
    (s1,) = pick_speakers(cie, rng, ["f"], used)
    conversation([L], [s1], [0], L.n / SR, rng, turn_gap=(3, 20), utts_per_turn=(1, 2))
    vocal = [m for m in music if m[2]]
    inst = [m for m in music if not m[2]]
    playlist = []
    for i in range(6):
        pool = vocal if (i % 2 == 0 and vocal) else (inst or vocal)
        playlist.append(pool[int(rng.integers(0, len(pool)))])
    mus = np.concatenate([set_level(m[1], SPEECH_DBFS - 3) for m in playlist])
    mus = tile(mus, R.n, rng)
    R.sig += mus
    L.sig += mus * 10 ** (-20 / 20)
    sessions.append(("S06_musica_fondo", "Música de fondo en el sistema (pistas con y sin voz cantada) y su eco en el micrófono; la voz cantada NO cuenta como voz", L, R))
    music_ids = [m[0] for m in playlist]

    # S07 — Lectura FLEURS: frases leídas limpias; sirve además para comprobar el arnés.
    rng, L, R = new("S07", 9)
    order = rng.permutation(len(fleurs))
    t = 1.0
    for i in order:
        u = fleurs[i]
        if t + len(u.audio) / SR > L.n / SR - 1:
            break
        t = L.place(u, t, set_level(u.audio, SPEECH_DBFS)) + float(rng.uniform(0.5, 2.0))
    sessions.append(("S07_lectura_fleurs", "Frases leídas de FLEURS es_419, limpias", L, R))

    rows = []
    OUT.mkdir(parents=True, exist_ok=True)
    for sid, desc, L, R in sessions:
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
        mp4 = d / "audio.mp4"
        cmd = [str(FFMPEG), "-hide_banner", "-loglevel", "error", "-y", "-i", str(wav), "-ar", "48000", "-ac", "2",
               "-c:a", "aac", "-b:a", "64k", "-profile:a", "aac_low", "-threads", "1", "-movflags", "+faststart", str(mp4)]
        subprocess.run(cmd, check=True)
        wav.unlink()
        dur = L.n / SR

        def speech_s(ch: Channel) -> float:
            return round(sum(s["end"] - s["start"] for s in ch.truth), 2)

        truth = {
            "session": sid,
            "description": desc,
            "duration_s": dur,
            "sample_rate_built": SR,
            "pcm_sha256": sha,
            "channels": {"L": {"role": "user", "segments": L.truth}, "R": {"role": "interlocutor", "segments": R.truth}},
        }
        if sid.startswith("S06"):
            truth["music_tracks"] = music_ids
        (d / "truth.json").write_text(json.dumps(truth, ensure_ascii=False, indent=1), encoding="utf-8")
        rows.append({
            "session": sid, "duration_s": round(dur, 1),
            "speech_L_s": speech_s(L), "speech_R_s": speech_s(R),
            "utts_L": len(L.truth), "utts_R": len(R.truth),
            "words_ref": sum(len(s["text"].split()) for s in L.truth + R.truth),
            "pcm_sha256": sha, "description": desc,
        })
        print(f"  {sid}: {dur:.0f} s, voz L {speech_s(L):.0f} s / R {speech_s(R):.0f} s")
    return rows


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--only")
    args = ap.parse_args()
    if not FFMPEG.exists():
        sys.exit(f"No existe {FFMPEG}")
    rows = build_sessions(args.only)
    if not args.only:
        with open(HERE / "manifest.csv", "w", newline="", encoding="utf-8") as f:
            w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
            w.writeheader()
            w.writerows(rows)
        ver = subprocess.run([str(FFMPEG), "-version"], capture_output=True, text=True).stdout.splitlines()[0]
        print(f"manifest.csv escrito ({len(rows)} sesiones); {ver}")


if __name__ == "__main__":
    main()
