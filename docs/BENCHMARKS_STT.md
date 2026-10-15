# Registro de experimentos de transcripción (STT)

Índice único de todo lo que se ha medido, planeado o descartado sobre los motores de transcripción. Existe porque en octubre de 2026 se buscó un experimento (Ultra contra v3 con FLEURS) y no apareció ni su resultado ni constancia de si se había corrido.

**Regla:** todo experimento de STT, se corra donde se corra, deja una fila aquí el mismo día, aunque el resultado sea "no concluyente" o "no se pudo correr". El procedimiento está en la skill `/stt-bench` (`.claude/skills/stt-bench/SKILL.md`).

## Experimentos corridos

| Fecha | Pregunta | Datos | Máquina | Resultado | Dónde está |
|---|---|---|---|---|---|
| 2026-10-15 | ¿La diarización aguanta 60/90 min y cabe en 8 GiB? | AMI ES2005a–d concatenadas (4 voces, inglés), 3600 s y 5400 s, con RTTM | Ryzen 5 5600H, 16 GiB (3,2–4,4 libres), sherpa 1.13.8 CPU 2 hilos, umbral 0,7 | **No.** 60 min: RTF 0,279, pico 2,9 GiB en el clustering, 130 grupos / 4, DER 51,29%. 90 min con tope de 4 GiB: cae (`0xC0000409`) tras 25 min de trabajo; la app lo reintenta como `helper_failed`. Falta ventaneo o límite de duración | [DIARIZACION_LOCAL.md](DIARIZACION_LOCAL.md) § Stress; [mediciones](../diarization-helper/stress-measurement.json) |
| 2026-10-14 | Corregir fallo nativo y ajustar diarización | 12 ejecuciones: muestra 30 s, AMI 0–120 s para ajuste; AMI 120–240 s reservado (misma reunión) | Ryzen 5 5600H, Windows x64, sherpa 1.13.8 / ORT 1.28.2 CPU | **Aplicado: ERes2Net, 2 hilos, umbral 0,7.** DER 22,07→13,58%, 29,62→21,94% y reservado 45,33→24,86%. Los casos de un grupo/umbral 0,8 ya no fallan. Sigue fragmentación; español pendiente. WeSpeaker a umbrales no calibrados no se adopta | [DIARIZACION_LOCAL.md](DIARIZACION_LOCAL.md); [mediciones](../diarization-helper/tuning-measurement.json) |
| 2026-10-14 | Diarización sherpa: velocidad y fragmentación de hablantes | Podcast sin referencia; muestra pyannote 30 s (2 voces) y AMI ES2005a 0–120 s (4 voces), con RTTM | Ryzen 5 5600H, Windows x64, sherpa 1.12.15 / ORT 1.17.1 CPU | Podcast: 2 hilos bajan 97,21 a 66,81 s con turnos idénticos. DER actual en referencias: 22,07% y 29,62%. Forzar el conteo mejora AMI pero empeora la muestra. Umbral 0,8 provoca fallo nativo en muestra corta; defecto upstream TopkIndex identificado. Defaults sin cambios | [DIARIZACION_LOCAL.md](DIARIZACION_LOCAL.md), secciones de experimentos y referencias públicas; reportes locales ignorados en `target/diarization-tuning/` |
| 2026-07-20 | ¿Parakeet int8 va mejor en DirectML o en CPU? | Un video de 3 min en español reproducido por bocinas; diff manual de 9 fragmentos | PC con RTX 3050 4 GB | CPU 2.3× más rápido (RTF 0.39 contra 0.95). Precisión: empate. Decisión: Parakeet en CPU | [AB_PARAKEET_EP_2026-07-20.md](AB_PARAKEET_EP_2026-07-20.md) |
| 2026-09-10 | ¿El lote aguanta una jornada completa? | 9 segmentos de una jornada real; el contenido fueron podcasts | PC de desarrollo | 9 de 9 segmentos procesados, RTF ≤ 0.18. **No sirve para WER** | [PLAN_MIGRACION_LOTE.md](PLAN_MIGRACION_LOTE.md) |
| 2026-10-05 | ¿Cuánto CPU, tiempo y RAM cuesta cada configuración de hilos, espera activa y decoder? | Ventana de 5 min del canal del micrófono de una grabación real. **Sin transcripción de referencia** | Ryzen 5 5600H, 6 núcleos / 12 hilos, 15 GB, ONNX Runtime 1.22.1 | Config actual: 408 % de CPU. Encoder 2 hilos + sesiones chicas 1 hilo + spinning apagado: −47 % de CPU, +33 % de tiempo, tokens idénticos. RAM: 67 → 740 → 865 → 76 MB. Decoder TDT (tope 3): 2× menos llamadas, 96–98 % de palabras iguales | [INVESTIGACION_PARAKEET_HANDY_MEETILY.md](INVESTIGACION_PARAKEET_HANDY_MEETILY.md) §7; scripts y CSV en `scripts/stt_bench/2026-10-05_hilos_spinning/` |
| 2026-10-05/06 | **P1: ¿Cambiamos a Ultra?** Ultra int8 contra v3 int8 (más fp32 de los dos, v3 re-exportado como control y decoder TDT tope 10) | FLEURS es_419 test (908), CIEMPIESS Test (mitad: 1779), Common Voice 17 es México (690, espejo de terceros); limpio y MUSAN 10/5 dB; concatenados 20–30 s y 40–50 s; todo también por AAC 64k | Mac mini M4, 10 núcleos (4P+6E), 16 GB, ONNX Runtime 1.22.1 CPU | Arnés OK (v3 int8 FLEURS sin compuerta 3.56 %; fp32 3.46 %). **Ultra pasa por el mínimo:** −10.15 % relativo en limpio, IC [−12.5, −7.7]; ninguna celda con ruido peor. **Pero en CIEMPIESS no mejora** (+0.5 %, IC cruza 0) y en fp32 la ventaja de Ultra no sale de cero en FLEURS ni CV. **TDT no se recomienda para v3** (peor en FLEURS, aunque baja repeticiones 2.8 → 1.1 %) | [BENCHMARK_STT_ULTRA_2026-10.md](BENCHMARK_STT_ULTRA_2026-10.md); scripts y CSV en `scripts/stt_bench/2026-10-05_ultra_vs_v3/` |
| 2026-10-08 | **CM-1: ¿Silero en el lote en lugar de la compuerta de energía?** Misma ruta de código que la app (test `bench_vad_sobre_sesiones`), v3 int8 | **Set Maity v1** (7 sesiones, 55 min, con verdad de texto y de dónde hay voz: CIEMPIESS Test + FLEURS es_419 con DEMAND y MUSAN, AAC 64k) + 3 jornadas reales sin referencia | Ryzen 5 5600H, 6/12 hilos, 15 GB, build de tests debug | **Silero falla 10 de 10 → default `vad` vuelve a `energy`.** Sin ahorro salvo con música (S06: 0.51×). En una jornada real casi en silencio manda **32× más** audio (30 min de ruido, 4 palabras): el lote no portó el piso de energía del vivo (`worker.rs:1097`). WER mixto: gana con ruido de cafetería (−14 pp) y música (−5.8 pp), pierde en llamada (+2.4 pp) y silencios largos (+5.7 pp). C3 (retención contra la compuerta) resultó mal criterio | `scripts/stt_bench/2026-10-08_silero_lote/` (README con tabla, `results.csv`, `eval.py`); dataset en `scripts/stt_bench/datasets/set_maity_v1/` |
| 2026-10-09 | **P11: ¿alguna Silero corregida vuelve a ser el default del lote?** `silero`, `silero_floor` (piso del vivo 2.5e-4), `intersect` (Silero ∩ energía) y `silero_floor_low` (piso −55 dBFS) contra `energy` | **Set Maity v2** (27 sesiones, 4.07 h: 3 por tipo A–H + FLEURS + jornada de 45 min, con cuarto callado y micrófono casi mudo) + 9 jornadas reales (~5 h) | Ryzen 5 5600H, 6/12 hilos, 15 GB, build de tests debug; corrida cortada dos veces y reanudada | **Ninguna pasa → se queda `energy`.** `silero_floor_low` arregla la falla de CM-1 (R3: 37 s en vez de 1773 s) y mejora el WER total (−0.65 pp; ruido −7.2, voz baja −3.0) pero cuesta 14 % más CPU. El piso del vivo borra la voz baja (D: 100 % WER). La compuerta de energía pierde voz en ruido (recall 0.91) y voz baja (0.93): confirma P10. Silero no ahorra CPU en ningún caso real | `scripts/stt_bench/2026-10-09_silero_variantes/` (README, CSV, `eval.py`, `jornadas.md`); dataset `scripts/stt_bench/datasets/set_maity_v2/` |

## Arneses que existen pero nunca se corrieron

| Qué | Estado | Dónde |
|---|---|---|
| Evaluación de Moonshine `base-es` con 4 frases grabadas y WER | La plantilla de resultados está vacía y la carpeta de audios no existe | `scripts/test_moonshine_spanish.py`, `scripts/moonshine_evaluation_results.md` |

## Corridos de los que no quedó registro

| Qué | Lo que se recuerda | Estado |
|---|---|---|
| Ultra contra v3 int8 con un dataset público en español (se cree que FLEURS) | Ultra salió mejor. No hay cifras, scripts ni fecha | Repetido como P1 el 2026-10-05/06 (arriba). En FLEURS int8 se confirma (−20.6 %); en CIEMPIESS no |

## Lo que se sabe de Parakeet Ultra

Verificado el 2026-10-05 en la ficha del modelo ([moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra)):

- Lo publica **Moondream**, no NVIDIA. Es parakeet-tdt-0.6b-v3 re-entrenado: **misma arquitectura, mismo tokenizer**, 0.6 B de parámetros.
- Licencia de los pesos: CC BY 4.0. Permite uso comercial con atribución.
- WER publicado en FLEURS español: **2.72 %**. NVIDIA publica 3.45 % para v3 en el mismo conjunto ([artículo](https://arxiv.org/abs/2509.14128)). Serían 21 % de mejora relativa, pero son dos fuentes con normalización que puede diferir, y ambas en precisión completa, no int8.
- Promedio FLEURS de 25 idiomas: 9.55 % contra 11.62 % de v3. También publica mejora con ruido de fondo (MUSAN) y en audio largo, medidos en inglés.
- El "límite de 30 s" del plan original no es una VAD dentro del modelo: es el runtime de Moondream (Photon), que corta las grabaciones en pausas en segmentos de 30 s como máximo. Nuestro troceo ya entrega chunks de 10–30 s.
- La ficha distribuye safetensors. No menciona ONNX ni int8.

Verificado en P1 (2026-10-05/06): `config.json` y `tokenizer.json` idénticos byte a byte a los de v3; el safetensors trae las mismas 723 claves que v3 más 6 de `vad_head` (la VAD de Photon), con 356 tensores en FP16. Se exportó al formato de tres archivos de la app (int8, misma receta que producción) mapeando los pesos HF → NeMo por igualdad exacta con v3 — es solo un cambio de pesos, `nemo128.onnx` y `vocab.txt` se reusan. Pérdida por int8: ver el reporte de P1.

Sin verificar: RAM y tiempo de carga (P3); con qué datos se re-entrenó (la ficha dice que usó la mitad de MUSAN que no evalúa).

## Pendientes

| # | Experimento | Necesita | Decide |
|---|---|---|---|
| P2 | WER con set propio: 2–3 h de llamadas reales LATAM corregidas a mano, en grupos (limpia, con ruido o crosstalk, junta presencial, nombres propios) | Grabaciones autorizadas y una persona que corrija escuchando (10–15 h para 2–3 h de audio; se puede arrancar con 30–45 min) | Decoder TDT y cambio de modelo |
| P3 | RAM pico y tiempo de carga de Ultra contra v3 | PC con Windows x86 | La segunda mitad del criterio de corte de Ultra |
| P4 | Hilos y espera activa en hardware del piloto, con un segmento de 1 hora completa | Portátil de 4 núcleos / 8 hilos y 8 GB | Si la fórmula de hilos del hotfix aguanta el throttling térmico |
| P5 | Respuesta de la PC bajo carga: tiempo de abrir Chrome u Outlook con un job corriendo, a prioridad normal y baja | PC del piloto | Si la prioridad baja resuelve "se traba" |
| P6 | Memoria en 8 GB: ciclo cargar–transcribir–descargar con Chrome y Outlook abiertos, contando páginas leídas de disco | PC de 8 GB | Si el atasco es de memoria; calibra `BATCH_HEADROOM_MB` (medición F0c del plan de lote) |
| P7 | Diarización: usuario / otros con embeddings; después Nemotron-3 contra pipeline tipo pyannote | Juntas presenciales propias con los hablantes marcados | Qué opción de diarización se integra |
| P8 | WER de la app sobre AAC 64k | P1 lo midió en datos públicos (con v3 int8, AAC suma de 0 a 0.8 puntos de WER en limpio y hasta 2.7 con ruido (CV México 10 dB); Ultra se degrada parecido); falta P2 con audio propio | Si hay que subir el bitrate |
| P9 | Cuantización de v3: int8 le cuesta +49 % relativo en Common Voice México y +19 % en FLEURS (P1). Probar pesos por canal, `QInt8`, excluir capas sensibles | Mac mini para WER; Windows para RAM y tiempo | Si hay un int8 mejor sin crecer en RAM |
| P10 | La compuerta de energía le cuesta a v3 int8 un 20 % relativo en FLEURS (3.56 → 4.26 %, P1). Revisar si corta inicios o finales de palabra | Audio propio y la réplica de `common.py` | Si se ajustan prepad/hangover |
| P10b | Mejorar la compuerta de energía sin Silero: umbral adaptativo y márgenes, para recuperar la voz que pierde en ruido (recall 0.91) y voz baja (0.93) sin costo de CPU. Medir con el arnés Rust sobre el Set Maity v2 contra `energy` actual y `silero_floor_low` | PC Windows; ~1 h por variante | Si sube la calidad del lote sin gastar CPU |

## Lo que sigue (orden propuesto, 2026-10-08)

1. **Fuera de STT, pero lo más urgente: el ffmpeg de macOS no puede decodificar para el lote.** Encontrado en P1: `frontend/scripts/build-ffmpeg-macos.sh` no habilita el filtro `pan` ni el muxer `f32le`, que `batch/decoder.rs` necesita. Primero confirmarlo en la app (el comando dev `batch_transcribe_folder` sobre una grabación existente, en una Mac con sesión). Si se confirma, añadir `pan` a `--enable-filter`, y `pcm_f32le` a `--enable-muxer` y `--enable-encoder`, recompilar y actualizar `docs/THIRD-PARTY-NOTICES.md`.
2. **P3 en Windows x86:** RAM pico y tiempo de carga de Ultra int8 contra v3 int8. Es la otra mitad del criterio de corte. De paso, correr `verif_pack.py check` para confirmar que las salidas coinciden con las de la Mac.
3. **P2, set propio:** arrancar con 30–45 min de grabaciones autorizadas, corregidas a mano por alguien que no use el borrador de Ultra. Medir v3 int8 y Ultra int8, cada uno con decoder actual y TDT. Esto decide el cambio de modelo y el del decoder. Falta un cargador del set en `prep_data.py`; el resto del arnés sirve igual.
4. **P9 (cuantización)** y **P10 (compuerta)**: independientes de Ultra. Se pueden correr en la Mac mini con el arnés de P1 mientras se arma P2.

## Decisiones registradas

| Fecha | Decisión | Base |
|---|---|---|
| 2026-07-20 | Parakeet corre en CPU | A/B de julio |
| 2026-10-05 | **Redux queda descartado.** Se había planteado como tier de bajo consumo (178 MB contra ~600 MB) | Recordado en la sesión del 2026-10-05; no hay registro escrito anterior. El plan original citaba una degradación de +35 % relativo con ruido según un benchmark de Moondream, sin verificar |
| 2026-10-05 | Nemotron-3-Diarization no se toca por ahora | Sin medición de CPU en x86; exige una versión más nueva de `ort`. Nota: ya existe un export ONNX de un tercero, contra lo que decía el plan original |
| 2026-10-05 | Criterio de corte para Ultra: al menos 10 % de mejora relativa en WER en español sobre v3 int8, sin crecer en RAM ni en tiempo de arranque | Plan original (abajo) |
| 2026-10-05 | Si se porta el decoder TDT, con tope de 10 tokens por frame, no 3 | NeMo y onnx-asr usan 10; sherpa-onnx 5. Detalle en la investigación, §8.3 |
| 2026-10-06 | **Ultra pasa a la siguiente etapa (P2 y P3)** por el criterio fijado, con margen mínimo (−10.15 %) y sin mejora en CIEMPIESS. No se cambia el modelo de producción todavía | P1, [BENCHMARK_STT_ULTRA_2026-10.md](BENCHMARK_STT_ULTRA_2026-10.md) |
| 2026-10-06 | **El decoder TDT no se porta para v3**: empeora FLEURS (+2.6 a +5.8 %) aunque reduce repeticiones. Con Ultra sí mejora; reevaluar si Ultra pasa P2 | P1 |
| 2026-10-08 | **El lote vuelve a la compuerta de energía por defecto** (`remote_config.rs`); Silero queda como opción remota `"vad":"silero"`. El Set Maity v1 es el dataset por defecto del banco | CM-1, `scripts/stt_bench/2026-10-08_silero_lote/README.md` |
| 2026-10-09 | **P11: el lote se queda con la compuerta de energía.** Ninguna Silero corregida pasa; `silero_floor_low` queda como candidata si se prioriza calidad sobre CPU (+14 %). El Set Maity v2 es el dataset por defecto | P11, `scripts/stt_bench/2026-10-09_silero_variantes/README.md` |

## Plan original de Ultra y Redux

Texto pegado en la sesión del 2026-10-05. Venía de una sesión anterior y **no se encontraron sus resultados**. Se conserva literal para que no vuelva a perderse.

> **Experimento 1 — Ultra int8 vs v3 int8 en español LATAM.** Exportar Ultra a ONNX int8 con el mismo pipeline que ya usamos para v3 (existe además mldecode/sherpa-onnx-parakeet-ultra-int8, pero con README vacío y sin benchmarks: lo trataría como punto de partida a validar, no como referencia). Medir sobre un set propio de 2–3 h de llamadas reales LATAM: WER en español, RTF, RSS pico en inferencia y latencia de arranque. Criterio de corte: si Ultra-int8 conserva al menos 10% de mejora relativa en WER-es sobre v3-int8 sin crecer en RAM ni en tiempo de arranque, se cambia el default. Ojo con el límite de 30s por segmento de su VAD interna: hay que verificar cómo se comporta nuestro chunking encima de eso.
>
> **Experimento 2 — Redux como tier de bajo consumo, no como default.** Montar el export de sherpa-onnx de Redux sobre sherpa-onnx 1.13.8 y medir contra v3-int8 en dos buckets SEPARADOS: audio limpio y audio con ruido/crosstalk de llamada real. Lo que se decide aquí no es el WER promedio, es si la degradación con ruido (+35% relativo en el benchmark de Moondream) rompe la separación de interlocutor y por lo tanto contamina los índices de comunicación y el Close Probability Index. Si la rompe, Redux queda relegado a máquinas con poca RAM y con aviso explícito de calidad degradada; si no, tenemos 178 MB en vez de ~600 MB y eso cambia el perfil de instalación de la app.
>
> Lo que NO haría esta semana: tocar Nemotron 3 Diarization. Sin export ONNX no hay camino a Tauri, y cambiar de stack de diarización por números medidos en GPU con NeMo sería comprarnos un problema.
>
> Dos advertencias sobre este reporte: ningún lanzamiento de la semana publica WER de español LATAM específicamente (todo es FLEURS es-419/es-ES sin desglosar), así que las cifras son un proxy, no una medición de nuestro dominio; y no pude leer el hilo de Hacker News sobre Redux/Ultra, así que no traigo reportes de campo de terceros — solo model cards y releases.

De ese texto, lo de Ultra que ya se comprobó está en "Lo que se sabe de Parakeet Ultra". Lo de Redux sigue sin verificar.
