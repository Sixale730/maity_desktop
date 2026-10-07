---
slug: burbuja-reunion
run_id: wf_e5d59fa7-b7f
base_commit: 3422edc864357b880b4da7bd3c4a5548ca438163
head_commit: 9fa4a8141324818e33d9aaf931f289ca268dbee9
status: executed
---

# Reporte de ejecución: burbuja-reunion

Historial de corridas:
- `wf_2c3b29c1-c29`: 0 commits. En el worktree faltaban `binaries/`, `vcredist/` y `Cargo.lock`, que están en `.gitignore`.
- `wf_d0b55566-ee9`: A1–A4 commiteadas. B1 se frenó porque la regla de `tsc` no podía pasar en la base (34 errores pre-existentes en tests). Su reporte quedó en el commit `3e49d2c`.
- Julio decidió agregar T0a/T0b (`3422edc`).
- `wf_e5d59fa7-b7f` (esta corrida): las 11 tareas restantes, sin fallos.

## Tareas
| Tarea | Riesgo | Correcciones | Refutadores | Verificación | Commit |
|---|---|---|---|---|---|
| A1 | medium (tdd) | 0 | 2 no sostenidas | verde | `b4e3152` (corrida anterior) |
| A2 | medium (tdd) | 1 | 1 sostenida → corregida | verde | `063d9bb` (corrida anterior) |
| A3 | high | 0 | 2 no sostenidas | verde | `8702aaa` (corrida anterior) |
| A4 | high | 0 | 2 no sostenidas | verde en Windows; macOS sin compilar | `76c0ba2` (corrida anterior) |
| T0a | medium | 0 | 2 no sostenidas | verde | `7264ae5` |
| T0b | medium | 0 | 2 no sostenidas | verde (tsc 0) | `8be846e` |
| B1 | medium | 0 | 2 no sostenidas | verde | `ff71865` |
| B2 | high | 0 | 2 no sostenidas | verde | `dc519f5` |
| C1 | high (tdd) | 0 | 2 no sostenidas | verde | `39103c0` |
| B3 | high | 0 | 2 no sostenidas | verde | `1389ca5` |
| B4 | high | 0 | 2 no sostenidas | verde | `2c89114` |
| B5 | medium | 0 | 2 no sostenidas | verde | `ccffb81` |
| C2 | medium (tdd) | 0 | 2 no sostenidas | verde | `2b0798f` + `964e7d4` |
| C3 | medium | 0 | 2 no sostenidas | verde | `d37b329` |
| D1 | low | 0 | — | verde | `9fa4a81` |

> REFERENCIA HISTÓRICA — este reporte describe una corrida ya terminada; no re-ejecutar sus tareas.

## Resumen
Esta corrida retomó la spec después de la corrida fallida `wf_d0b55566-ee9`, que había dejado A1–A4 en commit (`b4e3152`..`76c0ba2`) y por eso aquí se saltaron. Ejecutó en serie T0a, T0b, B1, B2, C1, B3, B4, B5, C2, C3 y D1, y las 11 tareas quedaron en `done` sin correcciones. Hay 12 commits nuevos sobre `3422edc`, todos en la rama `feat/burbuja-reunion` del worktree `C:\maity_burbuja`. El árbol quedó limpio (`git status --short` vacío). T0a y T0b pagaron la deuda de 34 errores de tipos en tests que bloqueó la corrida anterior, y ahora `npx tsc --noEmit` sale con exit 0. Volví a correr todo: `cargo test --lib` da 1139 ok, vitest da 616/616 y `lint-telemetry`, `lint-tauri-events`, `lint-tauri-acl` y `tsc` salen con 0. **Veredicto: spec COMPLETA en código y pruebas automáticas.** Faltan la compuerta final (`tauri:build:store` + los 8 lints), la compilación de macOS y los E2E (AC-4 y AC-14).

## Criterios de aceptación
| AC | Evidencia (comando o archivo:línea) | Resultado |
|---|---|---|
| AC-1 | `cargo test --lib meeting_bubble::classify` → 14 passed (commit `b4e3152`, de la corrida anterior) | cumplido |
| AC-2 | `cargo test --lib meeting_bubble::tracker` → 25 passed (`063d9bb`) | cumplido |
| AC-3 | `cargo test --lib meeting_bubble::signal` → 33 passed (incluye `signal::`, `signal_windows` y la parte pura de `signal_macos`; `8702aaa`) | cumplido en lo puro. La lectura real del ConsentStore y `EnumWindows` sobre una llamada viva no se observaron. |
| AC-4 | `signal_macos.rs` (`76c0ba2`) compila en Windows por el stub. La rama `cfg(target_os="macos")` nunca pasó por un compilador. | no verificable (falta `build-macos.yml` y `manual[3]`) |
| AC-5 | `recording_preferences.rs`: `meeting_bubble_enabled` con serde default `true`. `cargo test --lib audio::recording_preferences` → 5 passed. `meeting_bubble::tests` (kill-switch) → 1 passed. Interruptor en `RecordingSettings.tsx` (`ff71865`). `npx tsc --noEmit` → exit 0. | cumplido |
| AC-6 | `service.rs:46` `TICK_INTERVAL` 2 s. Gates en `:353-372`: con el kill-switch activo resetea, emite y termina el loop, en vez de salir en cada tick; como es una constante, el efecto es equivalente. `service.rs:321` usa solo `emit_to(COACH_FLOAT_LABEL, …)`. Apertura sin foco en `:398-403`. Auto-stop por `coach_float_stop_recording` en `:449`, con guard `should_auto_stop`. `commands.rs:50` hace `emit_to("main", WIDGET_REQUEST_START_RECORDING, …)`. Comandos registrados en `lib.rs:1814-1817`. `spawn` corre después del scheduler en `lib.rs:1538`. `cargo test --lib meeting_bubble::service` → 14 y `::commands` → 1. `lint-tauri-events` → OK (96 eventos). | cumplido |
| AC-7 | `recording_helpers.rs:570` llama `set_owned(owned_by_trigger(trigger))` y `:576` pone `false` si falla el commit. La llamada quedó justo antes de `start_gate.commit()`, no junto a `RECORDING_STARTED` (`:654`), y está justificada en un comentario: así no hay ventana con el valor de la sesión anterior. `service.rs:385-386` pone `owned=false` en `Idle`. Tests `trigger_kind_de_la_burbuja_es_manual` (`:1018`). `ownership` → 6 passed y `audio::recording_helpers` → 5 passed. | cumplido |
| AC-8 | `coach/float_geometry.rs` (nuevo, 471 líneas): `cargo test --lib coach::float_geometry` → 22 passed. `commands.rs:76` usa `work_area()`. `:153` tiene el handler de `Moved` con `MoveGuard` para ignorar movimientos programáticos. `:517` usa `.focused(focus)`. `coach_float_set_layout` en `:912` está registrado en `lib.rs:1873`. `coach_float_set_size` en `:895` quedó como envoltura. | cumplido en lo puro. La posición sobre la barra de tareas real y el arrastre persistido se verifican en el E2E (k). |
| AC-9 | `RecordingWidgetListener.tsx` y `useRecordingStart.ts` (`964e7d4`). Test rojo previo en `2b0798f`. `npm run test` → 616 passed, con los 3 tests nuevos de `RecordingWidgetListener.test.tsx`. `tsc` → exit 0. | cumplido |
| AC-10 | `components/meeting-bubble/{useMeetingBubble.ts,MeetingBubbleBar.tsx,MeetingBubbleBar.test.tsx}` y montaje en `coach-float/page.tsx` (+35 líneas, layout `meeting`/`bar`/`drawer` por comando Rust). `npm run test` → 73 archivos y 616 tests ok, con `(aux)/layout.test.ts` y los tests del coach-float en verde. `lint-tauri-acl` → OK. La animación es `transition-all duration-300` de CSS, no `@keyframes`; no hay framer-motion. | cumplido. Desvío menor: transición en vez de keyframes. |
| AC-11 | Las 3 entradas existen: `telemetry-events.ts:75-76`, `catalog.rs:78-79` y `TELEMETRIA.md:246-247`. Payloads en `service.rs:232-253`. `Error` solo en un `auto_stop` fallido (`:289`, `:456`). `node scripts/lint-telemetry.js` → `OK: catálogo espejo (40 eventos, 12 legacy)`. | cumplido |
| AC-12 | `git diff e02a5ac -- …/meeting_detector …/scheduled_recording \| wc -l` → 0. `cargo test --lib meeting_detector` → 12 passed. | cumplido |
| AC-13 | `grep -c "meeting_bubble\|Burbuja de reunión"` → REGLAS_AUDIO_GRABACION.md 5, UI_REGLAS.md 1, CLAUDE.md 2 (`9fa4a81`) | cumplido |
| AC-14 | E2E manual en el MSIX de Windows y en macOS | no verificable (pendiente de Julio) |
| AC-15 | `npx tsc --noEmit` → exit 0 y sin salida. `npm run test` → 616 ≥ 606, 0 failed. `git diff 3422edc..HEAD -- '*.test.ts' '*.test.tsx' \| grep '^-.*expect('` → sin resultados. T0a y T0b tocaron solo los 8 archivos de test previstos. | cumplido |

## Commits
Commits de esta corrida (`3422edc..HEAD`):
- `7264ae5` · test: tipar mocks de RecordingControls, retry y supabase (deuda de tsc previa a la burbuja) (S4) · T0a
- `8be846e` · test: fixtures de minuta, Update y layout aux tipados — npx tsc --noEmit en 0 errores (S4) · T0b
- `ff71865` · feat(reunion): preferencia 'Avisarme cuando entre a una reunión' (ON por defecto) en Ajustes de grabación (S4) · B1
- `dc519f5` · feat(reunion): la grabación es de la burbuja solo si arrancó con trigger meeting_bubble (S4) · B2
- `39103c0` · feat(coach-float): ancla abajo-centro sobre el área de trabajo, crece hacia arriba, respeta la posición arrastrada y abre sin robar foco (S4) · C1
- `1389ca5` · feat(reunion): servicio de la burbuja — detección cada 2 s, aviso al coach-float, grabar con un clic y auto-stop de lo que ella arrancó (S4) · B3
- `2c89114` · feat(reunion): registrar comandos y arrancar el servicio de la burbuja en el setup (S4) · B4
- `ccffb81` · feat(telemetria): meeting.detected y meeting.bubble_action de la burbuja de reunión (S4) · B5
- `2b0798f` · test: Arranque con origen: WidgetStartPayload con trigger y meetingName, RecordingWidgetListener los pasa y handleRecordingStart los acepta (S4) · C2 (rojo)
- `964e7d4` · feat(grabacion): el pedido de inicio del flotante puede llevar trigger y nombre de reunión (S4) · C2 (verde)
- `d37b329` · feat(coach-float): la barra se expande con 'Reunión detectada', confirma si ya se graba y cuenta regresiva al terminar (S4) · C3
- `9fa4a81` · docs: burbuja de reunión — señal de mic en uso, tiempos, propiedad de la grabación y anclaje del coach-float (S4) · D1

Commits de la corrida anterior que esta corrida saltó (A1–A4): `b4e3152` A1, `063d9bb` A2, `8702aaa` A3 y `76c0ba2` A4.

## Fallos
Ninguno. Ninguna tarea falló ni necesitó correcciones, y `git status --short` está vacío, así que no quedaron archivos sucios.

## Riesgos
- **Sin compuerta final.** No corrieron `npm run tauri:build:store`, `lint-aux-bundle` (presupuesto de 450 KB del coach-float con el componente nuevo), `lint-main-bundle`, `lint-providers-tree`, `lint-cargo-deps` ni `lint-cargo-workspace`. Solo volví a correr `lint-telemetry`, `lint-tauri-events` y `lint-tauri-acl`.
- **macOS sin compilar.** La rama `cfg(target_os="macos")` de `signal_macos.rs` no pasó por un compilador. Un error de API de cidre `a9587fa` o de core-graphics 0.24 puede romper el build universal.
- **Robo de foco con la ventana existente pero oculta.** `open_floating_coach_impl` (`coach/commands.rs:465-469`) llama `w.show()` sin `set_focus()`. En Windows, `show()` sobre una ventana ya creada podría activarla aunque se creó con `.focused(false)`. Esto no está verificado y es justo el caso (i) del E2E: cerrar el coach-float con su X y entrar a una llamada.
- **La señal de Windows solo se probó en su parte pura.** El ConsentStore real, la liveness, `EnumWindows` y la limitación de la pestaña activa de Meet no se observaron sobre una llamada viva.
- **`meeting.bubble_action` con `start` se emite al pedir el arranque** (`commands.rs:53`), no cuando la grabación arranca de verdad. Si main rechaza el arranque (por ejemplo, porque falta el motor), la tasa start/(start+dismiss+timeout) puede salir inflada.
- **Con el drawer abierto, la barra de la burbuja se monta en el ancho de 352.** El texto truncado está previsto por AC-10, pero roza la regla `commands.rs:30-35` sobre texto de ancho variable en la barra de 352. Hay que revisarlo a ojo.
- **Tests inestables en vitest.** Los implementadores de C2 y C3 reportaron corridas con timeouts de 5 s en tests que recorren el sistema de archivos, que pasaron al reintentar. En mi corrida pasó 616/616 a la primera.
- **Refutadores:** D1 no tuvo refutador (lista vacía). Las demás tareas tuvieron 2 cada una y ninguno logró refutarlas.
- **Ratchets** (no bloquean):
  - vitest: 616 tests que pasan, frente a una base de 606 (+10, sube).
  - `cargo test --lib`: 1139 que pasan, 0 fallidos y 3 ignorados, frente a una base de 1006 (+133, sube; la base estaba desactualizada, y la corrida anterior medía 1092).
  - Eventos del catálogo: 40, frente a una base de 38 (+2, sube).
- **Conflictos al integrar** con S3 (`hotfix-0264-lote`) en `lib.rs` (setup y `generate_handler!`) y en `recording_helpers.rs` (zona de commit de fase y de la cola del lote).

## Lecciones propuestas para CLAUDE.md
- `npx tsc --noEmit` ya está en 0 errores (T0a/T0b): agregarlo como compuerta del pre-build o un guard para que la deuda de tipos en `*.test.ts(x)` no vuelva a acumularse.
- En cualquier ventana que se abra "sin foco", probar tanto el caso de la ventana nueva (`.focused(false)`) como el de la ventana existente y oculta (`show()`); el segundo puede activarla en Windows.
- Correr `npm run test` sin un `cargo build`/`cargo test` en paralelo: con la máquina cargada aparecen timeouts de 5 s que pasan solos al reintentar.

## Qué queda para Julio
1. **Compuerta final** en `C:\maity_burbuja\frontend`: `npm run tauri:build:store` con exit 0, más los 8 lints sueltos (con atención a `lint-aux-bundle` ≤ 450 KB para el coach-float), `cargo test --lib` y `npm run test` completos.
2. **E2E de Windows en el MSIX instalado**, casos (a) a (l) de `manual[2]`. Prioridad: (a) e (i), que prueban no robar el foco, (c) y (d), que prueban el auto-stop y "Seguir grabando", y (g), donde la jornada no se toca.
3. **macOS**: disparar a mano `build-macos.yml` sobre el commit final, hacer el E2E en macOS 14 o posterior (Zoom, Teams, y Meet con y sin permiso de Grabación de pantalla), confirmar que en macOS 12-13 no se detecta nada y no truena, y revisar con `otool -L` que no apareció ninguna PrivateFramework.
4. **Integrar `feat/burbuja-reunion` a main** (rebase o merge). Resolver los conflictos con S3 en `lib.rs` y `recording_helpers.rs`. El push es manual; esta corrida no hizo push.
5. **Telemetría tras instalar**: revisar las filas `meeting.detected` y `meeting.bubble_action` con status `ok`, y durante una semana de piloto la tasa start/(start+dismiss+timeout), teniendo en cuenta que `start` se registra al pedir el arranque, y si aparecen apps no esperadas.
6. Correr `graphify update .`, y después el bump de versión y `/store-msix`.