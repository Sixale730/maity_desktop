---
name: stt-bench
description: Correr, registrar o consultar experimentos de transcripción (STT) de Maity — comparar modelos (Parakeet v3, Ultra, otros), decoders, hilos, cuantizaciones o diarización — sin que los resultados se pierdan. Úsalo cuando el usuario diga "prueba este modelo", "mide el WER", "corre el benchmark", "compara Ultra contra v3", "¿ya probamos X?", "¿dónde quedaron los resultados de…?", o antes de proponer cualquier cambio que altere el texto transcrito.
---

# Banco de pruebas de STT

Existe porque en octubre de 2026 se buscó un experimento ya corrido (Ultra contra v3) y no apareció ni el resultado ni constancia de que se hubiera hecho. Hubo que repetirlo.

## Lo primero, siempre

1. **Lee `docs/BENCHMARKS_STT.md`.** Es el registro único: qué se corrió, qué está pendiente y qué se descartó. Antes de decir "no se ha probado" o de proponer un experimento, búscalo ahí.
2. Si la pregunta es "¿ya probamos X?" y no está en el registro, dilo así: no hay constancia. No lo des por corrido ni por no corrido.

## Reglas que no se negocian

- **Todo experimento deja una fila en `docs/BENCHMARKS_STT.md` el mismo día**, aunque el resultado sea "no concluyente" o "no se pudo correr". Sin fila, no cuenta como hecho.
- **Los resultados crudos van al repo** (CSV dentro de la carpeta del experimento), no solo el resumen. Un número sin su CSV no se puede revisar.
- **Los criterios de decisión se fijan antes de ver resultados** y se escriben en el reporte. No se ajustan después.
- **Sin transcripción de referencia no se habla de calidad.** Comparar dos salidas entre sí dice cuánto difieren, no cuál acierta. La referencia la corrige una persona escuchando el audio, y el borrador nunca sale del modelo que se evalúa.
- **Un cambio que no altera el texto no necesita referencia** (hilos, espera activa, prioridad): basta verificar que los tokens salen idénticos y medir tiempo, CPU y RAM.
- **El audio propio es privado.** En reportes y registros solo van métricas, nunca texto transcrito. Los ejemplos de texto solo pueden venir de datasets públicos.
- **Audio, modelos y entornos no entran a git.** Van en `scripts/stt_bench/data/` y `scripts/stt_bench/models/`, ya ignoradas.
- **Lo medido en una máquina no se traslada a otra sin decirlo.** Calidad medida en la Mac mini vale como ranking; rendimiento (RTF, CPU, RAM, arranque) solo vale medido en Windows x86, y para el piloto, en un portátil de 4 núcleos / 8 hilos y 8 GB.
- **Verifica cada modelo nuevo antes de descargarlo:** ficha oficial, licencia de los pesos (¿uso comercial?), idiomas, interfaz del export. Lo que venga de una nota o de memoria va marcado "sin verificar".
- **Nada de prompts en el repo.** Aquí viven los scripts y el proceso; el prompt de cada corrida se arma a partir de esta skill.

## Dónde está cada cosa

| Qué | Dónde |
|---|---|
| Registro de experimentos, pendientes y decisiones | `docs/BENCHMARKS_STT.md` |
| Scripts y resultados por experimento | `scripts/stt_bench/<fecha>_<tema>/` |
| **Arnés de calidad (WER)**: réplica del camino de LOTE (compuerta, troceo, pico, mel, encoder, decoders actual/TDT, `clean_transcription`), preparación de datos, export de modelos y análisis con bootstrap | `scripts/stt_bench/2026-10-05_ultra_vs_v3/` (ver § Reproducir P1) |
| **Set Maity v1**: dataset fijo con verdad (qué se dijo y dónde hay voz), 7 sesiones estéreo como las graba la app | `scripts/stt_bench/datasets/set_maity_v1/` (README, `build.py`, `manifest.csv`) |
| Arnés en Rust con la MISMA ruta del lote de la app (decoder → detector → `process_region`), corre `energy` y `silero` por sesión; para cambios del detector de voz | test `#[ignore] bench_vad_sobre_sesiones` en `frontend/src-tauri/src/audio/transcription/batch/transcriber.rs` |
| Réplica mínima para hilos/CPU (sin compuerta, decoder TDT con tope 3) | `scripts/stt_bench/2026-10-05_hilos_spinning/pk.py` |
| Investigación de fondo, mediciones del 2026-10-05 y revisión de expertos | `docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md` |
| A/B de julio (DirectML contra CPU) | `docs/AB_PARAKEET_EP_2026-07-20.md` |

## Pasos comunes a cualquier experimento

1. **Escribe la pregunta y el criterio de corte** en una frase cada uno.
2. **Crea la carpeta** `scripts/stt_bench/<fecha>_<tema>/` con su propio venv (`onnxruntime==1.22.*`, la versión que trae `ort` rc.10). En la app Parakeet corre solo en CPU: usa `CPUExecutionProvider` (en Mac, sin CoreML) y la misma configuración de sesión que `frontend/src-tauri/src/audio/transcription/onnx_providers.rs`.
3. **Anota la máquina** (CPU, núcleos físicos y lógicos, RAM) y qué más estaba corriendo.
4. **Guarda el progreso por celda** en disco, para que una interrupción no obligue a empezar de cero.
5. **Guarda** los resultados crudos en CSV dentro de la carpeta del experimento.
6. **Registra** la fila en `docs/BENCHMARKS_STT.md` y, si hubo decisión, en la tabla de decisiones. Si el experimento estaba en "Pendientes", muévelo.
7. **Limpia** el audio temporal y lista los archivos nuevos para que el usuario haga commit.

## Protocolo: comparar un modelo candidato contra el de producción

Es el caso de "¿cambiamos a Ultra?". El de producción es Parakeet TDT 0.6b v3 int8.

**1. Verificar los modelos.**
- Producción: el SHA-256 de `encoder-model.int8.onnx`, `decoder_joint-model.int8.onnx`, `nemo128.onnx` y `vocab.txt` debe coincidir con `frontend/src-tauri/src/parakeet_engine/manifest.rs`. Si no coincide, no es lo que corren los usuarios: detente.
- Candidato: ficha oficial con URL, licencia de los pesos, idiomas, arquitectura, tokenizer. Si el export es de un tercero, dilo y trátalo como no validado.

**2. Misma ruta de código para los dos.** El candidato se exporta al mismo formato que producción (tres archivos ONNX, int8) y pasa por el mismo arnés y el mismo decoder. Si el candidato solo corre en otro runtime (por ejemplo sherpa-onnx), corre también producción en ese runtime: si no, no se sabe si la diferencia es del modelo o del runtime. Si se puede, mide además el candidato sin cuantizar, para saber cuánto se pierde al pasar a int8: las cifras publicadas suelen ser de precisión completa.

**3. Reproducir lo que hace la app.** 16 kHz mono, compuerta de energía y troceo en chunks de 10–30 s (lógica de `audio/transcription/batch/energy_gate.rs` y `chunker.rs`), normalización de pico a −3 dB por chunk, encoder a 2 hilos, decoder y mel a 1 hilo, spinning apagado. Decoder: el actual de `parakeet_engine/model.rs` (avanza 1 frame, tope 10 tokens por frame).

**4. Comprobar el arnés antes de creerle.** Corre producción sobre FLEURS `es_419` y compara contra la cifra publicada del modelo (ver tabla de datos). Si queda lejos, el error está en el arnés o en la normalización, no en el modelo. Arréglalo antes de seguir.

**5. Matriz.** Modelos × datasets × audio {original; recodificado a AAC 64k estéreo con ffmpeg y decodificado de vuelta, como lo guarda la app}. Si un dataset trae frases cortas, arma además un conjunto concatenando frases consecutivas con 0.5 s de silencio hasta 20–30 s y 40–50 s, para ejercitar el troceo.

**6. Métricas por celda.** WER con `jiwer` y una normalización declarada por escrito (minúsculas, sin puntuación, criterio para números); sustituciones, omisiones e inserciones por separado; porcentaje de audios con una palabra repetida 3 o más veces seguidas; número de llamadas al decoder. Para cada diferencia de WER contra producción, intervalo de confianza del 95 % por bootstrap. **Si el intervalo cruza cero, no hay ganador.**

**7. Rendimiento, aparte.** Tiempo, RSS pico y tiempo de carga se anotan, pero en una máquina que no sea Windows x86 van etiquetados "solo referencia". Deja un paquete de verificación (una lista fija de 200 frases con la salida de cada configuración y un script que las repita) para confirmar en Windows que las salidas coinciden.

**8. Veredicto por criterio**, con lo no verificado en una lista aparte.

## Datos para medir calidad en español

**Por defecto se mide con el Set Maity v1** (`scripts/stt_bench/datasets/set_maity_v1/README.md`): CIEMPIESS Test + FLEURS es_419 armados en sesiones de llamada, junta, silencios largos, voz baja, ruido y música, con DEMAND y MUSAN, y la verdad exacta en `truth.json`. Se genera con `build.py` (determinista, verifica el PCM por hash). Un experimento que use otros datos lo justifica en su reporte. Si cambia la construcción, es un set nuevo (v2), no se edita el v1.

Revisado el 2026-10-05. Antes de usar uno, confirma licencia y tamaño en su ficha.

| Dataset | Qué es | Para qué sirve | Licencia | Estado |
|---|---|---|---|---|
| FLEURS `es_419` (test) | Frases leídas, español latinoamericano | Comprobar el arnés: v3 publica 3.45 % y Ultra 2.72 % de WER en español, ambos en precisión completa | CC BY 4.0 | Verificado |
| CIEMPIESS Test (`ciempiess/ciempiess_test`) | Radio mexicana: conversación espontánea entre conductor e invitados, 8 h, acento del centro de México | **El público más parecido a nuestro uso** | CC BY-SA 4.0 | Verificado |
| Common Voice español, subconjunto México | Frases leídas por voluntarios con micrófonos caseros | Variedad de micrófonos y voces | CC0. La fuente oficial (Mozilla Data Collective) pide cuenta y el paquete español pesa 52 GB; P1 usó el espejo `fsicoli/common_voice_17_0` (test: 690 audios con acento México) | Usado en P1 (espejo de terceros) |
| CoVoST-2 español | Derivado de Common Voice | v3 publica 3.41 % | CC0 | Cifra verificada |
| MLS español | Audiolibros | v3 publica 4.39 %. Poco parecido a una junta | CC BY 4.0 | Cifra verificada |
| MUSAN (ruido) mezclado sobre los anteriores | Ruido de fondo a relaciones señal/ruido fijas | Donde Ultra dice mejorar más; se parece a una oficina | CC BY 4.0 (verificado en OpenSLR 17). Espejo rápido: `openslr.elda.org` | Usado en P1 (`noise/`, 930 archivos) |
| TEDx Spanish (OpenSLR 67) | Charlas, mayoría de hablantes mexicanos | Habla espontánea larga | CC BY-NC-ND 4.0: no comercial | De memoria, sin verificar |
| Google LatAm (OpenSLR 71–76) | Frases leídas por país; no incluye México | Acentos de Chile, Colombia, Perú, Venezuela, Argentina | CC BY-SA 4.0 | De memoria, sin verificar |
| Fisher / CALLHOME español | Llamadas telefónicas reales | Lo más parecido a una llamada | LDC, de pago | No evaluado |
| **Set propio** | Llamadas y juntas reales de Maity, corregidas a mano | **El único que decide** | Privado | Pendiente (P2 del registro) |

Descartados como referencia: datasets comerciales cuyas transcripciones salen de otro modelo y solo se verifican por muestreo (por ejemplo `UsergyAI/Global-Conversational-Speech`). Sirven para entrenar, no para medir.

Dos límites que hay que decir en todo reporte:
- No se encontró un dataset público en español de juntas presenciales con varios hablantes y un solo micrófono. Eso solo lo cubre el set propio.
- Un modelo re-entrenado pudo haber visto en su entrenamiento los mismos corpus públicos con los que se le mide. Una mejora en FLEURS o Common Voice puede ser mayor que la que se verá en audio nuestro.

## Reproducir P1 (Ultra contra v3) — el arnés de calidad

Carpeta `scripts/stt_bench/2026-10-05_ultra_vs_v3/`. Corrido en la Mac mini M4; la matriz completa (62 h de audio por modelo int8) tarda ~2 h por modelo con 9 procesos.

```
cd scripts/stt_bench/2026-10-05_ultra_vs_v3
# 1. Entornos (Python 3.12 con uv). El de export lleva NeMo y torch; fija transformers o el
#    resolvedor baja a 4.12 y falla compilando tokenizers.
uv venv --python 3.12 .venv && uv pip install --python .venv/bin/python "onnxruntime==1.22.*" numpy jiwer soundfile psutil safetensors onnx scipy imageio-ffmpeg
uv venv --python 3.12 .venv-export && uv pip install --python .venv-export/bin/python "nemo_toolkit[asr]" "transformers>=4.51,<5" onnx "onnxruntime==1.22.*" safetensors
# 2. Modelos en ../models/: v3_int8_app/ (los 4 archivos del manifest, en el commit pinneado;
#    verificar SHA-256 contra manifest.rs), v3_hf/ (nvidia/parakeet-tdt-0.6b-v3: .nemo y
#    model.safetensors), ultra_hf/ (moondream/parakeet-ultra). Datos en ../data/: fleurs/,
#    ciempiess/, cv17/, musan/ (URLs con commit en la cabecera de prep_data.py y en el reporte).
# 3. Export: mapeo HF->NeMo derivado por igualdad exacta con v3, export NeMo, int8 QUInt8
.venv-export/bin/python export_models.py map
.venv-export/bin/python export_models.py v3 && .venv-export/bin/python export_models.py quant v3
.venv-export/bin/python export_models.py ultra && .venv-export/bin/python export_models.py quant ultra
.venv/bin/python verify_export.py && .venv/bin/python verify_encoder_content.py
# 4. Audio: manifiestos, ruido MUSAN 10/5 dB, AAC 64k por el camino de la app, concatenados
touch ../data/musan/noise_ready      # cuando ../data/musan/musan/noise esté completo
.venv/bin/python prep_data.py
# 5. Arnés primero: v3 int8 en FLEURS sin compuerta debe quedar cerca de 3.45 % (dio 3.56 %)
.venv/bin/python run_cells.py --model v3_int8 --cells fleurs:clean --nogate --workers 9 --enc-threads 1
.venv/bin/python analyze.py          # results/cells.csv
# 6. Matriz completa (reanudable: cada celda deja un .done y cada audio una línea)
./run_all.sh
.venv/bin/python analyze.py          # cells.csv, comparisons.csv, criteria.json, per_audio_*.csv
.venv/bin/python verif_pack.py build # 200 frases fijas con la salida de cada configuración
```

Para un candidato nuevo: añádelo a `MODEL_DIRS` en `common.py`, al par de comparación en `analyze.py` y a `run_all.sh`; los criterios van en un `CRITERIOS.md` nuevo ANTES de correr.

Para confirmar en Windows x86 que las salidas coinciden: copiar la carpeta, los modelos (`models/v3_int8_app`, `models/export/ultra`) y `data/fleurs/test/`, y correr `python verif_pack.py check --model v3_int8` (y `ultra_int8`).

Trampas encontradas:
- **El ffmpeg que bundlea la app en macOS no sirve para decodificar** (no trae `pan` ni el muxer `f32le`). El arnés lo usa solo para codificar AAC y decodifica con `imageio-ffmpeg`.
- Los nombres de inicializadores del ONNX los autogenera torch: compara exports por contenido (`verify_encoder_content.py`), no por nombre.
- Encoder fp32 ~2.4 GB por proceso: máximo 3 procesos en 16 GB.
- Los hilos no cambian los tokens (comprobado), así que se puede paralelizar con procesos de 1 hilo.

## Reproducir las mediciones del 2026-10-05 (hilos y espera activa)

Desde `scripts/stt_bench/2026-10-05_hilos_spinning/`, con un venv que tenga `onnxruntime numpy psutil`:

```
python prep_audio.py <prefijo_de_carpeta_de_grabacion> 300   # recorta 5 min con más habla a clip.wav
python bench_load.py                                          # carga y memoria
python bench_matrix.py                                        # encoder, decoder y pipeline completo
python summarize.py                                           # results_all.csv
```

Los scripts tienen rutas de la máquina donde se escribieron (modelos en `%APPDATA%\com.maity.ai\models\`, grabaciones en `Music\maity-recordings`, ffmpeg en `frontend/src-tauri/binaries/`); ajústalas si corres en otra. El decoder TDT de `pk.py` usa tope 3; para un experimento nuevo vuélvelo parámetro y usa 10.

## Fuentes de las cifras publicadas

- Ultra: https://huggingface.co/moondream/parakeet-ultra
- v3: https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3 y https://arxiv.org/abs/2509.14128
- CIEMPIESS Test: https://huggingface.co/datasets/ciempiess/ciempiess_test
- Common Voice (México): https://mozilladatacollective.com/datasets
