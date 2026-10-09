# CM-1: Silero contra la compuerta de energía en el lote

**Pregunta.** ¿El detector Silero del lote (`batch/silero_gate.rs`, default de 0.2.64) manda a Parakeet bastante menos audio que la compuerta de energía sin perder voz ni palabras?

**Corte.** Si Silero falla C1, C2 o C3 en cualquier sesión, el default compilado `vad` pasa a `energy` antes del release (`fix(lote): vad default energy tras medición`). Si solo falla C4, Silero no da el ahorro esperado y se reporta, pero no se revierte por eso.

## Criterios (fijados el 2026-10-08, antes de correr)

Amplían el CM-1 de `docs/specs/hotfix-0264-lote/spec.md` (C3 y C4 son los originales) con la verdad del Set Maity v1, por decisión de Julio del mismo día.

| | Criterio | Dónde aplica |
|---|---|---|
| C1 | Silero cubre ≥ 97 % del tiempo con voz de la verdad | Cada sesión del set |
| C2 | WER(Silero) − WER(energía) ≤ 0.5 puntos | Cada sesión del set |
| C3 | Palabras retenidas ≥ 97 %: palabras del texto de Silero presentes en el de energía (multiconjunto, normalizado), sobre las palabras del de energía | Cada sesión del set y cada jornada real |
| C4 | `voiced_secs(silero) ≤ 0.5 × voiced_secs(energía)` | Jornadas reales, S03 y S06 (las que tienen mucho audio sin voz) |

Normalización para WER y retención: minúsculas, NFC, puntuación Unicode a espacio, espacios colapsados. Sin conversión de números: un "15" contra "quince" cuenta igual para los dos detectores, y el criterio es la diferencia.

## Datos

- **Set Maity v1** (`scripts/stt_bench/datasets/set_maity_v1/`): 7 sesiones, ~55 min, con verdad.
- **3 jornadas reales** de la PC de desarrollo, sin referencia, elegidas por actividad de canal (el contenido no se escuchó ni se reporta):
  - R1_sistema_llamada: 19 min; micrófono activo 6 % del tiempo y sistema 19 %.
  - R2_reunion_presencial: 13 min; micrófono activo 73 %, sistema en silencio.
  - R3_silencios_largos: 59 min; micrófono activo 1 %, sistema en silencio.

## Cómo se corrió

Misma ruta de código que la app: el test `#[ignore] bench_vad_sobre_sesiones` de `frontend/src-tauri/src/audio/transcription/batch/transcriber.rs` usa `ChannelDecoder` → `make_gate` → `process_region` (troceo, normalización de pico, Parakeet int8, anti-alucinación, `enhance` y correcciones). Solo cambia que el motor se carga directo de la carpeta de modelos y que guarda también las regiones que el detector mandó a Parakeet.

```
cd frontend/src-tauri
MAITY_BENCH_SET=<carpeta con sesiones> MAITY_BENCH_MODELS=%APPDATA%/com.maity.ai/models \
MAITY_BENCH_FFMPEG=<ffmpeg bundleado> cargo test --lib bench_vad_sobre_sesiones -- --ignored --nocapture
python scripts/stt_bench/2026-10-08_silero_lote/eval.py scripts/stt_bench/data/set_maity_v1 scripts/stt_bench/data/real
```

`eval.py` escribe `results.csv` en esta carpeta (solo métricas).

## Máquina

Ryzen 5 5600H, 6 núcleos / 12 hilos, 15 GB, Windows 11. Build de tests en debug de Cargo: los tiempos de pared y CPU sirven para comparar los dos detectores entre sí, no como cifra de producción.

## Resultado (2026-10-08)

**Silero falla CM-1 en las 10 de 10 sesiones. Decisión: el default compilado `vad` vuelve a `energy`** (`remote_config.rs`), como fijaba el corte. Silero queda disponible como opción remota (`"vad":"silero"` en `desktop_batch_tuning`). CSV completo en `results.csv`.

| Sesión | Voz verdad (s) | Audio a Parakeet energía / Silero (s) | Recall energía / Silero | WER energía / Silero | CPU energía / Silero (s) | Falla |
|---|---|---|---|---|---|---|
| S01 llamada | 431 | 452 / 462 | 1.000 / 0.993 | 9.9 % / 12.3 % | 94 / 90 | C2 (+2.4 pp), C3 |
| S02 junta presencial | 435 | 464 / 472 | 0.995 / 0.993 | 35.5 % / 35.7 % | 83 / 94 | C3 |
| S03 silencios largos | 102 | 114 / 113 | 1.000 / 0.991 | 14.9 % / 20.6 % | 27 / 36 | C2 (+5.7 pp), C3, C4 (0.99) |
| S04 voz baja | 276 | 279 / 311 | 0.964 / 0.996 | 15.0 % / 13.3 % | 49 / 59 | C3 (0.968) |
| S05 oficina ruidosa | 426 | 366 / 474 | 0.826 / 0.992 | 37.2 % / 23.2 % | 71 / 116 | C3 |
| S06 música de fondo | 283 | 746 / 381 | 1.000 / 0.995 | 23.4 % / 17.6 % | 147 / 78 | C3, C4 (0.51) |
| S07 lectura FLEURS | 474 | 443 / 457 | 0.911 / 0.916 | 6.6 % / 5.3 % | 76 / 86 | C1 (0.916) |
| R1 real, sistema activo | — | 355 / 325 | — | — | 73 / 79 | C3 (0.949), C4 (0.92) |
| R2 real, reunión | — | 747 / 758 | — | — | 132 / 145 | C3 (0.867), C4 (1.02) |
| R3 real, casi silencio (59 min) | — | **55 / 1 773** | — | — | **22 / 372** | C3 (0.267), C4 (**32×**) |

Lectura:

- **No hay ahorro de CPU salvo con música.** En las jornadas reales y en 5 de 7 sesiones Silero manda a Parakeet lo mismo o más que la compuerta de energía, y gasta más CPU (Silero corre su propio ONNX cada 30 ms). Solo con música del sistema (S06) manda la mitad. La hipótesis "la compuerta marca 4–8× de más" no se reproduce fuera de la música. Ojo: 1.8 s de voz por segundo en una llamada no prueba exceso por sí solo, porque `voiced_secs` suma los dos canales.
- **R3 es un defecto, no un ajuste fino.** En un micrófono casi mudo (99 % del tiempo bajo −40 dB) Silero marcó 30 min como voz y Parakeet sacó 4 palabras. En vivo, detrás de Silero había un piso de energía (`worker.rs:1097`, `NOISE_ENERGY_THRESHOLD = 2.5e-4`) que el lote no portó. Silero no mira el volumen y en un cuarto callado se engancha con el ruido de fondo.
- **Calidad mixta.** Silero gana WER con ruido de cafetería (−14 pp, la compuerta pierde 17 % de la voz real), música (−5.8 pp), voz baja y lectura; pierde en llamada (+2.4 pp) y silencios largos (+5.7 pp, sobre todo por omisiones: 48 contra 29 palabras).
- **C3 resultó un criterio malo.** Falla incluso donde Silero tiene mejor WER contra la verdad: comparar contra el texto de la compuerta mide cuánto cambia el troceo, no quién acierta. Se reporta porque estaba fijado; para el próximo experimento con verdad, sobra.
- **C1 en S07 falla igual para los dos detectores** (0.911 / 0.916): es la verdad de FLEURS (el recorte a −35 dB deja silencio dentro de los límites), no Silero.

**Contraste con P1 (re-evaluación con la normalización de `2026-10-05_ultra_vs_v3/common.py`, números a palabras; es la que usa `eval.py` desde ahora, `MAITY_EVAL_NORM=cm1` reproduce la original):** S07 da 4.1 % con la compuerta de energía, y P1 midió 4.22–4.26 % en FLEURS con compuerta. El arnés en Rust y la réplica en Python de la Mac coinciden. Con esa normalización, en S07 Silero y energía empatan (4.1 % los dos): la ventaja de Silero en lectura era ruido de números. El resto de las conclusiones no cambia (S01 +2.1 pp, S03 +5.7 pp, S05 −14 pp, S06 −5 pp).

**Lo que el set no detectó:** el fallo de R3 (micrófono casi mudo) no aparece en ninguna sesión sintética. S03 tiene ruido de oficina a −38 dBFS, mucho más fuerte que el piso de un cuarto callado. El set v2 debe incluir ese caso.

Qué haría falta para volver a proponer Silero (experimento nuevo, con estos mismos datos): Silero + el piso de energía del vivo, o la intersección Silero ∩ energía (corta música y ruido tenue a la vez). Se mide contra este mismo set y estas 3 jornadas.
