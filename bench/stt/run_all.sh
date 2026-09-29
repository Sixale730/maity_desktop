#!/usr/bin/env bash
# Corre todos los sistemas del experimento, de a uno (nunca en paralelo: RTF y RAM se contaminan).
# Uso: bash run_all.sh [--ids data/gold_ids.txt]
set -euo pipefail
cd "$(dirname "$0")"
PY=.venv/Scripts/python.exe
REF="${APPDATA}/com.maity.ai/models/parakeet/parakeet-tdt-0.6b-v3-int8"
EXTRA=("$@")

run() { echo "=== $1"; "$PY" run_model.py --system "$1" "${@:2}" "${EXTRA[@]}" | grep -E '"(load_s|model_peak_mb|rtf|model_bytes)"'; }

run v3-int8        --model-dir "$REF"
run v3-hf-int8     --model-dir models/onnx/v3-hf
run ultra-int8     --model-dir models/onnx/ultra
run redux-nbits4   --model-dir models/onnx/redux
run v3-int8-tdt    --model-dir "$REF"               --decoder tdt
run ultra-int8-tdt --model-dir models/onnx/ultra    --decoder tdt
run redux-fp32     --model-dir models/onnx/redux    --fp32
