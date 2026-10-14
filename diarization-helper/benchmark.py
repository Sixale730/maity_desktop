"""Offline helper measurements on caller-supplied mono 16 kHz WAV recordings.

Usage: python benchmark.py --models PATH --output report.json input1.wav input2.wav
No recordings are downloaded. Paths are not included in the output. The ordered
clip index links results to the caller's local corpus manifest. Does not claim
DER/attribution quality: score turns separately against held-out annotations.
"""
import argparse
import ctypes
from ctypes import wintypes
import json
from pathlib import Path
import platform
import subprocess
import threading
import time
import wave


class MemoryCounters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
            "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage",
            "PagefileUsage", "PeakPagefileUsage")]


def measure(helper, pack, models, wav, index):
    with wave.open(str(wav), "rb") as audio:
        if audio.getnchannels() != 1 or audio.getframerate() != 16000:
            raise ValueError("Benchmark input must be mono 16 kHz PCM WAV")
        duration = audio.getnframes() / 16000
    if not 0 < duration <= pack["max_duration_secs"]:
        raise ValueError("Unsupported duration")
    request = dict(protocol_version=1, job_id=f"benchmark-{index}", generation=1,
                   model_pack_id=pack["id"], channel="system", input_path=str(wav.resolve()),
                   model_dir=str(models.resolve()), settings=pack["settings"])
    counters = MemoryCounters()
    counters.cb = ctypes.sizeof(counters)
    get_memory = ctypes.WinDLL("psapi").GetProcessMemoryInfo
    get_memory.argtypes = [wintypes.HANDLE, ctypes.POINTER(MemoryCounters), wintypes.DWORD]
    get_memory.restype = wintypes.BOOL
    started = time.monotonic()
    with subprocess.Popen([str(helper)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, creationflags=subprocess.CREATE_NO_WINDOW) as child:
        completed = threading.Event()
        captured = {}

        def communicate():
            try:
                captured["stdout"], captured["stderr"] = child.communicate(json.dumps(request).encode())
            finally:
                completed.set()

        reader = threading.Thread(target=communicate)
        reader.start()
        peak = 0
        timeout = False
        while not completed.wait(0.1):
            if get_memory(wintypes.HANDLE(int(child._handle)), ctypes.byref(counters), counters.cb):
                peak = max(peak, counters.PeakWorkingSetSize)
            if time.monotonic() - started > max(120, duration):
                timeout = True
                child.kill()
                break
        reader.join(timeout=5)
        if reader.is_alive():
            child.kill()
            raise RuntimeError("Child did not terminate within five seconds")
        elapsed = time.monotonic() - started
        if timeout or child.returncode != 0:
            return dict(clip_index=index, duration_secs=duration, wall_secs=elapsed,
                        peak_helper_rss_bytes=peak, outcome="timeout" if timeout else "failed")
        result = json.loads(captured["stdout"])
        if result["duration_secs"] != duration:
            raise ValueError("Helper duration differs from exact input WAV frame count")
        return dict(clip_index=index, duration_secs=duration, wall_secs=elapsed,
                    rtf=elapsed / duration, peak_helper_rss_bytes=peak, outcome="done",
                    speaker_count=len({t["cluster_id"] for t in result["turns"]}), turns=result["turns"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--models", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    if platform.system() != "Windows":
        parser.error("The v1 helper and RSS measurement require Windows")
    folder = Path(__file__).resolve().parent
    pack = json.loads((folder / "model-pack.json").read_text())
    helper = folder.parent / "frontend/src-tauri/binaries/diarization/diarization-helper.exe"
    measurements = [measure(helper, pack, args.models, wav, i) for i, wav in enumerate(args.inputs)]
    done = [m for m in measurements if m["outcome"] == "done"]
    report = dict(engine_version=pack["engine_version"], model_pack_id=pack["id"], settings=pack["settings"],
                  platform=platform.platform(), cpu=platform.processor(),
                  lifecycle="fresh helper and models per clip; filesystem cache uncontrolled",
                  aggregate_rtf=sum(m["wall_secs"] for m in done) / sum(m["duration_secs"] for m in done) if done else None,
                  measurements=measurements,
                  limitations="Helper RSS only, not total app memory. No accuracy score or annotation corpus.")
    args.output.write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
