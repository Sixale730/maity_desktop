"""Extrae el canal IZQUIERDO (mic) de una grabacion real a mono 16 kHz PCM y
elige la ventana de N segundos con mas habla. Solo imprime metricas numericas.

Uso: python prep_audio.py <prefijo_carpeta> [segundos=300]
"""
import os
import subprocess
import sys
import wave

import numpy as np

BENCH = os.path.dirname(os.path.abspath(__file__))
FFMPEG = r"C:\maity_desktop\frontend\src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe"
REC_ROOT = os.path.join(os.environ["USERPROFILE"], "Music", "maity-recordings")
SR = 16000


def main():
    prefix = sys.argv[1]
    win_s = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    cands = [d for d in os.listdir(REC_ROOT) if d.startswith(prefix)
             and os.path.exists(os.path.join(REC_ROOT, d, "audio.mp4"))]
    if not cands:
        print("NO_RECORDING")
        return 1
    cands.sort(key=lambda d: -os.path.getsize(os.path.join(REC_ROOT, d, "audio.mp4")))
    src = os.path.join(REC_ROOT, cands[0], "audio.mp4")
    print(f"fuente_bytes={os.path.getsize(src)} candidatos={len(cands)}")

    full = os.path.join(BENCH, "full_left.wav")
    cmd = [FFMPEG, "-hide_banner", "-loglevel", "error", "-y", "-i", src,
           "-af", "pan=mono|c0=c0", "-ar", str(SR), "-c:a", "pcm_s16le", full]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        print("FFMPEG_FAIL", r.returncode, r.stderr[-300:])
        return 1

    with wave.open(full, "rb") as w:
        assert w.getframerate() == SR and w.getnchannels() == 1
        pcm = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16)
    total_s = len(pcm) // SR
    x = pcm[: total_s * SR].astype(np.float32) / 32768.0
    rms = np.sqrt((x.reshape(total_s, SR) ** 2).mean(axis=1) + 1e-12)
    db = 20 * np.log10(rms)
    floor = float(np.percentile(db, 10))
    print("percentiles_db p5/p25/p50/p75/p95 =",
          [round(float(np.percentile(db, p)), 1) for p in (5, 25, 50, 75, 95)])
    # actividad por frames de 30 ms: un segundo es "con habla" si >=30% de sus
    # frames superan -40 dBFS (umbral absoluto; el piso relativo falla si casi
    # todo el audio es voz).
    fr = SR * 30 // 1000
    nfr = (total_s * SR) // fr
    frms = np.sqrt((x[: nfr * fr].reshape(nfr, fr) ** 2).mean(axis=1) + 1e-12)
    fdb = 20 * np.log10(frms)
    per_s = SR // fr
    fa = (fdb > -40.0)[: (nfr // per_s) * per_s].reshape(-1, per_s).mean(axis=1)
    total_s = len(fa)
    thr = -40.0
    active = (fa >= 0.30).astype(np.int32)
    print(f"duracion_total_s={total_s} piso_ruido_db={floor:.1f} umbral_db={thr:.1f} "
          f"segundos_activos_total={int(active.sum())} ({100*active.mean():.1f}%)")
    if total_s < win_s:
        print("AUDIO_MAS_CORTO_QUE_VENTANA")
        win_s = total_s
    csum = np.concatenate([[0], np.cumsum(active)])
    scores = csum[win_s:] - csum[:-win_s]
    start = int(np.argmax(scores))
    print(f"ventana_inicio_s={start} ventana_s={win_s} segundos_activos_ventana={int(scores[start])} "
          f"({100*scores[start]/win_s:.1f}%)")
    clip = pcm[start * SR: (start + win_s) * SR]
    out = os.path.join(BENCH, "clip.wav")
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(clip.tobytes())
    peak = float(np.abs(clip).max()) / 32768.0
    print(f"clip_muestras={len(clip)} clip_pico_dbfs={20*np.log10(peak+1e-9):.1f}")
    os.remove(full)
    print("full_left.wav borrado; clip.wav escrito")
    return 0


if __name__ == "__main__":
    sys.exit(main())
