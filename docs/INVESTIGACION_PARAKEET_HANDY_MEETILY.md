# Investigación: Parakeet en Handy y Meetily — qué podemos traer

**Fecha:** 2026-10-05 · **Versión 2** (integra revisión de tres expertos, mediciones propias y diarización) · **Alcance:** solo investigación, no se modificó código · **Motivo:** en 0.2.63 cada job de lote tarda 4–28 min con el proceso a 340–450 % de CPU y las usuarias de Dingler reportan que "se traba toda la computadora"; en PCs de 6–8 GB la recarga horaria del modelo provoca swap.

## 1. Conclusión

1. **Ni Handy ni Meetily resuelven nuestro problema.** No limitan hilos, no bajan prioridad, no miran RAM/CPU ni pausan cuando la persona usa la PC. Su sesión ONNX es más agresiva que la nuestra. No les duele porque Handy transcribe dictados de segundos y Meetily transcribe en vivo una sola pista mezclada, o por una importación que el usuario lanza a mano.
2. **Nuestra configuración actual reproduce el síntoma en una medición propia.** Con el modelo real, 4 hilos por sesión y spinning activo, el proceso marca 408 % de CPU (producción: 340–450 %). Un tercio del CPU del encoder a 4 hilos es espera activa, no trabajo (§7).
3. **Hilos y spinning cortan el CPU a la mitad con un costo acotado.** Encoder a 2 hilos, sesiones chicas a 1 hilo y spinning apagado: −47 % de CPU total y +33 % de duración, sin cambiar un solo token del texto. Medido en una máquina de desarrollo, no en un portátil del piloto.
4. **No sabemos todavía si en 6–8 GB el atasco es CPU o memoria.** Los tres revisores piden telemetría por job antes de afirmar que funcionó. El revisor de arquitectura encontró que en esas máquinas casi todo el trabajo sale por el *drenaje*, que ignora la compuerta y corre al cierre de jornada y al abrir la app (§8.1).
5. **La palanca que faltaba en la versión 1 es la prioridad.** Los tres revisores, por separado, señalan lo mismo: bajar la prioridad de los hilos de cómputo cede el CPU a Chrome y Outlook al instante sin alargar el job cuando la PC está libre. Microsoft midió casi este caso: 14–76 % de mejora en respuesta (§8.2).
6. **Salen del hotfix cinco de los siete cambios de la versión 1:** pausar entre chunks (H3), `spawn_blocking` en la carga (H4), decoder TDT (A1), modelo residente (M1) y proceso aparte (M2). Las razones están en §8 y el plan revisado en §9.
7. **Diarización para juntas presenciales: existe, y hay un precedente casi idéntico.** Hyprnote (Tauri + Rust, MIT) la agregó en septiembre sobre `ort`. La versión mínima "usuario / otros" cuesta poco; la completa suma CPU a un problema de CPU (§11).

## 2. Método y cómo leer la evidencia

- **Código nuestro:** leído directamente en `main` (commit `3dda72f`). Las referencias llevan archivo y línea.
- **Código externo:** leído por el MCP de GitHub, sin clonar, en commits fijos:
  - Handy `a94b403e0610049fafa54b0a4077db2945084dd8` (v0.9.8).
  - transcribe-rs `49356e1359f1725adac9d491aeb892be37b15d89` (v0.3.8, la versión que resuelve el `Cargo.lock` de Handy).
  - Meetily `a2cb62e827da7ef59f65064c97233efb2313878e` (v0.4.1).
  - ONNX Runtime tag `v1.22.0`; NeMo tag `v2.4.0`; sherpa-onnx `040afe36`; onnx-asr `675f0e68`.
  - El MCP devuelve los archivos sin numerar. Hay número de línea solo donde el archivo se numeró completo en ese commit.
- **Revisión independiente:** tres revisores (arquitectura contra nuestro código, planificador y memoria de Windows, ONNX Runtime y CPU) recibieron la versión 1 de este reporte con la instrucción de buscar dónde se rompe, no de confirmarla. Verifiqué de primera mano cuatro hallazgos del revisor de arquitectura.
- **Mediciones propias:** benchmark en una máquina de desarrollo con el modelo real (§7).
- **Etiquetas:** **[código]** = leído en el código; **[medido]** = medición propia de §7; **[PR/issue]** = lo afirma un PR, issue o medición de terceros; **[doc]** = documentación primaria (Microsoft, ONNX Runtime); **[inferencia]** = razonamiento de un revisor sin medición; **[no verificado]** = no se pudo confirmar.
- **URLs verificadas:**
  - `https://github.com/cjpais/Handy` existe (MIT, Rust).
  - `https://github.com/Zackriya-Solutions/meeting-minutes` **fue renombrado** a `https://github.com/Zackriya-Solutions/meetily`. La URL vieja sigue sirviendo archivos, pero la búsqueda de GitHub solo acepta el nombre nuevo.

## 3. Tabla comparativa

### a) Sesión ONNX

| | Handy (transcribe-rs 0.3.8) | Meetily (v0.4.1) | Maity (0.2.63) |
|---|---|---|---|
| Hilos intra-op | No los fija → default de ORT (= núcleos físicos, según la doc de ORT) | No los fija (`intra_threads = None` en las 3 sesiones) | `(núcleos lógicos / 2).clamp(2, 4)` por sesión — [onnx_providers.rs:148](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L148) |
| Modo de ejecución | `with_parallel_execution(true)` | `with_parallel_execution(true)` | Secuencial — [onnx_providers.rs:146](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L146) |
| Spinning | Default (activo). `main` lo apaga solo con XNNPACK | Default (activo) | Default (activo); no se toca en [onnx_providers.rs:243-256](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L243-L256) |
| Arena del CPU EP | Default (activa) | Default (activa) | Desactivada para Parakeet — [model.rs:128](../frontend/src-tauri/src/parakeet_engine/model.rs#L128) |
| Memory pattern | Default (solo se apaga con DirectML/WebGPU) | Default | Desactivado — [onnx_providers.rs:147](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L147) |
| Optimización de grafo | Level3 | Level3 | Level3 |
| Providers en Windows | Solo CPU (quitaron DirectML) | Solo CPU (Parakeet nunca tuvo GPU) | CPU; DirectML es opt-in y Parakeet pide `prefer_gpu = false` — [model.rs:123](../frontend/src-tauri/src/parakeet_engine/model.rs#L123) |
| Cuantización | int8 | int8 (único spec descargable) | int8 (encoder 652 MB) — [manifest.rs:37-38](../frontend/src-tauri/src/parakeet_engine/manifest.rs#L37-L38) |
| Sesiones | 3 (`nemo128` + encoder + decoder_joint) | 3 | 3 — [model.rs:60-62](../frontend/src-tauri/src/parakeet_engine/model.rs#L60-L62) |
| Decode TDT con salto por duración | No (PR abierto transcribe-rs#90) | **Sí** (PR #459, desde v0.4.0) | No — [model.rs:406-410](../frontend/src-tauri/src/parakeet_engine/model.rs#L406-L410) |
| Crate `ort` | `=2.0.0-rc.12`, ORT "baseline" enlazado dinámico | `2.0.0-rc.10` + `load-dynamic`, DLL de Microsoft 1.22.0 | `2.0.0-rc.10`, prebuilt estático de pyke |

Evidencia Handy **[código]**: `src/onnx/session.rs::build_session` y `create_session` (`build_session(path, None, true)`); `src/onnx/parakeet/mod.rs::ParakeetModel::load` y `decode_sequence` (`t += 1`, `MAX_TOKENS_PER_STEP = 10`); `managers/transcription.rs` L641-642 (`Quantization::Int8`); comentario de `src-tauri/Cargo.toml` sobre CPU-only y el prebuilt de pyke.
Evidencia Meetily **[código]**: `frontend/src-tauri/src/parakeet_engine/model.rs::init_session` y `decode_sequence`; `Cargo.toml` (`ort = { version = "2.0.0-rc.10", features = ["load-dynamic"] }` en Windows).

### b) Ciclo de vida del modelo

| | Handy | Meetily | Maity |
|---|---|---|---|
| Residencia | Residente, con descarga por inactividad | Bajo demanda: carga al iniciar grabación o lote, descarga al terminar | En lote: carga por job, descarga al vaciar la cola — [planner.rs:515-520](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L515-L520). No hay precarga al login — [engine.rs:107-113](../frontend/src-tauri/src/audio/transcription/engine.rs#L107-L113) |
| Descarga por inactividad | Sí. `ModelUnloadTimeout`: Never / Immediately / 2 / **5 (default)** / 10 / 15 / 60 min. Un hilo revisa cada 10 s y no descarga mientras se graba | No hay timers | `idle_unload` solo en tier Low y fuera de jornada; reciclado cada 2700 inferencias — [parakeet_engine.rs:133](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L133) |
| Cómo descarga | `*engine = None` (drop). Sin trim de working set en Windows | `current_model.write().await.take()` | `model_guard.take()` — [parakeet_engine.rs:539-550](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L539-L550) |
| RAM medida | 46 MB base → 1.1 GB cargado → 80–88 MB tras descargar, en ~30 s (macOS, Parakeet V2) **[PR/issue]** | Ninguna publicada | 67 MB → 740 MB cargado → 865 MB pico en inferencia → 76 MB tras descargar **[medido]**, §7.4 |
| Carga del modelo | Suelta el motor viejo antes de construir el nuevo | En `spawn_blocking`, bajo `model_lifecycle_lock` | En el hilo async, sin `spawn_blocking` — [parakeet_engine.rs:509](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L509) |

Evidencia Handy: `settings.rs` L134-146 y L239-251; `managers/transcription.rs` L308-346 (watcher), L418-422 (unload), L544-551 (drop antes de cargar) **[código]**; PR [#1051](https://github.com/cjpais/Handy/pull/1051) (mediciones) **[PR/issue]**.
Evidencia Meetily **[código]**: `parakeet_engine.rs` L432-511 (`load_model`) y L514-530 (`unload_model`); `recording_commands.rs` L848-873; `audio/common.rs::unload_engine_after_batch`.

### c) Hilos y prioridad

| | Handy | Meetily | Maity |
|---|---|---|---|
| Prioridad de hilo o proceso para STT | Ninguna | Ninguna | Ninguna |
| Proceso aparte para STT | No (mismo proceso) | No (mismo proceso) | No. Inferencia por chunk en `spawn_blocking` — [transcriber.rs:234](../frontend/src-tauri/src/audio/transcription/batch/transcriber.rs#L234) |
| Único uso de prioridad baja | — | `BELOW_NORMAL_PRIORITY_CLASS` en el sidecar llama-helper | El mismo, heredado — [sidecar.rs:597-599](../frontend/src-tauri/src/summary/summary_engine/sidecar.rs#L597-L599) |
| Hilos de sesiones chicas | Silero VAD a 1 intra / 1 inter | — | `decoder_joint` y `nemo128` usan el mismo `intra_threads` que el encoder |

Búsquedas con 0 resultados en Handy y en Meetily: `SetThreadPriority`, `SetPriorityClass`, `PowerThrottling`, `EcoQoS`, `THREAD_MODE_BACKGROUND`, `thread_priority`, `n_threads`. En nuestro repo la misma búsqueda solo encuentra el sidecar.
Evidencia del VAD a 1 hilo **[código]**: `cjpais/vad-rs` `src/session.rs` (`.with_intra_threads(1)` + `.with_inter_threads(1)`), mismo patrón en `transcribe-rs` `src/vad/silero.rs`.

### d) Audio largo

| | Handy | Meetily (importar / re-transcribir) | Maity (lote) |
|---|---|---|---|
| Troceo | **No trocea**: la grabación entera en una sola llamada | Segmentos del VAD con tope de 25 s; los largos se cortan en silencio (±3 s, RMS < 0.02) | Chunks de 10–30 s, corte en el bloque de menor energía cerca de 20 s — [chunker.rs:29-31](../frontend/src-tauri/src/audio/transcription/batch/chunker.rs#L29-L31) |
| Detección de voz | Silero v4 (umbral 0.3) filtra frames al capturar | Silero: 0.50 / 0.35, redemption 2000 ms, pads 300/400 ms | Compuerta de energía por bloques de 100 ms (sin red neuronal) — [energy_gate.rs:26-51](../frontend/src-tauri/src/audio/transcription/batch/energy_gate.rs#L26-L51) |
| RAM vs. duración | Crece con la duración; el ONNX falla con audios de ~7–9 min (#1332) | **Todo el archivo en RAM** (decodificado, mono y remuestreado) | Ventanas de 60 s por canal; nada retiene el canal entero — [decoder.rs:24-27](../frontend/src-tauri/src/audio/transcription/batch/decoder.rs#L24-L27) |
| Velocidad reportada | README de transcribe-rs: ~30× (M4 Max), ~20× (Ryzen 5700X), ~5× (i5-6500) **[PR/issue]** | Ninguna | 13× en un Ryzen 5 5600H **[medido]**; `rtf` por job en `stt.batch_job` — [planner.rs:619](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L619) |

Evidencia Handy **[código]**: `managers/transcription.rs` L1362-1371 (`transcribe_with(&audio, &params)` con todo el audio). Meetily **[código]**: `audio/decoder.rs::decode_audio_file_with_progress`, `audio/vad.rs::ContinuousVadProcessor::new`, `audio/common.rs::split_segment_at_silence`, `MAX_SEGMENT_SAMPLES = 25 * 16000`.

### e) Control de recursos

| | Handy | Meetily | Maity |
|---|---|---|---|
| Mira RAM/CPU antes de transcribir | No (`sysinfo`: 0 resultados) | No para Parakeet ni para el lote | Sí: presión de memoria, headroom 1800/400 MB, CPU < 80 % — [planner.rs:125-149](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L125-L149). El drenaje se salta todo salvo presión crítica — [planner.rs:129-134](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L129-L134) |
| Perfiles de gama baja | No | Tiers solo para Whisper; la RAM se "detecta" como la variable `MEMORY_GB` o 8 | Tiers reales; el reciclado cambia de estrategia en tier Low — [parakeet_engine.rs:165-172](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L165-L172) |
| Presencia de la persona | No | No | Sí, pero **solo antes del job** (`user_away`, 10 min) — [planner.rs:444-445](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L444-L445) |
| Pausa o cancelación a mitad | No (`transcribe()` no tiene token de cancelación) | Cancelación por `AtomicBool` revisada antes de cada segmento; pierde lo ya transcrito | No: dentro de `transcribe_folder` no hay ninguna revisión entre chunks — [transcriber.rs:193-216](../frontend/src-tauri/src/audio/transcription/batch/transcriber.rs#L193-L216) |
| Setting de hilos | Propuesto y rechazado (PR #1120) | No | No |

## 4. Issues y PRs relevantes

### Handy / transcribe-rs

| Ref | Qué es | Estado | Cómo se resolvió |
|---|---|---|---|
| [transcribe-rs#90](https://github.com/cjpais/transcribe-rs/pull/90) | Salto de frames con la cabeza de duración TDT | Abierto | Sin fusionar. Mide `decoder_joint` 3 471 → 1 162 llamadas por segmento de 195 s y decode 0.89 s → 0.30 s en CPU; transcript 98.3 % idéntico. cjpais responde que la librería se mantendrá menos y recomienda transcribe-cpp |
| [Handy#1051](https://github.com/cjpais/Handy/pull/1051) | Descarga del modelo tras inactividad | Fusionado 2026-03-17 | Default `Never` → 5 min. RAM 1.1 GB → 80–88 MB |
| [Handy#1332](https://github.com/cjpais/Handy/issues/1332) | Parakeet ONNX falla con audios de ~7–9 min | Abierto | Sin fix. cjpais: "The onnx implementation does not allow for this". No nos afecta: nuestro tope es 30 s por chunk |
| [Handy#2074](https://github.com/cjpais/Handy/issues/2074) | Windows 11 se cae con grabaciones largas (Parakeet GGUF) | Abierto | Asignación de 5.47 GB en ggml/Vulkan. cjpais: "We should not be consuming anywhere near as much memory as we are" |
| [Handy#1884](https://github.com/cjpais/Handy/issues/1884) | Degradación de rendimiento desde v0.9.4 | Abierto | `Auto` elige Vulkan en GPU integrada, más lento que CPU. Workaround: forzar CPU |
| [Handy#1120](https://github.com/cjpais/Handy/pull/1120) | Setting de hilos de ORT con auto-benchmark | Cerrado sin fusionar | cjpais: "I will be deprecating the ORT path for Handy". Dato del autor: 6 hilos rinden más que 16 (para Qwen3, no Parakeet) |
| [transcribe-rs#64](https://github.com/cjpais/transcribe-rs/pull/64) | Hilos intra-op configurables | Abierto | Sin fusionar. Dato útil: cada llamada a `decoder_joint` cuesta ~0.26 ms en el CPU EP |
| [transcribe-rs#67](https://github.com/cjpais/transcribe-rs/pull/67) | Capa de chunking (`VadChunked`, `EnergyAdaptive`) | Fusionado | Handy no la usa. Su `EnergyAdaptive` (objetivo 30 s, búsqueda ±3 s) equivale a nuestro chunker |
| [Handy#1872](https://github.com/cjpais/Handy/issues/1872) | El modo siempre-encendido quema CPU en reposo | Cerrado | PR [#1873](https://github.com/cjpais/Handy/pull/1873) |

### Meetily

| Ref | Qué es | Estado | Cómo se resolvió |
|---|---|---|---|
| [#459](https://github.com/Zackriya-Solutions/meetily/pull/459) | Usar la cabeza de duración TDT en el decoder | Fusionado 2026-05-11 (v0.4.0) | Commit `240b9ee`. Repetición máxima de una palabra 11 → 2; "Decode is also ~2-3× faster" |
| [#652](https://github.com/Zackriya-Solutions/meetily/pull/652) | Optimizaciones de velocidad (modelo residente; 1 hilo para decoder y preprocessor) | Cerrado sin fusionar a los 3 min | Su autor lo retiró "until further validation". Nada de eso está en `main` salvo el `spawn_blocking` de la carga |
| [#378](https://github.com/Zackriya-Solutions/meetily/pull/378) | Descargar el motor tras cada job de lote | Fusionado 2026-03-03 | `unload_engine_after_batch` |
| [#749](https://github.com/Zackriya-Solutions/meetily/pull/749) | Lock de ciclo de vida + carga en `spawn_blocking` | Fusionado 2026-09-05 | Commit `254ea02` |
| [#465](https://github.com/Zackriya-Solutions/meetily/issues/465) / [#767](https://github.com/Zackriya-Solutions/meetily/pull/767) | Crash silencioso en CPUs sin AVX2 (pre-Haswell) | Issue abierto; PR fusionado (v0.4.1) | Empaquetan el `onnxruntime.dll` de Microsoft y lo cargan dinámicamente |
| [#227](https://github.com/Zackriya-Solutions/meetily/issues/227) | No se puede detener una transcripción en curso "with all CPU resources consumed uselessly" | Abierto desde 2025-10-28 | Sin PR |
| [#356](https://github.com/Zackriya-Solutions/meetily/issues/356) | Parakeet v3 falla con error de ORT en sesiones > 5 min (Windows) | Abierto | Sin respuesta de mantenedores |
| [#756](https://github.com/Zackriya-Solutions/meetily/issues/756) | En vivo, un segmento del VAD puede no cerrarse nunca con habla continua | Abierto | Propone objetivo 20 s / máximo 25 s |
| [#311](https://github.com/Zackriya-Solutions/meetily/pull/311) | Bajar el nivel de optimización ONNX por compatibilidad | Cerrado sin fusionar | Sustituido por #767 |

La búsqueda de issues por "high CPU", "memory leak" y "RAM" en Meetily devolvió 0 resultados. Eso no prueba que no existan **[no verificado]**.

## 5. Diff conceptual: Parakeet de Meetily hoy vs. nuestro `parakeet_engine/`

Nuestro commit inicial (`dbc1bc7`, 2026-01-29) parte de Meetily v0.2.0 (2025-12-31). Desde entonces el directorio upstream recibió 7 commits.

### Lo que upstream cambió y nosotros no tenemos

| Cambio upstream | Commit / PR | Nuestro estado |
|---|---|---|
| Decoder TDT avanza `t += skip` según la duración predicha; `MAX_TOKENS_PER_STEP` 10 → 3 | `240b9ee`, PR #459 | Seguimos en `t += 1` y tope 10 — [model.rs:15](../frontend/src-tauri/src/parakeet_engine/model.rs#L15), [model.rs:406-410](../frontend/src-tauri/src/parakeet_engine/model.rs#L406-L410). Las palabras repetidas que ese bug produce las limpiamos después con `text_cleanup` (UX-013) — [model.rs:450-451](../frontend/src-tauri/src/parakeet_engine/model.rs#L450-L451) |
| Carga del modelo en `spawn_blocking` bajo `model_lifecycle_lock` | `254ea02`, PR #749 | La carga normal corre en el hilo async — [parakeet_engine.rs:509](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L509). El reciclado de tier Low sí usa `spawn_blocking` ([parakeet_engine.rs:747](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L747)); el de los demás tiers no ([parakeet_engine.rs:673](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L673)) |
| ORT cargado dinámicamente desde el DLL de Microsoft; gate `ensure_onnx_runtime_available` | `0860e0d` + `10d6ce9`, PR #767 | Seguimos con el prebuilt estático de pyke |
| Descargas reanudables y estados de modelo sin carreras | `3fb4ad0`, `80a31c9`, `bf76e37`, `f63a34d` | Tenemos nuestro propio manifiesto con SHA-256 — [manifest.rs](../frontend/src-tauri/src/parakeet_engine/manifest.rs) |
| Importación y re-transcripción por lote (PR #358) | v0.3.0 | Tenemos nuestro propio lote (`audio/transcription/batch/`) |

### Lo que nosotros tenemos y upstream no

| Nuestro cambio | Referencia |
|---|---|
| Tope de hilos intra-op por sesión | [onnx_providers.rs:148](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L148) |
| Ejecución secuencial (upstream sigue en paralelo) | [onnx_providers.rs:146](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L146) |
| Arena y memory pattern desactivados | commit `626b1f1` (2026-04-30) |
| Reciclado de la sesión con estrategia por tier | [parakeet_engine.rs:116-172](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L116-L172) |
| Inferencia en `spawn_blocking` (upstream la corre bajo el write-lock en el hilo async) | [transcriber.rs:234](../frontend/src-tauri/src/audio/transcription/batch/transcriber.rs#L234) |
| Lease del lote, compuerta de memoria/CPU/presencia, decode por ventanas | `engine.rs`, `planner.rs`, `decoder.rs` |
| Limpieza de texto post-decoder (UX-013) | `text_cleanup.rs` |

### 5.1 `intra_threads` se calcula sobre núcleos lógicos

`intra_threads = (cpu_cores / 2).clamp(2, 4)` usa `HardwareProfile::cpu_cores`, que viene de `std::thread::available_parallelism()` ([hardware_detector.rs:89-90](../frontend/src-tauri/src/audio/hardware_detector.rs#L89-L90)): cuenta núcleos **lógicos**.

| Máquina | Lógicos | `intra_threads` | Núcleos físicos ocupados por el encoder |
|---|---|---|---|
| 2 núcleos / 4 hilos | 4 | 2 | 2 de 2 |
| 4 núcleos / 8 hilos | 8 | 4 | 4 de 4 |
| 6 núcleos / 12 hilos | 12 | 4 | 4 de 6 |
| Intel híbrido 2P + 8E | 12 | 4 | 2 rápidos + 2 lentos, o los hyperthreads de los rápidos **[inferencia]** |

Además cada una de las 3 sesiones crea su propio pool (hasta 9 hilos de trabajo), y con spinning activo esos hilos giran en espera activa. La medición de §7 confirma el efecto: 408 % con un tope de 4.

### 5.2 Modo en vivo: Meetily contra el que teníamos

Nuestro streaming sigue intacto detrás del kill-switch. La diferencia de fondo es que **Meetily transcribe una sola pista mezclada y nosotros transcribíamos dos canales por separado**.

| | Meetily en vivo (v0.4.1) | Nuestro en vivo (hasta 0.2.62) |
|---|---|---|
| Qué audio va al motor | Mic + sistema mezclados en ventanas de 600 ms (`audio/pipeline.rs` L41, L851) | Mic y sistema por separado |
| VAD | Uno solo, sobre la mezcla (L697, L860) | Dos, uno por canal — [pipeline.rs:722-723](../frontend/src-tauri/src/audio/pipeline.rs#L722-L723) |
| Quién habla | No se sabe: el chunk sale etiquetado `Microphone` con el comentario "Mixed audio" (L874); `TranscriptUpdate` no tiene `source_type` | `user` / `interlocutor` por canal — [worker.rs:444-446](../frontend/src-tauri/src/audio/transcription/worker.rs#L444-L446) |
| Tamaño de lo que recibe Parakeet | Lo que cierre el VAD, sin tope y sin acumulador (`worker.rs`: "Main dispatcher: receive chunks and distribute to workers") | Acumulador por canal de 4–6 s — [worker.rs:690-692](../frontend/src-tauri/src/audio/transcription/worker.rs#L690-L692) |
| Parámetros del VAD | 0.50 / 0.35, redemption 500 ms, habla mínima 250 ms | 0.50 / 0.25, redemption 600 ms, habla mínima 100 ms — [vad.rs:71-84](../frontend/src-tauri/src/audio/vad.rs#L71-L84) |
| Filtros antes de emitir | Solo descarta texto vacío (`should_emit_transcript`) | Baja energía, alucinaciones, mejora de español, correcciones de términos, limpieza de repeticiones |
| Si el motor falla seguido | Emite un aviso | Breaker que recicla la sesión tras 5 fallos — [worker.rs:45-47](../frontend/src-tauri/src/audio/transcription/worker.rs#L45-L47) |
| Modelo en RAM | Carga al iniciar la grabación, descarga al detenerla | Residente desde el login hasta el logout |

Su modo en vivo es más barato porque hace menos: sin hablantes, sin filtros y sin tope de segmento. No sirve como referencia de eficiencia para nosotros.

## 6. Licencias

| Repo | Licencia | ¿Se puede copiar código tal cual? |
|---|---|---|
| Meetily | MIT, "Copyright (c) 2024 Zackriya Solutions" | Sí. Somos fork y nuestro `LICENSE.md` de la raíz ya conserva el aviso |
| Handy | MIT (cjpais) | Sí, conservando el aviso MIT. El nombre, logo e iconos de Handy **no** son abiertos |
| transcribe-rs | MIT, "Copyright (c) 2025 Ilya Stupakov" | Sí, pero hay que agregar ese aviso de copyright si se copia código |
| vad-rs (fork de cjpais) | MIT según `Cargo.toml`; el repo no tiene archivo LICENSE | Sí; no necesitamos copiar nada, solo la idea de 1 hilo |
| Hyprnote / anarlog | MIT | Sí; es la referencia de diseño para diarización |
| Pesos de Parakeet | CC-BY-4.0 (NVIDIA), según el catálogo de Handy | Exige atribución a NVIDIA **[no verificado contra la ficha del modelo]** |

## 7. Mediciones propias

**Máquina:** AMD Ryzen 5 5600H (6 núcleos / 12 hilos, no híbrida), 15.3 GB, disco NVMe. **Runtime:** `onnxruntime` 1.22.1 para Python, la misma versión de ONNX Runtime que trae `ort` rc.10. **Modelo:** los mismos archivos int8 que usa la app. **Config de sesión:** igual a la de la app (CPU EP, arena y memory pattern desactivados, optimización completa, ejecución secuencial). **Audio:** ventana de 300 s con más habla del canal del micrófono de una grabación real, en chunks fijos de 20 s. **Método:** mediana de 3 corridas; el % de CPU es tiempo de CPU del proceso ÷ tiempo de reloj, igual que en nuestra telemetría.

**Límites:** un solo tramo de 5 minutos; máquina de desarrollo y no un portátil del piloto; otros procesos ocuparon entre 1.3 y 2 núcleos durante las corridas; corridas cortas que no capturan throttling térmico; sin transcripción de referencia, así que no mide calidad.

### 7.1 Encoder + preprocessor, según hilos y spinning

| Hilos | Spinning | Tiempo | % CPU | CPU total | RTF |
|---|---|---|---|---|---|
| 1 | activo | 44.2 s | 100 % | 43.9 s | 0.147 |
| 1 | apagado | 43.8 s | 100 % | 43.7 s | 0.146 |
| 2 | activo | 27.8 s | 197 % | 54.8 s | 0.093 |
| 2 | apagado | 28.7 s | 169 % | 48.0 s | 0.096 |
| 4 | activo | 21.0 s | 391 % | 82.1 s | 0.070 |
| 4 | apagado | 21.2 s | 257 % | 54.6 s | 0.071 |
| 6 | activo | 22.3 s | 585 % | 130.1 s | 0.074 |
| 6 | apagado | 21.0 s | 322 % | 67.3 s | 0.070 |

- De 4 a 2 hilos el tiempo sube **1.33×**; de 4 a 1, **2.1×**.
- Apagar spinning con 4 hilos baja el CPU total **33 %** y el tiempo sube **1 %**. Con 2 hilos: −12 % de CPU, +3 % de tiempo.
- 6 hilos no son más rápidos que 4.

### 7.2 Decoder aislado (3 765 frames de encoder)

| Algoritmo | Hilos | Spinning | Tiempo | % CPU | CPU total | Llamadas | ms/llamada |
|---|---|---|---|---|---|---|---|
| Actual (`t += 1`) | 1 | — | 2.61 s | 100 % | 2.59 s | 4 654 | 0.56 |
| Actual | 4 | activo | 1.03 s | 398 % | 4.17 s | 4 654 | 0.22 |
| Actual | 4 | apagado | 1.44 s | 246 % | 3.55 s | 4 654 | 0.31 |
| TDT con salto | 1 | — | 1.25 s | 100 % | 1.25 s | 2 295 | 0.55 |
| TDT con salto | 4 | activo | 0.52 s | 397 % | 2.08 s | 2 295 | 0.23 |

- Con 4 hilos y spinning el decoder marca 398 % de CPU: confirma que sus workers nunca llegan a dormirse.
- A 1 hilo el decoder tarda 2.5× más en reloj pero gasta 38 % menos CPU.
- El salto TDT reduce las llamadas **2.03×** en este audio, no las 3× del PR de transcribe-rs.

### 7.3 Pipeline completo

| Configuración | Tiempo | % CPU | CPU total | RTF | Decode / total |
|---|---|---|---|---|---|
| **Actual**: 3 sesiones a 4 hilos, spinning activo | 23.1 s | **408 %** | 94.6 s | 0.077 | 6.0 % |
| **Hilos + spinning**: encoder 2 hilos, decoder y mel 1 hilo, spinning apagado | 30.7 s | 162 % | 49.9 s | 0.102 | 8.6 % |
| Lo anterior + decoder TDT | 29.6 s | 166 % | 49.0 s | 0.099 | 4.5 % |

- La configuración actual reproduce el rango de producción (340–450 %).
- El cambio de hilos y spinning deja el CPU total en **−47 %** con **+33 %** de tiempo.
- **Texto:** entre la configuración actual y la de hilos + spinning los tokens son idénticos (889 de 889). Con el decoder TDT coinciden 479 de 498 palabras (96.2 %; 97.6 % normalizando mayúsculas y puntuación).
- **Repeticiones:** la repetición consecutiva máxima fue 2 en las tres variantes. En este audio el decoder actual no produjo el defecto que A1 corrige.

### 7.4 Carga y memoria

| Momento | RSS | Bytes privados |
|---|---|---|
| Antes de cargar | 67 MB | 49 MB |
| Pico durante la carga | 740 MB | — |
| Cargado, estable | 740 MB | 721 MB |
| Pico durante la inferencia | 865 MB (working set máximo del SO: 869 MB) | 849 MB |
| Tras destruir las sesiones, 0 s | 76 MB | — |
| Tras destruir las sesiones, 30 s | 76 MB | 54 MB |

- Crear las 3 sesiones tarda **2.3 s** con el archivo en caché; el encoder es 2.25 s de eso y es trabajo de CPU, no de disco.
- Leer los 652 MB sin caché tarda 0.23 s en este NVMe. En un disco mecánico o un SSD lento serán varios segundos **[inferencia]**.
- **No apareció el pico transitorio de ~1.3 GB** que [planner.rs:40-43](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L40-L43) da por hecho para fijar `BATCH_HEADROOM_MB = 1800`. El máximo fue ~870 MB y ocurrió durante la inferencia, no durante la carga. Una explicación posible es que el 1.3 GB venga del reciclado `LoadThenSwap`, donde coexisten dos modelos ([parakeet_engine.rs:152-154](../frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs#L152-L154)) **[inferencia]**. La medición dentro de la app (F0c del plan de lote) sigue pendiente.
- La memoria vuelve completa al destruir las sesiones, en el mismo proceso.

### 7.5 Otros puntos de comparación ya documentados

- A/B de julio ([AB_PARAKEET_EP_2026-07-20.md](AB_PARAKEET_EP_2026-07-20.md)): CPU a 0.78 s por chunk de 2 s (RTF 0.39) en streaming, máquina con RTX 3050.
- Piloto interno del 10 de septiembre: RTF ≤ 0.18 por job en la PC de desarrollo. Dingler reporta 4–28 min por hora (RTF 0.07–0.47): sus PCs llegan a ser unas 2.5 veces más lentas.
- No existe un corpus etiquetado de español para medir WER. El WER sobre AAC 64k quedó como pendiente aceptado del plan de lote ([PLAN_MIGRACION_LOTE.md](PLAN_MIGRACION_LOTE.md) líneas 15-16 y 165).

## 8. Revisión de expertos: contras de cada cambio

### 8.1 Arquitectura (contra nuestro código)

Hechos que la versión 1 no vio. Los cuatro primeros los verifiqué directamente.

1. **El drenaje ignora la compuerta y corre en los peores momentos.** En drenaje solo la presión crítica difiere ([planner.rs:129-134](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L129-L134)). Se pide al cierre de jornada ([service.rs:1371](../frontend/src-tauri/src/scheduled_recording/service.rs#L1371)) y 120 s después de abrir la app si quedó cola ([planner.rs:53](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L53), [271-276](../frontend/src-tauri/src/audio/transcription/batch/planner.rs#L271-L276)). En 8 GB la compuerta normal difiere todo mientras la persona está presente, así que casi todo el trabajo cae en el drenaje: al cerrar y a la mañana siguiente, con Outlook y Chrome arrancando **[inferencia sobre código]**.
2. **La actualización de la Store no se instala mientras haya un job en `processing`**, ni la obligatoria ([store_update.rs:122](../frontend/src-tauri/src/store_update.rs#L122)). Jobs más largos dejan menos ventanas para actualizar.
3. **Un proceso que muere a mitad de job pierde todo y no deja rastro.** Los borradores viven en un `Vec` ([transcriber.rs:97](../frontend/src-tauri/src/audio/transcription/batch/transcriber.rs#L97)) y se escriben al final. `reset_processing` reencola sin quemar intento ([batch_queue.rs:194](../frontend/src-tauri/src/database/repositories/batch_queue.rs#L194)) y `stt.batch_job` solo se emite en desenlace terminal. Un job que cuelgue el proceso se reintentaría para siempre y bloquearía la cola, que es FIFO.
4. **`finalize` guarda con el usuario que tiene sesión en ese momento, no con el dueño del job** ([service.rs:1836](../frontend/src-tauri/src/scheduled_recording/service.rs#L1836)). Tras un cambio de cuenta, el segmento de A se guardaría bajo B. Riesgo de privacidad que ya existe.
5. **El CPU que mira la compuerta es el del sistema e incluye a Maity** (`mem_sampler.rs:125-131`), muestreado cada 30–60 s.
6. **Con el lease vivo nada descarga el modelo, ni con presión crítica** (`engine.rs:530-533`; `idle_unload.rs:111`). `idle_unload` tampoco actúa dentro de la jornada.
7. **El contador de reciclado no se reinicia al descargar ni al cargar** (`onnx_lifecycle.rs`). En lote, cada ~2700 chunks dispara una recarga a mitad de job sobre un modelo recién cargado.
8. **En grabación manual sí hay alguien esperando el transcript**: el frontend navega al detalle cuando llega `ready` con `trigger === 'manual'`.
9. **La premisa de `user_away` ya es falsa:** `presence.rs:6-8` asume "una hora en ~4 min"; producción da 4–28 min.

Contras por cambio:

| Cambio | Contra principal | Severidad |
|---|---|---|
| H1 | La fórmula de la versión 1 seguía usando lógicos: dejaría 1 hilo en máquinas de 2, 4 y 6 hilos lógicos | Media |
| H1 | La sesión es una instancia única compartida con el streaming; el reciclado reconstruye sin parámetro de modo y a los ~2700 chunks volvería la config vieja en silencio | Media |
| H1 | 9 segmentos al día × job más largo engordan el atraso que pasa al drenaje | Alta en PCs lentas de 8 GB |
| H2 | `OnnxSessionOpts` lo comparten Moonshine y Canary: un campo nuevo rompe 3 literales y 13 llamadas de test | Baja |
| H3 | Pausar por presión no la alivia: el modelo sigue cargado y es parte de ella | Alta |
| H3 | `user_away()` exige 10 min sin entrada ni voz; una persona trabajando nunca vuelve a "ausente" | Alta |
| H3 | No existe "devolver a `pending` sin quemar intento"; finalizar con borradores parciales cae bajo 250 palabras y **borra el audio** | Alta |
| H4 | No ataca el incidente y toca una función que ya tuvo un self-deadlock | — |
| A1 | El decoder no tiene ningún test, y un bucle sin avance colgaría el job, la cola y la actualización | Alta |
| A1 | Menos repeticiones mueve el conteo contra el umbral de 250 palabras; un cambio a "descartado" borra el audio | Media |
| M1 | No hay vía de descarga por presión durante la jornada; en 8 GB puede llevar a presión crítica permanente | Alta |
| M2 | El costo está en el empaquetado en dos canales (provenance, `externalBin` por plataforma, VC++ app-local, delay-load de DirectML, presupuesto de fin de sesión): 2–3 semanas, no 3–5 días | Alta |

### 8.2 Windows: planificador y memoria

- **Por qué se traba hoy [doc]:** el impulso de primer plano solo cubre al proceso dueño de la ventana activa. Los procesos auxiliares de Chrome y Outlook compiten de igual a igual con nuestros hilos, y un turno dura hasta 2 ticks de reloj. [Priority Boosts](https://learn.microsoft.com/en-us/windows/win32/procthread/priority-boosts), [Scheduling Priorities](https://learn.microsoft.com/en-us/windows/win32/procthread/scheduling-priorities).
- **Bajar la prioridad sí arregla la planificación [doc, con medición]:** Microsoft puso un hilo a prioridad normal por núcleo al 100 % y, al aplicarle prioridad baja + EcoQoS, la respuesta mejoró "14% ~ 76% across the common scenarios". [Efficiency mode](https://devblogs.microsoft.com/performance-diagnostics/reduce-process-interference-with-task-manager-efficiency-mode/).
- **Lo que la prioridad no arregla [doc]:** "even an idle CPU priority process can easily interfere with system responsiveness when it uses the disk and memory" ([SetPriorityClass](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setpriorityclass)). Calor, turbo y contención de caché siguen igual; eso solo lo bajan menos hilos.
- **La prioridad de hilo no se hereda [doc]:** "All threads are created using THREAD_PRIORITY_NORMAL". Los hilos los crea ONNX Runtime, así que bajar el hilo que llama no alcanza. Vías: los callbacks de creación de hilos de ORT (`with_thread_manager` en `ort` rc.10) o un proceso hijo.
- **`PROCESS_MODE_BACKGROUND_BEGIN` nunca [PR/issue]:** recorta el working set a 32 MB y lo mantiene; Bruce Dawson midió trabajos "about 250 times as long". Chromium lo documenta como roto en Windows 11 22H2. [Dawson](https://randomascii.wordpress.com/2023/10/01/32-mib-working-sets-on-a-64-gib-machine/).
- **No bajar la clase del proceso principal [inferencia]:** arrastra la captura de audio y la UI, y los sidecars (ffmpeg, Gemma) la heredarían.
- **EcoQoS [doc]:** en Windows 10 enchufado no tiene efecto documentado. En Windows 10 con CPU híbrida, los procesos de prioridad baja van a núcleos "2-3x slower" **[PR/issue]**.
- **Modelo residente en 6–8 GB [inferencia sobre doc]:** los ~700 MB son páginas privadas modificadas; Windows no puede descartarlas, tiene que comprimirlas y escribirlas al pagefile, y traerlas de vuelta son lecturas dispersas de 4 KB, peor que releer el archivo en secuencia. En 16 GB o más sin presión, dejarlo residente sale gratis.
- **Límite duro de CPU (Job Objects) [doc]:** existe (`JOBOBJECT_CPU_RATE_CONTROL_INFORMATION`), pero dentro del proceso congelaría UI y audio; solo sirve con proceso hijo, y no es adaptativo.
- **Cómo lo hacen otros [doc]:** Windows Search frena por actividad del usuario, CPU o disco altos y memoria baja; Defender apunta a ≤ 50 % de CPU y por defecto escanea solo en reposo; Chromium limita a 2 las tareas de mejor esfuerzo cuando no puede bajar prioridad.
- **Detección de presencia [doc]:** `GetLastInputInfo` no ve video, llamadas ni juntas presenciales. `SHQueryUserNotificationState` distingue pantalla completa y modo presentación.

Salvedad del propio revisor: las citas de Microsoft Learn y del código de Chromium las leyó completas; las de blogs (Dawson, Kraus, Mozilla, Duffy) pasaron por un resumidor automático y conviene verificarlas antes de citarlas hacia fuera.

### 8.3 ONNX Runtime y CPU

- **Cuánto gira un worker [código]:** `EigenNonBlockingThreadPool.h`: `log2_spin = 20`, es decir 2^20 iteraciones antes de bloquear. Un ingeniero de Microsoft lo midió en 16–47 ms según la CPU, y anota que el giro "is treated as CPU busy in Task Manager" ([PR #27916](https://github.com/microsoft/onnxruntime/pull/27916)). Nuestro decoder vuelve a llamar cada ~0.25–0.5 ms: sus workers nunca se duermen. Confirmado en §7.2.
- **Con 1 hilo no hay pool [código]:** `thread_utils.cc`: `if (options.thread_pool_size <= 1) { return nullptr; }`. Todo corre en el hilo que llama y el flag de spinning es irrelevante.
- **El hilo que llama también trabaja [código]:** con N hilos se crean N−1 workers. Tres sesiones a 4 hilos son hasta 9 workers.
- **Costo de apagar spinning [PR/issue]:** en un i9-13900KF, DistilBERT a 4 hilos pierde 10 % de latencia y a 8 hilos 40 % ([PR #28096](https://github.com/microsoft/onnxruntime/pull/28096)). Nuestra medición con este modelo dio 1–3 % (§7.1).
- **Escalado por hilos [PR/issue]:** Parakeet v2 int8 en ARM (sherpa-onnx): 2 hilos son 1.6× más lentos que 4 y 1 hilo 2.5×. Nuestra medición en x86 dio 1.33× y 2.1× (§7.1).
- **CPUs híbridas [código]:** en cliente Windows ORT no fija afinidad ("On client best to let OS scheduler handle"). Con pocos hilos y el proceso en segundo plano, pueden caer en núcleos lentos **[inferencia]**.
- **El int8 que usamos es más lento que el fp32 [PR/issue]:** el autor del export midió RTFx 31.4 (int8) contra 35.4 (fp32) en un Ryzen 9800X3D. El int8 gana en tamaño (652 MB contra 2.44 GB). [Benchmarks de onnx-asr](https://istupakov.github.io/onnx-asr/benchmarks/).
- **Otra cuantización [PR/issue]:** un tercero midió un encoder con cuantización estática por canal 2× más rápido, con validación de calidad débil (5 muestras). Línea a explorar, no para el hotfix.
- **Pico de carga [doc]:** `session.save_external_prepacked_constant_initializers` permite mapear en memoria los pesos ya preparados. Hay que generarlos en la máquina de cada usuario.
- **Decoder TDT de referencia [código]:** NeMo usa `max_symbols = 10`, onnx-asr 10 y sherpa-onnx 5. **Ninguna referencia usa 3.** La justificación del PR de Meetily ("matches NVIDIA NeMo") es falsa según el código de NeMo. Una versión más estricta de la misma regla perdía palabras en sherpa-onnx ([#2605](https://github.com/k2-fsa/sherpa-onnx/issues/2605)). Las duraciones del modelo v3 sí son `[0,1,2,3,4]`.
- **Reparto de costo [PR/issue]:** un tercero midió encoder ~97.8 %, mel ~1.1 % y decoder ~1.1 % a 8 hilos. Nuestra medición a 4 hilos dio 6 % para el decoder (§7.3).

## 9. Plan revisado

Cada punto indica en qué se apoya. Lo medido es de §7 y vale para la máquina de desarrollo.

### 9.1 Antes de programar (1 hora)

**Consultar `stt.batch_job` cruzando `gate` × tier × `wall_ms`**, y la distribución de `cpu_cores` y RAM del piloto en `device.profile`. Si la mayoría de los jobs de 8 GB sale por `drain`, el problema principal es el drenaje y la memoria, y los hilos son secundarios.

### 9.2 Hotfix 0.2.64

| # | Qué | Base | Efecto esperado | Esfuerzo |
|---|---|---|---|---|
| 1 | **Telemetría por job**: `threads`, `chunks`, `active_ms`, `load_ms`, tier, RAM disponible al inicio y mínima, CPU propio promedio y máximo; más un evento de job iniciado | Los tres revisores lo ponen primero | Permite saber si el hotfix funcionó y separar CPU de memoria. Iniciados menos terminados da los jobs muertos a mitad, hoy invisibles | 0.5 día |
| 2 | **`decoder_joint` y `nemo128` a 1 hilo** | **[medido]** §7.2; **[código]** de ORT | Elimina 2 de los 3 pools. El decode gasta 38 % menos CPU y tarda 1.6 s más por cada 5 min de audio | 2–3 h |
| 3 | **Spinning apagado en el encoder** | **[medido]** §7.1 | −33 % de CPU con 4 hilos, +1 % de tiempo. Sin cambio en el texto | 1 h, junto con el anterior |
| 4 | **Hilos del encoder sobre núcleos físicos**: `(físicos / 2).clamp(1, 2)` | **[medido]** §7.1 y §7.3; corrección de arquitectura y Windows | Junto con 2 y 3: −47 % de CPU total, +33 % de tiempo. En 2 núcleos / 4 hilos deja 1 hilo: 2.1× más lento, pero un núcleo libre | 3–4 h, con el perfil propagado al reciclado |
| 5 | **Ajuste remoto de parámetros** (hilos, spinning) vía `maity.system_config` | Arquitectura: la Store no tiene rollback rápido | Permite revertir sin release; aplica en el siguiente job porque el modelo se recarga | 0.5 día |
| 6 | **Tres correcciones chicas**: reiniciar el contador de reciclado al cargar; ignorar filas `processing` rancias en la actualización al abrir; comparar `job.user_id` antes de finalizar | Arquitectura, hechos 2, 4 y 7 | Cierra un riesgo de privacidad y dos bugs que el hotfix agravaría | 0.5 día |

Los puntos 2–4 tocan el mismo sitio ([onnx_providers.rs:243-256](../frontend/src-tauri/src/audio/transcription/onnx_providers.rs#L243-L256)). Conviene una función nueva `build_session_with(...)` y dejar `build_session` intacta para Moonshine y Canary.

### 9.3 Requiere un spike de 1 día antes de decidir

| Qué | Base | Por qué no entra directo |
|---|---|---|
| **Prioridad baja de los hilos de cómputo** (`THREAD_PRIORITY_LOWEST` en el hilo que llama y en los workers del encoder vía `with_thread_manager`) | Los tres revisores; medición de Microsoft | Hay que verificar que `with_thread_manager` de `ort` rc.10 funciona en Windows, y que no hay inversión de prioridad con el hilo de captura de audio. Si el spike sale bien, es el cambio de mayor efecto sobre "se traba" |
| **Que el drenaje de arranque respete la presencia** y que los jobs manuales no se difieran | Arquitectura, hechos 1 y 8 | Depende de lo que diga la consulta de §9.1 |

### 9.4 Fuera del hotfix

| Cambio | Decisión | Razón |
|---|---|---|
| H3, pausar entre chunks | Rediseñar | La condición de pausa está mal definida, deja el modelo clavado en RAM sin tope y puede borrar audio si se finaliza a medias. Hace falta una señal nueva de actividad reciente y un `requeue` |
| H4, `spawn_blocking` en la carga | Release normal | No ataca el incidente |
| A1, decoder TDT | Release posterior, detrás de un flag | Cambia el texto, el decoder no tiene tests, no hay corpus de referencia y el beneficio medido fue chico: 2× menos llamadas sobre un 6 % del job, y sin repeticiones que corregir en el audio probado. Si se porta, con tope 10 y no 3 |
| M1, modelo residente | Solo en 16 GB o más | En 6–8 GB es probablemente dañino; necesita su propio vigilante de presión |
| M2, proceso aparte | Proyecto de 2–3 semanas | Es la arquitectura correcta a largo plazo (prioridad y memoria resueltas de raíz), pero no un hotfix |
| Otra cuantización del encoder | Explorar | 2× publicado por un tercero, calidad sin validar |

### 9.5 No traer de Handy ni de Meetily

| Qué | Por qué |
|---|---|
| Su configuración de sesión ONNX | Es más agresiva que la nuestra: hilos por default y ejecución paralela |
| Migrar a GGUF / transcribe-cpp como Handy | Handy#2074 (asignación de 5.47 GB) y Handy#1884 (más lento con GPU integrada) siguen abiertos |
| Decodificar el archivo entero a RAM como Meetily | Nuestro decode por ventanas de 60 s ya es mejor |
| Pasar el audio completo en una sola llamada como Handy | Falla con audios de más de ~7 min (Handy#1332) |
| El tope de 3 tokens por frame de Meetily | Ninguna implementación de referencia lo usa |

## 10. Correcciones a la versión 1 de este reporte

| La versión 1 decía | Corrección | Fuente |
|---|---|---|
| H1: `(lógicos / 4).clamp(1, 2)` | Repetía el error de lógicos contra físicos que el mismo reporte señalaba | Arquitectura, Windows |
| H1 alarga el job 1.5–2× | 1.33× medido con 2 hilos | §7.1 |
| "Nadie espera ese transcript en vivo" | Falso para grabaciones manuales | Arquitectura |
| H3 cabe en el hotfix (4–6 h) | No entra como estaba escrito; son 2–3 días más QA | Arquitectura, Windows |
| A1 con `MAX_TOKENS_PER_STEP = 3` | Usar 10 como NeMo y onnx-asr | ONNX Runtime |
| A1: ~3× menos llamadas al decoder | 2.03× medido | §7.2 |
| M1 "hay que medirlo antes de elegir" | En 6–8 GB es peor que recargar; solo conviene en 16 GB o más | Windows, arquitectura |
| M2: 3–5 días | 2–3 semanas | Arquitectura |
| "Bajar la prioridad de un solo hilo no cubre los hilos de ORT" | `with_thread_manager` permite crear nosotros los hilos del pool | Arquitectura, Windows |
| "Solo el reciclado usa `spawn_blocking`" | Solo el de tier Low | Arquitectura |
| Pico transitorio de carga de ~1.3 GB (tomado de un comentario del código) | No apareció al medir: 740 MB al cargar, 865 MB en inferencia | §7.4 |

## 11. Diarización para juntas presenciales con un solo micrófono

**El problema:** hoy "quién habla" se decide por canal (micrófono = usuario, sistema = interlocutor). En una junta presencial varias personas hablan por el mismo micrófono y todo queda etiquetado como el usuario.

**Precedente a tomar como referencia:** Hyprnote, hoy `fastrepl/anarlog` (Tauri + Rust, MIT, commit `36715ccb`), agregó el 2026-09-02 diarización local por lote sobre `ort`, con detección de junta presencial y huellas de voz **[código]**.
- `crates/pyannote-local/src/pipeline.rs`: ventanas de 10 s con paso de 2 s, embeddings sobre habla limpia, umbral de clustering 0.7045.
- `assign_words` cruza cada palabra con el turno de mayor solape.
- `apply_local_diarization` corre después del ASR, solo sobre canales sin etiqueta; si falla, conserva la transcripción.
- Detección presencial (`in_person_capture`): canal de sistema con ≤ 3 s de habla y al menos 2 participantes esperados según el calendario.

### 11.1 Candidatos

| Candidato | Licencia de los pesos | Tamaño | Hablantes | Error publicado en micrófono lejano (AMI-SDM) | Costo en CPU publicado | Integración en Rust |
|---|---|---|---|---|---|---|
| **Verificación "usuario / otros"** con CAM++ o WeSpeaker ResNet34 | WeSpeaker CC-BY-4.0; CAM++ Apache-2.0 según fuente secundaria | ~27 MB | 2 etiquetas | No aplica | RTF 0.013 por hilo (CAM++) | Directa sobre `ort` rc.10 |
| **NVIDIA Nemotron-3-Diarization** (Sortformer v3, 2026-09-23) | OpenMDW-1.1, comercial, sin registro | 401 MB | Máx. 8, con solapes | **11.14 %** | "~30× tiempo real" en Apple M3; nada en x86 | `parakeet-rs` exige `ort` rc.13 |
| **Pipeline tipo pyannote** (segmentation-3.0 + embeddings + clustering), como Hyprnote | segmentation-3.0 MIT (ver riesgo legal) | ~35 MB | Sin tope global | ~20–22 % (pyannote 3.1: 22.4; community-1: 19.9) | RTF 0.2 en un i7-1165G7 (sherpa-onnx #2355) | Alta: ya existe en Rust + `ort` |
| speakrs (community-1 completo) | Deriva de CC-BY-4.0 | — | Con solapes | 19.7 % | No publica CPU | Exige `ort` rc.13 y enlaza Intel MKL |
| sherpa-onnx | Por modelo | 5.7 MB + embedding | Por umbral | No publica | 0.2 en i7-1165G7 | Trae su propio ONNX Runtime estático |

Descartados: **pyannote-rs** (80 % de error medido por un tercero; un colaborador de Meetily lo descartó: "was not very accurate in my experience"); **Sortformer 4spk-v1, DiariZen y Reverb** (pesos no comerciales); **Sortformer v2 / v2.1** (máximo 4 hablantes); **pyannote.audio, WhisperX, diart, NeMo** (requieren Python); **FluidAudio** (solo Apple).

**Meetily no tiene diarización** en su edición abierta, pese a la descripción del repo. Su README dice "Speaker diarization is also planned for PRO". Handy tampoco.

### 11.2 Recomendación

**Paso 1, versión mínima: "usuario / otros".**
- Un modelo de embeddings compara cada tramo del micrófono contra la huella del usuario.
- La huella sale gratis de las videollamadas, donde el canal del micrófono solo lo contiene a él. Conviene enrolar solo con ventanas en las que el canal del sistema esté en silencio, para que el eco de los altavoces no contamine **[inferencia]**.
- Corre solo si el canal del sistema está en silencio y el micrófono tiene más de una voz. La mayoría de las grabaciones no paga nada.
- Costo estimado: 0.5–2 min por hora de habla **[inferencia, extrapolado del RTF publicado]**.
- Umbrales en uso en otros proyectos: Hyprnote exige coseno ≥ 0.62 y margen ≥ 0.08 sobre el segundo candidato.

**Paso 2, versión completa:** comparar en audio propio Nemotron-3 contra el pipeline tipo pyannote. El trabajo del paso 1 se conserva en ambos caminos, porque sigue haciendo falta para saber cuál de los hablantes es el usuario.

### 11.3 Riesgos

- **Suma CPU a un problema de CPU.** El pipeline tipo pyannote agregaría 6–12 min por hora de audio en un portátil de 4 núcleos **[inferencia]**, contra los 4–28 min del ASR.
- **Nadie publica calidad en español con micrófono lejano**, ni consumo de RAM de ningún candidato. Lo único en español es CALLHOME telefónico: pyannote 3.1 27.3 %, Sortformer v2 21.1 % (arXiv 2509.26177).
- **El modelo de embeddings importa más que el umbral.** En 30 juntas reales (OpenWhispr #2449), el mismo tipo de modelo pasó de reconocer al 44 % de las personas a 91 % cambiando solo los pesos. Ninguno se probó en español.
- **Desajuste acústico:** si el usuario hace llamadas con diadema y las juntas con el micrófono del portátil, la huella y la prueba no coinciden.
- **Zona gris legal:** segmentation-3.0 se publica como MIT pero se entrenó con datos (DIHARD, MSDWild) que prohíben uso comercial; los autores de DiariZen publican sus pesos como no comerciales por esa razón. Nemotron-3 no tiene esa ambigüedad.
- **Nemotron-3 tiene dos semanas**, el export ONNX es de un tercero y el español no figura entre sus idiomas de entrenamiento listados.
- **Detectar "junta presencial" solo por audio no es fiable:** Hyprnote usa además el calendario ("A solo memo and a two-person meeting sound the same to the recorder"). Nosotros no tenemos calendario.

## 12. Lo que no se pudo verificar

- **Si en Dingler el atasco es CPU o memoria.** Ningún cambio de hilos arregla la paginación. La consulta de §9.1 y la telemetría de §9.2 lo separan.
- **Cuánto se alarga el job con 2 hilos en un portátil de 4 núcleos / 8 hilos** del piloto, donde 4 hilos saturan los núcleos físicos, y en corridas de más de 20 min con throttling térmico.
- **Que `with_thread_manager` de `ort` rc.10 funcione en Windows** para fijar la prioridad de los workers.
- **Origen del 1.3 GB** que el planner da por hecho: no apareció en la medición fuera de la app.
- **Calidad del decoder TDT en español:** no hay corpus etiquetado. La medición solo dice cuánto difiere del actual.
- **Comportamiento de Job Objects, límites de CPU y CPU Sets dentro de MSIX.**
- **Retención de memoria de ORT dentro de nuestro proceso Rust** tras destruir la sesión (en Python volvió completa).
- **RTF y RAM de cualquier candidato de diarización** en un portátil x86 de 4 núcleos.
- **Licencia de los pesos CAM++ "zh-en advanced"** y del `embedding.onnx` de Hyprnote.
- **Issues de CPU alto o fuga de memoria en Meetily:** la búsqueda devolvió cero, lo que no prueba ausencia.
- **GitHub Discussions** de Handy y Meetily: el MCP no las expone.
- **Citas de blogs** en §8.2 (Dawson, Kraus, Mozilla, Duffy): extraídas por un resumidor automático.

## 13. Fuentes

**Repos en commits fijos**
- Handy: <https://github.com/cjpais/Handy/tree/a94b403e0610049fafa54b0a4077db2945084dd8>
- transcribe-rs: <https://github.com/cjpais/transcribe-rs/tree/49356e1359f1725adac9d491aeb892be37b15d89>
- vad-rs: <https://github.com/cjpais/vad-rs/tree/2a412ed858695b9251f3f5a1a20d95b59fa7c498>
- Meetily: <https://github.com/Zackriya-Solutions/meetily/tree/a2cb62e827da7ef59f65064c97233efb2313878e>
- Hyprnote / anarlog: <https://github.com/fastrepl/anarlog> (commit `36715ccb21978187ea417bb68bd5647efcc37ef8`)

**ONNX Runtime**
- Hilos y spinning: <https://onnxruntime.ai/docs/performance/tune-performance/threading.html>
- Duración del giro: <https://github.com/microsoft/onnxruntime/pull/27916>
- Costo de apagar spinning: <https://github.com/microsoft/onnxruntime/pull/28096>
- Afinidad en CPUs híbridas: <https://github.com/microsoft/onnxruntime/pull/19318>
- Prepacking y memoria: <https://github.com/microsoft/onnxruntime/issues/21448>
- Arena: <https://github.com/microsoft/onnxruntime/issues/11627>
- Cuantización: <https://onnxruntime.ai/docs/performance/model-optimizations/quantization.html>
- Opciones de `ort` 2.0.0-rc.10 verificadas en el registro local de Cargo: `with_intra_op_spinning` (`session/builder/impl_config_keys.rs:96`), `with_thread_manager` (`session/builder/impl_options.rs:239`), `with_optimized_model_path` (`session/builder/impl_options.rs:96`).

**Decoder TDT y modelo**
- Meetily, commit del decoder: <https://github.com/Zackriya-Solutions/meetily/commit/240b9ee4cfe0f89bc741a8bd551edfb934f9cc30>
- sherpa-onnx, palabra perdida: <https://github.com/k2-fsa/sherpa-onnx/issues/2605>
- Benchmarks de onnx-asr: <https://istupakov.github.io/onnx-asr/benchmarks/>
- Escalado por hilos en sherpa-onnx: <https://k2-fsa.github.io/sherpa/onnx/pretrained_models/offline-transducer/nemo-transducer-models.html>
- Export ONNX de Parakeet v3: <https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx>

**Windows**
- Priority Boosts: <https://learn.microsoft.com/en-us/windows/win32/procthread/priority-boosts>
- Scheduling Priorities: <https://learn.microsoft.com/en-us/windows/win32/procthread/scheduling-priorities>
- Efficiency mode (medición): <https://devblogs.microsoft.com/performance-diagnostics/reduce-process-interference-with-task-manager-efficiency-mode/>
- Quality of Service: <https://learn.microsoft.com/en-us/windows/win32/procthread/quality-of-service>
- Job Objects, límite de CPU: <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_cpu_rate_control_information>
- CPU Sets: <https://learn.microsoft.com/en-us/windows/win32/procthread/cpu-sets>
- Working set de 32 MiB (Dawson): <https://randomascii.wordpress.com/2023/10/01/32-mib-working-sets-on-a-64-gib-machine/>
- Windows Search, back-off: <https://learn.microsoft.com/en-us/troubleshoot/windows-client/shell-experience/windows-search-performance-issues>
- Defender, límite de CPU: <https://learn.microsoft.com/en-us/defender-endpoint/troubleshoot-mdav-scan-issues>

**Diarización**
- Nemotron-3: <https://huggingface.co/nvidia/Nemotron-3-Diarization>
- pyannote: <https://huggingface.co/pyannote/speaker-diarization-community-1>, <https://huggingface.co/pyannote/segmentation-3.0>
- speakrs: <https://github.com/avencera/speakrs>
- sherpa-onnx, RTF en portátil: <https://github.com/k2-fsa/sherpa-onnx/issues/2355>
- WeSpeaker ResNet34-LM: <https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM>
- 3D-Speaker (CAM++): <https://github.com/modelscope/3D-Speaker>
- OpenWhispr, 30 juntas reales: <https://github.com/OpenWhispr/openwhispr/issues/2449>
- Meetily sobre pyannote-rs: <https://github.com/Zackriya-Solutions/meetily/issues/230>
- Error por idioma: <https://arxiv.org/html/2509.26177>

**Mediciones propias**
- Scripts y resultados del benchmark: carpeta `bench\` del scratchpad de la sesión (`results_all.csv`, `bench_matrix.py`, `bench_load.py`). El audio temporal se borró.
