# Plan: hotfix 0.2.64 del lote — garantía de memoria con ausencia abortable, config remota, telemetría, CPU y finalize

Spec: `spec.md` · Verificación: `verify.md`

## Tareas

El bloque JSON es la fuente de verdad para `/spec-execute`: se copia verbatim a `args.plan`.
Campos por tarea: `id` (único), `title`, `files` (rutas relativas, no vacío), `deps` (ids), `risk` (`low` = 0 refutadores; `medium` = 2; `high` = 2 + lente de seguridad + implementador Opus), `tdd` (solo si `verify.tests` es true), `suites` (claves de `verify.suites`; vacío = `verify.default`), `verify` (comandos propios; vacío = usar suites), `criteria` (ids AC-n), `commit` (mensaje exacto, con tag de fase).

`planner.rs` (A2, A3, A4, E1, B2, C2), `transcriber.rs` (A4, D3, D4, C1), `batch/mod.rs` (B1, D3, D4) y
`docs/TELEMETRIA.md` (C2, C3) se comparten A PROPÓSITO y EN SECUENCIA (cadena de `deps`), igual que en #83 y en
`fixes-pre-0262`: cada tarea agrega su propio cambio sobre el anterior. `check-spec` lo reporta como "already owned": es
intencional. Motor serial, nunca `--parallel`.

```json
{
  "spec": "hotfix-0264-lote",
  "phaseTag": "S3",
  "tasks": [
    {
      "id": "A1",
      "title": "Cola del lote: manuales primero, reset que cuenta intento, requeue sin intento y stats de atraso",
      "files": ["frontend/src-tauri/src/database/repositories/batch_queue.rs"],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib database::repositories::batch_queue"
      ],
      "criteria": ["AC-1"],
      "commit": "feat(lote): cola — manuales primero, reset que cuenta intento, requeue sin intento y stats de atraso (S3)"
    },
    {
      "id": "B1",
      "title": "remote_config: tuning del lote con defaults compilados, merge por tier, parser tolerante y cache local",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/remote_config.rs",
        "frontend/src-tauri/src/audio/transcription/batch/mod.rs"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::remote_config"
      ],
      "criteria": ["AC-8"],
      "commit": "feat(lote): tuning del lote con defaults compilados y caché local (remote_config) (S3)"
    },
    {
      "id": "A2",
      "title": "Compuerta nueva: piso unico, rama de ausencia con piso propio, drenaje que solo relaja, CPU sin la propia, espera al arrancar y al reanudar, descarga al diferir",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/planner.rs",
        "frontend/src-tauri/src/audio/transcription/batch/presence.rs",
        "frontend/src-tauri/src/logging/telemetry/lifecycle.rs"
      ],
      "deps": ["A1", "B1"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::planner",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::presence",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib logging::telemetry::lifecycle"
      ],
      "criteria": ["AC-2", "AC-3", "AC-4"],
      "commit": "feat(lote): compuerta con piso único, rama de ausencia con piso propio, espera al arrancar/reanudar y descarga al diferir (S3)"
    },
    {
      "id": "A3",
      "title": "Planner: recuperacion inmediata que cuenta intento, manuales primero, descarte de segmentos cortos sin cargar el modelo, tope por pasada, deferred en el status y snapshot de la cola",
      "files": ["frontend/src-tauri/src/audio/transcription/batch/planner.rs"],
      "deps": ["A2"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::planner"
      ],
      "criteria": ["AC-4", "AC-5", "AC-6"],
      "commit": "feat(lote): recuperación inmediata que cuenta intento, manuales primero, descarte de segmentos cortos sin cargar el modelo y tope por pasada (S3)"
    },
    {
      "id": "A4",
      "title": "Aborto por regreso: JobOptions y BatchError en el transcriptor, chequeo entre chunks, requeue sin intento y descarga del modelo",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/transcriber.rs",
        "frontend/src-tauri/src/audio/transcription/batch/planner.rs"
      ],
      "deps": ["A3"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::transcriber",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::planner"
      ],
      "criteria": ["AC-7"],
      "commit": "feat(lote): abortar el job entre chunks si la persona vuelve — requeue sin gastar intento y descarga del modelo (S3)"
    },
    {
      "id": "E1",
      "title": "Finalize con motivo: FailReason reintentable o deterministico, dueno esperado, disposicion en el planner y reuso del transcripts.json",
      "files": [
        "frontend/src-tauri/src/scheduled_recording/service.rs",
        "frontend/src-tauri/src/audio/transcription/batch/planner.rs"
      ],
      "deps": ["A4"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib scheduled_recording",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::planner",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib database::repositories::batch_queue"
      ],
      "criteria": ["AC-20", "AC-21", "AC-22"],
      "commit": "fix(lote): finalize con motivo — sin voz no se reintenta, dueño distinto regresa a pendiente y no se re-transcribe lo que ya está en disco (S3)"
    },
    {
      "id": "E2",
      "title": "El contador de reciclado de Parakeet vuelve a cero al cargar el modelo",
      "files": [
        "frontend/src-tauri/src/audio/transcription/onnx_lifecycle.rs",
        "frontend/src-tauri/src/parakeet_engine/parakeet_engine.rs"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::onnx_lifecycle",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib parakeet_engine"
      ],
      "criteria": ["AC-23"],
      "commit": "fix(parakeet): el contador de reciclado vuelve a cero al cargar el modelo (S3)"
    },
    {
      "id": "B2",
      "title": "Lectura remota de desktop_batch_tuning por PostgREST con ultimo valor conocido, modo por persona por RPC tolerante a 404 y refresh desde el planner",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/remote_config.rs",
        "frontend/src-tauri/src/audio/transcription/batch/planner.rs"
      ],
      "deps": ["E1", "B1"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::remote_config",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::planner"
      ],
      "criteria": ["AC-9", "AC-10"],
      "commit": "feat(lote): lectura remota de desktop_batch_tuning por PostgREST con último valor conocido, y modo por persona por RPC tolerante a 404 (S3)"
    },
    {
      "id": "D1",
      "title": "build_session_with con hilos y espera activa por sesion (Moonshine y Canary intactos) y nucleos fisicos en el perfil de hardware",
      "files": [
        "frontend/src-tauri/src/audio/transcription/onnx_providers.rs",
        "frontend/src-tauri/src/audio/hardware_detector.rs"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::onnx_providers",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::hardware_detector"
      ],
      "criteria": ["AC-15", "AC-19"],
      "commit": "feat(onnx): build_session_with con hilos y espera activa por sesión; núcleos físicos en el perfil de hardware (S3)"
    },
    {
      "id": "D2",
      "title": "Parakeet por sesion: encoder sobre nucleos fisicos, decoder y mel a 1 hilo, spinning apagado, tambien en el reciclado",
      "files": ["frontend/src-tauri/src/parakeet_engine/model.rs"],
      "deps": ["B1", "D1"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib parakeet_engine"
      ],
      "criteria": ["AC-16"],
      "commit": "perf(parakeet): encoder sobre núcleos físicos, decoder y mel a 1 hilo, espera activa apagada — también en el reciclado (S3)"
    },
    {
      "id": "D3",
      "title": "Silero en el lote detras del trait VoiceGate, con la compuerta de energia como respaldo",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/silero_gate.rs",
        "frontend/src-tauri/src/audio/transcription/batch/energy_gate.rs",
        "frontend/src-tauri/src/audio/transcription/batch/transcriber.rs",
        "frontend/src-tauri/src/audio/transcription/batch/mod.rs"
      ],
      "deps": ["A4", "B1"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::silero_gate",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::energy_gate",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::chunker"
      ],
      "criteria": ["AC-17"],
      "commit": "feat(lote): detector de voz Silero en el lote detrás de VoiceGate, con la compuerta de energía como respaldo (S3)"
    },
    {
      "id": "D4",
      "title": "Prioridad minima del hilo que infiere con la persona presente y ffmpeg del lote en BELOW_NORMAL",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/thread_priority.rs",
        "frontend/src-tauri/src/audio/transcription/batch/transcriber.rs",
        "frontend/src-tauri/src/audio/transcription/batch/decoder.rs",
        "frontend/src-tauri/src/audio/transcription/batch/mod.rs"
      ],
      "deps": ["D3"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::thread_priority",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::decoder"
      ],
      "criteria": ["AC-18"],
      "commit": "perf(lote): prioridad mínima del hilo que infiere con la persona presente y ffmpeg del lote en BELOW_NORMAL (S3)"
    },
    {
      "id": "C1",
      "title": "Metricas por job: tiempo de carga, RAM minima, CPU propia por GetProcessTimes y configuracion de la sesion",
      "files": [
        "frontend/src-tauri/src/audio/transcription/batch/transcriber.rs",
        "frontend/src-tauri/src/utils.rs"
      ],
      "deps": ["D4"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib utils",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch"
      ],
      "criteria": ["AC-11"],
      "commit": "feat(lote): métricas por job — tiempo de carga, RAM mínima, CPU propia y configuración de la sesión (S3)"
    },
    {
      "id": "C2",
      "title": "Evento stt.batch_job_started y campos nuevos en stt.batch_job y stt.batch_deferred (catalogo Rust + TS + doc)",
      "files": [
        "frontend/src-tauri/src/logging/telemetry/catalog.rs",
        "frontend/src/lib/telemetry-events.ts",
        "docs/TELEMETRIA.md",
        "frontend/src-tauri/src/audio/transcription/batch/planner.rs"
      ],
      "deps": ["C1", "B2"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription::batch::planner",
        "cd /c/maity_desktop/frontend && node scripts/lint-telemetry.js"
      ],
      "criteria": ["AC-12"],
      "commit": "feat(telemetria): stt.batch_job_started y campos nuevos en stt.batch_job / stt.batch_deferred (S3)"
    },
    {
      "id": "C3",
      "title": "physical_cores en device.profile, bloque batch_queue en ambos latidos, tier real en el nativo y queries de atraso y capacidad",
      "files": [
        "frontend/src-tauri/src/logging/commands.rs",
        "frontend/src-tauri/src/logging/mem_sampler.rs",
        "frontend/src/services/healthHeartbeatService.ts",
        "docs/TELEMETRIA.md"
      ],
      "deps": ["C2"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib logging::commands",
        "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib logging::mem_sampler",
        "cd /c/maity_desktop/frontend && npm run test",
        "cd /c/maity_desktop/frontend && node scripts/lint-telemetry.js"
      ],
      "criteria": ["AC-13", "AC-14"],
      "commit": "feat(telemetria): physical_cores en device.profile, atraso de la cola en ambos latidos y tier real en el nativo (S3)"
    },
    {
      "id": "U1",
      "title": "UI: por que espera una transcripcion (deferred) y aviso de grabacion manual sin voz",
      "files": [
        "frontend/src/lib/tauri-events.ts",
        "frontend/src/features/conversations/components/pendingLabel.ts",
        "frontend/src/features/conversations/components/pendingLabel.test.ts",
        "frontend/src/features/conversations/components/PendingTranscriptionsBlock.tsx",
        "frontend/src/contexts/RecordingPostProcessingProvider.tsx"
      ],
      "deps": ["E1"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend && npm run test"
      ],
      "criteria": ["AC-24"],
      "commit": "feat(lote): la UI dice por qué espera una transcripción y avisa cuando una grabación manual no tenía voz (S3)"
    },
    {
      "id": "Z1",
      "title": "Docs: reglas del hotfix 0.2.64 en PLAN_MIGRACION_LOTE, TRANSCRIPTION_PIPELINE y CLAUDE.md",
      "files": [
        "docs/PLAN_MIGRACION_LOTE.md",
        "docs/TRANSCRIPTION_PIPELINE.md",
        "CLAUDE.md"
      ],
      "deps": ["C3", "U1", "D2", "E2", "B2"],
      "risk": "low",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_desktop/frontend && node scripts/lint-telemetry.js"
      ],
      "criteria": ["AC-25"],
      "commit": "docs(lote): reglas del hotfix 0.2.64 — piso único, ausencia con aborto, Silero, hilos, prioridad y config remota (S3)"
    }
  ]
}
```

Rutas Rust relativas a `frontend/src-tauri/src/`. Los hechos con `ruta:línea` están en `spec.md` § Hechos ya verificados:
no re-explorar. `cargo test` en FOREGROUND con timeout 600000. Nunca `python -c` / `node -e`. Mutex con
`.lock().map_err()` o `unwrap_or_else(|e| e.into_inner())`, nunca `.lock().unwrap()`. Políticas nuevas = funciones PURAS
tabuladas en tests (patrón de `gate()`, `is_orphan`, `recovery_action`).

## Parte A — garantía de memoria

### A1. Cola: manuales primero, reset que cuenta intento, requeue, stats
1. `database/repositories/batch_queue.rs:92-113` `next_pending_excluding`: cambiar el `ORDER BY id ASC` por
   `ORDER BY CASE WHEN trigger_kind = 'manual' THEN 0 ELSE 1 END, id ASC`. Doc-comment: "los manuales tienen a alguien
   esperando; la jornada no". Conservar `next_pending` como wrapper.
2. Nueva `pub async fn reset_processing_counting(pool, max_attempts: i64) -> Result<u64>`: `UPDATE ... SET attempts =
   attempts + 1, last_error = 'interrupted', status = CASE WHEN attempts + 1 >= ? THEN 'failed' ELSE 'pending' END,
   updated_at = datetime('now') WHERE status = 'processing'`. Doc-comment con el porqué (un job que tumba la app se
   repetía en cada arranque, bloqueaba la cola FIFO y la actualización de la Store, `store_update.rs:122`). Borrar
   `reset_processing` (`:194-203`) o dejarla `#[cfg(test)]`; actualizar `reset_processing_revive_jobs_abandonados`
   (`:535-545`) a la nueva semántica.
3. Nueva `pub async fn requeue(pool, id, reason: &str) -> Result<bool>`: `SET status='pending', last_error=?,
   updated_at=datetime('now') WHERE id=? AND status='processing'`. NO toca `attempts`. Doc-comment: usos
   `user_returned` (aborto) y `owner_mismatch`.
4. Nueva `pub struct QueueStats { pub pending: i64, pub processing: i64, pub failed: i64, pub oldest_pending_age_s:
   Option<i64> }` (`serde::Serialize`, `Clone`, `Copy`) y `pub async fn queue_stats(pool) -> Result<QueueStats>` con UNA
   consulta: `SELECT SUM(status='pending'), SUM(status='processing'), SUM(status='failed'), MIN(CASE WHEN
   status='pending' THEN created_at END)`; la edad se calcula en Rust contra `datetime('now')` leído en la misma
   consulta (ambos UTC). Sin filtro por usuario (es el atraso de la máquina).
5. Tests (mismo `setup_pool`): `next_pending_prioriza_manuales` (manual con `id` mayor sale antes que un `rotation`
   más viejo; dos manuales FIFO); `reset_processing_counting_quema_intento_y_agota_a_failed` (5 resets con max 5 ⇒
   `failed`, `last_error == "interrupted"`); `requeue_conserva_attempts_y_solo_desde_processing`; `queue_stats_cuenta_y_mide_la_antiguedad`.
- Importadores conocidos: `planner.rs:262` (`reset_processing`), `:435` (`next_pending_excluding`), `store_update.rs:500`
  (`processing_count`, intacto), `database/batch_queue_commands.rs` (`list_active`/`retry_failed`, intactos).
- Resultado esperado: el repo ofrece las cuatro primitivas que A2–A4, E1 y C3 consumen; la UI sigue mostrando
  "reintento N" porque `attempts` sube con cada `interrupted`.

### B1. remote_config: tipos, defaults, merge, parser tolerante, caché
1. Nuevo `audio/transcription/batch/remote_config.rs` + `pub mod remote_config;` en `batch/mod.rs` (y una línea en su
   doc de módulo). Tipos: `#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)] pub enum BatchMode {
   Normal, AwayOnly, Off }` (`rename_all = "snake_case"`), `pub enum VadKind { Silero, Energy }`; `#[derive(Default,
   Deserialize, Serialize, Clone, Debug)] #[serde(default)] pub struct TierTuning { mode: Option<BatchMode>, floor_mb:
   Option<u64>, footprint_mb: Option<u64>, away_floor_mb: Option<u64>, startup_wait_s: Option<u64>, stale_sample_s:
   Option<u64>, cpu_max_pct: Option<f32>, max_jobs_per_pass: Option<usize>, encoder_threads: Option<usize>,
   small_threads: Option<usize>, allow_spinning: Option<bool>, vad: Option<VadKind>, low_ram_gb: Option<u8>,
   short_segment_secs: Option<f64> }`; `pub struct BatchTuning { v: Option<u32>, global: TierTuning, tiers:
   BTreeMap<String, TierTuning> }` (`#[serde(default)]`); `#[derive(Clone, Copy, Debug, PartialEq)] pub struct
   EffectiveTuning { ... }` con todos los campos resueltos y `impl Default` = los defaults de AC-8.
2. `pub fn resolve(tuning: Option<&BatchTuning>, tier: &str) -> EffectiveTuning`: defaults ← `global` ← `tiers[tier]`,
   validando rangos por campo (`encoder_threads 1..=8`, `small_threads 1..=4`, `floor_mb ≥ 128`, `footprint_mb
   128..=4096`, `away_floor_mb ≥ 128`, `startup_wait_s ≤ 3600`, `stale_sample_s 30..=900`, `cpu_max_pct 10..=100`,
   `max_jobs_per_pass 1..=20`, `low_ram_gb 4..=64`, `short_segment_secs 0..=120`); valor fuera de rango ⇒ `warn!` +
   default del campo. `pub fn parse(json: &str) -> Option<BatchTuning>` (`serde_json::from_str(...).ok()`; campos
   desconocidos se ignoran por default de serde).
3. Estado: `static CURRENT: RwLock<EffectiveTuning>` (std) + `static PERSON_MODE: RwLock<Option<BatchMode>>`;
   `pub fn current() -> EffectiveTuning` (lectura fail-safe: lock envenenado ⇒ `Default`), `pub fn person_mode() ->
   Option<BatchMode>`, `pub fn apply(tuning: Option<&BatchTuning>, tier: &str)`, `pub fn set_person_mode(Option<BatchMode>)`.
4. Caché con `tauri_plugin_store::StoreExt` igual que `stt_corrections.rs:32-40,281`: `STORE_FILE = "batch_tuning.json"`,
   claves `tuning` (JSON del `BatchTuning`), `person_mode`, `fetched_at` (rfc3339). `pub fn init_from_store<R:
   Runtime>(app: &AppHandle<R>)` (lee y aplica con el tier de `HardwareProfile::detect().performance_tier.as_str()`),
   `pub fn persist<R>(app, tuning: &BatchTuning, person_mode: Option<BatchMode>)`.
5. Tests: `defaults_son_la_garantia` (todos los valores de AC-8); `tier_gana_a_global_y_global_a_default`;
   `json_parcial_y_campos_desconocidos`; `json_invalido_da_none`; `rango_invalido_cae_al_default` (`encoder_threads:
   0`, `floor_mb: 10`); `mode_y_vad_en_snake_case`.
- Importadores conocidos: ninguno todavía (A2, A3, B2, D2, D3 lo consumen).
- Resultado esperado: `remote_config::current()` devuelve la garantía compilada aunque nunca haya red.

### A2. Compuerta nueva
1. `logging/telemetry/lifecycle.rs`: `static LAST_RESUME: Mutex<Option<Instant>>` escrito en `spawn_alive_ticker`
   cuando `resume.is_some()` (`:584-611`, junto a la emisión de `app.resumed`) y `pub(crate) fn since_last_resume() ->
   Option<Duration>`. Doc de 2 líneas: lo consume el gate del lote para no cargar el modelo justo al reanudar.
2. `batch/presence.rs`: `is_away(input_idle, voice_silence_ms, recording_active: bool)`: `voice_away =
   voice_silence_ms.map_or(!recording_active, |ms| ms >= away_ms)` (sin dato de voz CON grabación activa ⇒ no es
   ausencia: pasa durante el `take()` de una rotación); `pub(crate) fn input_idle()`; `user_away(recording_active)`.
   Actualizar `ausente_exige_entrada_quieta_y_silencio` y agregar el caso "grabación activa sin dato de voz NO es ausencia".
3. `batch/planner.rs`: borrar `BATCH_HEADROOM_MB`, `BATCH_HEADROOM_WARM_MB`, `CPU_MAX_PCT` y `required_headroom_mb`
   (y sus tests); importar `remote_config::{EffectiveTuning, BatchMode}`. `GateInputs` gana `memory_gb: u8, cpu_cores:
   u8, proc_cpu_pct: Option<f32>, since_start: Duration, since_resume: Option<Duration>, sample_age_s: Option<u64>,
   trigger_manual: bool, tuning: EffectiveTuning, person_mode: Option<BatchMode>` (sigue `Copy`). Nuevo `pub(crate)
   enum GateBranch { Normal, Away, Drain }` + `fn branch(i) -> GateBranch` (Away si `user_away && mode != Off`; Drain
   si `drain`; Normal) y `gate()` reescrita con las reglas 1–7 de AC-2 (modo efectivo = `person_mode.unwrap_or(tuning.mode)`;
   `effective_cpu = (cpu_pct - proc_cpu_pct / cpu_cores.max(1)).max(0)`; razones nuevas `floor|away_floor|startup_wait|
   stale_sample|no_sample|mode_off|mode_away_only`). `gate_path(i)` devuelve el nombre de la rama.
4. `defer_actions(reason, drain, model_loaded) -> DeferActions { clear_drain, unload_model }` pura (AC-3). En
   `process_queue` rama `Defer`: `emit_deferred_latched` → `if a.clear_drain { DRAIN=false }` → `if a.unload_model {
   unload_stt(app, "batch_deferred") }` → `return`.
5. `collect_gate_inputs(trigger_manual)` llena los campos nuevos: `HardwareProfile::detect()` (`memory_gb`, `cpu_cores`),
   `mem_sampler::last_sample()` (avail, cpu, `proc_cpu_pct`, edad), `PLANNER_STARTED: OnceLock<Instant>` (fijado en
   `run()`), `lifecycle::since_last_resume()`, `remote_config::current()` / `person_mode()`, `presence::user_away(recording_active)`.
6. Tests: `gate_tabla` nueva (≥ 24 casos: 8 GB presente difiere por `floor`; 8 GB ausente con 950 MB pasa por `away`;
   ausente con 850 MB difiere `away_floor`; ausente con Critical difiere `pressure`; drain con Elevated pasa; drain con
   700 MB difiere `floor` (ya no ignora memoria); drain con CPU 90 difiere `cpu`; CPU 85 con Maity al 400 % en 8 núcleos
   ⇒ efectiva 35 ⇒ pasa; 8 GB `since_start` 5 min difiere `startup_wait` y a los 11 min pasa; manual exento de la
   espera pero no del piso; 8 GB sin muestra difiere `no_sample`; 16 GB sin muestra pasa; `sample_age_s` 300 en 8 GB
   difiere `stale_sample`; `mode_off` difiere hasta manuales; `mode_away_only` presente difiere, ausente pasa, manual
   pasa; 16 GB con 1500 MB frío pasa y con 1300 difiere; modelo residente con 600 pasa; streaming activo difiere en
   toda rama) + `drain_solo_relaja` (tabla de ≥ 12 entradas: si `Normal` da `Go`, `Drain` da `Go`) +
   `defer_actions_tabla` + `gate_path_es_la_rama`.
- Importadores conocidos: `planner.rs` es el único llamador de `gate`/`gate_path`; `presence::user_away` solo lo usa el
  planner; `since_last_resume` nuevo.
- Resultado esperado: una PC de 8 GB con la persona presente nunca carga el modelo; ausente carga solo si caben 900 MB;
  el drenaje ya no ignora memoria ni CPU; al diferir el modelo se descarga.

### A3. Recuperación inmediata, manuales primero, descarte corto, tope por pasada, deferred, snapshot
1. `run()`: fijar `PLANNER_STARTED`; `startup_recovery` ANTES de `sleep(STARTUP_DELAY)`, con hasta 10 reintentos de 3 s si
   `db_pool` da `None`; dentro usa `reset_processing_counting(&pool, MAX_ATTEMPTS)` (log con cuántas quedaron `failed`).
   El `request_drain()` por backlog se conserva (el gate lo sujeta con `startup_wait`).
2. `read_segment_duration(folder) -> Option<f64>` (lee `metadata.json.duration_seconds`, mismo molde que
   `read_meeting_name`) y `short_segment_discard(trigger_kind, duration_secs, min_secs) -> bool` puras. En
   `process_queue`, tras `next_pending_excluding` y ANTES de `collect_gate_inputs`: si aplica ⇒ `claim` →
   `complete(discarded)` → `remove_audio_artifacts` en `spawn_blocking` (best-effort) → `emit_status(discarded)` →
   `emit_batch_job(... outcome "discarded", discard_reason "short_segment", audio_secs = duración)` → `continue`.
   `emit_batch_job` gana `extra: serde_json::Map` (o campos opcionales) para `discard_reason`.
3. `should_stop_pass(processed, drain, max) -> bool` pura; `process_queue` corta la pasada al llegar a
   `tuning.max_jobs_per_pass` fuera de drain (los demás esperan al siguiente despertar; `NOTIFY.notify_one()` si quedó
   pendiente, para no esperar 5 min).
4. `deferred_label(reason) -> Option<&'static str>` pura (`floor|away_floor|pressure|no_sample|stale_sample ⇒ "memory"`,
   `cpu ⇒ "cpu"`, `mode_off|mode_away_only ⇒ "mode_off"`, resto `None`). En la rama `Defer`, si `job.trigger_kind ==
   "manual"` y hay etiqueta: `emit_status_deferred(app, folder, Some(label))` — extender `emit_status` con un
   parámetro `deferred: Option<&str>` (campo aditivo `"deferred"` del payload; `null` cuando no aplica).
5. `static QUEUE_STATS: Mutex<Option<QueueStats>>` + `pub(crate) fn queue_stats_snapshot() -> Option<QueueStats>`;
   refrescar al final de `process_queue` y en cada despertar del loop (`BatchQueueRepository::queue_stats`).
6. Tests: `short_segment_discard_tabla` (manual 5 s ⇒ false; rotation 29.9 ⇒ true; rotation 30.0 ⇒ false; auto_close 7
   ⇒ true; None ⇒ false), `should_stop_pass_tabla`, `deferred_label_tabla`, `read_segment_duration` con un
   `metadata.json` temporal (`tempfile` ya es dev-dep si existe; si no, `std::env::temp_dir()` + nombre único).
- Importadores conocidos: `emit_status` se llama en 6 sitios del planner (todos pasan `None` salvo el nuevo).
- Resultado esperado: un job que tumba la app llega a `failed` en 5 arranques y la Store puede actualizar; los 7 s de
  Melissa se descartan sin cargar 740 MB; una manual nunca espera detrás de jornadas diferidas.

### A4. Aborto por regreso
1. `batch/transcriber.rs`: `pub(crate) struct JobOptions { pub branch: GateBranch, pub vad: VadKind }` con `Default`
   (`Normal`, `remote_config::current().vad`); `pub(crate) enum BatchError { Aborted(&'static str), Failed(String) }`
   (`Display`); `transcribe_folder(app, folder, output_filename, opts: &JobOptions) -> Result<BatchMetrics,
   BatchError>`; `should_abort(branch, input_idle: Option<Duration>) -> bool` pura (AC-7). En `process_region`, antes de
   cada `transcribe_chunk`: `if should_abort(opts.branch, presence::input_idle()) { return Err(BatchError::Aborted("user_returned")) }`.
   El lease se suelta por `Drop`. El comando dev pasa `&JobOptions::default()` y mapea `BatchError` a `String`.
2. `planner.rs::process_queue`: construir `JobOptions { branch: branch(&inputs), vad: inputs.tuning.vad }`; en
   `Err(BatchError::Aborted(reason))`: `requeue(&pool, job.id, reason)`, `emit_status(pending)`, `unload_stt(app,
   "batch_aborted")`, `emit_batch_job(... outcome "aborted", TelemetryStatus::Skipped, sin métricas)`, y `return`
   (la pasada termina: la persona está usando la PC). `Err(BatchError::Failed(e))` conserva el camino actual.
3. Tests en `transcriber.rs` (`mod tests`): `should_abort_tabla` (Away + 30 s ⇒ true; Away + 11 min ⇒ false; Away + None
   ⇒ false; Normal + 30 s ⇒ false; Drain + 30 s ⇒ false).
- Importadores conocidos: `transcribe_folder` tiene dos llamadores (`planner.rs:474` y el comando dev `:60`).
- Resultado esperado: un job de ausencia se corta en ≤ 1 chunk (≤ 30 s de audio) al volver la persona, el modelo se
  suelta y el job se retoma en la siguiente ausencia sin perder intentos.

## Parte E — finalize y sesión

### E1. FailReason, dueño esperado, disposición y reuso
1. `scheduled_recording/service.rs`: `pub(crate) enum FailReason { ReadError, InvalidJson, NoSegmentsKey,
   EmptyTranscript, InvalidSegments, NoAppState, NoUser, OwnerMismatch, DbError }` con `as_str()` (snake_case) e
   `is_retryable()` (AC-20); `SegmentOutcome::Failed(FailReason)`; cada `return SegmentOutcome::Failed` de
   `finalize_segment_native` (`:1692, :1700, :1705, :1721, :1748, :1833, :1840` y el `Err` de `save_transcript`) lleva su
   razón; nuevo 8.º parámetro `expected_owner: Option<&str>` comparado con `current_user_id()` justo después de
   obtenerlo (`:1836`) ⇒ `Failed(OwnerMismatch)`. Los `match` de `close_scheduled` (`:1404-1440`) y `rotate_scheduled`
   (`:1529-1531`) pasan a `SegmentOutcome::Failed(_)`; ambos llamadores pasan `None`. Test `fail_reason_tabla`.
2. `planner.rs`: `finalize_job` pasa `Some(job.user_id)`. `finalize_disposition(reason, trigger_kind) -> Disposition {
   Retry, Permanent, DiscardNoSpeech, Requeue }` pura: `OwnerMismatch ⇒ Requeue`; `EmptyTranscript ⇒ DiscardNoSpeech`
   (manual y jornada: para jornada el finalize ya devolvía `Discarded` por `empty_is_discard`, así que aquí solo llega
   manual); reintentable ⇒ `Retry`; resto ⇒ `Permanent`. Aplicación en `process_queue` según AC-21 (`fail(...,
   &format!("finalize_failed:{}", r.as_str()), 5)` / `fail_permanent` / `complete(discarded)` + `emit_status` con
   `reason: "no_speech"` (campo aditivo) sin borrar audio / `requeue(..., "owner_mismatch")`). `emit_batch_job` manda
   `error = Some(reason.as_str())` en los `finalize_failed`.
3. Pre-chequeo de dueño: tras `next_pending_excluding`, si `job.user_id.as_deref() != Some(&user)` ⇒ `claim` +
   `requeue(..., "owner_mismatch")` + `continue` (sin cargar el modelo).
4. `can_reuse_transcript(last_error, transcripts_exists) -> bool` pura (AC-22); en `process_queue`, tras `claim`: si es
   `true` ⇒ saltar `transcribe_folder`, `finalize_job` directo, `emit_batch_job` con `reused_transcript: true` y sin
   métricas.
5. Tests en planner: `finalize_disposition_tabla` (9 razones × manual/rotation), `can_reuse_transcript_tabla` (4 casos).
- Importadores conocidos de `SegmentOutcome`: `service.rs:1394, :1404-1440, :1516, :1529-1531`, `planner.rs:481-500`.
- Resultado esperado: una manual sin voz termina en `discarded` a la primera (ya no 5 re-transcripciones); un cambio de
  cuenta a mitad de job nunca guarda en la cuenta nueva; un `finalize_failed` reintentable no vuelve a pagar la
  transcripción.

### E2. Contador de reciclado a cero al cargar
1. `audio/transcription/onnx_lifecycle.rs`: `pub fn reset(&self)` (`inference_count.store(0, Relaxed)`); `current_count()`
   deja de ser solo `#[cfg(test)]` si hace falta para logs.
2. `parakeet_engine/parakeet_engine.rs::load_model` (`:480-520`): tras escribir `current_model`, `self.lifecycle.reset()`
   con un `info!` del conteo descartado.
3. Tests: `reset_pone_el_contador_en_cero_y_maybe_recycle_no_dispara`.
- Resultado esperado: cada carga por job arranca su conteo de 2700 desde cero; no hay reciclado sorpresa tras una carga fresca.

## Parte B — config remota

### B2. Lectura remota, modo por persona y refresh
1. `remote_config.rs`: `pub enum FetchResult { Found(BatchTuning), Missing, Failed(String) }`;
   `resolve_after_fetch(prev: Option<BatchTuning>, fetched: FetchResult) -> Option<BatchTuning>` pura (AC-9);
   `async fn fetch_tuning<R>(app) -> FetchResult`: sesión de `CloudSyncState` (`cloud_sync/session.rs:43-54`) + token de
   `get_valid_token`; `GET {supabase_url}/rest/v1/system_config?select=value&key=eq.desktop_batch_tuning` con
   `apikey`, `Authorization: Bearer`, `Accept-Profile: maity` (`crate::api::HTTP`, timeout ≤ 10 s); 200 con `[{"value":
   "<json>"}]` ⇒ `parse(value)` (`None` ⇒ `Failed("json")`); 200 con `[]` ⇒ `Missing`; otro ⇒ `Failed`. `auth:no_session`
   ⇒ `Failed` (sin sesión no hay lectura, el caché manda).
2. `parse_person_mode(status: u16, body: &str) -> Result<Option<BatchMode>, String>` pura (AC-10) y `async fn
   fetch_person_mode<R>(app) -> Option<BatchMode>` (`POST /rest/v1/rpc/get_desktop_batch_mode`, body `{}`, sin
   profile; 404 o error ⇒ `None`).
3. `pub async fn refresh<R>(app)`: `fetch_tuning` → `resolve_after_fetch` → `apply` + `persist`; `fetch_person_mode` →
   `set_person_mode` (+ persist). Log de una línea con el modo efectivo.
4. `planner.rs::run()`: `remote_config::init_from_store(&app)` antes de la recuperación; `refresh(&app).await` después
   de `STARTUP_DELAY` y luego cada 60 min (contador de ticks o `Instant` en el loop). Nunca bloquea una pasada: si
   la red tarda, el tick sigue con el valor cacheado.
5. Tests: `resolve_after_fetch_tabla` (Found ⇒ nuevo; Missing ⇒ prev; Failed ⇒ prev; Failed sin prev ⇒ None),
   `parse_person_mode_tabla` (200 `"off"`, 200 `"basura"` ⇒ Err, 404 ⇒ Ok(None), 500 ⇒ Err).
- Importadores conocidos: `remote_config::current()` (A2/A3/D2/D3), `init_from_store` nuevo.
- Resultado esperado: una fila en `system_config` cambia hilos, piso o modo de toda la base sin release; sin red o sin
  fila, la garantía compilada sigue vigente.

## Parte D — CPU

### D1. SessionTuning, build_session_with y núcleos físicos
1. `audio/transcription/onnx_providers.rs`: `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct SessionTuning {
   pub intra_threads: Option<usize>, pub allow_spinning: bool }` + `SessionTuning::legacy()`; `pub fn
   effective_intra_threads(plan: &SessionPlan, tuning: &SessionTuning) -> usize` pura
   (`tuning.intra_threads.unwrap_or(plan.intra_threads).max(1)`); `pub fn build_session_with(model_path, opts,
   tuning: SessionTuning)` = cuerpo actual de `build_session` con `with_intra_threads(effective_intra_threads(..))` y
   `with_intra_op_spinning(tuning.allow_spinning)?` (ort rc.10, `impl_config_keys.rs:96-99`); `build_session(path,
   opts)` delega con `legacy()`. El log de `:232-242` imprime también `spinning`.
2. `audio/hardware_detector.rs`: `HardwareProfile.physical_cores: Option<u8>`; `detect_physical_cores()` con override
   `MAITY_PHYSICAL_CORES` (pareja de `MEMORY_GB`) y `sysinfo::System::new().physical_core_count()` (método de
   instancia en 0.32, `common/system.rs:517`), clamp a 1..=255; se llena en `detect_hardware`. Doc-comment: `cpu_cores`
   siguen siendo hilos lógicos (no renombrar: telemetría histórica).
3. Tests: `legacy_reproduce_el_plan_actual`, `effective_intra_threads_tabla`, `tuning_no_altera_ep_ni_optimizacion`
   (AC-19: `resolve_plan` no depende del tuning), `physical_cores_override_de_pruebas`.
- Importadores conocidos: `build_session` lo llaman `parakeet_engine/model.rs:125`, Moonshine y Canary (buscar
  `onnx_providers::build_session` en `moonshine_engine/` y `canary_engine/`): no cambian.
- Resultado esperado: Parakeet puede pedir hilos y spinning por sesión; los otros motores siguen igual.

### D2. Parakeet por sesión
1. `parakeet_engine/model.rs`: `pub(crate) fn parakeet_session_tuning(label: &str, physical_cores: Option<u8>,
   logical_cores: u8, cfg: &EffectiveTuning) -> SessionTuning` pura (AC-16); `init_session` calcula el tuning con
   `HardwareProfile::detect()` y `remote_config::current()` y llama `build_session_with`. Doc-comment: por qué 1 hilo en
   decoder y mel (la medición del 2026-10-05: −38 % de CPU en el decode, +1.6 s por 5 min) y por qué el encoder va
   sobre físicos (Intel híbrido y SMT; `docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md` §7).
2. Tests (`mod tests` en model.rs, sin cargar modelos): tabla de AC-16 (8 casos).
- Importadores conocidos: `ParakeetModel::new` (`:59-62`) ← `load_model` y `recycle_reload`.
- Resultado esperado: en el Ryzen de dev el encoder corre a 2 hilos sin spinning y las sesiones chicas a 1; el
  reciclado hereda lo mismo.

### D3. Silero en el lote
1. `batch/energy_gate.rs`: `pub(crate) trait VoiceGate { fn push(&mut self, samples: &[f32]); fn take_closed(&mut self)
   -> Vec<VoicedRegion>; fn finish(&mut self) -> Vec<VoicedRegion>; fn kind(&self) -> &'static str; }` e `impl VoiceGate
   for EnergyGate` (`"energy"`) delegando a los métodos existentes (que se conservan).
2. Nuevo `batch/silero_gate.rs` (+ `pub mod silero_gate;` en `mod.rs`): `SileroGate { vad: ContinuousVadProcessor, ring:
   VecDeque<f32> (≥ 3 s), ring_start_abs: u64, consumed_abs: u64, hp: HighPassState, pending: Vec<(u64,u64)>, closed }`;
   `new() -> Result<Self, String>` con `ContinuousVadProcessor::new(16_000, 600)`; `push` alimenta el ring y
   `vad.process_audio`, convierte cada `SpeechSegment` a `(start_sample_abs, end_sample_abs)` con `start_timestamp_ms
   / end_timestamp_ms` (×16) y lo pasa al merger; `finish` hace `vad.flush()` y cierra lo pendiente. Funciones PURAS:
   `merge_spans(spans, max_gap_samples) -> Vec<(u64,u64)>`, `pad_and_align(span, prepad, hangover, block, stream_end) ->
   (u64,u64)` (recorta a lo que el ring todavía tiene), `min_voiced_ok(span, min_samples) -> bool`; `build_region(span,
   ring)` extrae muestras, aplica `dc_remove` + `high_pass_80hz` y calcula `block_rms` por bloque (reutilizando
   `BLOCK_SAMPLES`). Una región se cierra cuando el VAD cerró su último span (`ended_by_silence`) o al `finish`.
3. `transcriber.rs`: `fn make_gate(vad: VadKind) -> (Box<dyn VoiceGate>, &'static str)` (Silero ⇒ `SileroGate::new()`
   o `warn!` + `EnergyGate` con `"energy_fallback"`); el loop por canal usa `Box<dyn VoiceGate>`; `BatchMetrics` gana
   `vad: &'static str` (lo llena C1 con el resto; aquí basta el campo).
4. Tests `silero_gate`: `merge_spans_une_huecos_cortos_y_separa_largos` (700 ms une, 900 ms separa), `pad_and_align_a_bloques`
   (inicio múltiplo de 1600, pre-pad 3200, hangover 8000, recorte al final del stream), `min_voiced_descarta_300ms`,
   `build_region_cumple_el_invariante_del_chunker` (`samples.len() == block_rms.len() * 1600`), y `#[ignore] fn
   silero_real_sobre_audio_local` (lee `MAITY_BENCH_AUDIO` como f32le 16 kHz, imprime `voiced_secs`; sin la variable
   hace `return`).
- Importadores conocidos: `EnergyGate` solo lo usa `transcriber.rs:104`; `VoicedRegion`/`BLOCK_SAMPLES` los usa `chunker.rs`.
- Resultado esperado: con `vad=silero` el lote manda a Parakeet solo lo que Silero marca como voz; la medición CM-1
  decide el default del release.

### D4. Prioridad
1. Nuevo `batch/thread_priority.rs` (+ `mod.rs`): `pub(crate) enum ChunkPriority { Lowest, Normal }`; `pub(crate) fn
   chunk_priority(input_idle: Option<Duration>) -> ChunkPriority` pura (AC-18); `pub(crate) struct LowestPriorityGuard
   { prev: i32 }` con `enter() -> Option<Self>` (Windows: `GetThreadPriority(GetCurrentThread())` + `SetThreadPriority(...,
   THREAD_PRIORITY_LOWEST)`; `None` si falla o fuera de Windows) y `Drop` que restaura `prev`. Comentar cada `unsafe`
   (handles pseudo, sin punteros retenidos). Verificar nombres en `windows-0.58/src/Windows/Win32/System/Threading/mod.rs`.
2. `transcriber.rs::transcribe_chunk`: dentro del closure de `spawn_blocking`, `let _g = match chunk_priority(presence::input_idle())
   { Lowest => LowestPriorityGuard::enter(), Normal => None };` antes de `block_on`.
3. `decoder.rs:112-115`: `const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;` y `creation_flags(CREATE_NO_WINDOW |
   BELOW_NORMAL_PRIORITY_CLASS)`. Doc-comment: nunca `IDLE_PRIORITY_CLASS` (el decode alimenta al transcriptor).
4. Tests: `chunk_priority_tabla` (None ⇒ Lowest; 9 min ⇒ Lowest; 10 min ⇒ Normal); `decode_args` golden intacto.
- Resultado esperado: con la persona tecleando, el hilo que infiere corre en Lowest y ffmpeg en Below Normal; ausente,
  normal.

## Parte C — telemetría

### C1. Métricas por job
1. `utils.rs`: `pub fn process_cpu_time_ms() -> Option<u64>` (Windows: `GetProcessTimes(GetCurrentProcess(), ...)`,
   `(kernel + user) / 10_000`; otros SO: `None`) y `pub fn proc_cpu_pct_avg(proc_cpu_ms: Option<u64>, wall_ms: u64) ->
   Option<f64>` pura (`None` si `wall_ms == 0`). Test de la pura.
2. `transcriber.rs`: `BatchMetrics` gana `load_ms`, `min_sys_avail_mb`, `proc_cpu_ms`, `proc_cpu_pct_avg`,
   `encoder_threads`, `small_threads`, `spinning`, `vad`; `transcribe_folder` mide `load_ms` con `Instant` alrededor de
   `ensure_stt_warm_parakeet` (0 si `AlreadyLoaded`), toma `min_sys_avail_mb` de `mem_sampler::last_sys_avail_mb()`
   antes de cada chunk y al final, y `process_cpu_time_ms()` al inicio y al final; los campos de configuración salen de
   `parakeet_session_tuning` (D2) y `remote_config::current()`.
- Resultado esperado: cada `stt.batch_job` dice con qué configuración corrió y cuánto costó de verdad.

### C2. Evento started y campos nuevos
1. `logging/telemetry/catalog.rs:40-42`: `pub const STT_BATCH_JOB_STARTED: &str = "stt.batch_job_started";` en el
   bloque del lote; `frontend/src/lib/telemetry-events.ts:38-40`: `STT_BATCH_JOB_STARTED: 'stt.batch_job_started',`.
2. `planner.rs`: `emit_batch_job_started(app, job, &inputs, path)` tras `claim` con el payload de AC-12;
   `emit_batch_job` serializa los campos nuevos de `BatchMetrics` + `memory_gb`, `tier`, `physical_cores`,
   `discard_reason`, `reused_transcript`, `outcome = aborted` con `TelemetryStatus::Skipped`; `emit_deferred_latched`
   agrega `sys_avail_mb`, `memory_gb`, `since_resume_s`.
3. `docs/TELEMETRIA.md:199-200`: fila nueva `stt.batch_job_started` y filas de `stt.batch_job` / `stt.batch_deferred`
   actualizadas campo por campo con "Desde 0.2.64"; quitar "`finalize_failed` sigue sin motivo".
- Resultado esperado: `lint-telemetry` OK con 39 eventos; iniciados − terminados = jobs muertos a mitad.

### C3. physical_cores, batch_queue en los latidos, tier real, queries
1. `logging/commands.rs`: `DeviceProfile.physical_cores: Option<u8>` (desde `hw.physical_cores`) + literales de test;
   `HealthSnapshot.batch_queue: Option<QueueStats>` desde `planner::queue_stats_snapshot()` (sin DB).
2. `logging/mem_sampler.rs::emit_native_heartbeat`: `"batch_queue": planner::queue_stats_snapshot()` y
   `"performance_tier": HardwareProfile::detect().performance_tier.as_str()`; actualizar el comentario `:408-410`.
3. `frontend/src/services/healthHeartbeatService.ts`: `interface HealthSnapshot` + `batch_queue?: BatchQueueStats | null`;
   `interface DeviceProfile` + `physical_cores: number | null`; el payload del heartbeat copia `batch_queue:
   snapshot.batch_queue ?? null` junto a `queue`.
4. `docs/TELEMETRIA.md`: fila `device.profile` (`physical_cores`, Desde 0.2.64); sección del heartbeat: `batch_queue`
   en AMBOS emisores con sus 4 campos y la nota de `performance_tier` corregida; queries "Atraso de la cola por
   instalación" y "Alerta de capacidad" (AC-14) con el formato de "¿Por qué no grabó?".
- Resultado esperado: en SQL se ve cuánto atraso acumula cada PC de 8 GB y qué instalaciones pasan del 80 % del tiempo
  transcribiendo.

## Parte U — frontend

### U1. deferred en la UI y aviso de manual sin voz
1. `frontend/src/lib/tauri-events.ts:189-194`: `deferred?: 'memory' | 'cpu' | 'mode_off' | null` y `reason?: string |
   null` en `BatchTranscriptionStatusPayload`.
2. Nuevo `features/conversations/components/pendingLabel.ts`: `export function pendingLabel(row: { status: string;
   attempts: number; folder_path: string }, deferred: { folderPath: string; kind: string } | null): string` ("Pendiente
   de transcribir", "· reintento N", "· se transcribirá cuando haya memoria" / "cuando la PC esté libre" /
   "transcripción pausada por tu administrador" solo si `deferred.folderPath === row.folder_path`). Test
   `pendingLabel.test.ts` con 4 casos.
3. `PendingTranscriptionsBlock.tsx`: estado `lastDeferred` alimentado por el handler del bus (`:128-138`) cuando
   `detail.status === 'pending' && detail.deferred`; se limpia en `processing|ready|discarded|failed` de esa carpeta;
   la etiqueta de `:195-200` usa `pendingLabel`.
4. `RecordingPostProcessingProvider.tsx` (listener `:222-226`): `discarded` con `trigger === 'manual'` ⇒
   `toast.info('Sin voz detectada en la grabación')` (una vez por carpeta).
- Resultado esperado: la persona entiende por qué su grabación espera y no ve "No se pudo transcribir" por un audio sin voz.

## Parte Z — docs

### Z1. Reglas del hotfix en los docs del área
1. `docs/PLAN_MIGRACION_LOTE.md`: sección nueva "Hotfix 0.2.64 (S3) — garantía de memoria, config remota, Silero,
   hilos y finalize" tras Fase 6, con las reglas de A–E y el porqué (una línea cada una), más "Decisión 2026-10-05: en ≤
   8 GB, ausencia con aborto (B) sobre piso estricto (A) y nube (C)".
2. `docs/TRANSCRIPTION_PIPELINE.md` § "Cola persistente y planificador híbrido (F2)": reescribir el párrafo del gate y
   el de recuperación (ramas, pisos 1412/512/900, espera 10 min en RAM < 12 GB, manuales primero, reset que cuenta
   intento, aborto por regreso, `desktop_batch_tuning`, Silero en el lote con `energy` como respaldo).
3. `CLAUDE.md`: en el bloque del lote, sustituir la mención de `BATCH_HEADROOM_MB`/gate antiguo si existe y agregar dos
   reglas: "Silero en el lote: cambiar el detector exige medición en `BENCHMARKS_STT.md` (CM-1)" y "nunca
   `PROCESS_MODE_BACKGROUND_BEGIN`/`THREAD_MODE_BACKGROUND_BEGIN`; la prioridad baja va por hilo con guard RAII".
- Resultado esperado: un lector nuevo encuentra las reglas vigentes del lote sin leer la spec.

## Verificación

Ver `verify.md`. Cada tarea corre sus `verify`; después, 2 refutadores independientes (0 si `risk: low`; con lente de
seguridad en A2, A4, E1, B2, D3, D4) intentan demostrar que no cumple sus `criteria`. Una sola corrección por tarea.
La compuerta final (`tauri:build:store` + 8 lints + `cargo test --lib` completo), CM-1 y el E2E son manuales.

## Commit

Un commit por tarea con el mensaje de `commit`. **Sin `git push`** — lo hace Julio.
