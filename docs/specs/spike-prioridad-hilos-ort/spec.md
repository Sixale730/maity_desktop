---
slug: spike-prioridad-hilos-ort
repo: maity_desktop
status: approved
base_commit: eb4f84feb52c2248813e3f7e83612aa38398c251
approved_at: 2026-10-09T15:00:00-06:00
---

# Spec: bajar la prioridad de los hilos de cómputo de ONNX Runtime en el lote (apagado por defecto) y medir P5

## Contexto

En el hotfix 0.2.64 la transcripción por lote baja a `THREAD_PRIORITY_LOWEST` el hilo que llama a Parakeet mientras la persona usa la PC, para que Windows atienda primero a sus programas (`batch/thread_priority.rs`). Pero ONNX Runtime crea sus propios hilos de cómputo (el pool intra-op del encoder) y esos siguen en prioridad normal: Windows no hereda la prioridad del hilo que llama. Con la configuración por defecto el encoder corre con 2 hilos (el que llama + 1 de ONNX), así que cerca de la mitad del trabajo pesado sigue compitiendo de igual a igual con la persona.

`ort` 2.0.0-rc.10 permite crear nosotros esos hilos (`SessionBuilder::with_thread_manager`). Este spike lo implementa **detrás de un flag remoto apagado por defecto**, baja y sube la prioridad de esos hilos por chunk con la misma regla que el hilo que llama, y deja lista la medición P5 (¿responde mejor la PC con un job corriendo?). Es el paso 2 del artifact "Lote en PCs de 16 GB" y el punto de §9.3 de `docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md`.

### Decisiones tomadas con el usuario
1. **Implementar apagado + medir** (2026-10-09). El flag `lower_ort_workers` vive en `desktop_batch_tuning` y su default compilado es `false`. Encenderlo para usuarios es otro cambio: la investigación pide antes la alerta de capacidad (con prioridad baja la transcripción tarda más).
2. **Prioridad por chunk**, igual que el hilo que llama: `Lowest` si la persona está (`chunk_priority` de `thread_priority.rs`), `Normal` si no; al terminar el chunk los hilos vuelven a `Normal`.
3. **Medición P5 con sonda automática + confirmación a mano** (2026-10-09): un proceso en prioridad normal mide cuánto se retrasa su trabajo con un job corriendo, con hilos de ONNX en normal y en baja; Julio confirma abriendo Chrome y Outlook.
4. **Fuera:** arreglar el aumento de prioridad de cpal para el hilo del micrófono (hallazgo lateral, ver Hechos) y la telemetría del flag.

### Hechos ya verificados durante el planeo (no re-investigar)
- `Cargo.lock:4267-4268` y `:4279-4280` — `ort` y `ort-sys` en `2.0.0-rc.10`. `frontend/src-tauri/Cargo.toml:135` y `:275` (Windows): `ort = { version = "2.0.0-rc.10" }`, features por defecto; ningún feature condiciona la API de hilos.
- `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ort-2.0.0-rc.10/src/session/builder/impl_options.rs:239-245` — `pub fn with_thread_manager<T: ThreadManager + Any + 'static>(mut self, manager: T) -> Result<Self>`. Mete el manager en un `Arc`, lo pasa a `SessionOptionsSetCustomThreadCreationOptions/CreateThreadFn/JoinThreadFn`, y el `Arc` vive en los extras de la `Session` (`impl_commit.rs:208-209`). **No necesita pool global** y convive con `with_intra_threads` en el mismo builder.
- `.../ort-2.0.0-rc.10/src/environment.rs:163-182` — el trait:
  ```rust
  pub struct ThreadWorker { data: *mut c_void, worker: ort_sys::OrtThreadWorkerFn }
  unsafe impl Send for ThreadWorker {}
  impl ThreadWorker { pub fn work(self) { ... } }   // el loop completo del worker; regresa al apagar el pool
  pub trait ThreadManager {
      type Thread;
      fn create(&mut self, worker: ThreadWorker) -> crate::Result<Self::Thread>;
      fn join(thread: Self::Thread) -> crate::Result<()>;
  }
  ```
  `create` se llama a través de un puntero `*mut` sacado del `Arc`: el estado compartido del manager va con mutabilidad interior (atómicos/`Mutex`). `thread_create`/`thread_join` (`environment.rs:184-225`) envuelven en `catch_unwind`; si `create` falla, ORT recibe un handle nulo. `ThreadWorker` es `Send`: se mueve a `std::thread::spawn`.
- Un pool intra-op de tamaño N crea N−1 hilos y el que llama participa (comportamiento de ORT, no verificado en código local). Con `intra_threads = 1` no hay hilos de ONNX. Los hilos se crean al crear la sesión y viven toda la sesión (y se recrean al reciclar): para cambiar su prioridad por chunk hay que **guardar su handle** y llamar `SetThreadPriority` desde afuera.
- `frontend/src-tauri/src/audio/transcription/onnx_providers.rs:186-190` — `SessionTuning { intra_threads: Option<usize>, allow_spinning: bool }` (`Copy`). `:212-213` `build_session` delega en `build_session_with(model_path, opts, SessionTuning::legacy())`. `:217-221` firma de `build_session_with(model_path, opts, tuning)`; la cadena del builder en `:282-296` (`with_optimization_level` → `with_execution_providers` → `with_intra_threads` → `with_intra_op_spinning` → `with_parallel_execution` → `commit_from_file`): ahí va el `.with_thread_manager(..)`. Únicos llamadores de `build_session_with`: `build_session` (`:213`) y `parakeet_engine/model.rs:168`. No hay `ort::init`/`EnvironmentBuilder` en el repo.
- `frontend/src-tauri/src/parakeet_engine/model.rs:59-77` — `parakeet_session_tuning(label, physical, logical, cfg)`: `"encoder-model"` → `cfg.encoder_threads` o `(physical/2).clamp(1,2)`; el resto → `cfg.small_threads` (1). `:119-188` `init_session` lee `HardwareProfile` y `remote_config::current()` y llama a `build_session_with` en `:168`; comentario `:160-162`: el reciclado (`recycle_reload` → `ParakeetModel::new`) hereda el mismo tuning. Tests de hilos en `model.rs:546-581`.
- `frontend/src-tauri/src/audio/transcription/batch/thread_priority.rs` — `ChunkPriority { Lowest, Normal }` (`:27`), `chunk_priority(input_idle)` (`:37-42`, `None` = presente = `Lowest`), `LowestPriorityGuard` `!Send` con `enter()` (`:64-86`: `GetCurrentThread` + `GetThreadPriority` + `SetThreadPriority(THREAD_PRIORITY_LOWEST)`) y `Drop` que restaura (`:94-106`); fuera de Windows devuelve `None` (`:88-91`). Reglas de cabecera (`:12-19`): nunca `*_MODE_BACKGROUND_BEGIN`, nunca bajar la clase de prioridad del proceso. Tests `:115`, `:134` (Windows, en hilo propio), `:156`.
- `frontend/src-tauri/src/audio/transcription/batch/transcriber.rs:464` — `transcribe_chunk(engine, chunk)`: normaliza el pico y, dentro de `spawn_blocking`, decide `chunk_priority(presence::input_idle())` y entra `LowestPriorityGuard::enter()` (`:477`) antes de `handle.block_on(engine.transcribe_audio(samples))`.
- `frontend/src-tauri/src/audio/transcription/batch/remote_config.rs` — `TierTuning` (`:60`, todo `Option`, `#[serde(default)]`), `EffectiveTuning` (`:88`), `Default` (`:107-128`), `layer()` (`:151`), static `CURRENT` (`:241-260`, debe coincidir con `Default`: lo asserta `defaults_son_la_garantia`, `:575-594`). Patrón a seguir: `allow_spinning` (`:71`, `:99`, `:119`, `:158-159`, `:256`).
- `frontend/src-tauri/src/audio/transcription/batch/mod.rs:29-38` — declaraciones `pub mod` del lote (agregar `ort_threads` en orden alfabético).
- Candados: `parakeet_engine.rs:580-601` — `transcribe_audio` toma `current_model.write().await` (RwLock de tokio) durante toda la inferencia; el worker de streaming (`transcription/worker.rs:1164`) usa el mismo `Arc<ParakeetEngine>`. Ningún hilo de captura toca candados del motor. El riesgo de inversión de prioridad es el worker de streaming esperando un chunk del lote (≤ ~30 s, FIFO); hoy el vivo está apagado (`LIVE_TRANSCRIPTION_KILL_SWITCH`).
- Hallazgo lateral (fuera de alcance): cpal 0.15.3 `host/wasapi/stream.rs:325-333` pasa un thread id como `HANDLE` a `SetThreadPriority(THREAD_PRIORITY_TIME_CRITICAL)` e ignora el error: el hilo del micrófono corre en prioridad normal. `wasapi_loopback.rs:163` es un `std::thread::spawn` normal. En el repo nadie usa MMCSS.
- `docs/BENCHMARKS_STT.md:51` — P5 pendiente: "Respuesta de la PC bajo carga: tiempo de abrir Chrome u Outlook con un job corriendo, a prioridad normal y baja". El arnés `bench_vad_sobre_sesiones` (`transcriber.rs`, `#[ignore]`) muestra cómo cargar Parakeet sin AppHandle: `ParakeetEngine::new_with_models_dir(Some(models))` → `discover_models()` → `load_model("parakeet-tdt-0.6b-v3-int8")`; `ChannelDecoder::spawn` para decodificar.

## Alcance

### Dentro
- Módulo nuevo `batch/ort_threads.rs`: registro de hilos de ONNX vivos (handles), manager que implementa `ort::environment::ThreadManager` (crea hilos con nombre y los registra; los saca del registro al unirlos), función para aplicar `Lowest`/`Normal` a todos los registrados, y un guard por chunk que baja y restaura.
- Campo remoto `lower_ort_workers` (`bool`, default `false`) en `desktop_batch_tuning`.
- `build_session_with` acepta un manager opcional; Parakeet lo pasa **solo** al encoder, solo con el flag encendido y solo si tiene más de 1 hilo intra-op.
- `transcribe_chunk` aplica la prioridad del chunk también a los hilos de ONNX cuando el flag está encendido.
- Arnés de medición P5: test `#[ignore] bench_prioridad_hilos` (job en bucle con prioridad forzada) + sonda Python + README del experimento con los criterios fijados antes de medir.
- Documentación de la regla y del flag.

### Fuera
- Encender el flag para usuarios (requiere la alerta de capacidad, paso 4 del artifact).
- Telemetría del flag o de la prioridad de los hilos.
- Moonshine y Canary (siguen por `build_session`, sin manager).
- El aumento de prioridad del hilo del micrófono en cpal y MMCSS.
- Cambiar hilos, spinning o el gate del lote.

## Criterios de aceptación

- **AC-1** — El registro aplica la prioridad a los hilos registrados y los olvida al unirse: en Windows, un hilo registrado queda en `THREAD_PRIORITY_LOWEST` tras `apply(Lowest)` y vuelve a `THREAD_PRIORITY_NORMAL` tras `apply(Normal)` (leído con `GetThreadPriority` desde el propio hilo); tras `unregister` el hilo ya no se toca; fuera de Windows `apply` no hace nada. Evidencia: `cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::ort_threads` → `test result: ok`.
- **AC-2** — `lower_ort_workers` existe en `TierTuning` (`Option<bool>`) y `EffectiveTuning` (`bool`), default compilado `false` en `Default` y en `CURRENT`, y un JSON `{"global":{"lower_ort_workers":true}}` lo enciende. Evidencia: `cargo test --lib audio::transcription::batch::remote_config` → ok, con `defaults_son_la_garantia` assertando `false`.
- **AC-3** — Con el flag apagado las sesiones se crean exactamente como hoy (sin `with_thread_manager`); con el flag encendido solo `encoder-model` con `intra_threads > 1` recibe el manager. Evidencia: test de la función pura de decisión en `model.rs` (tabla: flag on/off × encoder/decoder/nemo128 × 1/2 hilos) y `cargo test --lib parakeet_engine` + `cargo test --lib audio::transcription::onnx_providers` en verde.
- **AC-4** — Por chunk: con el flag encendido y la persona presente, los hilos registrados quedan en `Lowest` durante la inferencia y vuelven a `Normal` al terminar, también si la inferencia falla (guard con `Drop`); con la persona ausente o el flag apagado no se tocan. Evidencia: test del guard en `ort_threads.rs` con hilos registrados y lectura de prioridad; `transcriber.rs` usa el guard dentro del mismo `spawn_blocking` que `LowestPriorityGuard`.
- **AC-5** — Existe el arnés P5: `#[ignore] bench_prioridad_hilos` corre la inferencia de una sesión en bucle durante `MAITY_BENCH_SECONDS` con la prioridad forzada por `MAITY_BENCH_PRIORITY` (`normal|lowest`) y el flag encendido, opcionalmente con `MAITY_BENCH_ENCODER_THREADS`; sin `MAITY_BENCH_AUDIO` no hace nada (no corre en CI). Evidencia: `cargo test --lib audio::transcription` compila y lo reporta como `ignored`.
- **AC-6** — La sonda y el protocolo existen: `scripts/stt_bench/2026-10-09_prioridad_hilos/probe.py` lanza un proceso por hilo lógico en prioridad normal, cada uno repite una unidad de trabajo fija y guarda la duración de cada vuelta; escribe un CSV y p50/p95/p99. El `README.md` de la carpeta fija ANTES de medir el criterio: con `lowest`, el p95 de la sonda baja al menos 10 % frente a `normal` y el job no tarda más del doble. Evidencia: los dos archivos; `python probe.py --help` sale con 0.
- **AC-7** — Documentado: regla del flag en `docs/TRANSCRIPTION_PIPELINE.md` (qué hace, que está apagado, que encenderlo requiere la alerta de capacidad, que los hilos viven toda la sesión y se recrean al reciclar) y P5 en `docs/BENCHMARKS_STT.md` con el protocolo y el estado "listo para medir". La medición en sí y la confirmación con Chrome/Outlook son manuales (`verify.md` `manual[2]` y `manual[3]`). Evidencia: los dos docs contienen `lower_ort_workers`.

## Qué NO hacer
- No encender `lower_ort_workers` por defecto ni en el `CURRENT` compilado.
- No usar `PROCESS_MODE_BACKGROUND_BEGIN`/`THREAD_MODE_BACKGROUND_BEGIN` ni bajar la clase de prioridad del proceso (reglas de `thread_priority.rs:12-19`: recortan el working set).
- No fijar la prioridad una sola vez dentro del hilo al crearlo: sería permanente y bajaría también el trabajo con la persona ausente.
- No activar un pool global de hilos (`with_global_thread_pool`): cambia a TODAS las sesiones (Moonshine, Canary, Silero).
- No pasar el manager a sesiones con 1 hilo intra-op (no hay hilos de ONNX que bajar) ni a Moonshine/Canary.
- No tocar cpal ni la captura de audio.
- No correr la medición P5 mientras corre el banco de STT u otra carga.
- No `git push`: lo hace Julio.
