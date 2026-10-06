# Verificación: hotfix-0264-lote

El bloque JSON es la fuente de verdad para `/spec-execute`: se copia verbatim a `args.verify`.

- `tests`: `true` si el repo tiene tests ejecutables; `false` con el motivo en `reason`. Con `false` ninguna tarea puede usar `tdd`.
- `suites`: comandos por suite, en forma `cd /c/<repo> && <comando>` (rutas POSIX, sin `git -C`, sin `node -e`, sin heredocs). `expect` describe cómo se ve el éxito.
- `default`: suites que corre una tarea que no declara `suites`.
- `ratchets`: métricas que solo pueden mejorar (v1: se reportan, no bloquean).
- `manual`: comprobaciones que hace Julio a mano después.
- `prompts`: comandos que solo pasan por allow-list exacta y podrían pedir permiso.

Política de esta spec (igual que `telemetria-ciclo-vida-83` y `fixes-pre-0262`): cada tarea corre SOLO sus `verify`
(tests del módulo que toca). Ni build ni smoke por tarea. La compuerta final es manual (`manual[2]`): `tauri:build:store`
exit 0 + los 8 lints sueltos + `cargo test --lib` completo, antes del bump a 0.2.64. `cargo test` SIEMPRE en foreground con
timeout 600000 (el reaper de Claude Code mató un `cargo test` en background por RAM baja en #83).

```json
{
  "tests": true,
  "reason": "",
  "suites": {
    "ts": [
      { "cmd": "cd /c/maity_desktop/frontend && npm run test", "expect": "vitest: 0 failed (línea base 2026-10-05: 606 tests en 72 archivos)" }
    ],
    "rust": [
      { "cmd": "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib", "expect": "test result: ok. 0 failed (línea base 2026-10-05: 1006 passed, 3 ignored). FOREGROUND, timeout 600000" }
    ],
    "telemetry": [
      { "cmd": "cd /c/maity_desktop/frontend && node scripts/lint-telemetry.js", "expect": "[lint-telemetry] OK (línea base 2026-10-05: 38 eventos, 12 legacy; tras C2: 39)" }
    ],
    "store": [
      { "cmd": "cd /c/maity_desktop/frontend && npm run tauri:build:store", "expect": "exit 0. Compila el MISMO Rust y Next.js en release y empaqueta el MSIX. Tarda 15-20 min. NO se usa por tarea: es la compuerta final manual (manual[2]) junto con los 8 lints sueltos" }
    ]
  },
  "default": ["ts"],
  "ratchets": [
    { "name": "vitest tests", "cmd": "cd /c/maity_desktop/frontend && npm run test", "metric": "tests que pasan", "baseline": 606, "direction": "up" },
    { "name": "cargo tests lib", "cmd": "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib", "metric": "tests que pasan", "baseline": 1006, "direction": "up" },
    { "name": "eventos en catálogo", "cmd": "cd /c/maity_desktop/frontend && node scripts/lint-telemetry.js", "metric": "eventos del catálogo espejo", "baseline": 38, "direction": "up" }
  ],
  "manual": [
    "ANTES de ejecutar: git branch backup/2026-10-05-hotfix-0264-lote (Protocolo Guardian: se tocan transcriber.rs, planner.rs y service.rs). Árbol limpio: commitear o guardar aparte docs/INVESTIGACION_PARAKEET_HANDY_MEETILY.md (modificado) y docs/AUDITORIA_PROYECTO_2026-09-29.md (sin trackear). Ejecutar SOLO con el motor serial: /spec-execute hotfix-0264-lote (sin --parallel: planner.rs, transcriber.rs, batch/mod.rs y TELEMETRIA.md se comparten en secuencia).",
    "0b y 0c (hoy, sin código): hablar con Dingler (¿desinstalaron?; que no borren %USERPROFILE%\\Music\\maity-recordings; que no reinstalen hasta 0.2.64). Pedir a Ollin (serviswipe) sus logs locales para confirmar la hipótesis de 0c: grabaciones manuales con 0 segmentos devolvían Failed y se re-transcribían 5 veces (spec.md § Hechos, finalize :1718-1722). Con E1 el motivo viaja en stt.batch_job.error y la hipótesis se confirma o descarta en la siguiente fila.",
    "COMPUERTA FINAL antes del bump: cd /c/maity_desktop/frontend && npm run tauri:build:store con exit 0; luego los 8 lints sueltos (node scripts/lint-providers-tree.js, lint-tauri-events.js, lint-telemetry.js, lint-tauri-acl.js, lint-cargo-deps.js, lint-cargo-workspace.js, lint-aux-bundle.js, lint-main-bundle.js, todos exit 0; los dos últimos leen el out/ del mismo build); y cd /c/maity_desktop/frontend/src-tauri && cargo test --lib completo en verde.",
    "CM-1 — medición de Silero con /stt-bench ANTES del release (criterio fijado en spec.md § CM-1): ≥ 3 audios reales (llamada con voz en los dos canales, junta presencial, grabación con silencios largos) por batch_transcribe_folder con vad=energy y vad=silero; en cada audio voiced_secs(silero) ≤ 0.5 × voiced_secs(energy) Y palabras retenidas ≥ 97 %. Si algún audio falla: commit 'fix(lote): vad default energy tras medición' con el default compilado en energy. SIEMPRE: fila en docs/BENCHMARKS_STT.md el mismo día + CSV en scripts/stt_bench/<fecha>_silero_lote/. Sin fila no cuenta como hecho.",
    "E2E en el MSIX instalado (sideload desde /store-msix) con un programa que ocupe memoria DE VERDAD (MEMORY_GB solo cambia el tier; la compuerta mira la RAM real) y la variable MAITY_PHYSICAL_CORES para simular 2 núcleos: (a) matar la app 5 veces a mitad de un job → la fila llega a failed con last_error=interrupted y la cola sigue con el siguiente; (b) un segmento de jornada de 7 s no carga el modelo y queda discarded con discard_reason=short_segment; una grabación manual de 2 min sí se transcribe aunque haya jobs de jornada diferidos delante; (c) encender y reanudar de suspensión con atraso: ningún stt.batch_job_started antes de 10 min en una PC (o simulación) con RAM < 12 GB; (d) diferir por memoria descarga el modelo (stt.engine_lifecycle unloaded reason=batch_deferred); (e) cambio de cuenta a mitad de un job → la fila vuelve a pending con last_error=owner_mismatch, sin reunión guardada en la cuenta nueva; (f) actualizar desde 0.2.63 con jobs pendientes y uno en curso → la cola se conserva y no hay doble transcripción; (g) con la persona presente el hilo del job corre a prioridad mínima (Process Explorer: hilo maity-desktop en Lowest mientras transcribe) y ffmpeg del lote en Below Normal; (h) rama de ausencia: dejar la PC quieta 10 min con un job pendiente y RAM entre 900 MB y 1.4 GB libres → el job arranca con gate=away; mover el ratón a mitad → fila pending con last_error=user_returned y stt.batch_job outcome=aborted.",
    "Telemetría tras el package flight a Dingler (query 'Atraso de la cola por instalación' y 'Alerta de capacidad' de docs/TELEMETRIA.md): en las PCs de ≤ 8 GB el oldest_pending_age_s no debe pasar de 1 día hábil; en 14-16 GB wall/audio debe bajar de 0.59 (Xóchitl) a < 0.3. Marcar la 0.2.64 como obligatoria SOLO después de verla bien.",
    "Repo web (Sixale730/maity): abrir issue con la migración propuesta para el modo por persona: tabla maity.desktop_batch_mode (user_id uuid PK → maity.users.id, mode text CHECK IN ('normal','away_only','off'), updated_at) con RLS SELECT de la propia fila, y RPC public.get_desktop_batch_mode() SECURITY DEFINER que resuelve el usuario con auth.uid() y devuelve text o NULL. El desktop ya tolera que no exista (404 ⇒ sin override). Sembrar la fila desktop_batch_tuning en maity.system_config con el JSON de defaults de spec.md AC-8 (valor idéntico a los compilados) para poder afinar sin release.",
    "graphify update . al terminar la ejecución (regla de CLAUDE.md). Después: push (Julio), /build patch (0.2.64), /store-msix, package flight a Dingler, bump de maity.system_config['desktop_store_latest_version'] al publicar."
  ],
  "prompts": [
    "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib <modulo>  (nightshift lo auto-aprueba; check-spec lo marca como forma fuera de su lista conocida: es esperado, igual que en #83 y fixes-pre-0262)"
  ]
}
```

## Receta legible

| Suite | Comando | Éxito se ve como |
|---|---|---|
| (por tarea) | `cd /c/maity_desktop/frontend/src-tauri && cargo test --lib <modulo>` | `test result: ok` (foreground, timeout 600000) |
| ts | `cd /c/maity_desktop/frontend && npm run test` | vitest verde (línea base 606) |
| telemetry | `cd /c/maity_desktop/frontend && node scripts/lint-telemetry.js` | `[lint-telemetry] OK` (38 → 39 eventos tras C2) |
| rust | `cd /c/maity_desktop/frontend/src-tauri && cargo test --lib` | 1006+ passed, 0 failed |
| store (final, manual) | `cd /c/maity_desktop/frontend && npm run tauri:build:store` | exit 0 + 8 lints sueltos exit 0 |

## Comprobaciones manuales
- Rama de respaldo, árbol limpio y motor serial (`manual[0]`).
- 0b/0c con Dingler y Ollin (`manual[1]`).
- Compuerta final: `tauri:build:store` + 8 lints + `cargo test --lib` completo (`manual[2]`).
- CM-1: medición de Silero con `/stt-bench` y fila en `BENCHMARKS_STT.md` (`manual[3]`).
- E2E (a)-(h) en el MSIX con consumidor real de memoria (`manual[4]`) y lectura de telemetría tras el flight (`manual[5]`).
- Issue web del RPC y siembra de `desktop_batch_tuning` (`manual[6]`); `graphify update .`, push, bump, flight (`manual[7]`).
