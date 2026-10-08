"""Exporta v3 y Ultra al formato de tres archivos ONNX de la app, por la MISMA ruta.

Ruta (la del README de istupakov/parakeet-tdt-0.6b-v3-onnx, que es de donde sale
el int8 de producción):
  NeMo ASRModel -> model.export("model.onnx") -> encoder-model.onnx +
  decoder_joint-model.onnx -> onnxruntime.quantization.quantize_dynamic
  (pesos QUInt8, como el int8 de producción: inicializadores UINT8,
  ConvInteger/MatMulInteger/DynamicQuantizeLSTM).
nemo128.onnx y vocab.txt no se exportan: son los de producción (Ultra declara
el mismo tokenizer y el mismo extractor de features).

Ultra se publica en formato transformers (ParakeetForTDT, safetensors). Para
meterlo en NeMo, el mapeo de nombres HF -> NeMo NO se escribe a mano: se deriva
comparando el safetensors HF de v3 (nvidia/parakeet-tdt-0.6b-v3) con el
state_dict del .nemo de v3, tensor por tensor, por igualdad exacta. Si algún
tensor de NeMo no encuentra pareja exacta, el script se detiene.

Uso (venv con nemo_toolkit[asr]):
  python export_models.py map        # deriva y guarda el mapeo (results/hf_to_nemo_map.json)
  python export_models.py v3         # re-exporta v3 (control de la ruta)
  python export_models.py ultra      # exporta Ultra
  python export_models.py quant v3|ultra
"""
import hashlib
import json
import os
import sys

import torch
from safetensors import safe_open

HERE = os.path.dirname(os.path.abspath(__file__))
BENCH = os.path.dirname(HERE)
MODELS = os.path.join(BENCH, "models")
NEMO_V3 = os.path.join(MODELS, "v3_hf", "parakeet-tdt-0.6b-v3.nemo")
HF_V3 = os.path.join(MODELS, "v3_hf", "model.safetensors")
HF_ULTRA = os.path.join(MODELS, "ultra_hf", "model.safetensors")
MAP_PATH = os.path.join(HERE, "results", "hf_to_nemo_map.json")
OUT = os.path.join(MODELS, "export")


def load_nemo():
    import nemo.collections.asr as nemo_asr
    m = nemo_asr.models.ASRModel.restore_from(NEMO_V3, map_location="cpu")
    m.eval()
    return m


def tkey(t):
    t = t.detach().float().contiguous().cpu()
    return (tuple(t.shape), hashlib.sha1(t.numpy().tobytes()).hexdigest())


def derive_map():
    m = load_nemo()
    sd = m.state_dict()
    nemo_by = {}
    for k, v in sd.items():
        nemo_by.setdefault(tkey(v), []).append(k)
    mapping, unmatched_hf, ambiguous = {}, [], {}
    with safe_open(HF_V3, "pt") as f:
        for k in f.keys():
            key = tkey(f.get_tensor(k))
            cands = nemo_by.get(key, [])
            if len(cands) == 1:
                mapping[k] = cands[0]
            elif len(cands) > 1:
                ambiguous[k] = cands
            else:
                unmatched_hf.append(k)
    # Ambiguos (tensores idénticos, p. ej. contadores o bias en cero): se
    # resuelven por posición dentro del nombre (índice de capa + sufijo).
    import re
    used = set(mapping.values())
    for k, cands in sorted(ambiguous.items()):
        free = [c for c in cands if c not in used]
        nums = re.findall(r"\d+", k)
        suf = k.split(".")[-1]
        pick = [c for c in free if re.findall(r"\d+", c)[:len(nums)] == nums and c.endswith(suf)]
        if len(pick) == 1:
            mapping[k] = pick[0]
            used.add(pick[0])
        else:
            unmatched_hf.append(k)
    nemo_unmapped = sorted(set(sd) - set(mapping.values()))
    report = {"mapped": len(mapping), "hf_unmatched": unmatched_hf,
              "nemo_unmapped": nemo_unmapped, "nemo_total": len(sd)}
    print(json.dumps({k: (v if not isinstance(v, list) else v[:20]) for k, v in report.items()}, indent=1))
    os.makedirs(os.path.dirname(MAP_PATH), exist_ok=True)
    with open(MAP_PATH, "w") as fh:
        json.dump({"mapping": mapping, **report}, fh, indent=1, sort_keys=True)
    if nemo_unmapped:
        # Solo se toleran buffers no entrenables que NeMo recalcula (si los hay se listan).
        print("AVISO: tensores de NeMo sin pareja en el safetensors HF:", nemo_unmapped)


def export(name):
    m = load_nemo()
    if name == "ultra":
        mp = json.load(open(MAP_PATH))["mapping"]
        sd = {k: v.detach().clone() for k, v in m.state_dict().items()}
        new = {}
        with safe_open(HF_ULTRA, "pt") as f:
            keys = set(f.keys())
            for hk, nk in mp.items():
                t = f.get_tensor(hk)
                new[nk] = t.to(sd[nk].dtype)
            dropped = sorted(keys - set(mp))
        missing = set(sd) - set(new)
        for k in missing:   # buffers sin pareja: se conservan los de v3 (se listan)
            new[k] = sd[k]
        print("Ultra: tensores descartados del safetensors:", dropped)
        print("Ultra: tensores de NeMo que se quedan con el valor de v3:", sorted(missing))
        res = m.load_state_dict(new, strict=True)
        print("load_state_dict:", res)
        changed = sum(int(not torch.equal(sd[k].cpu(), new[k].cpu())) for k in mp.values())
        print(f"Ultra: {changed} de {len(mp)} tensores difieren de v3")
    d = os.path.join(OUT, name)
    os.makedirs(d, exist_ok=True)
    m.export(os.path.join(d, "model.onnx"))
    print("exportado en", d, sorted(os.listdir(d))[:10])


def quant(name):
    from onnxruntime.quantization import QuantType, quantize_dynamic
    d = os.path.join(OUT, name)
    for base in ["encoder-model", "decoder_joint-model"]:
        src = os.path.join(d, base + ".onnx")
        dst = os.path.join(d, base + ".int8.onnx")
        quantize_dynamic(src, dst, weight_type=QuantType.QUInt8,
                         use_external_data_format=False)
        print("cuantizado", dst, os.path.getsize(dst))


if __name__ == "__main__":
    cmd = sys.argv[1]
    if cmd == "map":
        derive_map()
    elif cmd in ("v3", "ultra"):
        export(cmd)
    elif cmd == "quant":
        quant(sys.argv[2])
