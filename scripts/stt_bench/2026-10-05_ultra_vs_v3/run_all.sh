#!/bin/sh
# Matriz completa de P1 en orden. Cada celda se salta si ya tiene su .done, así que
# se puede volver a lanzar tras una interrupción. Log en ../logs/run_<modelo>.log
cd "$(dirname "$0")"
PY=.venv/bin/python
W=9   # workers x 1 hilo de encoder (los hilos no cambian los tokens, comprobado)
$PY run_cells.py --model v3_int8 --cells all --workers $W --enc-threads 1 >> ../logs/run_v3_int8.log 2>&1
$PY run_cells.py --model ultra_int8 --cells all --workers $W --enc-threads 1 >> ../logs/run_ultra_int8.log 2>&1
# Comprobación de la ruta de export: v3 re-exportado por la misma ruta que Ultra
$PY run_cells.py --model v3_int8_reexp --cells fleurs:clean,ciempiess:clean,cv_mx:clean --workers $W --enc-threads 1 >> ../logs/run_v3_int8_reexp.log 2>&1
$PY run_cells.py --model v3_int8_reexp --cells fleurs:clean --nogate --workers $W --enc-threads 1 >> ../logs/run_v3_int8_reexp.log 2>&1
# Precisión completa (cuánto se pierde al pasar a int8), solo audio limpio original.
# 3 workers: cada encoder fp32 ocupa ~2.4 GB y la Mac tiene 16 GB.
$PY run_cells.py --model ultra_fp32 --cells fleurs:clean,ciempiess:clean,cv_mx:clean --workers 3 --enc-threads 3 >> ../logs/run_ultra_fp32.log 2>&1
$PY run_cells.py --model v3_fp32 --cells fleurs:clean,ciempiess:clean,cv_mx:clean --workers 3 --enc-threads 3 >> ../logs/run_v3_fp32.log 2>&1
$PY run_cells.py --model ultra_int8 --cells fleurs:clean --nogate --workers $W --enc-threads 1 >> ../logs/run_ultra_int8.log 2>&1
$PY run_cells.py --model v3_fp32 --cells fleurs:clean --nogate --workers 3 --enc-threads 3 >> ../logs/run_v3_fp32.log 2>&1
$PY run_cells.py --model ultra_fp32 --cells fleurs:clean --nogate --workers 3 --enc-threads 3 >> ../logs/run_ultra_fp32.log 2>&1
echo ALL_DONE >> ../logs/run_all.log
