"""Qué hizo quantize_dynamic en un ONNX int8: tipo de pesos, per-channel, ops cuantizados.

Uso: python inspect_quant.py <archivo.onnx>
"""
import collections
import sys

import onnx
from onnx import numpy_helper

m = onnx.load(sys.argv[1])
inits = {i.name: i for i in m.graph.initializer}
ops = collections.Counter(n.op_type for n in m.graph.node)
print("ops:", dict(ops))
for op in ("MatMulInteger", "ConvInteger", "DynamicQuantizeLSTM"):
    node = next((n for n in m.graph.node if n.op_type == op), None)
    if node is None:
        continue
    print(f"\n{op}: inputs={list(node.input)}")
    for name in node.input:
        if name in inits:
            arr = numpy_helper.to_array(inits[name])
            print(f"   {name}: dtype={arr.dtype} shape={arr.shape}")
float_mm = [n for n in m.graph.node if n.op_type in ("MatMul", "Gemm") and any(i in inits for i in n.input)]
print(f"\nMatMul/Gemm con peso float sin cuantizar: {len(float_mm)}")
for n in float_mm[:5]:
    w = next(i for i in n.input if i in inits)
    print("  ", n.name, numpy_helper.to_array(inits[w]).shape)
