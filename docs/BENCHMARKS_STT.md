# Registro de experimentos de transcripción (STT)

Índice único de todo lo que se ha medido, planeado o descartado sobre los motores de transcripción. Existe porque en octubre de 2026 se buscó un experimento (Ultra contra v3 con FLEURS) y no apareció ni su resultado ni constancia de si se había corrido.

**Regla:** todo experimento de STT, se corra donde se corra, deja una fila aquí el mismo día, aunque el resultado sea "no concluyente" o "no se pudo correr". El procedimiento está en la skill `/stt-bench` (`.claude/skills/stt-bench/SKILL.md`).

## Experimentos corridos

| Fecha | Pregunta | Datos | Máquina | Resultado | Dónde está |
|---|---|---|---|---|---|
| 2026-07-20 | ¿Parakeet int8 va mejor en DirectML o en CPU? | Un video de 3 min en español reproducido por bocinas; diff manual de 9 fragmentos | PC con RTX 3050 4 GB | CPU 2.3× más rápido (RTF 0.39 contra 0.95). Precisión: empate. Decisión: Parakeet en CPU | [AB_PARAKEET_EP_2026-07-20.md](AB_PARAKEET_EP_2026-07-20.md) |
| 2026-09-10 | ¿El lote aguanta una jornada completa? | 9 segmentos de una jornada real; el contenido fueron podcasts | PC de desarrollo | 9 de 9 segmentos procesados, RTF ≤ 0.18. **No sirve para WER** | [PLAN_MIGRACION_LOTE.md](PLAN_MIGRACION_LOTE.md) |
| 2026-10-05 | ¿Cuánto CPU, tiempo y RAM cuesta cada configuración de hilos, espera activa y decoder? | Ventana de 5 min del canal del micrófono de una grabación real. **Sin transcripción de referencia** | Ryzen 5 5600H, 6 núcleos / 12 hilos, 15 GB, ONNX Runtime 1.22.1 | Config actual: 408 % de CPU. Encoder 2 hilos + sesiones chicas 1 hilo + spinning apagado: −47 % de CPU, +33 % de tiempo, tokens idénticos. RAM: 67 → 740 → 865 → 76 MB. Decoder TDT (tope 3): 2× menos llamadas, 96–98 % de palabras iguales | [INVESTIGACION_PARAKEET_HANDY_MEETILY.md](INVESTIGACION_PARAKEET_HANDY_MEETILY.md) §7; scripts y CSV en `scripts/stt_bench/2026-10-05_hilos_spinning/` |

## Arneses que existen pero nunca se corrieron

| Qué | Estado | Dónde |
|---|---|---|
| Evaluación de Moonshine `base-es` con 4 frases grabadas y WER | La plantilla de resultados está vacía y la carpeta de audios no existe | `scripts/test_moonshine_spanish.py`, `scripts/moonshine_evaluation_results.md` |

## Corridos de los que no quedó registro

| Qué | Lo que se recuerda | Estado |
|---|---|---|
| Ultra contra v3 int8 con un dataset público en español (se cree que FLEURS) | Ultra salió mejor. No hay cifras, scripts ni fecha | **Hay que repetirlo: es P1.** El recuerdo coincide con lo que publica Moondream (abajo), pero no sustituye a la medición |

## Lo que se sabe de Parakeet Ultra

Verificado el 2026-10-05 en la ficha del modelo ([moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra)):

- Lo publica **Moondream**, no NVIDIA. Es parakeet-tdt-0.6b-v3 re-entrenado: **misma arquitectura, mismo tokenizer**, 0.6 B de parámetros.
- Licencia de los pesos: CC BY 4.0. Permite uso comercial con atribución.
- WER publicado en FLEURS español: **2.72 %**. NVIDIA publica 3.45 % para v3 en el mismo conjunto ([artículo](https://arxiv.org/abs/2509.14128)). Serían 21 % de mejora relativa, pero son dos fuentes con normalización que puede diferir, y ambas en precisión completa, no int8.
- Promedio FLEURS de 25 idiomas: 9.55 % contra 11.62 % de v3. También publica mejora con ruido de fondo (MUSAN) y en audio largo, medidos en inglés.
- El "límite de 30 s" del plan original no es una VAD dentro del modelo: es el runtime de Moondream (Photon), que corta las grabaciones en pausas en segmentos de 30 s como máximo. Nuestro troceo ya entrega chunks de 10–30 s.
- La ficha distribuye safetensors. No menciona ONNX ni int8.

Sin verificar: que exista un export ONNX int8 con la misma interfaz de tres archivos que usa la app (si la arquitectura es la misma, el cambio sería solo de pesos, pero hay que comprobarlo); cuánto WER se pierde al cuantizar; RAM y tiempo de carga; con qué datos se re-entrenó.

## Pendientes

| # | Experimento | Necesita | Decide |
|---|---|---|---|
| P1 | **¿Cambiamos el modelo a Ultra?** WER de Ultra int8 contra v3 int8 con FLEURS `es_419`, CIEMPIESS Test y Common Voice (México), limpio y con ruido. De paso: decoder TDT contra el actual | Mac mini. Proceso en la skill `/stt-bench` § Protocolo: comparar un modelo candidato | Si Ultra pasa a la siguiente etapa (P2 y P3). No decide solo |
| P2 | WER con set propio: 2–3 h de llamadas reales LATAM corregidas a mano, en grupos (limpia, con ruido o crosstalk, junta presencial, nombres propios) | Grabaciones autorizadas y una persona que corrija escuchando (10–15 h para 2–3 h de audio; se puede arrancar con 30–45 min) | Decoder TDT y cambio de modelo |
| P3 | RAM pico y tiempo de carga de Ultra contra v3 | PC con Windows x86 | La segunda mitad del criterio de corte de Ultra |
| P4 | Hilos y espera activa en hardware del piloto, con un segmento de 1 hora completa | Portátil de 4 núcleos / 8 hilos y 8 GB | Si la fórmula de hilos del hotfix aguanta el throttling térmico |
| P5 | Respuesta de la PC bajo carga: tiempo de abrir Chrome u Outlook con un job corriendo, a prioridad normal y baja | PC del piloto | Si la prioridad baja resuelve "se traba" |
| P6 | Memoria en 8 GB: ciclo cargar–transcribir–descargar con Chrome y Outlook abiertos, contando páginas leídas de disco | PC de 8 GB | Si el atasco es de memoria; calibra `BATCH_HEADROOM_MB` (medición F0c del plan de lote) |
| P7 | Diarización: usuario / otros con embeddings; después Nemotron-3 contra pipeline tipo pyannote | Juntas presenciales propias con los hablantes marcados | Qué opción de diarización se integra |
| P8 | WER de la app sobre AAC 64k | Lo cubren P1 y P2 con el audio recodificado | Si hay que subir el bitrate |

## Decisiones registradas

| Fecha | Decisión | Base |
|---|---|---|
| 2026-07-20 | Parakeet corre en CPU | A/B de julio |
| 2026-10-05 | **Redux queda descartado.** Se había planteado como tier de bajo consumo (178 MB contra ~600 MB) | Recordado en la sesión del 2026-10-05; no hay registro escrito anterior. El plan original citaba una degradación de +35 % relativo con ruido según un benchmark de Moondream, sin verificar |
| 2026-10-05 | Nemotron-3-Diarization no se toca por ahora | Sin medición de CPU en x86; exige una versión más nueva de `ort`. Nota: ya existe un export ONNX de un tercero, contra lo que decía el plan original |
| 2026-10-05 | Criterio de corte para Ultra: al menos 10 % de mejora relativa en WER en español sobre v3 int8, sin crecer en RAM ni en tiempo de arranque | Plan original (abajo) |
| 2026-10-05 | Si se porta el decoder TDT, con tope de 10 tokens por frame, no 3 | NeMo y onnx-asr usan 10; sherpa-onnx 5. Detalle en la investigación, §8.3 |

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
