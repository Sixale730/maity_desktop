"""Compara el encoder int8 re-exportado con el de producción por CONTENIDO (los nombres de
inicializadores los autogenera torch.onnx y cambian entre corridas). Añade el resultado a
results/verify_export.json."""
import collections, hashlib, json, os
import numpy as np, onnx
from onnx import numpy_helper
from common import MODELS, RESULTS
def bag(p):
    m = onnx.load(p, load_external_data=True)
    c = collections.Counter()
    for i in m.graph.initializer:
        a = numpy_helper.to_array(i)
        c[(a.dtype.str, a.shape, hashlib.sha1(np.ascontiguousarray(a).tobytes()).hexdigest())] += 1
    ops = collections.Counter(n.op_type for n in m.graph.node)
    return c, ops
f = "encoder-model.int8.onnx"
a, oa = bag(os.path.join(MODELS, "export", "v3", f)); b, ob = bag(os.path.join(MODELS, "v3_int8_app", f))
inter = sum((a & b).values())
res = {"inicializadores_reexport": sum(a.values()), "inicializadores_app": sum(b.values()),
       "iguales_por_contenido": inter,
       "solo_reexport_por_tipo": collections.Counter(f"{k[0]}{len(k[1])}d" for k in (a - b).elements()),
       "ops_iguales": oa == ob, "ops_diff": {k: (oa.get(k, 0), ob.get(k, 0)) for k in set(oa) | set(ob) if oa.get(k, 0) != ob.get(k, 0)}}
print(res)
p = os.path.join(RESULTS, "verify_export.json"); d = json.load(open(p)); d["v3_reexport_vs_app::encoder_por_contenido"] = {k: (dict(v) if isinstance(v, collections.Counter) else v) for k, v in res.items()}
json.dump(d, open(p, "w"), indent=1)
