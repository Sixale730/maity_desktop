# Verificación: spike-prioridad-hilos-ort

El bloque JSON es la fuente de verdad para `/spec-execute`: se copia verbatim a `args.verify`.

- `tests`: `true` si el repo tiene tests ejecutables; `false` con el motivo en `reason`. Con `false` ninguna tarea puede usar `tdd`.
- `suites`: comandos por suite, en forma `cd /c/<repo> && <comando>` (rutas POSIX, sin `git -C`, sin `node -e`, sin heredocs). `expect` describe cómo se ve el éxito.
- `default`: suites que corre una tarea que no declara `suites`.
- `ratchets`: métricas que solo pueden mejorar (v1: se reportan, no bloquean).
- `manual`: comprobaciones que hace Julio a mano después.
- `prompts`: comandos que solo pasan por allow-list exacta y podrían pedir permiso.

Política (igual que `hotfix-0264-lote`): cada tarea corre SOLO los tests del módulo que toca, en foreground con timeout 600000. Ni build ni smoke por tarea. La compuerta final es manual (`manual[1]`). Esta spec no toca TypeScript.

```json
{
  "tests": true,
  "reason": "",
  "suites": {
    "rust": [
      { "cmd": "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib", "expect": "test result: ok. 0 failed (línea base 2026-10-09: 1201 passed, 5 ignored). FOREGROUND, timeout 600000" }
    ],
    "batch": [
      { "cmd": "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription", "expect": "test result: ok. 0 failed. FOREGROUND, timeout 600000" }
    ],
    "parakeet": [
      { "cmd": "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib parakeet_engine", "expect": "test result: ok. 0 failed. FOREGROUND, timeout 600000" }
    ],
    "store": [
      { "cmd": "cd /c/maity_desktop/frontend && npm run tauri:build:store", "expect": "exit 0. Compuerta final manual (manual[1]) junto con los 8 lints sueltos; NO se usa por tarea" }
    ]
  },
  "default": ["batch"],
  "ratchets": [
    { "name": "cargo tests lib", "cmd": "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib", "metric": "tests que pasan", "baseline": 1201, "direction": "up" }
  ],
  "manual": [
    "ANTES de ejecutar: (1) que NO esté corriendo el banco de STT (P11, scripts/stt_bench/2026-10-09_silero_variantes): la ejecución recompila el mismo crate y la medición P5 se falsea con la CPU ocupada; (2) árbol limpio: commitear antes, tras su compuerta, TODOS los cambios de CM-1/P11 que hoy están sin commit — batch/transcriber.rs (arnés bench_vad_sobre_sesiones, chunk_floor, chunk_energy), batch/remote_config.rs (vad default energy), docs/BENCHMARKS_STT.md, docs/PLAN_MIGRACION_LOTE.md, .claude/skills/stt-bench/SKILL.md y scripts/stt_bench/ — esta spec toca transcriber.rs, remote_config.rs y BENCHMARKS_STT.md y sus commits los arrastrarían; (3) git branch backup/<fecha>-spike-prioridad-hilos-ort (Protocolo Guardian: se toca la creación de sesiones de Parakeet). Motor SERIAL: /spec-execute spike-prioridad-hilos-ort (sin --parallel).",
    "COMPUERTA FINAL: cd /c/maity_desktop/frontend && npm run tauri:build:store con exit 0; después los 8 lints sueltos (node scripts/lint-providers-tree.js, lint-tauri-events.js, lint-telemetry.js, lint-tauri-acl.js, lint-cargo-deps.js, lint-cargo-workspace.js, lint-aux-bundle.js, lint-main-bundle.js), todos exit 0; y cd /c/maity_desktop/frontend/src-tauri && cargo test --lib completo en verde.",
    "MEDICIÓN P5 (AC-7), con la PC sin otra carga y sin el banco de STT: seguir scripts/stt_bench/<fecha>_prioridad_hilos/README.md. Tres condiciones de 60 s cada una, 3 repeticiones: (a) sonda sola; (b) sonda + test bench_prioridad_hilos con MAITY_BENCH_PRIORITY=normal; (c) igual con MAITY_BENCH_PRIORITY=lowest. Registrar p50/p95/p99 de la sonda y el tiempo de pared del job en el CSV de la carpeta y una fila en docs/BENCHMARKS_STT.md (P5 a 'Experimentos corridos') el mismo día. Segunda serie con MAITY_BENCH_ENCODER_THREADS=4 (el test fuerza encoder_threads=4, o sea 3 hilos de ONNX en lugar de 1) para ver el efecto cuando hay más hilos que bajar.",
    "CONFIRMACIÓN A MANO (AC-7): con un job de bench_prioridad_hilos corriendo, abrir Chrome y Outlook 3 veces en cada prioridad (normal / lowest) y anotar si se siente distinto y el tiempo aproximado hasta que la ventana responde. Va en la misma fila de BENCHMARKS_STT.md.",
    "El flag remoto lower_ort_workers queda en false. Encenderlo para usuarios es OTRO cambio y requiere antes la alerta de capacidad (paso 4 del artifact 'Lote en PCs de 16 GB'): con prioridad baja la transcripción tarda más y quien pasa el día en llamadas puede no alcanzar a transcribir lo que graba.",
    "graphify update . al terminar (regla de CLAUDE.md). Push lo hace Julio."
  ],
  "prompts": [
    "cd /c/maity_desktop/frontend/src-tauri && cargo test --lib <modulo>  (nightshift lo auto-aprueba; check-spec lo marca como forma fuera de su lista conocida: es esperado, igual que en hotfix-0264-lote)"
  ]
}
```

## Receta legible

| Suite | Comando | Éxito se ve como |
|---|---|---|
| batch (default) | `cd /c/maity_desktop/frontend/src-tauri && cargo test --lib audio::transcription` | `test result: ok` (foreground, timeout 600000) |
| parakeet | `cd /c/maity_desktop/frontend/src-tauri && cargo test --lib parakeet_engine` | `test result: ok` |
| rust | `cd /c/maity_desktop/frontend/src-tauri && cargo test --lib` | 1201+ passed, 0 failed |
| store (final, manual) | `cd /c/maity_desktop/frontend && npm run tauri:build:store` | exit 0 + 8 lints sueltos exit 0 |

## Comprobaciones manuales
- Sin banco de STT corriendo, árbol limpio (CM-1/P11 commiteados antes), rama de respaldo, motor serial (`manual[0]`).
- Compuerta final (`manual[1]`).
- Medición P5 con la sonda y fila en `BENCHMARKS_STT.md` (`manual[2]`); confirmación a mano con Chrome y Outlook (`manual[3]`).
- El flag queda apagado; encenderlo exige la alerta de capacidad (`manual[4]`).
- `graphify update .` (`manual[5]`).
