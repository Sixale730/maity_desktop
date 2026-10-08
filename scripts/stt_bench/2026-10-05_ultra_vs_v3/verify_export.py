"""Verifica los exports: (1) v3 re-exportado + cuantizado contra el int8 de producción,
inicializador por inicializador; (2) que el export de Ultra lleve pesos distintos a v3 y
que esa diferencia sea la del safetensors de Ultra. Escribe results/verify_export.json."""
import json, os, sys
import numpy as np, onnx
from onnx import numpy_helper
from safetensors import safe_open
from common import MODELS, RESULTS

def inits(path):
    m = onnx.load(path, load_external_data=True)
    return {i.name: numpy_helper.to_array(i) for i in m.graph.initializer}

def cmp(a, b):
    common = sorted(set(a) & set(b))
    same = sum(1 for k in common if a[k].shape == b[k].shape and np.array_equal(a[k], b[k]))
    maxdiff = 0.0
    for k in common:
        if a[k].shape == b[k].shape and a[k].dtype.kind in "fiu" and not np.array_equal(a[k], b[k]):
            maxdiff = max(maxdiff, float(np.abs(a[k].astype(np.float64) - b[k].astype(np.float64)).max()))
    return {"n_a": len(a), "n_b": len(b), "comunes": len(common), "identicos": same,
            "solo_a": len(set(a) - set(b)), "solo_b": len(set(b) - set(a)), "max_abs_diff_distintos": maxdiff}

out = {}
app = os.path.join(MODELS, "v3_int8_app"); v3 = os.path.join(MODELS, "export", "v3"); ul = os.path.join(MODELS, "export", "ultra")
for f in ["decoder_joint-model.int8.onnx", "encoder-model.int8.onnx"]:
    if os.path.exists(os.path.join(v3, f)):
        out["v3_reexport_vs_app::" + f] = cmp(inits(os.path.join(v3, f)), inits(os.path.join(app, f)))
        print(f, out["v3_reexport_vs_app::" + f], flush=True)
for f in ["decoder_joint-model.onnx", "encoder-model.onnx"]:
    a, b = inits(os.path.join(ul, f)), inits(os.path.join(v3, f))
    out["ultra_vs_v3_fp32::" + f] = cmp(a, b)
    print(f, out["ultra_vs_v3_fp32::" + f], flush=True)
# safetensors: cuántos tensores cambian entre v3 y Ultra
with safe_open(os.path.join(MODELS, "v3_hf", "model.safetensors"), "np") as fa, \
     safe_open(os.path.join(MODELS, "ultra_hf", "model.safetensors"), "np") as fb:
    keys = sorted(set(fa.keys()) & set(fb.keys()))
    diff = [k for k in keys if not np.array_equal(fa.get_tensor(k).astype(np.float32), fb.get_tensor(k).astype(np.float32))]
    rel = []
    for k in diff:
        x = fa.get_tensor(k).astype(np.float64); y = fb.get_tensor(k).astype(np.float64)
        rel.append(float(np.linalg.norm(y - x) / (np.linalg.norm(x) + 1e-12)))
    out["safetensors_v3_vs_ultra"] = {"comunes": len(keys), "distintos": len(diff),
        "cambio_relativo_mediana": float(np.median(rel)) if rel else 0.0,
        "cambio_relativo_max": float(max(rel)) if rel else 0.0}
    print(out["safetensors_v3_vs_ultra"])
os.makedirs(RESULTS, exist_ok=True)
json.dump(out, open(os.path.join(RESULTS, "verify_export.json"), "w"), indent=1)
