"""Humo: gate + chunker + motor sobre los primeros N segundos de una grabación.

Uso: python smoke.py <audio.mp4> <model_dir> [segundos=300]
"""
import sys
import time

from engine import ParakeetOnnx
from pipeline import chunk_region, decode_channel, energy_gate, SAMPLE_RATE

FFMPEG = r"C:\maity_desktop\frontend\src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe"


def main(audio: str, model_dir: str, secs: int = 300) -> None:
    t0 = time.perf_counter()
    model = ParakeetOnnx(model_dir)
    print(f"carga: {time.perf_counter() - t0:.2f}s")
    for ch in ("L", "R"):
        samples = decode_channel(FFMPEG, audio, ch)[: secs * SAMPLE_RATE]
        chunks = [c for r in energy_gate(samples) for c in chunk_region(r)]
        print(f"\n== canal {ch}: {len(chunks)} chunks, {sum(c.duration_secs for c in chunks):.0f}s de voz")
        for c in chunks[:4]:
            for dec in ("app", "tdt"):
                t = time.perf_counter()
                r = model.transcribe(c.samples, dec)
                dt = time.perf_counter() - t
                print(f"[{c.start_secs:7.1f}s {c.duration_secs:4.1f}s {dec} rtf={dt / c.duration_secs:.2f}] {r.text}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], *(int(a) for a in sys.argv[3:]))
