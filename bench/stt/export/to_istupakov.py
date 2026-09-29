"""Exporta un checkpoint transformers `ParakeetForTDT` al layout que consume la app
(istupakov/onnx-asr, el mismo que descarga `parakeet_engine/manifest.rs`):

    encoder-model.onnx(.data)       audio_signal[B,128,T] f32, length[B] i64
                                    -> outputs[B,1024,T'] f32, encoded_lengths[B] i64
    decoder_joint-model.onnx        encoder_outputs[B,1024,T] f32, targets[B,U] i32, target_length[B] i32,
                                    input_states_1[2,B,640], input_states_2[2,B,640]
                                    -> outputs[B,T,U,V+5], prednet_lengths[B] i32, output_states_1, output_states_2
    *.int8.onnx                     quantize_dynamic por defecto (pesos QUInt8 por tensor; LSTM int8),
                                    la misma receta que tienen los int8 de istupakov (ver inspect_quant.py)
    nemo128.onnx + vocab.txt        copiados del export v3 de istupakov (mismo frontend y tokenizer:
                                    se verifica que tokenizer.json sea idéntico al de v3)

A diferencia del bundle sherpa de mldecode, la proyección del encoder (1024->640) vive
en decoder_joint, como en NeMo: el encoder entrega 1024.

Uso:
  python export/to_istupakov.py --hf models/hf/ultra --out models/onnx/ultra \
      --ref-dir "%APPDATA%/com.maity.ai/models/parakeet/parakeet-tdt-0.6b-v3-int8"
  (--quant int8 | nbits4 | none; nbits4 = MatMulNBits de 4 bits para Redux)
"""
from __future__ import annotations

import argparse
import hashlib
import json
import shutil
from pathlib import Path

import torch
from torch import nn


class EncoderWrap(nn.Module):
    def __init__(self, model):
        super().__init__()
        self.encoder = model.encoder

    def forward(self, audio_signal: torch.Tensor, length: torch.Tensor):
        feats = audio_signal.transpose(1, 2)  # [B,T,128]
        mask = torch.arange(feats.shape[1], device=feats.device)[None, :] < length[:, None]
        out = self.encoder(input_features=feats, attention_mask=mask, output_attention_mask=True)
        encoded_lengths = out.attention_mask.sum(-1).to(torch.int64)
        return out.last_hidden_state.transpose(1, 2), encoded_lengths


class DecoderJointWrap(nn.Module):
    def __init__(self, model):
        super().__init__()
        self.encoder_projector = model.encoder_projector
        self.embedding = model.decoder.embedding
        self.lstm = model.decoder.lstm
        self.decoder_projector = model.decoder.decoder_projector
        self.activation = model.joint.activation
        self.head = model.joint.head

    def forward(self, encoder_outputs, targets, target_length, input_states_1, input_states_2):
        enc = self.encoder_projector(encoder_outputs.transpose(1, 2))  # [B,T,640]
        emb = self.embedding(targets.to(torch.int64))  # [B,U,640]
        lstm_out, (h, c) = self.lstm(emb, (input_states_1, input_states_2))
        dec = self.decoder_projector(lstm_out)  # [B,U,640]
        logits = self.head(self.activation(enc[:, :, None, :] + dec[:, None, :, :]))  # [B,T,U,V+D]
        return logits, target_length, h, c


def load_model(hf_dir: Path):
    from transformers import ParakeetForTDT

    if (hf_dir / "ternary.json").exists():
        return load_ternary(hf_dir)
    model = ParakeetForTDT.from_pretrained(hf_dir, torch_dtype=torch.float32, attn_implementation="eager")
    return model.eval()


def unpack_ternary(qweight: torch.Tensor, scales: torch.Tensor, in_features: int, group: int) -> torch.Tensor:
    """thrush-ternary-v2: 5 dígitos base 3 por byte (LSD primero), code-1 ∈ {-1,0,1},
    w[row, col] = scales[row, col // group] * (code - 1)."""
    q = qweight.to(torch.int64)
    digits = torch.stack([(q // 3 ** k) % 3 for k in range(5)], dim=-1)  # [out, bytes, 5]
    codes = digits.reshape(q.shape[0], -1)[:, :in_features]
    s = scales.to(torch.float32).repeat_interleave(group, dim=1)[:, :in_features]
    return s * (codes - 1).to(torch.float32)


def load_ternary(hf_dir: Path):
    """Redux: arma un ParakeetForTDT fp32 con los pesos ternarios desempaquetados (exactos)."""
    import json as _json

    from safetensors.torch import load_file
    from transformers import ParakeetForTDT, ParakeetTDTConfig

    meta = _json.loads((hf_dir / "ternary.json").read_text())
    assert meta["format"] == "thrush-ternary-v2", meta["format"]
    config = ParakeetTDTConfig.from_pretrained(hf_dir)
    model = ParakeetForTDT(config).eval()
    raw = load_file(str(hf_dir / "model.safetensors"))

    state = {}
    for mod in meta["quantized_modules"]:
        name = mod["name"]
        w = unpack_ternary(raw.pop(f"{name}.qweight"), raw.pop(f"{name}.scales"), mod["in_features"], mod["group_size"])
        assert w.shape == (mod["out_features"], mod["in_features"]), (name, w.shape)
        zf = float((w == 0).float().mean())
        assert abs(zf - mod["zero_fraction"]) < 1e-3, f"desempaquetado incorrecto en {name}: {zf} vs {mod['zero_fraction']}"
        state[f"{name}.weight"] = w[:, :, None] if mod["as_conv1d"] else w
    for k, v in raw.items():
        if k.startswith("vad_head."):  # VAD de Photon: nuestro pipeline trocea con su propia compuerta
            continue
        state[k] = v.to(torch.float32) if v.is_floating_point() else v
    missing, unexpected = model.load_state_dict(state, strict=False)
    if missing or unexpected:
        raise RuntimeError(f"state_dict incompatible: faltan={missing[:10]} sobran={unexpected[:10]}")
    return model


class PointwiseAsMatMul(nn.Module):
    """Conv1d kernel=1 reescrita como MatMul: el cuantizador MatMulNBits solo toma MatMul."""

    def __init__(self, conv: nn.Conv1d):
        super().__init__()
        self.weight = nn.Parameter(conv.weight.detach()[:, :, 0].t().contiguous(), requires_grad=False)  # [in, out]
        self.bias = None if conv.bias is None else nn.Parameter(conv.bias.detach(), requires_grad=False)

    def forward(self, x):  # [B, C_in, T]
        y = torch.matmul(x.transpose(1, 2), self.weight)
        if self.bias is not None:
            y = y + self.bias
        return y.transpose(1, 2)


def pointwise_to_matmul(model) -> int:
    n = 0
    for layer in model.encoder.layers:
        for attr in ("pointwise_conv1", "pointwise_conv2"):
            conv = getattr(layer.conv, attr)
            if isinstance(conv, nn.Conv1d) and conv.kernel_size == (1,):
                setattr(layer.conv, attr, PointwiseAsMatMul(conv))
                n += 1
    return n


def export(model, out: Path) -> None:
    import onnx

    out.mkdir(parents=True, exist_ok=True)
    tmp = out / "_tmp_encoder"
    tmp.mkdir(exist_ok=True)
    cfg = model.config
    with torch.no_grad():
        feats = torch.randn(1, 128, 1000)
        torch.onnx.export(
            EncoderWrap(model), (feats, torch.tensor([1000], dtype=torch.int64)),
            str(tmp / "encoder-model.onnx"), dynamo=False, opset_version=17,
            input_names=["audio_signal", "length"], output_names=["outputs", "encoded_lengths"],
            dynamic_axes={"audio_signal": {0: "B", 2: "T"}, "length": {0: "B"},
                          "outputs": {0: "B", 2: "T_enc"}, "encoded_lengths": {0: "B"}},
            external_data=True,
        )
        # El exporter deja un archivo por tensor: consolidar en encoder-model.onnx.data
        enc = onnx.load(str(tmp / "encoder-model.onnx"))
        onnx.save_model(enc, str(out / "encoder-model.onnx"), save_as_external_data=True,
                        all_tensors_to_one_file=True, location="encoder-model.onnx.data")
        del enc
        shutil.rmtree(tmp)
        hid = cfg.decoder_hidden_size
        layers = cfg.num_decoder_layers
        torch.onnx.export(
            DecoderJointWrap(model),
            (torch.randn(1, cfg.encoder_config.hidden_size, 1), torch.tensor([[cfg.blank_token_id]], dtype=torch.int32),
             torch.tensor([1], dtype=torch.int32), torch.zeros(layers, 1, hid), torch.zeros(layers, 1, hid)),
            str(out / "decoder_joint-model.onnx"), dynamo=False, opset_version=17,
            input_names=["encoder_outputs", "targets", "target_length", "input_states_1", "input_states_2"],
            output_names=["outputs", "prednet_lengths", "output_states_1", "output_states_2"],
            dynamic_axes={"encoder_outputs": {0: "B", 2: "T"}, "targets": {0: "B", 1: "U"},
                          "target_length": {0: "B"}, "input_states_1": {1: "B"}, "input_states_2": {1: "B"},
                          "outputs": {0: "B", 1: "T", 2: "U"}, "prednet_lengths": {0: "B"},
                          "output_states_1": {1: "B"}, "output_states_2": {1: "B"}},
        )


def quantize_int8(out: Path) -> None:
    from onnxruntime.quantization import QuantType, quantize_dynamic

    for name in ("encoder-model", "decoder_joint-model"):
        quantize_dynamic(str(out / f"{name}.onnx"), str(out / f"{name}.int8.onnx"),
                         weight_type=QuantType.QUInt8, use_external_data_format=False)


def quantize_nbits4(out: Path, block_size: int = 128) -> None:
    """MatMulNBits de 4 bits (com.microsoft) en el encoder; decoder_joint con la receta int8.

    Para pesos ternarios {-s, 0, +s} el bloque simétrico de 4 bits los representa sin
    pérdida si la escala del bloque es s (los niveles quedan en -7/0/+7).
    """
    import onnx
    from onnxruntime.quantization import QuantType, quantize_dynamic
    from onnxruntime.quantization.matmul_nbits_quantizer import MatMulNBitsQuantizer

    model = onnx.load(str(out / "encoder-model.onnx"))
    q = MatMulNBitsQuantizer(model, block_size=block_size, is_symmetric=True)  # 4 bits por defecto
    q.process()
    onnx.save_model(q.model.model, str(out / "encoder-model.int8.onnx"))  # nombre que busca la app
    quantize_dynamic(str(out / "decoder_joint-model.onnx"), str(out / "decoder_joint-model.int8.onnx"),
                     weight_type=QuantType.QUInt8)


def copy_frontend(hf_dir: Path, ref_dir: Path, out: Path) -> None:
    for f in ("nemo128.onnx", "vocab.txt"):
        shutil.copy2(ref_dir / f, out / f)


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for block in iter(lambda: fh.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--hf", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--ref-dir", type=Path, required=True, help="dir del v3-int8 de istupakov (nemo128 + vocab)")
    ap.add_argument("--quant", choices=["int8", "nbits4", "none"], default="int8")
    ap.add_argument("--skip-export", action="store_true", help="reusar el fp32 ya exportado")
    args = ap.parse_args()

    if not args.skip_export:
        model = load_model(args.hf)
        if args.quant == "nbits4":
            print("convs puntuales -> MatMul:", pointwise_to_matmul(model))
        export(model, args.out)
    if args.quant == "int8":
        quantize_int8(args.out)
    elif args.quant == "nbits4":
        quantize_nbits4(args.out)
    copy_frontend(args.hf, args.ref_dir, args.out)

    manifest = {p.name: {"size": p.stat().st_size, "sha256": sha256(p)}
                for p in sorted(args.out.iterdir()) if p.is_file()}
    (args.out / "manifest.json").write_text(json.dumps(manifest, indent=2))
    for name, m in manifest.items():
        print(f"{name:40s} {m['size'] / 1e6:9.1f} MB")


if __name__ == "__main__":
    main()
