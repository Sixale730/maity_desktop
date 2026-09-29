"""Lista llaves/dtypes/shapes de un safetensors (solo header). Uso: python peek_safetensors.py <file> [filtro]"""
import sys

from safetensors import safe_open

flt = sys.argv[2] if len(sys.argv) > 2 else ""
with safe_open(sys.argv[1], "pt") as f:
    keys = [k for k in f.keys() if flt in k]
    for k in keys:
        s = f.get_slice(k)
        print(k, s.get_dtype(), s.get_shape())
    print(len(keys), "llaves")
