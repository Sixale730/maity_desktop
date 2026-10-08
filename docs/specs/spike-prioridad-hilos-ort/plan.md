# Plan: bajar la prioridad de los hilos de cómputo de ONNX Runtime en el lote (apagado por defecto) y medir P5

Spec: `spec.md` · Verificación: `verify.md`

## Tareas

El bloque JSON es la fuente de verdad para `/spec-execute`: se copia verbatim a `args.plan`.
Campos por tarea: `id` (único), `title`, `files` (rutas relativas, no vacío), `deps` (ids), `risk` (`low` = 0 refutadores; `medium` = 2; `high` = 2 + lente de seguridad + implementador Opus), `tdd` (solo si `verify.tests` es true), `suites` (claves de `verify.suites`; vacío = `verify.default`), `verify` (comandos propios; vacío = usar suites), `criteria` (ids AC-n), `commit` (mensaje exacto, con tag de fase).

```json
{
  "spec": "spike-prioridad-hilos-ort",
  "phaseTag": "S5",
  "tasks": [
    {
      "id": "A1",
      "title": "Modulo ort_threads: registro de hilos de ONNX, ThreadManager propio y guard de prioridad por chunk",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/ort_threads.rs",
        "frontend/src-tauri/src/audio/transcription/batch/mod.rs"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": ["cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::ort_threads"],
      "criteria": ["AC-1", "AC-4"],
      "commit": "feat(lote): registro de hilos de ONNX con ThreadManager propio y guard de prioridad por chunk (S5)"
    },
    {
      "id": "A2",
      "title": "Flag remoto lower_ort_workers en desktop_batch_tuning, apagado por defecto",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/remote_config.rs"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": ["cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::remote_config"],
      "criteria": ["AC-2"],
      "commit": "feat(lote): flag remoto lower_ort_workers, apagado por defecto (S5)"
    },
    {
      "id": "A3",
      "title": "build_session_with acepta un manager opcional y Parakeet lo pasa solo al encoder con el flag encendido",
      "files": [
        "frontend/src-tauri/src/audio/transcription/onnx_providers.rs",
        "frontend/src-tauri/src/parakeet_engine/model.rs"
      ],
      "deps": ["A1", "A2"],
      "risk": "medium",
      "tdd": false,
      "suites": ["batch", "parakeet"],
      "verify": [],
      "criteria": ["AC-3"],
      "commit": "feat(parakeet): hilos del encoder con ThreadManager propio cuando lower_ort_workers está encendido (S5)"
    },
    {
      "id": "A4",
      "title": "transcribe_chunk aplica la prioridad del chunk a los hilos de ONNX y arnes #[ignore] bench_prioridad_hilos",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/transcriber.rs"
      ],
      "deps": ["A1", "A2", "A3"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": ["cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch"],
      "criteria": ["AC-4", "AC-5"],
      "commit": "feat(lote): la prioridad del chunk también baja los hilos de ONNX y arnés de medición P5 (S5)"
    },
    {
      "id": "B1",
      "title": "Sonda P5 y protocolo con criterio fijado antes de medir",
      "files": [
        "scripts/stt_bench/2026-10-09_prioridad_hilos/probe.py",
        "scripts/stt_bench/2026-10-09_prioridad_hilos/README.md"
      ],
      "deps": [],
      "risk": "low",
      "tdd": false,
      "suites": [],
      "verify": ["cd /c/maity_desktop/scripts/stt_bench/2026-10-09_prioridad_hilos && python probe.py --help"],
      "criteria": ["AC-6"],
      "commit": "docs(stt): P5 — sonda de respuesta de la PC y protocolo de prioridad de hilos (S5)"
    },
    {
      "id": "C1",
      "title": "Documentar el flag y P5 listo para medir",
      "files": [
        "docs/TRANSCRIPTION_PIPELINE.md",
        "docs/BENCHMARKS_STT.md"
      ],
      "deps": ["A4", "B1"],
      "risk": "low",
      "tdd": false,
      "suites": [],
      "verify": ["cd /c/maity_desktop && grep -c lower_ort_workers docs/TRANSCRIPTION_PIPELINE.md docs/BENCHMARKS_STT.md"],
      "criteria": ["AC-7"],
      "commit": "docs(lote): regla del flag lower_ort_workers y P5 listo para medir (S5)"
    }
  ]
}
```

## Parte A — Código

### A1. Módulo `ort_threads`
1. Crear `frontend/src-tauri/src/audio/transcription/batch/ort_threads.rs` con cabecera de comentario en el estilo de `thread_priority.rs` (por qué existe, reglas que no se revierten: ver spec § Qué NO hacer).
2. `pub(crate) struct WorkerRegistry` con `Mutex<Vec<(u64 /*id*/, isize /*HANDLE crudo*/)>>` y un contador atómico de ids. Métodos:
   - `register(raw_handle: isize) -> u64`, `unregister(id: u64)`;
   - `apply(&self, p: ChunkPriority)` — en Windows, `SetThreadPriority(HANDLE(h), THREAD_PRIORITY_LOWEST | THREAD_PRIORITY_NORMAL)` sobre cada handle registrado, ignorando y registrando con `warn!` (con límite) los fallos; fuera de Windows no hace nada;
   - `len()` para tests.
   Usar `.lock().map_err(..)`/`if let Ok(..)`, nunca `.lock().unwrap()` (regla de CLAUDE.md).
3. `pub(crate) static ENCODER_WORKERS: LazyLock<Arc<WorkerRegistry>>`.
4. `pub(crate) struct PriorityThreadManager { registry: Arc<WorkerRegistry> }` que implementa `ort::environment::ThreadManager` con `type Thread = (u64, Arc<WorkerRegistry>, std::thread::JoinHandle<()>)`:
   - `create(&mut self, worker: ThreadWorker)`: `std::thread::Builder::new().name("maity-ort-intra".into()).spawn(move || worker.work())`; en Windows obtener el handle con `std::os::windows::io::AsRawHandle` sobre el `JoinHandle` y registrarlo; devolver `Ok((id, registry, handle))`. Mapear el error de `spawn` a `ort::Error` (ver qué constructor expone rc.10, p. ej. `ort::Error::new`).
   - `join((id, registry, h))`: `registry.unregister(id)` ANTES de `h.join()`; mapear el panic del join a `ort::Error`.
   - `create` se llama a través de un `*mut` del `Arc` (spec § Hechos): el manager no guarda estado mutable fuera del `Arc<WorkerRegistry>`.
5. `pub(crate) struct WorkerPriorityGuard { registry: Arc<WorkerRegistry> }`: `enter(registry, p: ChunkPriority) -> Option<Self>` aplica `Lowest` y devuelve `Some` solo si `p == Lowest`; `Drop` aplica `Normal`.
6. En `batch/mod.rs` agregar `pub mod ort_threads;` en orden alfabético (`:29-38`).
7. Tests (Windows con `#[cfg(windows)]`, como `thread_priority.rs:134`): hilos propios que esperan en un canal, se registran con su handle, se aplica `Lowest` → el hilo lee `GetThreadPriority` = `THREAD_PRIORITY_LOWEST`; `Normal` → `THREAD_PRIORITY_NORMAL`; `unregister` → `len()` baja y `apply` ya no lo toca; el guard baja al entrar y restaura en `Drop` (también si el cuerpo hace panic dentro de `catch_unwind`); `enter(.., Normal)` devuelve `None` y no toca nada. Fuera de Windows, `apply` es no-op.
- Importadores conocidos: ninguno todavía (A3 y A4).
- Resultado esperado: el módulo compila y sus tests pasan; nada del resto del lote cambia.

### A2. Flag remoto `lower_ort_workers`
1. En `remote_config.rs` seguir el patrón de `allow_spinning` (spec § Hechos): `pub lower_ort_workers: Option<bool>` en `TierTuning`, `pub lower_ort_workers: bool` en `EffectiveTuning`, `false` en `Default` y en el static `CURRENT`, y la capa en `layer()`.
2. Comentario en el campo: qué hace, que está apagado a propósito y que encenderlo requiere la alerta de capacidad.
3. Tests: `defaults_son_la_garantia` assertando `!d.lower_ort_workers`; un JSON `{"global":{"lower_ort_workers":true}}` lo enciende; un tier lo sobreescribe.
- Resultado esperado: el JSON remoto viejo (sin el campo) se sigue leyendo igual (`#[serde(default)]`).

### A3. Manager en la creación de sesiones de Parakeet
1. En `onnx_providers.rs` agregar `pub fn build_session_with_manager(model_path, opts, tuning, manager: Option<PriorityThreadManager>)` con la misma lógica que hoy tiene `build_session_with`; si `manager` es `Some`, encadenar `.with_thread_manager(m)?` justo después de `.with_intra_op_spinning(..)` (`:286`). `build_session_with` pasa a delegar en ella con `None`. `build_session` no cambia.
2. En `parakeet_engine/model.rs` agregar la función pura `pub(crate) fn wants_worker_manager(label: &str, tuning: &SessionTuning, cfg: &EffectiveTuning) -> bool` = `cfg.lower_ort_workers && label == "encoder-model" && tuning.intra_threads.unwrap_or(1) > 1`.
3. En `init_session` (`:160-176`) llamar a `build_session_with_manager` con `Some(PriorityThreadManager { registry: ENCODER_WORKERS.clone() })` cuando `wants_worker_manager` sea `true`, y `None` si no. Log `info!` de una línea cuando se usa.
4. Tests en `model.rs`: tabla de `wants_worker_manager` (flag on/off × `encoder-model`/`decoder_joint-model`/`nemo128` × 1/2 hilos). Los tests existentes de `onnx_providers.rs` y `model.rs` siguen verdes.
- Importadores conocidos: `build_session_with` solo lo llaman `build_session` y `model.rs:168` (spec § Hechos).
- Resultado esperado: con el flag apagado el builder es idéntico al de hoy.

### A4. Prioridad por chunk en `transcribe_chunk` y arnés P5
1. Partir `transcribe_chunk` en `transcribe_chunk_with(engine, chunk, priority: ChunkPriority)` y un `transcribe_chunk` que calcula `chunk_priority(presence::input_idle())` y delega. Dentro del `spawn_blocking`, junto al `LowestPriorityGuard` actual, si `remote_config::current().lower_ort_workers` entrar `WorkerPriorityGuard::enter(ENCODER_WORKERS.clone(), priority)`. Los dos guards viven hasta terminar `block_on`.
2. Test `#[tokio::test(flavor = "multi_thread", worker_threads = 2)] #[ignore] async fn bench_prioridad_hilos()`: sin `MAITY_BENCH_AUDIO` regresa. Con ella: lee `MAITY_BENCH_MODELS`, `MAITY_BENCH_FFMPEG`, `MAITY_BENCH_PRIORITY` (`normal|lowest`), `MAITY_BENCH_SECONDS` (default 60) y `MAITY_BENCH_ENCODER_THREADS` (opcional); aplica un `remote_config` con `lower_ort_workers = true` (y `encoder_threads` si viene) ANTES de cargar el motor; carga Parakeet como `bench_vad_sobre_sesiones`; decodifica el canal izquierdo de `audio.mp4` con `ChannelDecoder`, lo trocea con `EnergyGate` + `chunk_region` y llama a `transcribe_chunk_with` en bucle con la prioridad forzada hasta cumplir los segundos; imprime chunks, segundos de audio procesados, tiempo de pared y `proc_cpu_ms`, y cuántos hilos tenía `ENCODER_WORKERS`.
- Importadores conocidos: `process_region` llama a `transcribe_chunk`.
- Resultado esperado: con el flag apagado el comportamiento es idéntico al de hoy; el arnés aparece como `ignored`.

## Parte B — Medición

### B1. Sonda P5 y protocolo
1. `probe.py` (Python 3, solo stdlib + numpy): `--threads N` (default `os.cpu_count()`), `--seconds S` (60), `--out archivo.csv`. Lanza N procesos (`multiprocessing`) en prioridad normal; cada uno repite una unidad de trabajo fija (p. ej. producto de matrices numpy de 200×200 con `OMP_NUM_THREADS=1`) y anota la duración de cada vuelta. Al final escribe el CSV (proceso, vuelta, ms) e imprime p50/p95/p99 agregados. `--help` sale con 0.
2. `README.md`: pregunta, criterio fijado ANTES de medir (con `lowest`, p95 de la sonda ≥ 10 % menor que con `normal`, y el job no tarda más del doble), las tres condiciones × 3 repeticiones, la segunda serie con `MAITY_BENCH_ENCODER_THREADS=4`, los comandos exactos (variables de entorno del test de A4) y la regla de no medir con el banco de STT u otra carga. Confirmación a mano con Chrome y Outlook. Sección "Resultado: pendiente".

## Parte C — Documentación

### C1. Regla del flag y P5
1. `docs/TRANSCRIPTION_PIPELINE.md`: subsección "Prioridad de los hilos de ONNX (`lower_ort_workers`)": qué hace, apagado por defecto, que solo aplica al encoder con más de 1 hilo, que los hilos viven toda la sesión y se recrean al reciclar (el flag se lee al crear la sesión: cambiarlo remoto actúa en la siguiente carga del modelo), que encenderlo requiere la alerta de capacidad, y las reglas de la spec § Qué NO hacer.
2. `docs/BENCHMARKS_STT.md`: en la fila de P5 de "Pendientes", apuntar al protocolo `scripts/stt_bench/2026-10-09_prioridad_hilos/README.md` y al flag `lower_ort_workers`, con estado "listo para medir".

## Verificación

Ver `verify.md`. Cada tarea corre sus `suites` o `verify`; después, 2 refutadores independientes (0 si `risk: low`) intentan demostrar que no cumple sus `criteria`. Una sola corrección por tarea.

## Commit

Un commit por tarea con el mensaje de `commit`. **Sin `git push`** — lo hace Julio.
