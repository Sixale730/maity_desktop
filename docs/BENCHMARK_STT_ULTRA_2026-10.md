# P1 — Parakeet Ultra contra v3 int8 (octubre 2026)

Corrido el 2026-10-05 y el 2026-10-06 en la Mac mini M4 (10 núcleos: 4 de rendimiento y 6 de eficiencia, 16 GB). ONNX Runtime 1.22.1, CPU, sin CoreML. Mientras corría no había otra carga pesada en la máquina. Scripts y CSV crudos: `scripts/stt_bench/2026-10-05_ultra_vs_v3/`. Proceso: skill `/stt-bench` § Protocolo.

## Veredicto

| Criterio (fijado antes de correr, `CRITERIOS.md`) | Resultado | ¿Cumple? |
|---|---|---|
| Arnés: v3 int8 sobre FLEURS es_419, sin compuerta, entre 2.45 y 4.45 % | **3.56 %** (v3 fp32: 3.46 %; NVIDIA publica 3.45 %) | Sí |
| Ultra 1: mejora ≥ 10 % relativo en limpio (original y AAC, 3 conjuntos con igual peso), IC 95 % sin cruzar cero | **−10.15 %**, IC [−12.46, −7.69] | **Sí, por 0.15 puntos** |
| Ultra 2: no empeora con ruido en ninguna de las 12 celdas | 0 celdas peores. Mejora o empata en todas | Sí |
| TDT 1: no empeora el WER en ninguna celda (v3 int8) | Peor con IC fuera de cero en 4 celdas de FLEURS (+2.6 a +5.8 % relativo) | **No** |
| TDT 2: reduce repeticiones | Audios con una palabra repetida 3 o más veces: 2.81 % → 1.13 % | Sí |

**Ultra pasa a la siguiente etapa (P2 con set propio y P3 de RAM y arranque en Windows), por el margen más chico posible y con tres salvedades:**

1. **En CIEMPIESS no mejora.** Es el conjunto más parecido a nuestro uso: radio mexicana, habla espontánea. En limpio da +0.5 %, IC [−2.1, +3.0], y en AAC +0.9 %, IC [−1.5, +3.3]. Solo gana con ruido a 5 dB (−3.0 % y −5.7 %). La mejora del agregado viene de FLEURS (−20.6 %) y Common Voice México (−14.0 %), que son frases leídas. `CRITERIOS.md` pedía decirlo explícitamente si pasaba esto.
2. **Buena parte de la ventaja es que Ultra aguanta mejor el int8, no que el modelo sea mejor.** En precisión completa, Ultra contra v3 da −5.3 % en FLEURS, IC [−19.0, +9.9], y −5.4 % en Common Voice México, IC [−14.3, +3.5]: ninguno sale de cero. En CIEMPIESS da −6.9 %, IC [−10.7, −3.1]. Sin compuerta, en FLEURS fp32, empatan: 3.46 % contra 3.47 %. Al pasar a int8, v3 pierde mucho más que Ultra en Common Voice México (+49 % contra +34 %) y en FLEURS (+19 % contra −4 %, este último sin salir de cero).
3. **Ultra repite más en CIEMPIESS.** Audios con una palabra 3 o más veces seguidas en la salida cruda: 7.6 % → 10.4 %. En los concatenados de 40–50 s: 12 % → 29 %. Las referencias traen 4.9 % de audios así (disfluencias reales del habla), así que no todo es error. `clean_transcription` las recorta a 2 en lo que ve el usuario.

**El decoder TDT no se recomienda para v3:** reduce repeticiones, pero empeora FLEURS. Con Ultra sí mejoraría (CIEMPIESS −2.4 %, IC [−3.4, −1.3], sin ninguna celda peor), pero el criterio se fijó sobre v3 y no se reinterpreta. Si Ultra pasa P2, conviene volver a probar TDT ahí.

## Qué se comparó

| Configuración | Origen | Notas |
|---|---|---|
| `v3_int8` | Producción: `istupakov/parakeet-tdt-0.6b-v3-onnx@8f23f0c` | SHA-256 de los 4 archivos coinciden con `parakeet_engine/manifest.rs` |
| `ultra_int8` | `moondream/parakeet-ultra@73175eb`, exportado aquí | Misma ruta que el int8 de producción (abajo) |
| `ultra_fp32` | El mismo export, sin cuantizar | Los pesos vienen en FP16 (356 de 729 tensores), así que es FP16 pasado a FP32 |
| `v3_int8_reexp` | v3 re-exportado por la misma ruta que Ultra | Control de la ruta |
| `v3_fp32` | El mismo export de v3, sin cuantizar | Cuánto pierde v3 al cuantizar |
| decoder `actual` / `tdt` | `actual` = `parakeet_engine/model.rs` (avanza 1 frame, tope 10). `tdt` = salto por duración, tope 10 | Los dos sobre la misma salida del encoder |

### Export de Ultra (validado)

- **Ficha verificada** (2026-10-05): CC BY 4.0 (uso comercial con atribución), 25 idiomas, "post-trained" de v3, misma arquitectura y mismo tokenizer. Se comprobó en los archivos: `config.json` y `tokenizer.json` son idénticos byte a byte a los de `nvidia/parakeet-tdt-0.6b-v3@541d1f9`. El safetensors tiene las mismas 723 claves que el de v3 más 6 de `vad_head`, la cabeza de VAD que usa Photon para segmentar; se descartan porque nuestro troceo ya hace ese trabajo.
- **Mapeo HF → NeMo derivado, no escrito a mano.** Se emparejó el safetensors HF de v3 con el `state_dict` del `.nemo` de v3 por igualdad exacta de tensores: 723 de 723. Solo quedan fuera el banco de filtros y la ventana del preprocesador, que en la app viven en `nemo128.onnx`. Ese mapeo se aplicó a Ultra. Ultra difiere de v3 en 651 de 723 tensores (cambio relativo mediano 0.4 %).
- **Ruta:** NeMo 3.0.0 `model.export()` → `quantize_dynamic(weight_type=QUInt8)`. Es la receta del README de istupakov; los pesos `UINT8` y los ops `ConvInteger`/`MatMulInteger`/`DynamicQuantizeLSTM` del int8 de producción la confirman.
- **Control de la ruta:**
  - Decoder int8 re-exportado: 29 de 29 inicializadores idénticos byte a byte al de producción.
  - Encoder: 1204 de 1229 inicializadores idénticos por contenido, incluidos todos los pesos cuantizados. Difieren 25 vectores float y el grafo tiene más nodos de forma, porque las versiones de NeMo y torch son otras.
  - En WER, `v3_int8_reexp` contra producción: +0.04 % en CIEMPIESS, +0.8 % en Common Voice México, +3.6 % en FLEURS y +1.2 % en FLEURS sin compuerta. Ningún IC sale de cero.
  - La ruta es equivalente dentro del ruido de medición. Su sesgo, si lo hay, va contra Ultra.

## Datos

| Conjunto | Qué es | Audios | Horas |
|---|---|---|---|
| FLEURS es_419 test (`google/fleurs@70bb2e8`) | Frases leídas, español latinoamericano | 908 | 3.09 |
| CIEMPIESS Test (`ciempiess/ciempiess_test@c134fff`) | Radio mexicana espontánea. **Uno de cada dos audios** (en orden de id) para que la matriz cupiera | 1779 de 3558 | 4.07 |
| Common Voice 17.0 es test, acento México | **Espejo de terceros** `fsicoli/common_voice_17_0@8262c16` (CC0). Mozilla Data Collective exige cuenta (401) y el paquete en español pesa 52 GB | 690 | 1.15 |
| `*_c25` / `*_c45` | Frases consecutivas, bordes recortados, unidas con 0.5 s de silencio hasta 20–30 s y 40–50 s. CIEMPIESS con tope de 150 y 100 grupos | 72–150 por conjunto | 0.9–1.2 |

Condiciones:
- **Limpio.**
- **Ruido MUSAN** (`noise/`, 930 archivos, CC BY 4.0 verificada en OpenSLR) a 10 y 5 dB de SNR, medida sobre el audio entero. Mismo archivo y offset de ruido para las dos SNR.
- **AAC 64k:** cada condición, otra vez por el camino de guardado de la app. Estéreo con L = audio de prueba y R = el siguiente audio del conjunto (un canal de interlocutor con voz), 48 kHz, `-c:a aac -b:a 64k -profile:a aac_low`. Se codificó con el ffmpeg que bundlea la app en macOS (8.1.2) y se decodificó como `batch/decoder.rs`: `pan=mono|c0=c0`, 16 kHz.
- Los concatenados solo van limpio y AAC.

Camino de la app replicado en Python (`common.py`):
- Compuerta de energía de `energy_gate.rs` (DC + high-pass por bloque; las regiones salen filtradas) y troceo de `chunker.rs`. La réplica reproduce los casos de sus tests de Rust.
- Pico a −3 dB por chunk.
- mel `nemo128.onnx`, encoder y decoder; `decode_tokens` y `clean_transcription`. Los chunks se unen con espacio.
- ORT como en `onnx_providers.rs`: sin arena, sin memory pattern, Level3, secuencial, spinning apagado. Encoder a 1 hilo por proceso; los tokens son idénticos con 1 y 2 hilos (40 de 40 comprobados).

**Normalización** (igual para referencia e hipótesis): NFC, minúsculas, `%` → "por ciento", números a palabras en español, sin puntuación, con acentos. WER con `jiwer` sobre la salida que ve el usuario (después de `clean_transcription`). Repeticiones: palabra 3 o más veces seguidas en la salida cruda del decoder.

## Resultados (decoder actual, camino de la app)

WER en %. Δ rel = (Ultra − v3) / v3, con IC 95 % por bootstrap pareado (2000 remuestreos).

| Conjunto | Condición | v3 int8 | Ultra int8 | Δ rel | IC 95 % |
|---|---|---|---|---|---|
| FLEURS | limpio | 4.26 | 3.38 | −20.6 % | [−29.1, −11.3] |
| FLEURS | limpio AAC | 4.22 | 3.69 | −12.6 % | [−17.6, −7.3] |
| FLEURS | 10 dB | 4.56 | 4.05 | −11.1 % | [−14.9, −7.1] |
| FLEURS | 5 dB | 6.05 | 5.03 | −16.8 % | [−21.5, −12.0] |
| FLEURS | 5 dB AAC | 6.92 | 5.84 | −15.6 % | [−19.5, −11.4] |
| CIEMPIESS | limpio | 10.63 | 10.69 | +0.5 % | [−2.1, +3.0] |
| CIEMPIESS | limpio AAC | 10.98 | 11.07 | +0.9 % | [−1.5, +3.3] |
| CIEMPIESS | 10 dB | 13.15 | 13.10 | −0.4 % | [−2.5, +1.7] |
| CIEMPIESS | 5 dB | 15.90 | 15.42 | −3.0 % | [−4.7, −1.4] |
| CIEMPIESS | 5 dB AAC | 18.18 | 17.14 | −5.7 % | [−7.5, −3.7] |
| CV México | limpio | 7.56 | 6.50 | −14.0 % | [−20.7, −7.6] |
| CV México | limpio AAC | 8.36 | 7.10 | −15.1 % | [−22.0, −7.7] |
| CV México | 10 dB | 11.90 | 9.46 | −20.5 % | [−26.2, −14.6] |
| CV México | 5 dB AAC | 19.29 | 15.75 | −18.4 % | [−23.1, −13.6] |
| CIEMPIESS 20–30 s | limpio | 12.08 | 11.01 | −8.8 % | [−20.5, +1.9] |
| CIEMPIESS 40–50 s | limpio AAC | 12.52 | 11.15 | −10.9 % | [−18.4, −3.7] |
| CV México 20–30 s | limpio | 8.99 | 6.22 | −30.8 % | [−43.0, −18.8] |
| FLEURS 40–50 s | limpio | 3.77 | 3.11 | −17.4 % | [−31.1, −5.2] |

Las 74 celdas, con sustituciones, omisiones e inserciones por separado, están en `results/cells.csv`; todas las comparaciones, en `results/comparisons.csv`.

Desglose en CIEMPIESS limpio:

| | Sustituciones | Omisiones | Inserciones |
|---|---|---|---|
| v3 int8 | 5.6 % | 4.3 % | 0.7 % |
| Ultra int8 | 4.7 % | 5.0 % | 0.9 % |

Ultra sustituye menos y omite más. Hipótesis sin verificar: Ultra omite más disfluencias ("e", "este", repeticiones), que las referencias de CIEMPIESS sí transcriben. Si es así, para nuestro uso puede no ser peor; solo el set propio (P2) lo dice.

### Cuantización (audio limpio, con compuerta)

| | FLEURS | CIEMPIESS | CV México |
|---|---|---|---|
| v3 fp32 → v3 int8 (re-export) | 3.70 → 4.41 (+19 %) | 11.13 → 10.64 (−4 %) | 5.12 → 7.62 (**+49 %**) |
| Ultra fp32 → Ultra int8 | 3.51 → 3.38 (−4 %, IC cruza 0) | 10.36 → 10.69 (+3 %) | 4.85 → 6.50 (**+34 %**) |

En fp32, Ultra sobre v3: FLEURS −5.3 % [−19.0, +9.9]; CIEMPIESS −6.9 % [−10.7, −3.1]; CV México −5.4 % [−14.3, +3.5]. FLEURS sin compuerta: 3.46 contra 3.47.

### Compuerta de energía

FLEURS limpio con v3 int8 pasa de 3.56 % sin compuerta a 4.26 % con compuerta (+20 % relativo, casi todo en omisiones y sustituciones). Con v3 fp32, de 3.46 a 3.70. Con Ultra int8, de 3.32 a 3.38.

### Decoder TDT (tope 10)

| | v3 int8 | Ultra int8 |
|---|---|---|
| Llamadas al decoder por segundo de audio (CIEMPIESS limpio) | 17.8 → 7.0 | 17.9 → 6.4 |
| Audios con 3+ repeticiones, todas las celdas | 2.8 % → 1.1 % | menos en todas las celdas |
| WER | FLEURS peor en 4 celdas (+2.6 a +5.8 %), CIEMPIESS −1.0 % en limpio, resto empata | Mejor o empate en todas; CIEMPIESS −2.4 %, FLEURS −5.5 % |

### Rendimiento (solo referencia: Mac mini ARM, no Windows x86)

- Tiempo de encoder por segundo de audio, 1 hilo con 9 procesos a la vez: v3 int8 0.26–0.30 s; Ultra int8 0.26–0.31 s. Iguales.
- Los int8 pesan lo mismo: 652 MB el encoder y 18 MB el decoder.
- RAM y tiempo de arranque: no medidos (P3).

## No verificado

- RAM pico y tiempo de carga de Ultra (P3, Windows x86).
- Que las salidas coincidan en Windows x86. Hay paquete de verificación: `results/verif_200.jsonl` (200 frases de FLEURS con la salida de las 4 configuraciones) + `verif_pack.py check --model v3_int8|ultra_int8`.
- La réplica de compuerta y troceo en Python no es bit-exacta con Rust (f64 contra f32 en el filtro). Los casos de los tests de Rust coinciden; no se comparó contra la app con el mismo audio.
- Que el preprocesador de Ultra sea el de v3. La ficha dice "same architecture" y el config dice 128 mels; no hay `processor_config.json` en el repo de Ultra.
- Con qué datos se re-entrenó Ultra. La ficha dice que usó la mitad de MUSAN que no evalúa, y no dice cuál es; nuestro ruido sale de todo `noise/`. Puede haber visto parte de estos ruidos y de FLEURS o Common Voice.
- Common Voice salió de un espejo de terceros, no de Mozilla Data Collective.
- Si la diferencia de omisiones en CIEMPIESS son disfluencias (hipótesis de arriba).

## Límites

- No hay dataset público en español de juntas presenciales con varios hablantes y un solo micrófono. Eso solo lo cubre el set propio (P2), que es el que decide.
- Un modelo re-entrenado pudo haber visto estos corpus públicos. La mejora en FLEURS y Common Voice puede ser mayor que la que se verá en audio nuestro, y CIEMPIESS ya apunta en esa dirección.
- La mitad de CIEMPIESS, no el conjunto entero.

## Hallazgos laterales

1. **El ffmpeg bundleado de macOS no puede decodificar para el lote.** `frontend/scripts/build-ffmpeg-macos.sh` habilita solo el muxer `mp4` y los filtros `abuffer,abuffersink,anull,aformat,aresample`. `batch/decoder.rs` pide `-af pan=mono|c0=c0 -f f32le`, y el binario responde `Requested output format 'f32le' is not known` (comprobado con `binaries/ffmpeg-aarch64-apple-darwin`). Si macOS usa el lote (desde 2026-09-29 todas las grabaciones van por lote), la transcripción en macOS fallaría al decodificar. **No verificado en la app.** No se tocó `frontend/`.
2. **int8 le cuesta mucho a v3 en audio corto de micrófono casero:** Common Voice México 5.1 % → 7.6 %. Vale un experimento propio de cuantización (pesos por canal, excluir capas, `QInt8`), independiente de Ultra.
3. **La compuerta le cuesta a v3 int8 un 20 % relativo en FLEURS.** Vale revisar con audio propio si la compuerta corta inicios o finales de palabra.

## Lo que sigue

| Paso | Qué | Dónde | Decide |
|---|---|---|---|
| 1 | Confirmar en la app el fallo del ffmpeg de macOS en el lote (hallazgo lateral 1) y, si se confirma, ampliar la receta de `build-ffmpeg-macos.sh` | Mac con sesión | Si la transcripción por lote funciona en macOS |
| 2 | **P3:** RAM pico y tiempo de carga de Ultra int8 contra v3 int8, más `verif_pack.py check --model v3_int8` y `--model ultra_int8` | PC Windows x86 (idealmente la del piloto: 4 núcleos / 8 hilos, 8 GB) | La segunda mitad del criterio de corte |
| 3 | **P2:** set propio, 30–45 min para empezar, referencias corregidas a mano. Configuraciones: v3 int8 y Ultra int8, cada una con decoder actual y TDT. Criterios nuevos en un `CRITERIOS.md` antes de correr | Mac mini con el arnés de P1 (añadir el cargador del set a `prep_data.py`) | Si se cambia el modelo de producción y si se porta TDT |
| 4 | **P9:** int8 alternativo de v3 (pesos por canal, `QInt8`, excluir capas) para recuperar lo que se pierde en audio corto | Mac mini (WER) + Windows (RAM y tiempo) | Si hay un int8 mejor sin crecer en RAM |
| 5 | **P10:** revisar si la compuerta corta inicios o finales de palabra (prepad/hangover) | Réplica de `common.py` con audio propio | Ajuste de la compuerta |

Si Ultra pasa P2 y P3, el cambio en la app es solo de pesos: un manifiesto nuevo en `parakeet_engine/manifest.rs` con el export de esta carpeta, que habría que alojar en un repo propio con commit pinneado y SHA-256. El mel, el vocab y el código se quedan igual.
