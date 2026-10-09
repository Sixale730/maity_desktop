# P11: variantes de Silero en el lote, sobre el Set Maity v2

**Pregunta.** ¿Alguna versión corregida de Silero puede volver a ser el detector por defecto del lote, en lugar de la compuerta de energía?

Viene de CM-1 (`../2026-10-08_silero_lote/`): Silero tal cual falló porque el lote no portó el piso de energía del vivo (32× más audio en una jornada casi muda) y no ahorra CPU salvo con música.

## Configuraciones

| Tag | Qué es |
|---|---|
| `energy` | Compuerta de energía (default actual, línea base) |
| `silero` | Silero tal cual (lo que falló en CM-1), como referencia |
| `silero_floor` | Silero + el piso del vivo: un chunk con energía media (media de cuadrados) < 2.5e-4 no va a Parakeet (`worker.rs:1097`, `NOISE_ENERGY_THRESHOLD`) |
| `intersect` | Solo lo que marcan los dos: regiones de Silero recortadas a los tramos donde la compuerta de energía también marcó voz |

| `silero_floor_low` | **Agregada el 2026-10-09 a las 15:45, antes de correrla**, tras ver a medias que el piso del vivo (2.5e-4 ≈ −36 dBFS) borra la voz baja (D: 100 % de WER). Silero + piso bajo de **3.2e-6 (≈ −55 dBFS)**: corta el silencio casi digital de las jornadas reales (piso de −110 a −180 dBFS) y el ruido de G1–G3 (−58 a −62 dBFS), y queda ~14 dB debajo de la voz más baja del set (−41 dBFS). Mismos criterios V1–V3 |

`intersect` en el arnés junta las regiones de los dos detectores por canal y las cruza al final. Retiene en memoria el audio con voz del canal: sirve para medir, no es la implementación de producción. Si gana, la versión de producción en streaming es trabajo aparte.

## Criterios (fijados el 2026-10-09, antes de correr)

Una variante pasa a default solo si cumple los tres. Se evalúan contra `energy`.

| | Criterio | Cómo se mide |
|---|---|---|
| V1 | No pierde voz: cubre ≥ 97 % del tiempo con voz de la verdad, en cada categoría A–H del Set v2 | Recall agregado por categoría (suma de las 3 sesiones). La I (FLEURS) y la J se reportan pero no cuentan para V1: la verdad de FLEURS deja silencio dentro de los límites (visto en CM-1) |
| V2 | No empeora el texto: WER(variante) − WER(energía) ≤ +0.5 puntos en el agregado del set, **y** en ninguna categoría el IC 95 % de la diferencia queda entero por encima de cero | Bootstrap pareado por ventanas de 60 s (2000 remuestreos, semilla 20261009): cada palabra de referencia cae en la ventana de su enunciado; cada palabra de la hipótesis, en la ventana de su segmento repartida por tiempo |
| V3 | No cuesta más: CPU propia total (set + jornadas reales) ≤ la de `energy`, y en ninguna jornada real ni sesión G ("cuarto callado") manda más de 2× el audio de `energy` | `proc_cpu_ms` y `voiced_secs` de cada `result_<tag>.json` |

Sin criterio de "palabras retenidas contra la compuerta" (C3 de CM-1): ya se vio que mide cuánto cambia el troceo, no quién acierta.

Normalización de texto: la de P1 (`../2026-10-05_ultra_vs_v3/common.py::normalize`, números a palabras), la misma que usa `../2026-10-08_silero_lote/eval.py`.

Si ninguna variante pasa, el lote se queda con `energy`. Si pasa más de una, gana la de menor CPU total.

## Datos

- **Set Maity v2** (`../datasets/set_maity_v2/`): 3 sesiones por cada tipo A–H (llamada, junta con turnos encimados, silencios largos, voz baja, ruido, música, cuarto callado, micrófono casero), FLEURS como control y una jornada de 45 min.
- **~10 jornadas reales** de la PC de desarrollo, elegidas por actividad de canal y piso de ruido (lista en `jornadas.md`). Solo métricas; el contenido no se escucha ni se reporta.

## Resultado (2026-10-09, terminó 21:15)

**Ninguna variante pasa V1–V3. El lote se queda con `energy`** (ya es el default desde CM-1). CSV: `results_sessions.csv` y `results_categories.csv`.

La corrida se cortó dos veces (la PC se suspendió y Claude Code detuvo el shell) y se reanudó saltando lo terminado. Los tiempos de CPU vienen de tramos distintos de la corrida; sirven para comparar variantes en conjunto, no como cifra fina.

| Variante | Δ WER agregado | CPU total (set + reales) | Falla |
|---|---|---|---|
| `silero` | −0.65 pp | 5528 s (+20 %) | V1 H; V3 CPU; manda 32× en R3 y 6× en R9 |
| `silero_floor` (piso del vivo) | +8.99 pp | 5057 s | Borra la voz baja (D: 100 % de WER, 0 segmentos); B peor |
| `intersect` | +0.06 pp | 5019 s | Hereda las pérdidas de energía (recall D 0.92, E 0.91); V3 CPU |
| `silero_floor_low` (−55 dBFS) | −0.65 pp | 5286 s (+14 %) | V1 H; V3 CPU |
| `energy` (línea base) | — | 4624 s | — |

Silero con piso bajo contra energía, por categoría (Δ WER, IC 95 %): llamada +0.15; junta +1.6 [−2.0, 5.5]; silencios largos −1.0; **voz baja −3.0 [−3.8, −0.04]**; **ruido −7.2 [−6.7, −2.3]**; música −1.3; cuarto callado +1.3; micrófono casero +1.7; FLEURS +0.3; jornada larga +2.3 [−0.3, 4.4].

Lectura:

- **El piso bajo arregla la falla de CM-1.** En R3 (micrófono casi mudo) manda 37 s en lugar de 1773 s, y en R9 115 s en lugar de 459 s (energía: 55 y 76 s). Nunca toca la voz baja del set (mismo WER que Silero tal cual).
- **Silero no ahorra CPU en ningún caso real.** Corre su propio modelo sobre todo el audio; aun con el piso cuesta 14 % más que la compuerta. Para el problema de CPU de las PCs de 16 GB este camino no sirve: el ahorro está en los hilos (hotfix 0.2.64) y en el spike de prioridad.
- **La compuerta de energía pierde voz real** en ruido (recall 0.91, WER 7 pp peor que Silero) y en voz baja (0.93). Confirma P10 desde otro arnés. Si se prioriza calidad sobre CPU, `silero_floor_low` es el candidato; si no, hay que mejorar la compuerta (umbral adaptativo y márgenes), que no cuesta CPU.
- **H (micrófono casero) incumple V1 para todos, incluida `energy` (0.89).** Igual que FLEURS en CM-1: la verdad de Common Voice deja silencio dentro de los límites del enunciado. El criterio se reporta tal como se fijó; para el siguiente experimento hay que recortar mejor esas referencias o excluir H de V1.
- **El piso del vivo (2.5e-4) también borraba la voz baja en la transcripción en vivo** (mismo umbral en `worker.rs:1097`). El vivo está apagado; si se reactiva, revisarlo.
