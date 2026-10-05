"""Lectura secuencial SIN cache (FILE_FLAG_NO_BUFFERING) de los modelos: estima
el costo de disco de una carga en frio, que no se puede forzar sin vaciar la
standby list (requiere admin). Solo lectura.
"""
import ctypes
import json
import mmap
import os
import time
from ctypes import wintypes

MODEL_DIR = os.path.join(os.environ["APPDATA"], "com.maity.ai", "models", "parakeet",
                         "parakeet-tdt-0.6b-v3-int8")
GENERIC_READ = 0x80000000
SHARE_ALL = 0x7
OPEN_EXISTING = 3
NO_BUFFERING = 0x20000000
SEQ_SCAN = 0x08000000
k32 = ctypes.WinDLL("kernel32", use_last_error=True)
k32.CreateFileW.restype = wintypes.HANDLE
k32.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
                            wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
k32.ReadFile.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD,
                         ctypes.POINTER(wintypes.DWORD), ctypes.c_void_p]
INVALID = wintypes.HANDLE(-1).value


def read_unbuffered(path):
    h = k32.CreateFileW(path, GENERIC_READ, SHARE_ALL, None, OPEN_EXISTING, NO_BUFFERING | SEQ_SCAN, None)
    if h == INVALID or h is None:
        return None, ctypes.get_last_error()
    size = 4 * 1024 * 1024
    mm = mmap.mmap(-1, size)
    buf = (ctypes.c_char * size).from_buffer(mm)
    got = wintypes.DWORD(0)
    total = 0
    t0 = time.perf_counter()
    while True:
        ok = k32.ReadFile(h, buf, size, ctypes.byref(got), None)
        if not ok or got.value == 0:
            break
        total += got.value
    dt = time.perf_counter() - t0
    k32.CloseHandle(h)
    del buf
    mm.close()
    return (total, dt), 0


out = []
for name in ("encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "nemo128.onnx"):
    p = os.path.join(MODEL_DIR, name)
    runs = []
    for _ in range(3):
        r, err = read_unbuffered(p)
        if r is None:
            runs.append({"error": err})
        else:
            runs.append({"bytes": r[0], "s": round(r[1], 3), "MB_s": round(r[0] / 1048576 / r[1], 0)})
    out.append({"archivo": name, "lecturas_sin_cache": runs})
with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "results_disk.json"), "w") as f:
    json.dump(out, f, indent=1)
print(json.dumps(out, indent=1))
