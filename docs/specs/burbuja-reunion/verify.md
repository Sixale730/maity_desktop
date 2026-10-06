# Verificación: burbuja-reunion

El bloque JSON es la fuente de verdad para `/spec-execute`: se copia verbatim a `args.verify`.

- `tests`: `true` si el repo tiene tests ejecutables; `false` con el motivo en `reason`. Con `false` ninguna tarea puede usar `tdd`.
- `suites`: comandos por suite, en forma `cd /c/<repo> && <comando>` (rutas POSIX, sin `git -C`, sin `node -e`, sin heredocs). `expect` describe cómo se ve el éxito.
- `default`: suites que corre una tarea que no declara `suites`.
- `ratchets`: métricas que solo pueden mejorar (v1: se reportan, no bloquean).
- `manual`: comprobaciones que hace Julio a mano después.
- `prompts`: comandos que solo pasan por allow-list exacta y podrían pedir permiso.

Política (igual que `hotfix-0264-lote`, `telemetria-ciclo-vida-83` y `fixes-pre-0262`): cada tarea corre SOLO sus `verify`
(tests del módulo que toca + el lint que le corresponde). Ni build ni smoke por tarea. La compuerta final es manual (`manual[1]`):
`tauri:build:store` exit 0 + los 8 lints sueltos + `cargo test --lib` completo + vitest completo. `cargo test` SIEMPRE en
foreground con timeout 600000. **El código macOS (A4 y las ramas `cfg(target_os = "macos")`) NO compila en esta PC Windows**
(no hay target ni SDK de Apple): su verificación es el workflow manual `build-macos.yml` + E2E en una Mac (`manual[3]`).

```json
{
  "tests": true,
  "reason": "",
  "suites": {
    "ts": [
      { "cmd": "cd /c/maity_burbuja/frontend && npm run test", "expect": "vitest: 0 failed (línea base: la del árbol al arrancar la ejecución; 2026-10-05 eran 606 tests en 72 archivos)" }
    ],
    "tsc": [
      { "cmd": "cd /c/maity_burbuja/frontend && npx tsc --noEmit", "expect": "sin salida, exit 0 (el repo no tiene script typecheck; npx tsc es la forma permitida). OJO: en la base e02a5ac había 34 errores pre-existentes en *.test.ts(x); T0a/T0b los eliminan y a partir de T0b esta suite es exigible" }
    ],
    "rust": [
      { "cmd": "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib", "expect": "test result: ok. 0 failed. FOREGROUND, timeout 600000" }
    ],
    "events": [
      { "cmd": "cd /c/maity_burbuja/frontend && node scripts/lint-tauri-events.js", "expect": "exit 0 (sets de events.rs y lib/tauri-events.ts idénticos)" }
    ],
    "telemetry": [
      { "cmd": "cd /c/maity_burbuja/frontend && node scripts/lint-telemetry.js", "expect": "[lint-telemetry] OK (38 eventos, 12 legacy antes de B4; 40 después)" }
    ],
    "acl": [
      { "cmd": "cd /c/maity_burbuja/frontend && node scripts/lint-tauri-acl.js", "expect": "exit 0" }
    ],
    "store": [
      { "cmd": "cd /c/maity_burbuja/frontend && npm run tauri:build:store", "expect": "exit 0. 15-20 min. NO se usa por tarea: compuerta final manual (manual[1]) junto con los 8 lints sueltos" }
    ]
  },
  "default": ["ts"],
  "ratchets": [
    { "name": "vitest tests", "cmd": "cd /c/maity_burbuja/frontend && npm run test", "metric": "tests que pasan", "baseline": 606, "direction": "up" },
    { "name": "cargo tests lib", "cmd": "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib", "metric": "tests que pasan", "baseline": 1006, "direction": "up" },
    { "name": "eventos en catálogo", "cmd": "cd /c/maity_burbuja/frontend && node scripts/lint-telemetry.js", "metric": "eventos del catálogo espejo", "baseline": 38, "direction": "up" }
  ],
  "manual": [
    "SE EJECUTA EN EL WORKTREE C:\\maity_burbuja (rama feat/burbuja-reunion, creada desde main e02a5ac el 2026-10-06), por decisión de Julio: main está ocupado ejecutando hotfix-0264-lote (S3). La rama ES el respaldo del Protocolo Guardian (main no se toca). Antes de la primera tarea: cd /c/maity_burbuja/frontend && pnpm install (node_modules del worktree). El target/ de Cargo del worktree compila desde cero (primer cargo test lento). Motor SERIAL: /spec-execute burbuja-reunion (sin --parallel). Al terminar: Julio integra la rama a main (rebase/merge); posibles conflictos con S3 en lib.rs y recording_helpers.rs; las rutas /c/maity_burbuja de esta spec se leen como /c/maity_desktop tras integrar.",
    "COMPUERTA FINAL: cd /c/maity_burbuja/frontend && npm run tauri:build:store con exit 0; luego los 8 lints sueltos (node scripts/lint-providers-tree.js, lint-tauri-events.js, lint-telemetry.js, lint-tauri-acl.js, lint-cargo-deps.js, lint-cargo-workspace.js, lint-aux-bundle.js, lint-main-bundle.js, todos exit 0; los dos últimos leen el out/ del mismo build; lint-aux-bundle debe seguir ≤ 450 KB para coach-float); cargo test --lib completo y npm run test completo en verde.",
    "E2E Windows en el MSIX instalado (sideload desde /store-msix) con la jornada APAGADA: (a) entrar a una llamada de Zoom de escritorio → en ≤ 6 s la barra abajo-centro se expande a 'Reunión detectada · Zoom · [Grabar]' SIN quitarle el foco a Zoom (seguir escribiendo en el chat de Zoom); (b) Grabar → arranca la grabación (main puede estar minimizada en bandeja); (c) colgar → 'La reunión terminó · guardando en 0:59' con cuenta regresiva; dejarla correr → se detiene y aparece en Conversaciones; (d) repetir y pulsar 'Seguir grabando' → no se detiene y la grabación ya no se auto-detiene en esa reunión; (e) Google Meet en Chrome y en Edge con la pestaña de Meet ACTIVA → detecta 'Google Meet'; con WhatsApp Web usando el mic NO detecta; (f) Teams nuevo (MSIX) en una llamada → detecta 'Microsoft Teams'; (g) con la jornada ENCENDIDA y grabando → al entrar a la llamada aparece 3 s 'Grabando esta reunión · Zoom' sin botón; al colgar NO se detiene nada; (h) X sobre el aviso → no vuelve a aparecer en esa misma llamada, sí en la siguiente; ignorarlo 30 s → se encoge solo; (i) cerrar el coach-float con su X y entrar a una llamada → la barra reaparece abajo-centro sin robar foco; (j) Ajustes › Grabación › desactivar 'Avisarme cuando entre a una reunión' → ninguna de las anteriores ocurre; (k) arrastrar la barra a otra posición, cerrar y reabrir la app → respeta la posición; con el cajón abierto (grabando) la ventana no se sale por debajo de la barra de tareas; (l) sin sesión (logout) → nada se detecta ni se abre.",
    "macOS (A4 + ramas cfg macos): disparar a mano .github/workflows/build-macos.yml sobre el commit final (debe compilar universal-apple-darwin) y E2E en una Mac con macOS ≥ 14: Zoom y Teams de escritorio detectados; Meet en Chrome detectado solo si la app tiene permiso de Grabación de pantalla (si no, sin detección de navegador y sin error); en macOS 12-13 nada se detecta y nada truena. Verificar con otool -L que no apareció ninguna PrivateFramework (regla de Cargo.toml:219-230 sobre cidre).",
    "Telemetría tras instalar (docs/TELEMETRIA.md): filas meeting.detected y meeting.bubble_action en maity.platform_logs con status ok; revisar una semana de piloto la tasa start/(start+dismiss+timeout) y si hay detecciones de apps no esperadas.",
    "graphify update . al terminar la ejecución (regla de CLAUDE.md). Después: push (Julio), bump, /store-msix."
  ],
  "prompts": [
    "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib <modulo>  (nightshift lo auto-aprueba; check-spec puede marcarlo como forma fuera de su lista conocida: es esperado, igual que en specs anteriores)"
  ]
}
```

## Receta legible

| Suite | Comando | Éxito se ve como |
|---|---|---|
| (por tarea) | `cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib <modulo>` | `test result: ok` (foreground, timeout 600000) |
| ts | `cd /c/maity_burbuja/frontend && npm run test` | vitest verde |
| tsc | `cd /c/maity_burbuja/frontend && npx tsc --noEmit` | exit 0 |
| events | `cd /c/maity_burbuja/frontend && node scripts/lint-tauri-events.js` | exit 0 |
| telemetry | `cd /c/maity_burbuja/frontend && node scripts/lint-telemetry.js` | `OK` (38 → 40 eventos tras B4) |
| acl | `cd /c/maity_burbuja/frontend && node scripts/lint-tauri-acl.js` | exit 0 |
| store (final, manual) | `cd /c/maity_burbuja/frontend && npm run tauri:build:store` | exit 0 + 8 lints sueltos exit 0 |

## Comprobaciones manuales
- Rama de respaldo, árbol limpio y motor serial (`manual[0]`).
- Compuerta final: `tauri:build:store` + 8 lints + `cargo test --lib` + vitest completos (`manual[1]`).
- E2E Windows (a)-(l) en el MSIX (`manual[2]`).
- macOS: `build-macos.yml` manual + E2E en Mac ≥ 14 y 12-13 (`manual[3]`).
- Lectura de telemetría tras una semana (`manual[4]`); `graphify update .`, push, bump, Store (`manual[5]`).
