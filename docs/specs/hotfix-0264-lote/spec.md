---
slug: hotfix-0264-lote
repo: maity_desktop
status: executed
base_commit: 32f4230a5852d10e32940751f277270c2cd73e3b
approved_at: 2026-10-06T06:46:41Z
---

# Spec: hotfix 0.2.64 del lote — garantía de memoria con ausencia abortable, config remota, telemetría, CPU (Silero + hilos + prioridad) y finalize

## Contexto

El 2026-10-02 Dingler reportó que a quienes actualizaron a 0.2.63 (lote para todos) "se les trababa toda la
computadora". La investigación (`docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md` §9, artifact "Parakeet en Handy y
Meetily" v5 y "Recursos contra código") separó el problema en dos según la RAM:

1. **≤ 8 GB (11 de 22 instalaciones de la base)**: el límite es la memoria de la PC. Windows y las demás apps ocupan el
   84 % de la RAM; hay menos de 1.4 GB libres el 97 % del tiempo y menos de 512 MB el 24 %. Cargar Parakeet necesita
   ~740 MB (865 MB al inferir). Hoy la rama de ausencia del planner carga el modelo **sin ningún piso**
   (`planner.rs:138-141`), el drenaje de arranque ignora headroom y CPU (`:129-134`), diferir deja el modelo cargado
   toda la jornada (`:446-453` hace `return` sin `unload_stt`), y un job que tumba la app se repite en cada arranque sin
   quemar intento (`batch_queue.rs:194-203`), bloqueando la cola y la actualización de la Store (`store_update.rs:122`).
2. **14–16 GB**: el problema es CPU. La compuerta de energía del lote marca como voz 4–8× más audio del que se habla
   (Xóchitl: 1.8 s de "voz" por segundo grabado, máximo 2 con dos canales), las tres sesiones ONNX corren con el mismo
   `intra_threads` 2–4 y espera activa, y el hilo que infiere va a prioridad normal. Resultado: jobs de 4 a 28 min al
   340–450 % de CPU por cada hora grabada. Medido en dev: encoder a 2 hilos + sesiones chicas a 1 hilo + spinning
   apagado = −47 % de CPU, +33 % de tiempo, tokens idénticos.

El modo "híbrido" se evaluó y se descartó salvo una pieza: **el detector de voz Silero del vivo se lleva al lote**
(sin modelo residente). "En vivo sin mostrar" y "lote por goteo" exigen el modelo cargado mientras se graba y no caben
en 8 GB.

Resultado buscado: 0.2.64 (MSIX de la Store, package flight a Dingler primero) con los bloques A–E del plan: en
≤ 8 GB Maity no carga el modelo mientras alguien usa la PC y transcribe **el mismo día** en ausencia (comida, juntas
fuera del escritorio, fin de jornada) abortando si la persona vuelve; en ≥ 12 GB los jobs siguen corriendo minutos
después de cada rotación pero con la mitad de CPU; todo ajustable en remoto y comprobable por telemetría.

### Decisiones tomadas con el usuario
1. **≤ 8 GB = opción B del artefacto ("ausencia con aborto")**, elegida el 2026-10-05 sobre A (piso estricto en todas
   las ramas) y C (nube). Piso estricto en las ramas normal, drenaje y arranque, y para manuales; en ausencia un piso
   relajado (`away_floor_mb`, default 900) con presión no crítica, y **aborto entre chunks si la persona vuelve**: el
   job regresa a `pending` sin gastar intento y el modelo se descarga. Motivo: con el piso estricto esas 11 PCs casi
   nunca transcriben de día ("días después o nunca" = Maity sin valor); con el aborto el riesgo queda acotado a
   momentos en que nadie usa la máquina.
2. **Piso único de carga para TODAS las RAM**: frío `avail ≥ footprint_mb + floor_mb` (900 + 512 = 1412 MB), con el
   modelo residente `avail ≥ floor_mb` (512). Reemplaza `BATCH_HEADROOM_MB = 1800` / `BATCH_HEADROOM_WARM_MB = 400`.
   Motivo: el pico de ~1.3 GB que asumía el 1800 no apareció al medir (740 MB cargado, 865 al inferir).
3. **La garantía viene compilada** (defaults = reglas de A) y `system_config` solo la afina: una sola fila
   `desktop_batch_tuning` (JSON) leída por Rust vía PostgREST, con caché local; si la lectura falla se usa el último
   valor conocido, nunca "normal" por fallo. El modo por persona NO va en `system_config` (su RLS es `USING (TRUE)`
   para `authenticated`): va por un RPC `public.get_desktop_batch_mode` que tolera 404 (migración en el repo web; si
   no llega, entra en 0.2.65).
4. **Silero en el lote detrás de una selección `vad: silero|energy`**, default compilado `silero`. Como cambia qué se
   transcribe, se mide ANTES del release con `/stt-bench` y el criterio se fija ahora (CM-1); si falla, el default
   compilado pasa a `energy` y la medición se registra igual en `docs/BENCHMARKS_STT.md`.
5. **La compuerta de energía del lote marca 4–8× de más y el vivo era barato por Silero**: por eso Silero es el bloque
   D entero junto a hilos, spinning y prioridad; el "lote por goteo" queda fuera salvo que tras D sigan las ráfagas.
6. Decoder TDT, `with_thread_manager`, modelo residente, proceso aparte, nube para ≤ 8 GB y detección de llamadas sin
   grabar quedan FUERA (§ Alcance). Pausar entre chunks se reemplaza por abortar y descargar.
7. Verificación igual que `telemetria-ciclo-vida-83` y `fixes-pre-0262`: cada tarea corre SOLO los tests de su módulo;
   ni build ni smoke por tarea. Compuerta final manual: `tauri:build:store` exit 0 + los 8 lints sueltos (decisión del
   2026-09-24) + E2E en el MSIX con un consumidor real de memoria. Motor serial, sin `--parallel`.
8. Rama de respaldo antes de ejecutar (Protocolo Guardian: se tocan `transcriber.rs`, `planner.rs`, `service.rs`).

### Hechos ya verificados durante el planeo (no re-investigar)

Rutas relativas a `frontend/src-tauri/src/` salvo que se diga otra cosa. Líneas de HEAD `32f4230` (2026-10-05).

**Planner (`audio/transcription/batch/planner.rs`)**
- `:43` `BATCH_HEADROOM_MB = 1800`; `:46` `BATCH_HEADROOM_WARM_MB = 400`; `:48` `CPU_MAX_PCT = 80.0`; `:50`
  `MAX_ATTEMPTS = 5`; `:53` `STARTUP_DELAY = 120 s`; `:55` `RETRY_TICK = 5 min`; `:57-63` statics `NOTIFY`,
  `DRAIN: AtomicBool`, `DEFER_LATCH`; `:66-74` `notify_enqueued()` / `request_drain()`.
- `:81-96` `GateInputs { pressure, sys_avail_mb: Option<u64>, cpu_pct: Option<f32>, model_loaded, recording_active,
  recording_uses_stt, drain, user_away }` (`Copy`); `:99-103` `GateDecision { Go, Defer(&'static str) }`; `:105-111`
  `required_headroom_mb(model_loaded)`.
- `:125-149` `gate()`: `streaming_active` → drain (solo `Critical` difiere, `:129-134`) → presión (`Critical`, o
  `Elevated` sin `user_away`, `:135-137`) → headroom salvo `user_away` (`:138-142`) → CPU del SISTEMA `> 80`
  (`:143-147`). `None` en avail/cpu = fail-open.
- `:217-240` `spawn`/`run`: `sleep(STARTUP_DELAY)` → `startup_recovery` → loop `select!{notify, tick 5 min}` →
  `recover_orphans` → `process_queue`. `:256-281` `startup_recovery`: `reset_processing` (`:262`), `recover_orphans`,
  `pending_count > 0 ⇒ request_drain()` (`:271-280`).
- `:394-405` `collect_gate_inputs()`; `:408-419` `gate_path()` → `"drain" | "away" | "normal"`.
- `:422-521` `process_queue`: `next_pending_excluding` FIFO (`:435`); `Defer` ⇒ `emit_deferred_latched` + `return`
  SIN descargar el modelo (`:446-453`; solo apaga `DRAIN` si `reason == "pressure"`); `claim` (`:459`);
  `transcribe_folder(app, folder, "transcripts.json")` (`:474`); `Saved` ⇒ `complete(done)` + `emit_status(ready)`
  (`:483-487`); `Discarded` ⇒ `complete(discarded)` (`:488-492`); `Failed` ⇒ `fail(.., "finalize_failed", 5)` +
  `failed_this_pass` (`:493-499`); `Err(e)` ⇒ `fail` + `scrub_batch_error` (`:502-511`); cola vacía ⇒
  `DRAIN=false` y `unload_stt(app, "batch_done")` solo si `processed_any` (`:515-520`).
- `:531-557` `finalize_job`: `trigger_kind` → `("manual", false) | ("auto_close", true) | ("rotation", true)`
  (`:541-545`) → `finalize_segment_native(app, folder, name, started_at, trigger, enforce, true)` (`:546-556`).
- `:562-574` `read_meeting_name` (lee `metadata.json`; `pub(crate)`, lo reusa `batch_queue_commands`).
- `:580-596` `emit_status(app, folder, meeting_id, status, trigger)` → evento `BATCH_TRANSCRIPTION_STATUS` con
  `{meetingId, folderPath, status, trigger}`.
- `:598-641` `emit_batch_job` (payload `trigger, gate, recovered, attempts, outcome` + `audio_secs, voiced_secs,
  wall_ms, rtf, words, segments` con métricas); `:673-703` `emit_deferred_latched` (`{reason, level}`, latch por razón).
- Tests `:711-935`: `gate_tabla` (20 casos con `libre()` y `ocho_gb()`, `:733-844`), `gate_path_...`,
  `headroom_por_estado_del_modelo`, `is_orphan_tabla`, `recovery_action_tabla`, `scrub_batch_error` ×5.

**Transcriptor (`audio/transcription/batch/transcriber.rs`)**
- `:36-48` `BatchMetrics { audio_secs, voiced_secs, wall_ms, rtf, segments, words, discarded_hallucinations,
  output_file }` (`Serialize`, camelCase).
- `:55-61` comando dev `batch_transcribe_folder(folderPath)` → `transcribe_folder(&app, path, "transcripts.batch.json")`.
- `:65-178` `transcribe_folder(app, folder, output_filename) -> Result<BatchMetrics, String>`: `find_ffmpeg_path`
  (`:74`); `BatchSttLease::acquire()` (`:80`); `snapshot_now("batch-load")` (`:83`); `ensure_stt_warm_parakeet(app,
  "batch")` (`:84-92`); por canal `[Left, Right]`: `ChannelDecoder::spawn` (`:103`), `EnergyGate::new()` (`:104`),
  `while let Some(window) = decoder.next_window()` → `gate.push(&window)` → `for region in gate.take_closed()` →
  `process_region` (`:109-124`), `gate.finish()` (`:125-136`), `decoder.finish()` (`:137`).
- `:183-218` `process_region(engine, region, channel, lang, drafts, voiced_secs, discarded)`: `voiced_secs +=
  region.duration_secs()` (`:192`); `chunk_region(region)` → `transcribe_chunk` (`:196`) → `is_hallucination` →
  `enhance` → `stt_corrections::apply` (`:201-215`).
- `:223-241` `transcribe_chunk`: `peak_normalize_minus3db` (`:230`) y
  `spawn_blocking(move || handle.block_on(engine.transcribe_audio(samples)))` (`:234`) — el cómputo ONNX corre en ese
  hilo del blocking pool; **no hay punto de aborto entre chunks**.
- `:243-251` `parakeet_engine()` lee `parakeet_engine::commands::PARAKEET_ENGINE`.

**Compuerta de energía y chunker**
- `energy_gate.rs:26` `BLOCK_SAMPLES = SAMPLE_RATE/10` (1600 = 100 ms); `:28-36` `HANGOVER_BLOCKS 5`, `PREPAD_BLOCKS 2`,
  `MERGE_GAP_BLOCKS 3`, `CLOSE_AFTER_BLOCKS 8`, `MIN_VOICED_BLOCKS 3`; `:38-40` `MIN_THRESHOLD 0.006`, `THRESHOLD_FACTOR
  3.0`; `:50-51` `NOISE_FLOOR_LEAK 1.002` / `INIT 0.01` (misma ley que `audio/voice_activity.rs`: cambiar juntas; NO se
  tocan en esta spec).
- `:56-67` `pub(crate) struct VoicedRegion { start_sample_abs: u64, samples: Vec<f32>, block_rms: Vec<f32> }` +
  `duration_secs()`; `:79-90` `EnergyGate` (campos privados); `:93-103` `new()`; `:107-122` `push(&mut self, &[f32])`;
  `:126-128` `take_closed() -> Vec<VoicedRegion>`; `:132-143` `finish() -> Vec<VoicedRegion>`; `:145-227`
  `process_block` (DC + HP 80 Hz con estado, `:150-152`; `voiced = rms >= threshold`, `:166`); `:251-257`
  `into_region` (`start_sample_abs = start_block * BLOCK_SAMPLES`). Tests desde `:260` (11).
- `chunker.rs:13-27` `AudioChunk { start_sample_abs, samples }` + `start_secs()` / `duration_secs()`; `:30-32` 20 s /
  10 s / 30 s en bloques; `:38-46` `chunk_region(region)` con `debug_assert_eq!(region.samples.len(), total_blocks *
  BLOCK_SAMPLES)` (`:40`): toda región debe estar alineada a bloques de 100 ms y traer un RMS por bloque.
- `decoder.rs:60-93` `decode_args` (PCM `f32le` mono 16 kHz por stdout); `:100-118` `ChannelDecoder::spawn`:
  `tokio::process::Command` + `kill_on_drop`; en Windows `creation_flags(CREATE_NO_WINDOW = 0x08000000)` (`:112-115`).

**Presencia (`audio/transcription/batch/presence.rs`)**
- `:26` `AWAY_AFTER = 10 min`; `:42-55` `observe_silence` (pura); `:59-64` `is_away(input_idle: Option<Duration>,
  voice_silence_ms: Option<u64>) -> bool`: `voice_silence_ms == None` cuenta como "sin grabación, basta la entrada"
  (`:62`); `:69-78` `voice_silence_ms()` devuelve `None` cuando `RECORDING_MANAGER` está vacío — también durante el
  `take()` de una rotación, aunque la fase no sea `Idle`; `:82-93` `input_idle()` (privada; `GetLastInputInfo`,
  `wrapping_sub`); `:101-103` `user_away()`. Tests `:113-151` (`ausente_exige_entrada_quieta_y_silencio`).

**Cola (`database/repositories/batch_queue.rs`, modelo `database/models.rs:224-245` `BatchQueueJob`)**
- `:28-64` `upsert_recording`; `:68-78` `mark_pending`; `:92-113` `next_pending_excluding(pool, user, exclude)` con
  `ORDER BY id ASC LIMIT 1` (`:102-106`): FIFO sin prioridad para manuales; `:116-126` `claim` (mutex `AND
  status='pending'`); `:130-146` `complete(id, "done"|"discarded")` (solo desde `processing`); `:151-171` `fail(id,
  msg, max)` (`attempts+1`, `failed` al agotar; solo `processing`); `:174-189` `fail_permanent` (sin quemar intento);
  `:194-203` `reset_processing` (processing → pending, **no toca `attempts`**); `:208-214` `recording_rows`; `:225-245`
  `fail_recovery`; `:254-265` `mark_crash_recovery`; `:267-276` `pending_count(user)`; `:280-287`
  `processing_count()` (lo consulta `store_update.rs:500`); `:306-318` `list_active`; `:325-341` `retry_failed`.
- Tests `:344-713` (18): `SCHEMA` espejo de las migraciones `:351-367`, `setup_pool()` in-memory `:372-380`,
  `insert_recording` `:382-394`. Patrón a seguir para los tests nuevos.
- Migraciones aditivas: `frontend/src-tauri/migrations/20260909000000_add_batch_transcription_queue.sql` y
  `20260911100000_add_batch_queue_process_id.sql` (cada `.sql` lleva su `.sql.sha384`). **Esta spec no agrega columnas.**

**Motor STT (`audio/transcription/engine.rs`)**
- `:90` `STT_WARM_LOCK`; `:168-197` `BatchSttLease` RAII + `batch_lease_active()`; `:199-207`
  `ACTIVE_RECORDING_USES_STT`; `:214-216` `unload_allowed(phase, uses_stt)`; `:480-516` `ensure_stt_warm_parakeet(app,
  reason) -> Result<WarmOutcome, String>` (gates sesión/registro; `WarmOutcome::Loaded { provider, model, elapsed }`
  emite `stt.engine_lifecycle loaded` con `elapsed_ms`; `AlreadyLoaded` si residente); `:519-570` `unload_stt(app,
  reason) -> UnloadOutcome` (rehúsa por fase o por lease; emite `stt.engine_lifecycle unloaded`).

**ONNX (`audio/transcription/onnx_providers.rs`, `ort 2.0.0-rc.10` en `Cargo.toml:135`)**
- `:84-91` `SessionPlan { ep, parallel, disable_memory_pattern, intra_threads }`; `:94-104` `OnnxSessionOpts {
  disable_arena, prefer_gpu, label }`; `:121-147` `resolve_plan(platform, prefer_gpu, forced_cpu, directml_compiled,
  disable_arena, cpu_cores)` con `intra_threads: (cpu_cores / 2).clamp(2, 4)` (`:146`) sobre `hw.cpu_cores` = hilos
  LÓGICOS; `:177-258` `build_session(model_path, opts)`: `with_optimization_level(Level3)`, `with_execution_providers`,
  `with_intra_threads(plan.intra_threads)` (`:246`), `with_memory_pattern(false)` si aplica (`:248-252`),
  `with_parallel_execution(plan.parallel)` (`:254`), `commit_from_file`. **Nunca toca el spinning** (default ORT:
  activo). Tests desde `:262` (`intra_threads_acotado_entre_2_y_4` entre ellos).
- API de `ort` rc.10 verificada en el registry: `SessionBuilder::with_intra_threads(usize)`
  (`session/builder/impl_options.rs:51`), `with_inter_threads` (`:63`), `with_thread_manager` (`:239`, NO se usa),
  `with_intra_op_spinning(bool)` (`session/builder/impl_config_keys.rs:96-99`, clave
  `session.intra_op.allow_spinning`), `with_inter_op_spinning(bool)` (`:88-91`), `with_config_entry(k, v)`
  (`session/builder/mod.rs:123`).

**Parakeet (`parakeet_engine/`)**
- `model.rs:43-50` `ParakeetModel { encoder, decoder_joint, preprocessor, vocab, blank_idx, vocab_size }`; `:59-62`
  `new(model_dir, quantized)` = `init_session(dir, "encoder-model", q)` + `init_session(dir, "decoder_joint-model", q)`
  + `init_session(dir, "nemo128", false)`; `:81-133` `init_session(dir, model_name, try_quantized)` → `build_session(path,
  OnnxSessionOpts { disable_arena: true, prefer_gpu: false, label: model_name })` (`:125-132`). Las TRES sesiones
  reciben el mismo `intra_threads` del plan.
- `parakeet_engine.rs:133` `PARAKEET_RECYCLE_EVERY = 2700`; `:142` `MIN_GAP 300 s`; `:165-172` `recycle_strategy(tier)`
  (Low → `DropThenLoad`); `:174-186` struct con `lifecycle: Arc<OnnxSessionLifecycle>`; `:480-520` `load_model`:
  `unload_model` si hay otro + `ParakeetModel::new` + escribe `current_model` — **no toca `lifecycle`** (el contador
  sobrevive a `unload_model`/`load_model`: un job por hora que carga y descarga acumula hacia los 2700 y puede reciclar
  justo tras una carga fresca); `:565-609` `transcribe_audio` → `note_inference` + `maybe_recycle(recycle_reload)`;
  `:626-700` `recycle_reload` → `ParakeetModel::new` (mismo `init_session`: un tuning por sesión que viva en
  `init_session` sobrevive al reciclado).
- `audio/transcription/onnx_lifecycle.rs:42-55` `OnnxSessionLifecycle { inference_count: AtomicU64, last_recycle,
  recycle_every, min_gap, label }`; `:69-71` `note_inference()`; `:83-144` `maybe_recycle` (resetea con
  `compare_exchange(count, 0)` solo al disparar); `:188-191` `current_count()` solo `#[cfg(test)]`. **No existe
  `reset()`.**

**Memoria y hardware**
- `logging/mem_sampler.rs:37` `APP_RSS_CRITICAL_MB 4000`; `:39` `SYS_AVAIL_PRESSURE_MB 1024` (Elevated bajo 1 GB
  sostenido; Critical bajo 512); `:86-116` `PressureLevel { Normal, Elevated, Critical }` + `pressure_level()` (Normal
  antes del primer tick); `:121-123` `last_sys_avail_mb()`; `:129-131` `last_cpu_pct()` (CPU del SISTEMA);
  `:138-163` `MemSample { app_rss_mb, llama_rss_mb, llama_procs, webview_rss_mb, webview_procs, ffmpeg_procs,
  sys_avail_mb, sys_total_mb, cpu_pct, proc_cpu_pct }` — `proc_cpu_pct` normalizado ×nb_cpus (100 % = UN core,
  `:155-162`); `:196-203` `last_sample() -> Option<(MemSample, age_secs)>`; `:369-421` `emit_native_heartbeat` (sin
  `queue`; `"performance_tier": Null` en `:408-410`). Cadencia: 30 s grabando / 60 s idle (`:28-32`).
- `audio/hardware_detector.rs:7-11` `HardwareProfile { cpu_cores: u8, has_gpu_acceleration, gpu_type, memory_gb: u8,
  performance_tier }`; `:64-70` `detect()` cacheado en `OnceLock`; `:89-93` `detect_cpu_cores()` =
  `available_parallelism()` (lógicos); `:132-146` `detect_memory_gb()` (override `MEMORY_GB`; `sysinfo
  total_memory()/GiB`); `:149-190` `calculate_performance_tier` (con CUDA, 8 GB ⇒ `Medium`, `:163-164`: por eso la
  garantía se decide por `memory_gb`, no por tier).
- sysinfo 0.32 (`Cargo.toml:180`): `System::physical_core_count(&self) -> Option<usize>` (`common/system.rs:517`,
  método de instancia sobre `System::new()`, se calcula en cada llamada: cachear en el `OnceLock` del perfil).

**Reanudación (`logging/telemetry/lifecycle.rs`)**
- `:558-561` `resume_gap_ms(prev_tick_ms, now_ms) -> Option<u64>` (pura, > 180 s); `:567-611` `spawn_alive_ticker`:
  tick de 60 s con `Instant` (sigue corriendo en suspensión en Windows); al detectar salto escribe `last_resume` en el
  marcador y emite `app.resumed` (`:596-609`). **No expone a otros módulos el instante de la última reanudación.**

**Scheduler y finalize (`scheduled_recording/service.rs`)**
- `:1371` `request_drain()` al cerrar jornada en lote (`closing_batch`); `:1630` `MIN_SEGMENT_WORDS = 250`;
  `:1653-1657` `pub(crate) enum SegmentOutcome { Saved(String), Discarded, Failed }`.
- `:1678-1686` `finalize_segment_native(app, folder_path, meeting_name, segment_started_at: NaiveDateTime, trigger:
  &'static str, enforce_min_words, empty_is_discard) -> SegmentOutcome`. Devuelve `Failed` SIN motivo en: no se pudo
  leer `transcripts.json` (`:1688-1694`), JSON inválido (`:1696-1702`), sin clave `segments` (`:1703-1706`), **0
  segmentos sin `empty_is_discard`** — y `empty_is_discard` solo aplica si `enforce_min_words` (`:1718`), así que una
  grabación MANUAL con 0 segmentos devuelve `Failed` (`:1719-1722`) y el planner la reintenta 5 veces re-transcribiendo
  el mismo audio (`planner.rs:493-499`) — **hipótesis principal para los 17 de 19 manuales `finalize_failed` de 0.2.63
  (0c)**: re-transcribir no puede dar otro resultado; segmentos inválidos (`:1746-1749`); sin `AppState`
  (`:1829-1834`); sin usuario (`:1836-1841`). Guarda con `state.current_user_id()` (`:1836`), nunca con el dueño del
  job; `save_transcript` (`:1855-1865`); `enqueue_cloud_sync_jobs` (`:1876`). Descarte por umbral: `:1755-1809` (borra
  audio con `remove_audio_artifacts`, `:1789-1791`; emite `recording.segment_discarded`, `:1760`).
- Llamadores: `close_scheduled` (`:1394`, `"close"`, `match &outcome` `:1404-1440` con `SegmentOutcome::Failed =>`),
  `rotate_scheduled` (`:1516`, `"rotation"`, `:1529-1531`), planner (`planner.rs:546`).
- `:1908-1912` `async fn emit_segment_discarded(app, words_total, trigger)` (privada del módulo).
- `audio/audio_retention.rs:193` `pub(crate) fn remove_audio_artifacts(folder: &Path) -> io::Result<u64>`.
- `audio/recording_saver.rs:34-46` `MeetingMetadata { duration_seconds: Option<f64>, meeting_name, status, ... }` —
  `duration_seconds` es fiable desde 0.2.62 (fixes-pre-0262 F1). Se conoce SIN decodificar el audio.

**Store y recuperación**
- `store_update.rs:100-131` `ApplyInputs { batch_processing, ... }` / `may_apply` rehúsa instalar con
  `batch_processing` (`:122`); `:500` `batch_processing(app)` ← `processing_count`. Un job que tumba la app vuelve a
  `processing` en cada arranque y bloquea la actualización, también la obligatoria.

**Telemetría**
- `logging/telemetry/catalog.rs:40-42` `STT_BATCH_JOB`, `STT_BATCH_DEFERRED` (bloque "Transcripción por lote");
  `frontend/src/lib/telemetry-events.ts:38-40` espejo; `docs/TELEMETRIA.md:199-200` filas de ambos eventos; `:259`
  fila `device.profile`; `:260` fila `health.heartbeat`; `:293-352` sección del heartbeat (campo `queue` en
  `:330-332`, "AUSENTE en el nativo").
- `logging/telemetry/emit.rs::emit_event(app, session_id, event_type, payload, status: Option<TelemetryStatus>,
  error: Option<&str>, meeting_id)`; `TelemetryStatus` es dominio cerrado (`logging/telemetry/status.rs`:
  `success|error|timeout|skipped|ok|partial|warning`).
- `logging/commands.rs:327-346` `HealthSnapshot { mem, mem_sample_age_s, peaks, phase, lag_seconds, err_budget,
  idle_reason, jornada }`; `:349-384` `get_health_snapshot()` (comando SIN `AppHandle`); `:411-466` `DeviceProfile`
  (último campo agregado: `hiberboot_enabled`); `:487-540` `get_device_profile`; literales de test desde `:638`.
- `frontend/src/services/healthHeartbeatService.ts:89-101` `interface HealthSnapshot`; `:152-181` `interface
  DeviceProfile` (el payload se esparce `{ ...this.deviceProfile }` en `:268`: un campo nuevo llega solo);
  `:290-325` payload del heartbeat: los campos del snapshot se copian UNO A UNO (`mem`, `mem_sample_age_s`, `peaks`,
  `lag_seconds`, `queue`, `err_budget`, ...): un bloque nuevo del snapshot hay que copiarlo explícitamente.
- `frontend/scripts/lint-telemetry.js` (checks a–g: single writer, catálogo espejo, naming, inventario en
  TELEMETRIA.md con backticks, call sites literales). Hoy: `OK (38 eventos, 12 legacy)`.

**Supabase desde Rust y caché nativa**
- `cloud_sync/session.rs:43-54` `CloudSession { supabase_url, anon_key, access_token, refresh_token, expires_at,
  user_id }`; `:165` `get_valid_token(app) -> Result<String, String>` (errores con prefijo `auth:no_session`,
  `auth:session_expired`, `network:`, `server:`); `:205` `token_if_fresh`.
- Molde REST: `cloud_sync/feedback.rs:110-125` (`crate::api::HTTP.post(url).header("apikey", &session.anon_key)
  .header("Authorization", format!("Bearer {}", token))`); tablas del schema `maity` con `Content-Profile: maity` al
  escribir (`cloud_sync/executors.rs:281`); al LEER una tabla `maity` por PostgREST el header es `Accept-Profile: maity`.
  Los RPC viven en `public` (sin profile).
- `maity.system_config` (repo web, `C:\maity\supabase\migrations\20260512120100_billing_kill_switch.sql:16-33`): `key
  TEXT PK, value TEXT, description, updated_at, updated_by_user_id`; RLS `SELECT ... TO authenticated USING (TRUE)`
  (`:31-33`) — cualquier usuario con sesión lee TODAS las filas: nada por persona puede vivir ahí. El frontend ya lee
  `desktop_store_latest_version` de esa tabla; Rust NO lee `system_config` hoy (`store_update.rs:4,20` solo lo cita).
- Caché nativa de referencia: `audio/transcription/stt_corrections.rs:32` `use tauri_plugin_store::StoreExt;`,
  `STORE_FILE = "stt_corrections.json"` (`:40`), `init_from_store(app)` (`:281`).

**Frontend del lote**
- `frontend/src/lib/tauri-events.ts:189-194` `BatchTranscriptionStatusPayload { meetingId, folderPath, status, trigger? }`
  (`BatchTranscriptionStatus = pending|processing|ready|discarded|failed`, `:178-183`).
- `frontend/src/contexts/RecordingPostProcessingProvider.tsx:222-226` listener de `BATCH_TRANSCRIPTION_STATUS` →
  bus DOM `batch-transcription-status-changed` (`features/conversations/services/batchQueue.service.ts:17`).
- `frontend/src/features/conversations/components/PendingTranscriptionsBlock.tsx:128-138` handler del bus (solo
  invalida queries); `:195-200` etiqueta `"Pendiente de transcribir" + " · reintento N"`.
- `lib.rs:1178` `planner::spawn(app)`; `:1620` comando `batch_transcribe_folder`; `:1776-1777` `batch_queue_list_active`,
  `batch_queue_retry`. `audio/recording_helpers.rs:581-589` `upsert_recording(...)` al arrancar la grabación.

**Windows y Silero**
- `Cargo.toml:277-296` `windows 0.58` con `Win32_System_Threading` (`:288`) y `Win32_Foundation` (`:280`) ⇒
  `SetThreadPriority`, `GetCurrentThread`, `GetThreadPriority`, `THREAD_PRIORITY_LOWEST`, `GetProcessTimes` disponibles
  sin features nuevas (verificar los nombres exactos en `~/.cargo/registry/src/*/windows-0.58*/src/Windows/Win32/System/Threading/mod.rs`).
  `BELOW_NORMAL_PRIORITY_CLASS = 0x00004000` es un flag de creación de proceso.
- Silero vendorizado (`vendor/silero-rs/src/lib.rs:194-197`): su sesión ONNX ya va con `with_intra_threads(1)`.
  `audio/vad.rs:20-30` `SpeechSegment { samples, start_timestamp_ms, end_timestamp_ms, confidence, ended_by_silence }`;
  `:33-55` `ContinuousVadProcessor` (force-cut a 2 s, `max_speech_samples`); `:58` `new(input_sample_rate,
  redemption_time_ms) -> Result<Self>` (16 kHz ⇒ sin resample); `:121` `process_audio(&[f32]) ->
  Result<Vec<SpeechSegment>>`; `:226` `flush() -> Result<Vec<SpeechSegment>>`. Regla #01
  (`docs/REGLAS_AUDIO_GRABACION.md:5`): crate vendorizado con parches — no actualizarlo ni mover su `.onnx`.

**Líneas base (2026-10-05, HEAD `32f4230`)**: vitest 606 passed / 72 archivos; `node scripts/lint-telemetry.js` OK
38 eventos, 12 legacy; `cargo test --lib`: ver `verify.md` (se tomó al escribir la spec). Tags de fase en `git log`:
`(S1)` ×12, `(S2)` ×6 ⇒ esta spec usa `(S3)`.

## Alcance

### Dentro
- **A** — Garantía de memoria: piso único en normal/drenaje/manuales (1412 frío / 512 residente), rama de ausencia con
  piso relajado (900) y aborto entre chunks al volver la persona (requeue sin intento + unload), descarga del modelo
  al diferir, invariante "el drenaje solo relaja", espera de 10 min al arrancar y al reanudar (RAM < 12 GB, manuales
  exentos) con muestra de memoria fresca, recuperación inmediata al arranque contando intento, manuales primero,
  CPU de la compuerta sin la CPU de Maity, "sin dato de voz" con grabación activa ≠ ausencia, descarte de segmentos de
  jornada < 30 s sin cargar el modelo, tope de jobs por pasada fuera del drenaje.
- **B** — Config remota: `desktop_batch_tuning` en `system_config` (lectura Rust por PostgREST, caché local, último
  valor conocido), modo por persona por RPC tolerante a 404, defaults compilados = garantía.
- **C** — Telemetría: `stt.batch_job_started`; campos nuevos en `stt.batch_job` y `stt.batch_deferred`;
  `physical_cores` en `device.profile`; bloque `batch_queue` en ambos latidos; tier real en el latido nativo; motivo
  de `finalize_failed`; queries de atraso y de capacidad en `docs/TELEMETRIA.md`.
- **D** — CPU: Silero en el lote (seleccionable, default `silero`, medido con `/stt-bench`), encoder sobre núcleos
  físicos, sesiones chicas a 1 hilo, spinning apagado (solo Parakeet), prioridad mínima del hilo que infiere con la
  persona presente, ffmpeg del lote `BELOW_NORMAL`.
- **E** — Finalize: `SegmentOutcome::Failed(FailReason)` con reintentable/determinístico, manual con 0 segmentos =
  `discarded` (`no_speech`, audio conservado), no re-transcribir si `transcripts.json` ya existe, dueño del job ≠
  usuario ⇒ requeue sin intento, contador de reciclado a cero al cargar.
- Frontend mínimo: `deferred` y `reason` aditivos en `batch-transcription-status`; texto "Se transcribirá cuando haya
  memoria"; toast "Sin voz detectada" para manual descartado.
- Docs: `PLAN_MIGRACION_LOTE.md` (§ Hotfix 0.2.64), `TRANSCRIPTION_PIPELINE.md` (§ F2), `CLAUDE.md` (reglas del lote),
  `TELEMETRIA.md`.

### Fuera
- Bump de versión, `/build`, `/store-msix`, Partner Center, push, bump de `desktop_store_latest_version`.
- Decoder TDT, `with_thread_manager`, modelo residente, proceso aparte para el motor, nube para ≤ 8 GB, lote por goteo,
  detección de llamadas sin grabar como presencia, `MemoryUsageTargetLevel` del webview, escalonar el inicio de jornada.
- Cambiar constantes de la compuerta de energía (`NOISE_FLOOR_LEAK`, umbrales) o de `voice_activity.rs`.
- Actualizar `silero-rs` o mover su `.onnx` (#01). Tocar `CPU_MAX_PCT` fuera de la config (sigue 80).
- Migraciones SQLite nuevas (todo cabe en columnas existentes: `last_error` lleva marcas como `interrupted`,
  `user_returned`, `finalize_failed:<reason>`).
- La migración del repo web (`maity.desktop_batch_mode` + `public.get_desktop_batch_mode`): va por issue en
  `Sixale730/maity` (manual); el desktop solo tolera su ausencia.
- Las comprobaciones 0b (hablar con Dingler, rescatar `%USERPROFILE%\Music\maity-recordings`) y 0c (logs locales de
  Ollin): manuales, fuera del motor.
- Borrar el pipeline streaming o el kill-switch.

## Criterios de aceptación

Cada criterio es comprobable por alguien que no estuvo en la conversación. Comandos Rust:
`cd /c/maity_desktop/frontend/src-tauri && cargo test --lib <módulo>` en FOREGROUND con timeout 600000.

**Bloque A**

- **AC-1** — `BatchQueueRepository` gana: (a) `next_pending_excluding` devuelve los `manual` antes que cualquier otro
  trigger y, a igual clase, FIFO por `id`; (b) `reset_processing_counting(pool, max_attempts) -> u64`: todo
  `processing` vuelve a `pending` con `attempts + 1` y `last_error = 'interrupted'`, o a `failed` si
  `attempts + 1 >= max_attempts`; (c) `requeue(pool, id, reason) -> bool`: `processing → pending` SIN tocar
  `attempts`, `last_error = reason`, 0 filas fuera de `processing`; (d) `queue_stats(pool) -> QueueStats { pending,
  processing, failed, oldest_pending_age_s: Option<i64> }` sobre todos los usuarios. `reset_processing` deja de usarse
  (se borra o se marca `#[cfg(test)]`). Evidencia: `cargo test --lib database::repositories::batch_queue` → ok, con
  tests: manual con `id` mayor sale primero; 5 resets ⇒ `failed`; `requeue` conserva `attempts` y es no-op en `pending`.
- **AC-2** — `gate()` es una política pura sobre un `GateInputs` extendido (`memory_gb`, `cpu_cores`, `proc_cpu_pct`,
  `since_start`, `since_resume: Option<Duration>`, `sample_age_s: Option<u64>`, `trigger_manual`, `tuning:
  EffectiveTuning`, `person_mode: Option<BatchMode>`, además de los campos actuales) y cumple esta tabla, con
  `GateBranch { Normal, Away, Drain }` elegida como `Away` si `user_away && mode != Off`, si no `Drain` si `drain`, si
  no `Normal`:
  1. `streaming_active` difiere siempre (igual que hoy).
  2. Modo efectivo `Off` (tier o persona) ⇒ `Defer("mode_off")` para todo, manuales incluidos. `AwayOnly` ⇒
     `Defer("mode_away_only")` fuera de la rama `Away`, salvo manuales.
  3. Piso de memoria: `Normal` y `Drain` exigen `avail ≥ footprint_mb + floor_mb` sin modelo residente (1412 con los
     defaults) y `avail ≥ floor_mb` (512) con el modelo residente; `Away` exige `avail ≥ away_floor_mb` (900) y
     presión `< Critical`. Razones: `floor`, `away_floor`. Los manuales siguen el piso de su rama.
  4. Presión: `Critical` difiere en toda rama; `Elevated` difiere solo en `Normal` (`Drain` y `Away` la toleran).
  5. CPU efectiva = `cpu_pct − proc_cpu_pct / cpu_cores` (saturando en 0); `> tuning.cpu_max_pct` ⇒ `Defer("cpu")` en
     TODA rama, drenaje incluido.
  6. Con `memory_gb < tuning.low_ram_gb` (12) y `!trigger_manual`: `since_start < startup_wait_s` o `since_resume <
     startup_wait_s` ⇒ `Defer("startup_wait")`; `sys_avail_mb == None` ⇒ `Defer("no_sample")`; `sample_age_s >
     stale_sample_s` ⇒ `Defer("stale_sample")`. Con `memory_gb ≥ 12`, `None` sigue siendo fail-open.
  7. Invariante probado sobre una tabla de ≥ 12 entradas: `gate(i with drain=false, user_away=false) == Go ⇒ gate(i with
     drain=true) == Go` ("el drenaje solo relaja, nunca endurece").
  `gate_path` devuelve el nombre de la rama (`normal|away|drain`). Evidencia: `cargo test --lib
  audio::transcription::batch::planner` → ok con la tabla (reemplaza `gate_tabla`) y el test de invariante.
- **AC-3** — Al diferir: `defer_actions(reason, drain, model_loaded) -> DeferActions { clear_drain, unload_model }`
  pura: `unload_model = model_loaded` (el planner llama `unload_stt(app, "batch_deferred")`), `clear_drain = drain &&
  (reason == "pressure" || reason == "startup_wait")` (el drenaje se apaga también al reanudar). Evidencia: test
  tabulado en planner; `process_queue` llama `unload_stt` en la rama `Defer` (grep).
- **AC-4** — `run()` ejecuta `reset_processing_counting` + `recover_orphans` ANTES de dormir `STARTUP_DELAY` (con
  reintento corto si el pool aún no está), y el drenaje de arranque se pide igual que hoy pero queda sujeto al gate
  (`startup_wait` en RAM < 12 GB). `lifecycle.rs` expone `since_last_resume() -> Option<Duration>` (lo escribe el
  ticker al detectar el salto) y el planner lo lee. `presence::is_away(input_idle, voice_silence_ms, recording_active)`:
  con `recording_active && voice_silence_ms == None` NO es ausencia; `presence::input_idle()` pasa a `pub(crate)`.
  Evidencia: `cargo test --lib audio::transcription::batch::presence` con el caso nuevo; `cargo test --lib
  logging::telemetry::lifecycle` verde; `planner.rs` muestra el orden recovery → sleep.
- **AC-5** — Descarte sin cargar el modelo: `short_segment_discard(trigger_kind, duration_secs: Option<f64>, min_secs)
  -> bool` es `true` solo para `rotation|auto_close` con `Some(d) < min_secs` (30.0; `None` y `manual` ⇒ `false`).
  Cuando aplica, `process_queue` (antes de `ensure_stt_warm_parakeet`, sin lease) hace `complete(id, "discarded")`,
  `remove_audio_artifacts(folder)` best-effort, `emit_status(discarded)` y `stt.batch_job { outcome: "discarded",
  discard_reason: "short_segment", audio_secs }`. La duración se lee de `metadata.json.duration_seconds`
  (`read_segment_duration(folder) -> Option<f64>`). Evidencia: tests tabulados de ambas funciones puras en planner.
- **AC-6** — Tope por pasada: fuera del drenaje una pasada procesa a lo sumo `tuning.max_jobs_per_pass` (2) jobs y
  deja el resto para el siguiente despertar; en drenaje no hay tope. Al diferir un `manual` por `floor|away_floor|
  pressure|no_sample|stale_sample`, `emit_status(app, folder, None, "pending", Some("manual"))` incluye el campo
  aditivo `deferred: "memory"`; por `cpu` ⇒ `deferred: "cpu"`; por `mode_off` ⇒ `deferred: "mode_off"`. El planner
  mantiene un snapshot estático `queue_stats_snapshot() -> Option<QueueStats>` refrescado tras cada pasada y tick.
  Evidencia: test de `should_stop_pass(processed, drain, max)` y de `deferred_label(reason) -> Option<&str>` en
  planner.
- **AC-7** — Aborto por regreso (decisión 1): `transcribe_folder(app, folder, output, opts: &JobOptions) ->
  Result<BatchMetrics, BatchError>` con `JobOptions { branch: GateBranch, vad: VadKind }` y `BatchError {
  Aborted(&'static str), Failed(String) }`; entre chunks (en `process_region`, antes de cada `transcribe_chunk`)
  evalúa `should_abort(branch, input_idle) -> bool` = `branch == Away && input_idle.is_some_and(|d| d < AWAY_AFTER)`
  y devuelve `Err(Aborted("user_returned"))`. El planner entonces: `requeue(pool, id, "user_returned")`,
  `emit_status(pending)`, `unload_stt(app, "batch_aborted")`, `stt.batch_job { outcome: "aborted", status: skipped }`,
  y sale de la pasada. Los jobs `Normal`/`Drain` nunca abortan. El comando dev `batch_transcribe_folder` pasa
  `JobOptions::default()` (`Normal`, vad del tuning). Evidencia: test tabulado de `should_abort` (4 casos) y de que
  `BatchError::Aborted` no quema intento (`requeue`, AC-1c); `grep -n "should_abort" transcriber.rs` muestra la
  llamada dentro del loop de chunks.

**Bloque B**

- **AC-8** — Módulo nuevo `audio/transcription/batch/remote_config.rs`: `BatchTuning { global: TierTuning, tiers:
  BTreeMap<String, TierTuning> }` con todos los campos `Option<_>` y `#[serde(default)]`; `EffectiveTuning` (Copy) =
  defaults compilados ← `global` ← `tiers[tier]`: `mode: Normal`, `floor_mb: 512`, `footprint_mb: 900`,
  `away_floor_mb: 900`, `startup_wait_s: 600`, `stale_sample_s: 120`, `cpu_max_pct: 80.0`, `max_jobs_per_pass: 2`,
  `encoder_threads: None`, `small_threads: 1`, `allow_spinning: false`, `vad: Silero`, `low_ram_gb: 12`,
  `short_segment_secs: 30.0`. Parser tolerante: campo desconocido ignorado, valor fuera de rango (p. ej.
  `encoder_threads: 0` o `> 8`, `floor_mb < 128`) ⇒ default del campo con `warn!`, JSON ilegible ⇒ `None`.
  `current() -> EffectiveTuning` (static `RwLock`, fail-safe a defaults) y `apply(tuning, tier)`; caché en
  `batch_tuning.json` (tauri store: claves `tuning`, `person_mode`, `fetched_at`) con `init_from_store(app)` llamado
  desde el planner al arrancar. Evidencia: `cargo test --lib audio::transcription::batch::remote_config` → ok con:
  JSON parcial, JSON inválido ⇒ defaults, override por tier gana a global, rango inválido ⇒ default.
- **AC-9** — `refresh(app)`: `GET {supabase_url}/rest/v1/system_config?select=value&key=eq.desktop_batch_tuning`
  con headers `apikey`, `Authorization: Bearer <get_valid_token>`, `Accept-Profile: maity`; se corre al arrancar el
  planner (tras `init_from_store`) y cada 60 min dentro del loop. `resolve_after_fetch(prev: Option<BatchTuning>,
  fetched: FetchResult) -> Option<BatchTuning>` pura: `Ok(Some(t))` ⇒ `Some(t)` y se persiste; `Ok(None)` (sin fila)
  ⇒ `prev`; `Err(_)` (red, 401/403, JSON malo) ⇒ `prev`. Nunca se vuelve a defaults por un fallo si hubo un valor
  previo. Evidencia: test tabulado de `resolve_after_fetch` (4 casos); `grep -n "Accept-Profile" remote_config.rs`.
- **AC-10** — Modo por persona: `POST {supabase_url}/rest/v1/rpc/get_desktop_batch_mode` (sin profile, body `{}`) →
  `"normal" | "away_only" | "off"`; HTTP 404 (función inexistente) o cualquier error ⇒ `person_mode = None` (manda el
  modo del tier); éxito se cachea. El gate aplica `person_mode.unwrap_or(tier_mode)`. Evidencia: test de
  `parse_person_mode(status, body) -> Result<Option<BatchMode>, _>` (200 válido, 200 basura, 404, 500).

**Bloque C**

- **AC-11** — `BatchMetrics` gana `load_ms: u64` (0 si `AlreadyLoaded`), `min_sys_avail_mb: Option<u64>` (mínimo de
  `last_sys_avail_mb()` observado antes de cada chunk y al terminar), `proc_cpu_ms: Option<u64>` (delta de
  `utils::process_cpu_time_ms()` = user + kernel de `GetProcessTimes`; `None` fuera de Windows), `vad: &'static str`
  (`silero|energy|energy_fallback`), `encoder_threads`, `small_threads`, `spinning: bool`. `proc_cpu_pct_avg =
  proc_cpu_ms * 100 / wall_ms` se calcula con una función pura. Evidencia: `cargo test --lib utils` con el test de
  `proc_cpu_pct_avg(proc_cpu_ms, wall_ms)` (0 wall ⇒ None); `cargo test --lib audio::transcription::batch` verde.
- **AC-12** — Evento nuevo `stt.batch_job_started` (3 entradas: `catalog.rs`, `telemetry-events.ts`, fila en
  `docs/TELEMETRIA.md`) emitido al reclamar el job con `{ trigger, gate, attempts, queue_pending, sys_avail_mb,
  memory_gb, tier, since_start_s, since_resume_s, mem_sample_age_s, vad, encoder_threads, mode }`. `stt.batch_job`
  gana `load_ms, min_sys_avail_mb, proc_cpu_ms, proc_cpu_pct_avg, encoder_threads, small_threads, spinning, vad,
  memory_gb, tier, physical_cores, discard_reason, reused_transcript`; `outcome` admite `aborted` (con `status:
  skipped`); con `finalize_failed` la columna `error` lleva `FailReason::as_str()`. `stt.batch_deferred` gana
  `sys_avail_mb, memory_gb, since_resume_s` y las razones `floor|away_floor|startup_wait|stale_sample|no_sample|
  mode_off|mode_away_only`. Evidencia: `node scripts/lint-telemetry.js` → `OK (39 eventos, 12 legacy)`; las filas de
  TELEMETRIA listan cada campo con "Desde 0.2.64".
- **AC-13** — `device.profile.physical_cores: u8|null` (de `HardwareProfile.physical_cores`, sysinfo
  `physical_core_count`, cacheado en el perfil) con espejo en `interface DeviceProfile` y en la fila de TELEMETRIA;
  `HealthSnapshot.batch_queue: Option<QueueStats>` (del snapshot del planner, sin consulta a DB en el latido) copiado
  explícitamente al payload del heartbeat JS, y presente también en el latido nativo; el latido nativo manda
  `performance_tier` real (`HardwareProfile::detect().performance_tier.as_str()`), ya no `null`. Evidencia: `cargo
  test --lib logging::commands` (literales de `DeviceProfile` actualizados + test de serialización con
  `physical_cores`) y `cargo test --lib logging::mem_sampler`; `npm run test` verde; sección del heartbeat en
  TELEMETRIA documenta `batch_queue` en AMBOS emisores y corrige la nota de `performance_tier: null`.
- **AC-14** — `docs/TELEMETRIA.md` trae dos queries nuevas con el mismo formato que "¿Por qué no grabó?": "Atraso de
  la cola por instalación" (último `batch_queue` del latido por `install_id`, `pending` y `oldest_pending_age_s`) y
  "Alerta de capacidad" (por `install_id` × día: `sum(wall_ms)/1000 / sum(audio_secs)` de `stt.batch_job` con
  `outcome in (saved, discarded)` > 0.8). Evidencia: `grep -n "Alerta de capacidad" docs/TELEMETRIA.md`.

**Bloque D**

- **AC-15** — `onnx_providers.rs`: `SessionTuning { intra_threads: Option<usize>, allow_spinning: bool }` con
  `SessionTuning::legacy()` = `{ None, true }`; `build_session_with(path, opts, tuning)` aplica
  `with_intra_threads(tuning.intra_threads.unwrap_or(plan.intra_threads))` y `with_intra_op_spinning(tuning.allow_spinning)`;
  `build_session(path, opts)` = `build_session_with(path, opts, SessionTuning::legacy())` ⇒ Moonshine y Canary no
  cambian. `resolve_plan` no cambia su firma. `HardwareProfile.physical_cores: Option<u8>` nuevo (`detect_physical_cores()`
  con `MAITY_PHYSICAL_CORES` como override de pruebas, pareja de `MEMORY_GB`). Evidencia: `cargo test --lib
  audio::transcription::onnx_providers` (test: `legacy()` reproduce el plan actual; `effective_intra_threads(plan,
  tuning)` pura tabulada) y `cargo test --lib audio::hardware_detector`.
- **AC-16** — `parakeet_session_tuning(label, physical_cores: Option<u8>, logical_cores: u8, cfg: &EffectiveTuning) ->
  SessionTuning` pura: `"encoder-model"` ⇒ `intra_threads = cfg.encoder_threads` o `(físicos / 2).clamp(1, 2)` con
  físicos = `physical_cores.unwrap_or(logical_cores / 2).max(1)`; `"decoder_joint-model"` y `"nemo128"` ⇒
  `cfg.small_threads` (1); `allow_spinning = cfg.allow_spinning` (false) en las tres. `init_session` la usa y llama
  `build_session_with`, así el reciclado (`recycle_reload → ParakeetModel::new`) hereda el tuning. Evidencia: `cargo
  test --lib parakeet_engine` con tabla: 6 físicos ⇒ 2; 4 ⇒ 2; 2 ⇒ 1; `None` + 8 lógicos ⇒ 2; `None` + 4 lógicos ⇒
  1; override remoto 3 ⇒ 3; chicas siempre 1; spinning false.
- **AC-17** — Silero en el lote: trait `pub(crate) trait VoiceGate { fn push(&mut self, &[f32]); fn take_closed(&mut
  self) -> Vec<VoicedRegion>; fn finish(&mut self) -> Vec<VoicedRegion>; fn kind(&self) -> &'static str; }` en
  `energy_gate.rs`, implementado por `EnergyGate` (`"energy"`) y por `SileroGate` (`"silero"`, módulo nuevo
  `batch/silero_gate.rs`) que envuelve `ContinuousVadProcessor::new(16_000, 600)`, fusiona `SpeechSegment`s con huecos
  ≤ 800 ms, añade pre-pad 200 ms y hangover 500 ms desde un ring de audio crudo (≥ 3 s), descarta regiones con < 300 ms
  de voz, alinea inicio y fin a múltiplos de `BLOCK_SAMPLES` y calcula `block_rms` por bloque sobre audio con
  `dc_remove` + `high_pass_80hz` (el `debug_assert` del chunker se cumple). `transcribe_folder` construye el gate según
  `opts.vad`; si `SileroGate::new()` falla, cae a `EnergyGate` con `warn!` y `kind() == "energy_fallback"`. La fusión y
  la alineación son funciones puras sobre `(start_ms, end_ms)` + ring. Evidencia: `cargo test --lib
  audio::transcription::batch::silero_gate` (merger: huecos de 700 ms unen, 900 ms separan; pre-pad/hangover; alineación
  a 1600; regiones < 300 ms descartadas; `samples.len() == block_rms.len() * 1600`) y `cargo test --lib
  audio::transcription::batch::energy_gate` verde; un test `#[ignore]` corre el gate real sobre
  `MAITY_BENCH_AUDIO` si la variable existe.
- **AC-18** — Prioridad: módulo `batch/thread_priority.rs` con `LowestPriorityGuard::enter() -> Option<Self>`
  (Windows: `GetThreadPriority` + `SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST)`, restaura en `Drop`;
  no-Windows: `None`) y `chunk_priority(input_idle: Option<Duration>) -> ChunkPriority { Lowest, Normal }` pura
  (`Normal` solo si `input_idle ≥ AWAY_AFTER`; `None` ⇒ `Lowest`). `transcribe_chunk` crea el guard DENTRO del closure
  de `spawn_blocking` cuando toca `Lowest`. `decoder.rs` lanza ffmpeg con `CREATE_NO_WINDOW |
  BELOW_NORMAL_PRIORITY_CLASS (0x4000)`. Prohibido `PROCESS_MODE_BACKGROUND_BEGIN` / `THREAD_MODE_BACKGROUND_BEGIN`
  (recortan el working set). Evidencia: `cargo test --lib audio::transcription::batch::thread_priority` (tabla de
  `chunk_priority`) y `cargo test --lib audio::transcription::batch::decoder` (golden de `decode_args` intacto);
  `grep -n "0x4000\|BELOW_NORMAL" decoder.rs`.
- **AC-19** — Los textos no cambian con hilos/spinning/prioridad: el test `#[ignore]` de `silero_gate` NO aplica aquí;
  la evidencia es la medición de `scripts/stt_bench/2026-10-05_hilos_spinning/` (889/889 tokens idénticos) citada en
  `docs/BENCHMARKS_STT.md:13`, más un test unitario de que `SessionTuning` no altera `GraphOptimizationLevel` ni EP.
  Evidencia: `cargo test --lib audio::transcription::onnx_providers`.
- **CM-1** — **Compuerta manual de Silero (antes del release, fuera del motor)**: `/stt-bench` sobre ≥ 3 audios reales
  (una llamada con voz en los dos canales, una junta presencial, una grabación con silencios largos), misma ruta de
  código que la app (`batch_transcribe_folder` con `vad=energy` y `vad=silero`). Criterio fijado AHORA: en cada audio,
  `voiced_secs(silero) ≤ 0.5 × voiced_secs(energy)` **y** palabras retenidas ≥ 97 % (palabras del transcript Silero
  presentes en el de energía, normalizadas a minúsculas sin puntuación, sobre las palabras del de energía). Si algún
  audio falla, el default compilado `vad` pasa a `energy` en un commit `fix(lote): vad default energy tras medición`
  y se registra igual. Siempre: fila en `docs/BENCHMARKS_STT.md` el mismo día con CSV en `scripts/stt_bench/<fecha>_silero_lote/`.
  Evidencia: la fila y el CSV.

**Bloque E**

- **AC-20** — `SegmentOutcome::Failed(FailReason)` con `FailReason { ReadError, InvalidJson, NoSegmentsKey,
  EmptyTranscript, InvalidSegments, NoAppState, NoUser, OwnerMismatch, DbError }`, `as_str()` en snake_case y
  `is_retryable()`: `ReadError | DbError | NoAppState | NoUser` ⇒ `true`; `InvalidJson | NoSegmentsKey |
  EmptyTranscript | InvalidSegments` ⇒ `false`; `OwnerMismatch` ⇒ `false` (lo maneja el planner como requeue).
  `finalize_segment_native` gana `expected_owner: Option<&str>` (8.º parámetro): si `Some(o)` y `o !=
  current_user_id()` ⇒ `Failed(OwnerMismatch)` ANTES de tocar SQLite; los dos llamadores del scheduler pasan `None` y
  siguen compilando con `SegmentOutcome::Failed(_)`. Evidencia: `cargo test --lib scheduled_recording` → ok con la
  tabla de `is_retryable`.
- **AC-21** — El planner mapea el resultado del finalize con una función pura `finalize_disposition(reason, trigger)
  -> Disposition { Retry, Permanent, DiscardNoSpeech, Requeue }`: reintentable ⇒ `fail(.., "finalize_failed:<reason>",
  5)` (como hoy); no reintentable ⇒ `fail_permanent(.., "finalize_failed:<reason>")` + `emit_status(failed)`;
  `EmptyTranscript` ⇒ `complete(discarded)` + `emit_status(discarded)` con `reason: "no_speech"` + `stt.batch_job {
  outcome: discarded, discard_reason: no_speech }` **sin borrar el audio**; `OwnerMismatch` ⇒ `requeue(..,
  "owner_mismatch")` sin intento. Además, ANTES de transcribir, si `job.user_id != current_user` ⇒ `requeue` sin cargar
  el modelo. Evidencia: test tabulado de `finalize_disposition` (9 razones × manual/jornada); `cargo test --lib
  database::repositories::batch_queue` (requeue).
- **AC-22** — No re-transcribir: `can_reuse_transcript(last_error: Option<&str>, transcripts_exists: bool) -> bool` =
  `last_error.starts_with("finalize_failed") && transcripts_exists`; cuando es `true`, `process_queue` salta
  `transcribe_folder` y va directo a `finalize_job`, con `stt.batch_job { reused_transcript: true }` y sin métricas de
  audio. Evidencia: test tabulado (4 casos) en planner.
- **AC-23** — `OnnxSessionLifecycle::reset()` público pone el contador en 0; `ParakeetEngine::load_model` lo llama tras
  cargar con éxito. Evidencia: `cargo test --lib audio::transcription::onnx_lifecycle` (3 inferencias → `reset` →
  `current_count() == 0`; `maybe_recycle` tras `reset` no dispara) y `cargo test --lib parakeet_engine` verde.

**Frontend y docs**

- **AC-24** — `BatchTranscriptionStatusPayload` gana `deferred?: 'memory' | 'cpu' | 'mode_off' | null` y `reason?:
  string | null`. `PendingTranscriptionsBlock` muestra "Pendiente · se transcribirá cuando haya memoria" (o "...cuando
  la PC esté libre" para `cpu`, "...transcripción pausada por tu administrador" para `mode_off`) para la fila cuyo
  `folder_path` recibió el último `deferred`, mediante una función pura `pendingLabel(row, deferred)` exportada y
  testeada; `RecordingPostProcessingProvider` muestra `toast.info('Sin voz detectada en la grabación')` cuando llega
  `discarded` con `trigger === 'manual'`. Evidencia: `npm run test` verde con el test de `pendingLabel` (4 casos).
- **AC-25** — Docs: `docs/PLAN_MIGRACION_LOTE.md` gana la sección "Hotfix 0.2.64 (S3)" con las reglas de A–E en el
  mismo tono que las fases; `docs/TRANSCRIPTION_PIPELINE.md` § "Cola persistente y planificador híbrido (F2)" describe
  el gate nuevo (ramas, pisos, espera, aborto, manuales primero, reset que cuenta intento, config remota) y deja de
  decir "en drain solo Critical difiere" y "diferir no quema attempts... reset_processing"; `CLAUDE.md` actualiza las
  líneas del lote (gate híbrido, `BATCH_HEADROOM_MB`) y agrega la regla "Silero en el lote: medir antes de cambiar el
  detector; nunca `PROCESS_MODE_BACKGROUND_BEGIN`". Cada afirmación nueva trae `ruta:línea` real. Evidencia: `node
  scripts/lint-telemetry.js` OK; `grep -n "Hotfix 0.2.64" docs/PLAN_MIGRACION_LOTE.md`.

**Compuerta final manual (fuera del motor, obligatoria antes del bump; no es AC de tarea):** `npm run tauri:build:store`
exit 0 + los 8 lints sueltos (`lint-providers-tree`, `lint-tauri-events`, `lint-telemetry`, `lint-tauri-acl`,
`lint-cargo-deps`, `lint-cargo-workspace`, `lint-aux-bundle`, `lint-main-bundle`) + `cargo test --lib` completo + CM-1
+ E2E en el MSIX de `verify.md`.

## Qué NO hacer
- No `git push`: lo hace Julio. No bump, no `/build`, no `/store-msix` dentro de la spec.
- No correr con `--parallel`: `planner.rs`, `transcriber.rs`, `batch/mod.rs` y `docs/TELEMETRIA.md` se comparten en
  secuencia a propósito (`check-spec` lo reporta como "already owned": intencional, como en #83).
- No agregar migraciones SQLite ni columnas: las marcas van en `last_error` (`interrupted`, `user_returned`,
  `owner_mismatch`, `finalize_failed:<reason>`); `crash_recovery` sigue siendo la marca de la UI.
- No tocar `NOISE_FLOOR_LEAK`, umbrales ni hangover de `energy_gate.rs` / `voice_activity.rs`; no actualizar `silero-rs`
  ni mover su `.onnx` (#01); no cambiar `redemption_time` del Silero del VIVO (el lote crea su propio procesador).
- No cambiar `build_session` para Moonshine/Canary: solo Parakeet pasa por `build_session_with` con tuning.
- No usar `with_thread_manager`, `PROCESS_MODE_BACKGROUND_BEGIN` ni `THREAD_MODE_BACKGROUND_BEGIN`; no bajar la clase
  de prioridad del proceso principal (arrastra la captura de audio y la UI).
- No guardar un job con el usuario actual cuando difiere del dueño: `OwnerMismatch` ⇒ requeue, nunca `Saved` ni
  `Discarded`.
- No borrar el audio de un manual descartado por `no_speech`; el descarte por umbral de palabras de jornada sigue
  borrándolo como hoy.
- No consultar SQLite desde el latido: `batch_queue` sale del snapshot estático del planner.
- No leer `system_config` por fila por persona ni meter el modo por persona en esa tabla (RLS `USING (TRUE)`).
- No hacer que un fallo de red devuelva el tuning a defaults si había un valor conocido (nunca "normal" por fallo).
- No volver a cargar el modelo dentro de la rama `Defer` ni transcribir con `process_queue` sin pasar por `gate()`.
- No cambiar el default `vad` a `energy` sin la medición de CM-1 registrada, ni a `silero` en producción si la
  medición falló.
- No usar `python -c` / `node -e` (nightshift); scripts a archivo si hacen falta. `cargo test` en FOREGROUND.
