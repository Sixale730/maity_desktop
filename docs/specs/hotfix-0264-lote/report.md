---
slug: hotfix-0264-lote
run_id: wf_85f0860b-459
base_commit: 80a5ebe9ae44bf05e30a56e8f80102302b8ffa3f
head_commit: fcb4a9729cb7875d548a438a09e23333facc242d
status: executed
---

# Reporte de ejecución: hotfix-0264-lote

> REFERENCIA HISTÓRICA — este reporte describe una corrida ya terminada; no re-ejecutar sus tareas.

## Resumen
Las 17 tareas del plan (A1–A4, B1–B2, C1–C3, D1–D4, E1–E2, U1, Z1) quedaron en `done` con 0 correcciones. Hay 17 commits locales sobre `80a5ebe`, sin push: 32 archivos, +4046/−246 líneas. Ninguna tarea falló.

Volví a correr las tres métricas y subieron todas:
- `cargo test --lib`: 1063 pasan, 0 fallan, 4 ignorados.
- vitest: 610 tests en 73 archivos.
- `lint-telemetry`: OK con 39 eventos.

Hay dos detalles menores sin cerrar en AC-1 y AC-25. Además falta la compuerta manual: `tauri:build:store`, los 8 lints sueltos, la medición CM-1 y el E2E. Veredicto: el código está listo para la compuerta manual, pero todavía no para el release.

## Criterios de aceptación
| AC | Evidencia (comando o archivo:línea) | Resultado |
|---|---|---|
| AC-1 | `cargo test --lib` en verde, incluidos los 22 tests de `batch_queue`. `reset_processing_counting`, `requeue` y `queue_stats` están presentes y el planner llama al primero en `planner.rs:499`. Pero `reset_processing` sigue en `batch_queue.rs:211`: es pública, sin `#[cfg(test)]`, solo la usa un test (`:625`) y su comentario dice por error que "planner.rs aún la llama" | cumplido salvo un punto: el AC pide borrar `reset_processing` o marcarla `#[cfg(test)]`, y no se hizo |
| AC-2 | `gate()`, `GateBranch` y `gate_path`; los tests `gate_tabla` y `drain_solo_relaja` pasan en la suite completa | cumplido |
| AC-3 | `planner.rs:290` (`defer_actions`) y la llamada a `unload_stt(app, "batch_deferred")` en `planner.rs:788`; test `defer_actions_tabla` | cumplido |
| AC-4 | `planner.rs:435-440`: `startup_recovery` corre antes de `sleep(STARTUP_DELAY)`; `reset_processing_counting` + `recover_orphans` en `:499-508`. `lifecycle.rs:576` expone `since_last_resume`. `presence.rs:65` tiene `is_away` y `:94/:108` tienen `input_idle` como `pub(crate)` | cumplido |
| AC-5 | `planner.rs:316` (`short_segment_discard`); tests `short_segment_discard_tabla` y `read_segment_duration_lee_metadata` | cumplido |
| AC-6 | `planner.rs:299` (`deferred_label`), `:309` (`should_stop_pass`) y sus tests; `queue_stats_snapshot` lo consume `mem_sampler.rs:410` | cumplido |
| AC-7 | `transcriber.rs:92` (`should_abort`) y su llamada dentro del loop de chunks en `:404`; `planner.rs:858` hace `unload_stt(.., "batch_aborted")`; test `should_abort_tabla` | cumplido |
| AC-8 | `remote_config.rs` es nuevo y sus 10 tests pasan (defaults, JSON parcial, JSON inválido, prioridad tier > global, rango inválido) | cumplido |
| AC-9 | `remote_config.rs:472` envía `Accept-Profile: maity`; `:383` tiene `resolve_after_fetch` con el test `resolve_after_fetch_tabla`; `planner.rs:413` refresca cada 60 min | cumplido |
| AC-10 | `parse_person_mode` con test de los casos 200, basura, 404 y 500 (lo reportan B2 y su refutador); la suite completa está en verde | cumplido |
| AC-11 | `BatchMetrics` ganó los campos pedidos; en `utils.rs` están `process_cpu_time_ms` y `proc_cpu_pct_avg` con el test `proc_cpu_pct_avg_tabla` | cumplido |
| AC-12 | `node scripts/lint-telemetry.js` → `OK (39 eventos, 12 legacy)`. Las filas de `docs/TELEMETRIA.md:199-201` llevan los campos nuevos marcados "Desde/desde 0.2.64" | cumplido |
| AC-13 | `mem_sampler.rs:410-415` manda `batch_queue` y el `performance_tier` real. `healthHeartbeatService.ts:102/192/315` tiene `batch_queue` y `physical_cores`. `TELEMETRIA.md:260/333/357` lo documenta. vitest 610 en verde | cumplido |
| AC-14 | Las dos queries están en `docs/TELEMETRIA.md:988` ("Atraso de la cola por instalación") y `:1019` ("Alerta de capacidad") | cumplido |
| AC-15 | `onnx_providers.rs` tiene `SessionTuning`, `legacy()` y `build_session_with`; están los tests `legacy_reproduce_el_plan_actual` y `effective_intra_threads_tabla`; `physical_cores` acepta el override `MAITY_PHYSICAL_CORES` | cumplido |
| AC-16 | En `parakeet_engine/model.rs`, `parakeet_session_tuning` tiene los tests `encoder_sobre_fisicos_tabla`, `sesiones_chicas_siempre_un_hilo` y `override_remoto_del_encoder_manda` (21 tests de parakeet en total) | cumplido |
| AC-17 | `silero_gate.rs`: 9 tests ok y 1 `#[ignore]` sobre `MAITY_BENCH_AUDIO`; `energy_gate.rs` define el trait `VoiceGate` y su prueba pasa. Ninguna prueba unitaria usa voz real | cumplido (falta la medición CM-1, que es manual) |
| AC-18 | `thread_priority.rs` está presente con 2 tests. `decoder.rs:128-129` usa `BELOW_NORMAL_PRIORITY_CLASS = 0x4000`. `PROCESS_MODE_BACKGROUND_BEGIN` solo aparece en comentarios (`mod.rs:27`, `thread_priority.rs:15`) | cumplido |
| AC-19 | Test `onnx_providers.rs:465` (`tuning_no_altera_ep_ni_optimizacion`); `docs/BENCHMARKS_STT.md:13` dice "tokens idénticos"; el CSV está en `scripts/stt_bench/2026-10-05_hilos_spinning/results_all.csv`. La cifra "889/889" no está en el md, solo en el CSV y los jsonl | cumplido |
| AC-20 | `FailReason` y el 8.º parámetro `expected_owner` en `scheduled_recording/service.rs`; `cargo test --lib scheduled_recording` (111 tests) con `fail_reason_tabla` y `owner_check_tabla` | cumplido |
| AC-21 | `planner.rs:1051` (`finalize_disposition`) con test en `:1682`; `requeue(.., "owner_mismatch")` en `:715` (antes de transcribir) y en `:1021` (después del finalize) | cumplido |
| AC-22 | `planner.rs:1069` (`can_reuse_transcript`) con test en `:1705` | cumplido |
| AC-23 | `onnx_lifecycle.rs` tiene `reset()` y el test `reset_pone_el_contador_en_cero_y_maybe_recycle_no_dispara`; `load_model` lo llama solo cuando la carga sale bien | cumplido |
| AC-24 | `pendingLabel.ts:22-24` tiene los tres textos; `pendingLabel.test.ts` aporta 4 casos; `RecordingPostProcessingProvider.tsx:253` muestra `toast.info('Sin voz detectada en la grabación')`; vitest 610 en verde | cumplido |
| AC-25 | La sección está en `PLAN_MIGRACION_LOTE.md:169`. `CLAUDE.md:182-183` trae la regla de Silero y la de `PROCESS_MODE_BACKGROUND_BEGIN`. En `TRANSCRIPTION_PIPELINE.md` ya no aparecen "en drain solo Critical" ni "diferir no quema". `lint-telemetry` OK. Pero quedan referencias viejas: `transcriber.rs:241` todavía cita `BATCH_HEADROOM_MB`, y en `TELEMETRIA.md:199` la descripción de `gate=away` todavía habla de "headroom" | cumplido; quedan referencias viejas menores |

## Tareas
| Tarea | Riesgo | Correcciones | Refutadores | Verificación | Commit |
|---|---|---|---|---|---|
| A1 | medium | 0 | 2 no sostenidos | verde | `e2dd651` |
| B1 | medium | 0 | 2 no sostenidos | verde | `e02a5ac` |
| A2 | high | 0 | 2 no sostenidos | verde | `ccab3c6` |
| A3 | medium | 0 | 2 no sostenidos | verde | `90dabaa` |
| A4 | high | 0 | 2 no sostenidos | verde | `de318f6` |
| E1 | high | 0 | 2 no sostenidos | verde | `413339e` |
| E2 | medium | 0 | 2 no sostenidos | verde | `79ec708` |
| B2 | high | 0 | 2 no sostenidos | verde | `cfc2db3` |
| D1 | medium | 0 | 2 no sostenidos | verde | `92d309a` |
| D2 | medium | 0 | 2 no sostenidos | verde | `ed2b3b9` |
| D3 | high | 0 | 2 no sostenidos | verde | `72fe05d` |
| D4 | high | 0 | 2 no sostenidos | verde | `d74b89d` |
| C1 | medium | 0 | 2 no sostenidos | verde | `86de187` |
| C2 | medium | 0 | 2 no sostenidos | verde | `6e01404` |
| C3 | medium | 0 | 2 no sostenidos | verde | `db385b6` |
| U1 | medium | 0 | 2 no sostenidos | verde | `e7353fe` |
| Z1 | low | 0 | ninguno (docs) | verde | `fcb4a97` |

## Commits
- e2dd651 · feat(lote): cola — manuales primero, reset que cuenta intento, requeue sin intento y stats de atraso · A1
- e02a5ac · feat(lote): tuning del lote con defaults compilados y caché local (remote_config) · B1
- ccab3c6 · feat(lote): compuerta con piso único, rama de ausencia con piso propio, espera al arrancar/reanudar y descarga al diferir · A2
- 90dabaa · feat(lote): recuperación inmediata que cuenta intento, manuales primero, descarte de segmentos cortos sin cargar el modelo y tope por pasada · A3
- de318f6 · feat(lote): abortar el job entre chunks si la persona vuelve — requeue sin gastar intento y descarga del modelo · A4
- 413339e · fix(lote): finalize con motivo — sin voz no se reintenta, dueño distinto regresa a pendiente y no se re-transcribe lo que ya está en disco · E1
- 79ec708 · fix(parakeet): el contador de reciclado vuelve a cero al cargar el modelo · E2
- cfc2db3 · feat(lote): lectura remota de desktop_batch_tuning por PostgREST con último valor conocido, y modo por persona por RPC tolerante a 404 · B2
- 92d309a · feat(onnx): build_session_with con hilos y espera activa por sesión; núcleos físicos en el perfil de hardware · D1
- ed2b3b9 · perf(parakeet): encoder sobre núcleos físicos, decoder y mel a 1 hilo, espera activa apagada — también en el reciclado · D2
- 72fe05d · feat(lote): detector de voz Silero en el lote detrás de VoiceGate, con la compuerta de energía como respaldo · D3
- d74b89d · perf(lote): prioridad mínima del hilo que infiere con la persona presente y ffmpeg del lote en BELOW_NORMAL · D4
- 86de187 · feat(lote): métricas por job — tiempo de carga, RAM mínima, CPU propia y configuración de la sesión · C1
- 6e01404 · feat(telemetria): stt.batch_job_started y campos nuevos en stt.batch_job / stt.batch_deferred · C2
- db385b6 · feat(telemetria): physical_cores en device.profile, atraso de la cola en ambos latidos y tier real en el nativo · C3
- e7353fe · feat(lote): la UI dice por qué espera una transcripción y avisa cuando una grabación manual no tenía voz · U1
- fcb4a97 · docs(lote): reglas del hotfix 0.2.64 — piso único, ausencia con aborto, Silero, hilos, prioridad y config remota · Z1

## Fallos
Ninguno. `git status --short` muestra dos archivos sucios, `docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md` (modificado) y `docs/AUDITORIA_PROYECTO_2026-09-29.md` (sin trackear). Ya estaban así antes de la corrida, no los dejó ninguna tarea.

## Riesgos
- **Build sin correr:** no se corrió `tauri:build:store` ni `tauri:build:debug`, ni los 8 lints sueltos. Solo corrió `lint-telemetry`. Según CLAUDE.md no se puede bumpear ni entregar sin un build integrado con exit 0.
- **Silero sin medir sobre voz real (CM-1):** el default compilado es `vad: Silero` y las pruebas unitarias no lo validan con audio real. Si CM-1 falla, hay que pasar el default a `energy` antes del release.
- **Partes que las pruebas unitarias no cubren:**
  - El aborto por regreso.
  - La prioridad del hilo y de ffmpeg.
  - La espera tras arrancar o reanudar.
  - Las llamadas reales a PostgREST y a la RPC.
  - El owner mismatch a mitad de un job.
  - La migración desde 0.2.63 con la cola viva.

  Todo eso depende del E2E (a)–(h).
- **Lado de Supabase pendiente:** `get_desktop_batch_mode` aún no existe en la web y la fila `desktop_batch_tuning` no está sembrada. El desktop lo tolera (404 lleva a usar el modo del tier; sin fila, rigen los defaults), pero la config remota no sirve hasta que existan.
- **Deuda menor introducida:**
  - `BatchQueueRepository::reset_processing` quedó muerta, pública y con un comentario falso en `batch_queue.rs:205-210`.
  - `transcriber.rs:241` cita una constante que ya no existe (`BATCH_HEADROOM_MB`).
  - En `TELEMETRIA.md:199-201`, la descripción de `gate=away` y la razón `headroom` de `stt.batch_deferred` siguen con el texto de antes del hotfix.
- **Métricas:**
  - vitest: 610 (base 606, +4).
  - cargo: 1063 pasan, 4 ignorados (base 1006, +57).
  - Eventos del catálogo: 39 (base 38, +1).
- **Refutadores:** Z1 (docs) no tuvo ninguno. Las demás tareas tuvieron dos cada una y ninguno logró refutarlas.

## Lecciones propuestas para CLAUDE.md
- Cuando una tarea deja una función "obsoleta pero aún llamada", la tarea que quita al último llamador debe borrarla o marcarla `#[cfg(test)]` en el mismo commit. Si no, sobrevive con un comentario falso.
- Al retirar una constante, buscar con grep también comentarios y docs (`rg NOMBRE frontend/src-tauri docs`), no solo el código que compila.

## Qué queda para Julio
1. Push manual de los 17 commits (`e2dd651..fcb4a97`) cuando lo decidas.
2. Decidir qué hacer con `docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md` y `docs/AUDITORIA_PROYECTO_2026-09-29.md`, que siguen sucios desde antes de la corrida.
3. Compuerta final: `cd frontend && npm run tauri:build:store` con exit 0, luego los 8 lints sueltos (providers-tree, tauri-events, telemetry, tauri-acl, cargo-deps, cargo-workspace, aux-bundle, main-bundle) y `cargo test --lib` completo. Este último ya pasa hoy: 1063 ok.
4. CM-1 con `/stt-bench` sobre al menos 3 audios reales. Hay que registrar la fila en `docs/BENCHMARKS_STT.md` y el CSV en `scripts/stt_bench/<fecha>_silero_lote/`. Si algún audio falla: `fix(lote): vad default energy tras medición`.
5. E2E (a)–(h) en el MSIX instalado por sideload, con presión de memoria real y `MAITY_PHYSICAL_CORES`.
6. Lo de 0b/0c sin código:
   - Dingler: no borrar `maity-recordings` y no reinstalar hasta 0.2.64.
   - Pedir a Ollin sus logs para confirmar la hipótesis de 0c (manuales con 0 segmentos re-transcritos 5 veces).
7. Abrir un issue en `Sixale730/maity` con la tabla `maity.desktop_batch_mode` y la RPC `public.get_desktop_batch_mode()`, y sembrar `desktop_batch_tuning` en `maity.system_config` con los defaults de AC-8.
8. Opcional, antes del bump: limpiar `reset_processing`, el comentario de `transcriber.rs:241` y la descripción de `gate=away`/`headroom` en `TELEMETRIA.md`.
9. Correr `graphify update .`. Después: `/build patch` (0.2.64), `/store-msix`, package flight a Dingler y revisar las queries de atraso y capacidad. Marcar la versión como obligatoria solo cuando se vean bien, y bumpear `desktop_store_latest_version` al publicar.
