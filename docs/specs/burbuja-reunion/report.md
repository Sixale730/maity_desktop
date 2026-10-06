---
slug: burbuja-reunion
run_id: wf_d0b55566-ee9
base_commit: ae95a4a88e4f515643e06511b933d9cac1b57340
head_commit: 76c0ba2292d0d0a8ab1524d1799a31e31695175e
status: failed
---

# Reporte de ejecución: burbuja-reunion

Corrida previa `wf_2c3b29c1-c29`: 0 commits, porque en el worktree faltaban `binaries/`, `vcredist/` y `Cargo.lock`, que están en `.gitignore`. Se preparó el entorno, se descartó el trabajo a medias de A1 y se relanzó con esta corrida.

## Tareas
| Tarea | Riesgo | Correcciones | Refutadores | Verificación | Commit |
|---|---|---|---|---|---|
| A1 | medium (tdd) | 0 | 2 no sostenidas | verde (14 tests) | `b4e3152` |
| A2 | medium (tdd) | 1 | 1 sostenida (avisos que no expiraban con la fuente ausente) → corregida; 2 no sostenidas | verde (25 tests) | `063d9bb` |
| A3 | high | 0 | 2 no sostenidas | verde (23 tests) | `8702aaa` |
| A4 | high | 0 | 2 no sostenidas | verde en Windows (rama macOS sin compilar) | `76c0ba2` |
| B1 | medium | 1 | — | roja: `npx tsc --noEmit` exit 1 con 34 errores PRE-EXISTENTES en tests (mismos 34 en main, verificado 2026-10-06) | — (sucio) |
| B2, C1, B3, B4, B5, C2, C3, D1 | — | — | — | no ejecutadas | — |

> REFERENCIA HISTÓRICA — este reporte describe una corrida ya terminada; no re-ejecutar sus tareas.

## Resumen
La corrida de `burbuja-reunion` en el worktree `C:\maity_burbuja` (rama `feat/burbuja-reunion`) completó 4 de 13 tareas: A1, A2, A3 y A4. Esas tareas son la parte pura y de señal del módulo `meeting_bubble/` (clasificador, máquina de estados, señal de Windows y señal de macOS), con 2083 líneas en 8 archivos y 4 commits. B1 falló porque `npx tsc --noEmit` salió con exit 1. Los 34 errores de TypeScript están todos en archivos de test que ni esta corrida ni B1 tocaron, así que ya estaban en la base. Por eso el motor dio el árbol por roto y no ejecutó B2, C1, B3, B4, B5, C2, C3 ni D1. **Veredicto: spec INCOMPLETA.** El cimiento en Rust está sano y pasa sus pruebas, pero no hay servicio, comandos, UI, telemetría, geometría ni docs, y la función no es usable. Los cambios de B1 quedaron sin commit en el árbol.

## Criterios de aceptación
| AC | Evidencia (comando o archivo:línea) | Resultado |
|---|---|---|
| AC-1 | `cargo test --lib`: 14 tests `meeting_bubble::classify` ok. `classify.rs:47` (`SELF_EXE`), `:49` (`com.maity.ai`), `:228`/`:243` (PFN `Sixale.Maity_q5b9hqhck1xz0`) | cumplido |
| AC-2 | `cargo test --lib`: 25 tests `meeting_bubble::tracker` ok. Un refutador marcó que con la fuente ausente no expiraban los avisos; se corrigió con 1 corrección y 3 tests nuevos | cumplido |
| AC-3 | `cargo test --lib`: 23 tests `meeting_bubble::signal` ok. `signal_windows.rs:9` (regla `Stop==0 && Start!=0`). `Cargo.toml` agrega `"Win32_UI_WindowsAndMessaging"` (diff +4) | cumplido (las pruebas son del parseo puro; la lectura real del registro y de las ventanas no se probó en una máquina con llamada) |
| AC-4 | `signal_macos.rs:157-158` (`is_running_input` + `bundle_id`), `:140` (`PROCS_WARNED`, aviso una sola vez), `:209` (`copy_window_info`). No hay features nuevas de `cidre` en el diff. La parte pura tiene tests y compila en Windows | no verificable: la rama `#[cfg(target_os="macos")]` no se compiló en ningún lado (no corrió `build-macos.yml`) y `manual[3]` está pendiente |
| AC-5 | El kill-switch está en commit: `mod.rs:19` `MEETING_BUBBLE_KILL_SWITCH: bool = false` y el test `meeting_bubble::tests::kill_switch_is_off` da ok. `meeting_bubble_enabled`, sus 2 tests (que dan ok) y el interruptor de `RecordingSettings.tsx` existen SOLO sin commit. `npx tsc --noEmit` da exit 1 con 34 errores en `*.test.ts(x)` | no cumplido |
| AC-6 | No existe `meeting_bubble/service.rs` ni `commands.rs` (`ls frontend/src-tauri/src/meeting_bubble/`) | no cumplido (B3 no se ejecutó) |
| AC-7 | No existe `meeting_bubble::ownership`. `recording_helpers.rs` no aparece en el diff | no cumplido (B2 no se ejecutó) |
| AC-8 | No existe `coach/float_geometry.rs` (no está en el diff) | no cumplido (C1 no se ejecutó) |
| AC-9 | `frontend/src` no tiene cambios en commit (`git diff --stat -- frontend/src` vacío) | no cumplido (B4 no se ejecutó) |
| AC-10 | `frontend/src/components/meeting-bubble` no existe | no cumplido (C2/C3 no se ejecutaron) |
| AC-11 | `node scripts/lint-telemetry.js` da `OK (38 eventos, 12 legacy)`, cuando se esperaban 40. No hay `meeting.*` en `telemetry-events.ts` | no cumplido (B5 no se ejecutó) |
| AC-12 | `git diff ae95a4a -- …/meeting_detector …/scheduled_recording` vacío (0 líneas). 12 tests `meeting_detector::` ok, `kill_switch_is_on` incluido | cumplido |
| AC-13 | `grep -n "meeting_bubble\|Burbuja de reunión"` sobre `docs/REGLAS_AUDIO_GRABACION.md`, `docs/UI_REGLAS.md` y `CLAUDE.md` da 0 hits | no cumplido (D1 no se ejecutó) |
| AC-14 | Es E2E manual en el MSIX y en macOS | no verificable (y sin B/C/D no hay nada que probar de punta a punta) |

## Commits
- `b4e3152` · feat(reunion): módulo meeting_bubble con kill-switch y clasificador puro de apps de reunión (S4) · A1
- `063d9bb` · feat(reunion): máquina de estados pura de la burbuja — confirmación, anuncio único, fin con gracia de 60 s y auto-stop (S4) · A2
- `8702aaa` · feat(reunion): señal de Windows — app con el micrófono en uso vía ConsentStore, liveness y títulos de navegador (S4) · A3
- `76c0ba2` · feat(reunion): señal de macOS — procesos de CoreAudio con el micrófono abierto y títulos de navegador (S4) · A4

## Fallos
- **B1** · Su verificación pedía `npx tsc --noEmit` con exit 0, pero salió con exit 1 y 34 errores. Lo reproduje: 7 en `RecordingControls.errorBreaker.test.tsx`, 1 en `RecordingControls.listeners.test.tsx`, 6 en `MinutaHeroSummary.test.tsx`, 10 en `normalize-meeting-minutes.test.ts`, 2 en `retry.test.ts`, 2 en `supabase.test.ts`, 5 en `updateService.test.ts` y 1 en `app/(aux)/layout.test.ts(107,71)`. Ninguno de esos archivos está en el diff en commit ni en los cambios sin commit, así que la deuda ya estaba en la base `ae95a4a`. Esta compuerta no podía pasar en esta base, con o sin B1. Lo que B1 implementó es correcto: sus 2 tests de Rust dan ok y vitest da 606/606.
  - Archivos sucios (sin commit): `frontend/src-tauri/src/audio/recording_preferences.rs`, `frontend/src/components/recording/RecordingSettings.tsx`, `frontend/src/types/audio.ts`.
- **B2, C1, B3, B4, B5, C2, C3, D1** · No se ejecutaron porque el motor dio el árbol por roto tras el fallo de B1. No dejaron archivos.

## Riesgos
- **La compuerta `tsc` de verify.md es imposible de pasar en la base.** Bloquea también B4, C2 y C3, que la incluyen. Hay que decidir antes de relanzar: arreglar los 34 errores en otro commit o cambiar el criterio a "sin errores nuevos fuera de `*.test.ts(x)`".
- **macOS sin compilar.** El código de `signal_macos.rs` dentro de `cfg(target_os="macos")` nunca pasó por un compilador. Los refutadores lo revisaron a ojo contra cidre `a9587fa`. Hasta correr `build-macos.yml`, un error de API de cidre o de core-graphics 0.24 puede romper el build universal.
- **La señal de Windows solo tiene pruebas puras.** No se observaron la lectura real del ConsentStore, la liveness ni `EnumWindows` sobre una llamada viva.
- **El código ya en commit está muerto.** Nadie llama `read_active_sources()` ni el tracker hasta que exista B3. En main sería código sin consumidor, aunque no daña nada.
- **Ratchets** (ninguno bloquea en v1):
  - vitest: 606 tests que pasan (72 archivos), igual que la base de 606.
  - cargo `--lib`: 1092 que pasan, 0 fallidos y 3 ignorados. Incluye los 2 tests sin commit de B1 y 73 de `meeting_bubble`. La base de 1006 parece desactualizada: en A1 la suite tenía 1021 tests además de los nuevos.
  - Eventos del catálogo: 38, igual que la base de 38. No subió porque B5 no se ejecutó.
- **Refutadores:** A1 a A4 tuvieron 2 refutadores cada una, ninguno logró refutar y A2 tuvo una corrección. B1 y las tareas posteriores no tuvieron refutación.
- **Sin compuerta final.** No corrieron `tauri:build:store`, los 8 lints sueltos ni `lint-tauri-events`/`lint-tauri-acl`.

## Lecciones propuestas para CLAUDE.md
- Antes de aprobar una spec que exige `npx tsc --noEmit` con exit 0, correrlo en el commit base. Hoy falla con 34 errores en `*.test.ts(x)` (deuda previa); o se arregla aparte o la compuerta se escribe como "sin errores nuevos".
- En código con `cfg(target_os="macos")`, una verificación hecha solo desde Windows no prueba nada: hace falta `build-macos.yml` antes de dar la tarea por cerrada.

## Qué queda para Julio
1. **Decidir qué pasa con la compuerta `tsc`:**
   - arreglar los 34 errores de tipos en tests en un commit aparte (`test:`), o
   - ajustar `verify.md` y `plan.md` (B1, B4, C2, C3) para que acepten la deuda previa.

   Después, relanzar `/spec-execute burbuja-reunion` en modo serial desde B1. El motor debería reutilizar o rehacer los 3 archivos sucios de B1, que están bien. También se pueden commitear a mano tras revisarlos, porque sus pruebas de Rust y vitest pasan.
2. **No integrar la rama a main todavía.** Solo tiene la mitad pura del módulo. El push y el merge o rebase son decisión tuya. Ojo con posibles conflictos con S3 en `lib.rs` (por ahora solo la línea 51, `pub mod meeting_bubble;`).
3. **Correr `build-macos.yml` a mano** sobre `76c0ba2` (o sobre el commit final) para compilar la rama macOS de A4.
4. **Cuando la spec esté completa:**
   - compuerta `npm run tauri:build:store` más los 8 lints;
   - E2E de Windows en el MSIX, (a) a (l) de `manual[2]`;
   - E2E de macOS ≥ 14 más `otool -L`;
   - revisar la telemetría `meeting.*`;
   - `graphify update .`;
   - bump y `/store-msix`.