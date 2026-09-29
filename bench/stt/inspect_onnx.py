"""Imprime la firma (inputs/outputs + metadata) de los ONNX de un directorio de modelo.

Uso: python inspect_onnx.py <dir_modelo>
"""
import sys
from pathlib import Path

import onnx
import onnxruntime as ort


def main(model_dir: str) -> None:
    for path in sorted(Path(model_dir).glob("*.onnx")):
        print(f"== {path.name} ({path.stat().st_size / 1e6:.1f} MB)")
        m = onnx.load(str(path), load_external_data=False)
        print("   opset:", [(o.domain or "ai.onnx", o.version) for o in m.opset_import])
        if m.metadata_props:
            print("   metadata:", {p.key: p.value for p in m.metadata_props})
        ops = sorted({n.op_type for n in m.graph.node})
        print("   ops:", ops)
        sess = ort.InferenceSession(str(path), providers=["CPUExecutionProvider"])
        for i in sess.get_inputs():
            print(f"   in  {i.name}: {i.type} {i.shape}")
        for o in sess.get_outputs():
            print(f"   out {o.name}: {o.type} {o.shape}")


if __name__ == "__main__":
    main(sys.argv[1])
