# Plan: burbuja de reunión estilo Wispr Flow — el coach-float se expande al detectar una llamada (mic en uso) y graba con un clic

Spec: `spec.md` · Verificación: `verify.md`

## Tareas

El bloque JSON es la fuente de verdad para `/spec-execute`: se copia verbatim a `args.plan`.
Campos por tarea: `id` (único), `title`, `files` (rutas relativas, no vacío), `deps` (ids), `risk` (`low` = 0 refutadores; `medium` = 2; `high` = 2 + lente de seguridad + implementador Opus), `tdd` (solo si `verify.tests` es true), `suites` (claves de `verify.suites`; vacío = `verify.default`), `verify` (comandos propios; vacío = usar suites), `criteria` (ids AC-n), `commit` (mensaje exacto, con tag de fase).

Varios archivos se comparten A PROPÓSITO y EN SECUENCIA, con cadena de `deps`, igual que en `hotfix-0264-lote`, #83 y `fixes-pre-0262`:
- `meeting_bubble/mod.rs`: A1 → A2 → A3 → B2 → B3.
- `meeting_bubble/signal.rs`: A3 → A4.
- `meeting_bubble/service.rs` y `commands.rs`: B3 → B5.
- `src-tauri/src/lib.rs`: A1 → C1 → B4.

Cada tarea agrega su propio cambio sobre el anterior. `check-spec` lo reporta como "already owned": es intencional. Motor serial, nunca `--parallel`.

Raíz de las rutas Rust: `frontend/src-tauri/src/`. El módulo nuevo se llama `meeting_bubble` (no vive dentro de `meeting_detector/`, que queda intacto).

```json
{
  "spec": "burbuja-reunion",
  "phaseTag": "S4",
  "tasks": [
    {
      "id": "T0a",
      "title": "Deuda de tipos en tests (1/2): mocks tipados en RecordingControls.errorBreaker/listeners, retry y supabase sin debilitar aserciones",
      "files": [
        "frontend/src/components/recording/RecordingControls.errorBreaker.test.tsx",
        "frontend/src/components/recording/RecordingControls.listeners.test.tsx",
        "frontend/src/lib/retry.test.ts",
        "frontend/src/lib/supabase.test.ts"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend && npm run test"
      ],
      "criteria": ["AC-15"],
      "commit": "test: tipar mocks de RecordingControls, retry y supabase (deuda de tsc previa a la burbuja) (S4)"
    },
    {
      "id": "T0b",
      "title": "Deuda de tipos en tests (2/2): fixtures de minuta (MinutaHeroSummary, normalize-meeting-minutes), Update de updateService y layout.test de aux; tsc --noEmit queda en 0",
      "files": [
        "frontend/src/features/conversations/components/minuta/MinutaHeroSummary.test.tsx",
        "frontend/src/features/conversations/utils/normalize-meeting-minutes.test.ts",
        "frontend/src/services/updateService.test.ts",
        "frontend/src/app/(aux)/layout.test.ts"
      ],
      "deps": ["T0a"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend && npx tsc --noEmit",
        "cd /c/maity_burbuja/frontend && npm run test"
      ],
      "criteria": ["AC-15"],
      "commit": "test: fixtures de minuta, Update y layout aux tipados — npx tsc --noEmit en 0 errores (S4)"
    },
    {
      "id": "A1",
      "title": "meeting_bubble: modulo nuevo, kill-switch y clasificador puro de apps de reunion (exe, PFN, bundle id, titulos de navegador, autoexclusion)",
      "files": [
        "frontend/src-tauri/src/meeting_bubble/mod.rs",
        "frontend/src-tauri/src/meeting_bubble/classify.rs",
        "frontend/src-tauri/src/lib.rs"
      ],
      "deps": [],
      "risk": "medium",
      "tdd": true,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble::classify"
      ],
      "criteria": ["AC-1", "AC-5"],
      "commit": "feat(reunion): módulo meeting_bubble con kill-switch y clasificador puro de apps de reunión (S4)"
    },
    {
      "id": "A2",
      "title": "meeting_bubble: maquina de estados pura (confirmacion, anuncio unico, detected/recording_confirm/ending, dismiss, timeout, auto-stop, keep_recording)",
      "files": [
        "frontend/src-tauri/src/meeting_bubble/tracker.rs",
        "frontend/src-tauri/src/meeting_bubble/mod.rs"
      ],
      "deps": ["A1"],
      "risk": "medium",
      "tdd": true,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble::tracker"
      ],
      "criteria": ["AC-2"],
      "commit": "feat(reunion): máquina de estados pura de la burbuja — confirmación, anuncio único, fin con gracia de 60 s y auto-stop (S4)"
    },
    {
      "id": "A3",
      "title": "Senal de Windows: ConsentStore del microfono (empaquetadas + NonPackaged), liveness del proceso y titulos de ventanas de navegador",
      "files": [
        "frontend/src-tauri/src/meeting_bubble/signal.rs",
        "frontend/src-tauri/src/meeting_bubble/signal_windows.rs",
        "frontend/src-tauri/src/meeting_bubble/mod.rs",
        "frontend/src-tauri/Cargo.toml"
      ],
      "deps": ["A2"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble::signal"
      ],
      "criteria": ["AC-3"],
      "commit": "feat(reunion): señal de Windows — app con el micrófono en uso vía ConsentStore, liveness y títulos de navegador (S4)"
    },
    {
      "id": "A4",
      "title": "Senal de macOS: process objects de CoreAudio (cidre) con is_running_input + bundle id, y titulos de navegador por CGWindowList",
      "files": [
        "frontend/src-tauri/src/meeting_bubble/signal_macos.rs",
        "frontend/src-tauri/src/meeting_bubble/signal.rs"
      ],
      "deps": ["A3"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble"
      ],
      "criteria": ["AC-4"],
      "commit": "feat(reunion): señal de macOS — procesos de CoreAudio con el micrófono abierto y títulos de navegador (S4)"
    },
    {
      "id": "B1",
      "title": "Preferencia meeting_bubble_enabled (default true, serde default) + tipo TS + interruptor en RecordingSettings",
      "files": [
        "frontend/src-tauri/src/audio/recording_preferences.rs",
        "frontend/src/types/audio.ts",
        "frontend/src/components/recording/RecordingSettings.tsx"
      ],
      "deps": ["T0b"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib audio::recording_preferences",
        "cd /c/maity_burbuja/frontend && npx tsc --noEmit",
        "cd /c/maity_burbuja/frontend && npm run test"
      ],
      "criteria": ["AC-5"],
      "commit": "feat(reunion): preferencia 'Avisarme cuando entre a una reunión' (ON por defecto) en Ajustes de grabación (S4)"
    },
    {
      "id": "B2",
      "title": "Propiedad de la grabacion: ownership atomico y set_owned por trigger meeting_bubble en todo arranque exitoso",
      "files": [
        "frontend/src-tauri/src/meeting_bubble/ownership.rs",
        "frontend/src-tauri/src/meeting_bubble/mod.rs",
        "frontend/src-tauri/src/audio/recording_helpers.rs"
      ],
      "deps": ["A4"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble::ownership",
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib audio::recording_helpers"
      ],
      "criteria": ["AC-7"],
      "commit": "feat(reunion): la grabación es de la burbuja solo si arrancó con trigger meeting_bubble (S4)"
    },
    {
      "id": "C1",
      "title": "coach-float: geometria pura con ancla abajo-centro en work_area, expansion hacia arriba, ancla arrastrada persistida, layout meeting 440x76, apertura sin foco y comando coach_float_set_layout",
      "files": [
        "frontend/src-tauri/src/coach/float_geometry.rs",
        "frontend/src-tauri/src/coach/mod.rs",
        "frontend/src-tauri/src/coach/commands.rs",
        "frontend/src-tauri/src/lib.rs"
      ],
      "deps": ["A1"],
      "risk": "high",
      "tdd": true,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib coach"
      ],
      "criteria": ["AC-8"],
      "commit": "feat(coach-float): ancla abajo-centro sobre el área de trabajo, crece hacia arriba, respeta la posición arrastrada y abre sin robar foco (S4)"
    },
    {
      "id": "B3",
      "title": "Servicio y comandos de la burbuja: loop de 2 s con gates, emit_to coach-float, apertura sin foco, start/dismiss/keep, auto-stop por coach_float_stop_recording + evento meeting-bubble-state",
      "files": [
        "frontend/src-tauri/src/meeting_bubble/service.rs",
        "frontend/src-tauri/src/meeting_bubble/commands.rs",
        "frontend/src-tauri/src/meeting_bubble/mod.rs",
        "frontend/src-tauri/src/events.rs",
        "frontend/src/lib/tauri-events.ts"
      ],
      "deps": ["B1", "B2", "C1"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble",
        "cd /c/maity_burbuja/frontend && node scripts/lint-tauri-events.js",
        "cd /c/maity_burbuja/frontend && npx tsc --noEmit"
      ],
      "criteria": ["AC-6"],
      "commit": "feat(reunion): servicio de la burbuja — detección cada 2 s, aviso al coach-float, grabar con un clic y auto-stop de lo que ella arrancó (S4)"
    },
    {
      "id": "B4",
      "title": "lib.rs: registrar los comandos meeting_bubble_* y arrancar el servicio en setup() despues del scheduler",
      "files": ["frontend/src-tauri/src/lib.rs"],
      "deps": ["B3"],
      "risk": "high",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble",
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_detector"
      ],
      "criteria": ["AC-6", "AC-12"],
      "commit": "feat(reunion): registrar comandos y arrancar el servicio de la burbuja en el setup (S4)"
    },
    {
      "id": "B5",
      "title": "Telemetria: meeting.detected y meeting.bubble_action (catalogo TS + Rust + fila en TELEMETRIA.md) emitidos desde el servicio y los comandos",
      "files": [
        "frontend/src-tauri/src/logging/telemetry/catalog.rs",
        "frontend/src/lib/telemetry-events.ts",
        "docs/TELEMETRIA.md",
        "frontend/src-tauri/src/meeting_bubble/service.rs",
        "frontend/src-tauri/src/meeting_bubble/commands.rs"
      ],
      "deps": ["B4"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend && node scripts/lint-telemetry.js",
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble",
        "cd /c/maity_burbuja/frontend && npx tsc --noEmit"
      ],
      "criteria": ["AC-11"],
      "commit": "feat(telemetria): meeting.detected y meeting.bubble_action de la burbuja de reunión (S4)"
    },
    {
      "id": "C2",
      "title": "Arranque con origen: WidgetStartPayload con trigger y meetingName, RecordingWidgetListener los pasa y handleRecordingStart los acepta",
      "files": [
        "frontend/src/components/RecordingWidgetListener.tsx",
        "frontend/src/components/RecordingWidgetListener.test.tsx",
        "frontend/src/hooks/useRecordingStart.ts"
      ],
      "deps": ["T0b"],
      "risk": "medium",
      "tdd": true,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend && npm run test",
        "cd /c/maity_burbuja/frontend && npx tsc --noEmit"
      ],
      "criteria": ["AC-9"],
      "commit": "feat(grabacion): el pedido de inicio del flotante puede llevar trigger y nombre de reunión (S4)"
    },
    {
      "id": "C3",
      "title": "UI de la burbuja en el coach-float: hook useMeetingBubble, MeetingBubbleBar (detected / recording_confirm / ending con cuenta regresiva) y montaje en page.tsx con layout meeting",
      "files": [
        "frontend/src/components/meeting-bubble/useMeetingBubble.ts",
        "frontend/src/components/meeting-bubble/MeetingBubbleBar.tsx",
        "frontend/src/components/meeting-bubble/MeetingBubbleBar.test.tsx",
        "frontend/src/app/(aux)/coach-float/page.tsx"
      ],
      "deps": ["B5", "C2"],
      "risk": "medium",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend && npm run test",
        "cd /c/maity_burbuja/frontend && npx tsc --noEmit",
        "cd /c/maity_burbuja/frontend && node scripts/lint-tauri-acl.js",
        "cd /c/maity_burbuja/frontend && node scripts/lint-tauri-events.js"
      ],
      "criteria": ["AC-10"],
      "commit": "feat(coach-float): la barra se expande con 'Reunión detectada', confirma si ya se graba y cuenta regresiva al terminar (S4)"
    },
    {
      "id": "D1",
      "title": "Docs: seccion Burbuja de reunion en REGLAS_AUDIO_GRABACION, ancla y foco en UI_REGLAS, modulo y regla en CLAUDE.md",
      "files": [
        "docs/REGLAS_AUDIO_GRABACION.md",
        "docs/UI_REGLAS.md",
        "CLAUDE.md"
      ],
      "deps": ["C3"],
      "risk": "low",
      "tdd": false,
      "suites": [],
      "verify": [
        "cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_detector"
      ],
      "criteria": ["AC-12", "AC-13", "AC-14"],
      "commit": "docs: burbuja de reunión — señal de mic en uso, tiempos, propiedad de la grabación y anclaje del coach-float (S4)"
    }
  ]
}
```

## Parte 0 — Deuda de tipos en tests (agregada 2026-10-06 tras la corrida wf_d0b55566-ee9)

La corrida `wf_d0b55566-ee9` se frenó en B1. La causa: `npx tsc --noEmit` NUNCA sale limpio en este repo. Hay 34 errores pre-existentes, todos en
`*.test.ts(x)`, y son idénticos en main `e02a5ac`. Julio decidió arreglarlos antes de seguir. Lista exacta (2026-10-06):

- `app/(aux)/layout.test.ts(107,71)`: TS2322, `string` no asignable a `"<entry>"`.
- `RecordingControls.errorBreaker.test.tsx`:
  - `(18,54)`: TS2554, el mock se declaró sin parámetros;
  - `(83|105|127,54)` y `(152|177|181,43)`: TS2493, se indexa `mock.calls[0]` de una tupla `[]`.
- `RecordingControls.listeners.test.tsx(159,5)`: TS2349, la expresión no es invocable.
- `MinutaHeroSummary.test.tsx(15|22|28|34|44,…)`: TS2740, al fixture de meta le faltan propiedades del tipo; y `(44,69)`: TS2322, `{nombre,titulo,resumen}[]` no es `MinutaTema[]`.
- `normalize-meeting-minutes.test.ts`:
  - `(114|128|140|159|175|188,…)`: TS2353, `concretas` no existe;
  - `(343|348|357|362,45)`: TS2345, objetos no asignables a `string | MinutaSeguimientoReunion`.
- `retry.test.ts(292|322,30)`: TS2345, el argumento no es asignable a `never` (mock sin tipo de retorno).
- `supabase.test.ts(122,21|48)`: TS2352 y TS2493 (conversión de `undefined` e índice 2 de una tupla `[]`).
- `updateService.test.ts(79|103|142|408|418,33)`: TS2345, objeto literal no asignable a `Update`.

### T0a / T0b. Reglas comunes
1. **Solo tipos. No se debilita ninguna aserción** (`expect`), no se borra ningún test y no se cambia el comportamiento que se prueba. `npm run test` debe seguir con el
   mismo número de tests verdes (606 al 2026-10-06).
2. Mocks: tipar con la firma real, por ejemplo `vi.fn<(…) => …>()` o `vi.mocked(fn)`, o tomar los argumentos con `mock.calls[0]?.[0] as Tipo`. Evita `any`; si no
   queda otra, usa `as unknown as Tipo` con un comentario de una línea que diga por qué.
3. **Fixtures legacy a propósito** (p. ej. `concretas` en `normalize-meeting-minutes`, que prueba la normalización DESDE formatos viejos): no cambies los
   datos. Castea la entrada (`as unknown as <tipo de parámetro real del normalizador>`) con el comentario "fixture legacy a propósito".
   Si el fixture está incompleto respecto al tipo ACTUAL (p. ej. la meta de `MinutaHeroSummary`), completa los campos con valores neutros que no alteren lo
   que asierta el test, o usa un helper `makeMeta(partial)` local al archivo.
4. `updateService.test.ts`: `Update` es la clase de `@tauri-apps/plugin-updater`. Construye el doble con `as unknown as Update` en un helper `fakeUpdate({...})`
   local al archivo.
5. No toques código de producción. Si un error solo se resuelve cambiando un tipo de `src/` (no test), detente y anótalo en el reporte de la tarea.
### T0a. Mocks tipados (RecordingControls.errorBreaker/listeners, retry, supabase)
1. Aplica las reglas comunes a los 4 archivos de la tarea: errores TS2554/TS2493/TS2349 de mocks y TS2345/TS2352 de `retry` y `supabase`.
2. Resultado: sus 4 archivos quedan sin errores de tsc. El resto conserva los suyos hasta T0b. Verifica con `npm run test`, y el refutador revisa con
   `npx tsc --noEmit` que ningún error restante caiga en los archivos de T0a.

### T0b. Fixtures de minuta, Update y layout aux
1. Aplica las reglas comunes a `MinutaHeroSummary.test.tsx`, `normalize-meeting-minutes.test.ts` (los fixtures legacy van con cast y comentario),
   `updateService.test.ts` (helper `fakeUpdate`) y `app/(aux)/layout.test.ts(107,71)`. En este último, tipa el literal como `as const` o ensancha el tipo
   local; no cambies lo que el test compara.
2. Resultado: `npx tsc --noEmit` exit 0 en todo el proyecto y `npm run test` con el mismo número de tests verdes.

## Parte A — Detección (Rust, puro + señal por SO)

### A1. Módulo `meeting_bubble`, kill-switch y clasificador puro
1. En `lib.rs` agrega `mod meeting_bubble;` junto a `mod meeting_detector;`. Solo la declaración: los comandos y el setup llegan en C1 y B4.
2. Crea `meeting_bubble/mod.rs` con:
   - doc del módulo: señal = mic en uso; por qué no se reusa `ProcessMonitor` (spec § Contexto);
   - `pub mod classify;`;
   - `pub const MEETING_BUBBLE_KILL_SWITCH: bool = false;`, con doc que explique que es independiente de la preferencia del JSON, como `DETECTOR_KILL_SWITCH`;
   - un test `kill_switch_is_off` que fija su valor.
3. En `meeting_bubble/classify.rs` (sin E/S, compila en todas las plataformas):
   - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)] pub enum MeetingApp { Zoom, Teams, Webex, Slack, GoogleMeet, ZoomWeb, TeamsWeb }`, con `label()`:
     "Zoom", "Microsoft Teams", "Webex", "Slack", "Google Meet", "Zoom (web)", "Teams (web)".
   - `pub enum Browser { Chrome, Edge }`.
   - `pub enum MicUser { App(MeetingApp), Browser(Browser) }`, que es lo que devuelve el clasificador antes de mirar títulos.
   - `pub fn is_self(id: &str) -> bool`: el nombre de archivo (tras el último `#`, `\` o `/`) igual a `maity-desktop.exe`, el id igual a `Sixale.Maity_q5b9hqhck1xz0`
     o empieza con `com.maity.ai`. Todo case-insensitive.
   - `pub fn classify_windows_nonpackaged(key_name: &str) -> Option<MicUser>`. `key_name` es la subclave con `#` (p. ej. `C:#Program Files#Zoom#bin#Zoom.exe`).
     Toma el nombre de archivo en minúsculas y hace match EXACTO:
     - `zoom.exe` → Zoom;
     - `teams.exe`, `ms-teams.exe`, `msteams.exe` → Teams;
     - `webex.exe`, `webexmta.exe`, `ciscowebexstart.exe`, `atmgr.exe`, `ciscocollabhost.exe` → Webex;
     - `slack.exe` → Slack;
     - `chrome.exe` → Browser(Chrome);
     - `msedge.exe` → Browser(Edge);
     - `is_self` → None; cualquier otro → None.
   - `pub fn classify_windows_packaged(pfn: &str) -> Option<MicUser>`: `MSTeams_8wekyb3d8bbwe` → Teams (match exacto case-insensitive del PFN).
     El resto, `None`, incluido el PFN propio.
   - `pub fn classify_macos_bundle(bundle_id: &str) -> Option<MicUser>`: prefijo con punto o igualdad.
     - `us.zoom.xos` → Zoom;
     - `com.microsoft.teams`, `com.microsoft.teams2` → Teams;
     - `com.cisco.webex`, `com.webex` → Webex;
     - `com.tinyspeck.slackmacgap` → Slack;
     - `com.google.Chrome` → Browser(Chrome), incluidos los helpers `com.google.Chrome.helper…`;
     - `com.microsoft.edgemac` → Browser(Edge);
     - `com.maity.ai` → None.
     - Nada de `contains`: `com.zoomer.app` NO es Zoom.
   - `pub fn classify_browser_title(title: &str) -> Option<MeetingApp>`, case-insensitive y sobre el título completo de la ventana (el navegador agrega
     ` - Google Chrome` / ` - Microsoft Edge`):
     - empieza con `meet - ` o `meet – `, o contiene `google meet` → GoogleMeet;
     - contiene `| microsoft teams` → TeamsWeb;
     - contiene `zoom meeting`, `reunión de zoom` o `zoom workplace` → ZoomWeb;
     - si no, None.
   - Tests (TDD: escríbelos primero):
     - cada exe/PFN/bundle aceptado;
     - rechazos reales de la PC de Julio (spec § Hechos): `C:#Users#jagv1#AppData#Local#WisprFlow#app-1.5.1095#Wispr Flow.exe`, `C:#Program Files#obs-studio#bin#64bit#obs64.exe`,
       `C:#Program Files#BraveSoftware#Brave-Browser#Application#brave.exe`, `5319275A.WhatsAppDesktop_cv1g1gvanyjgm`;
     - autoexclusión de las 4 rutas de Maity de los Hechos;
     - títulos aceptados y rechazados (`Gmail - Google Chrome`, `meet the team - Google Docs - Google Chrome`).
- Importadores conocidos: ninguno todavía (A2, A3, A4 y B3).
- Resultado esperado: `cargo test --lib meeting_bubble::classify` verde.

### A2. Máquina de estados pura (`tracker.rs`)
1. En `mod.rs`: `pub mod tracker;`.
2. Constantes públicas: `START_CONFIRM_TICKS: u32 = 2`, `SESSION_END_GRACE_MS: i64 = 60_000`, `DETECTED_TIMEOUT_MS: i64 = 30_000`, `CONFIRM_SHOW_MS: i64 = 3_000`.
3. Tipos:
   - `pub enum SourceKind { Desktop, Browser }`.
   - `pub struct Source { pub app: MeetingApp, pub kind: SourceKind }`.
   - `#[derive(Serialize, Clone, PartialEq, Debug)] #[serde(rename_all = "camelCase")] pub struct BubbleState { phase: BubblePhase, app: Option<String>, source: Option<String>, ends_at_ms: Option<i64>, seq: u64 }`,
     con `BubblePhase` serializado `snake_case`: `idle | detected | recording_confirm | ending`.
     Este es EL contrato del evento `meeting-bubble-state` y de `meeting_bubble_get_state`.
   - `pub enum TrackerAction { Announced { app: MeetingApp, kind: SourceKind, bubble: AnnounceKind /* Offered|Confirm|Silent */ }, Timeout { app }, AutoStop { app }, SessionEnded { app } }`.
4. `Tracker::tick(&mut self, sources: &[Source], phase: RecordingPhase, owned: bool, now_ms: i64) -> TickOutput { changed: bool, actions: Vec<TrackerAction> }`.
   Usa `crate::audio::recording_phase::RecordingPhase`. Reglas:
   - Confirmación: `sources` no vacío durante `START_CONFIRM_TICKS` ticks seguidos abre una "sesión de reunión", con app = la de la primera fuente.
     Prioridad: Desktop sobre Browser, en orden estable.
   - Anuncio, una vez por sesión, en el primer tick confirmado con fase ≠ Starting/Stopping:
     - Idle → `detected`, `ends_at_ms = now + DETECTED_TIMEOUT_MS`, `Announced{Offered}`;
     - Recording|Paused y `!owned` → `recording_confirm`, `ends_at = now + CONFIRM_SHOW_MS`, `Announced{Confirm}`;
     - Recording|Paused y `owned` → sigue `idle`, `Announced{Silent}`.
   - `detected`: si la fase pasa a Recording/Paused → `idle` (alguien arrancó; si fue la burbuja ya es `owned`). Si vence `ends_at` → `idle` + `Timeout`.
   - `recording_confirm`: vence `ends_at` → `idle`.
   - Ausencia (`sources` vacío) dentro de una sesión:
     - si `owned` y la fase es Recording/Paused → `ending` con `ends_at = primera_ausencia + SESSION_END_GRACE_MS`;
     - si la fuente vuelve antes → `idle`, misma sesión, sin re-anuncio;
     - al vencer → `AutoStop` y estado `idle`.
     - Si `!owned`, nada visible. La sesión se cierra tras `SESSION_END_GRACE_MS` de ausencia continua (`SessionEnded`), y la próxima presencia confirmada es una sesión nueva.
   - Fase Idle estando en `ending` (alguien detuvo a mano) → `idle`.
   - `seq` se incrementa en cada cambio de estado. `changed` es true solo si `BubbleState` cambió.
5. Métodos:
   - `dismiss(&mut self)`: solo en `detected`. Pasa a `idle` y marca la sesión como suprimida (no re-anuncia hasta que se cierre).
   - `keep_recording(&mut self)`: en `ending` → `idle`. El llamador pone `owned=false` vía B2.
   - `reset(&mut self)`.
   - `state(&self) -> &BubbleState`.
6. Tests (TDD), uno por regla de arriba, con `now_ms` sintético:
   - confirmación a los 2 ticks y no a 1;
   - blip de 1 tick que no anuncia;
   - anuncio único con ausencia de 30 s en medio;
   - sesión nueva tras 61 s;
   - Starting pospone;
   - timeout a 30 s;
   - confirm de 3 s;
   - ending → AutoStop a 60 s, y ending cancelado por regreso;
   - dismiss;
   - keep_recording;
   - stop manual durante ending.
- Resultado esperado: `cargo test --lib meeting_bubble::tracker` verde.

### A3. Señal de Windows
1. En `Cargo.toml` agrega `"Win32_UI_WindowsAndMessaging"` a la lista de features de `windows = { version = "0.58", ... }` (`Cargo.toml:277-312`). No se agregan crates.
2. `meeting_bubble/signal.rs`: `pub fn read_active_sources() -> Vec<Source>`, que despacha con cfg:
   - Windows → `signal_windows::read_active_sources()`;
   - cualquier otra plataforma → `Vec::new()` (A4 cambia la rama macOS).
   - En `mod.rs`: `pub mod signal;` y `#[cfg(windows)] mod signal_windows;` (o declarado dentro de `signal.rs`, a criterio, consistente).
3. `meeting_bubble/signal_windows.rs`:
   - Parte pura, compilable en todas las plataformas para sus tests (puede vivir en `signal.rs` o con `#[cfg(any(windows, test))]`):
     - `pub struct ConsentEntry { pub key: String, pub packaged: bool, pub start: u64, pub stop: u64 }`;
     - `fn in_use(e) -> bool { e.stop == 0 && e.start != 0 }`;
     - `fn candidates(entries: &[ConsentEntry]) -> Vec<(MicUser, String /*key*/)>`: in_use + clasificador de A1 + `!is_self`.
   - Lectura (`#[cfg(windows)]`), con el patrón `autostart_state.rs:213-231` y `winreg`:
     - abre `HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone`;
     - itera las subclaves directas (empaquetadas, salvo `NonPackaged`) y las de `NonPackaged`;
     - lee `LastUsedTimeStart`/`LastUsedTimeStop` como u64; un valor ausente cuenta como 0;
     - cualquier error de registro → lista vacía con `warn!` limitado a una vez por proceso (no spamear cada 2 s).
   - Liveness, solo si hay candidatos. Para `NonPackaged`, la ruta (`#` → `\`) debe coincidir case-insensitive con el `exe()` de algún proceso vivo;
     usa `sysinfo` 0.32 refrescando solo procesos con exe (`ProcessRefreshKind::new().with_exe(UpdateKind::OnlyIfNotSet)` o equivalente) y guarda el
     `System` en un `thread_local!`/`OnceLock<Mutex<..>>` para no recrearlo. Para empaquetadas (Teams nuevo): algún proceso vivo llamado `ms-teams.exe`.
   - Navegadores: si hay un candidato `Browser(b)` vivo, `EnumWindows` + `IsWindowVisible` + `GetWindowThreadProcessId` + `GetWindowTextW`.
     - Para cada ventana top-level visible cuyo proceso tenga exe `chrome.exe`/`msedge.exe` (vía el mismo `System` de sysinfo por PID), aplica `classify_browser_title`.
     - La primera coincidencia produce `Source { app: GoogleMeet|TeamsWeb|ZoomWeb, kind: Browser }`. Sin coincidencia, el navegador no cuenta.
     - El callback de `EnumWindows` junta en un `Vec` vía `LPARAM`, sin `unsafe` más allá del FFI mínimo, y cada bloque `unsafe` lleva comentario `// SAFETY:`.
   - Apps de escritorio vivas → `Source { app, kind: Desktop }`. Se deduplica por app.
4. Tests de la parte pura, con entradas construidas con los nombres REALES de spec § Hechos:
   - Chrome con `stop != 0` no cuenta y con `stop == 0` sí cuenta como candidato;
   - Maity con `stop == 0` no cuenta;
   - WhatsApp empaquetado no cuenta;
   - `start == 0` no cuenta.
- Resultado esperado: `cargo test --lib meeting_bubble::signal` verde y la lectura real queda lista para B3.

### A4. Señal de macOS
1. `meeting_bubble/signal_macos.rs` (todo `#[cfg(target_os = "macos")]`), basado en `audio/system_detector.rs:358-379`:
   - `ca::System::processes()`: un `Err` da `Vec::new()` y un `warn!` una sola vez por proceso (macOS < 14 no tiene process objects).
   - Por proceso, `is_running_input().unwrap_or(false)` y `bundle_id()` → `classify_macos_bundle` (A1).
   - Si hay un `Browser` con input: `core_graphics::window::copy_window_info(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID)`.
     - Por ventana, `kCGWindowOwnerPID` → `ns::RunningApp::with_pid(pid)` → `bundle_id` del navegador (el bundle principal, no el helper).
     - `kCGWindowName` → `classify_browser_title`. Un título ausente o vacío (sin permiso de Grabación de pantalla) no cuenta.
   - Sin features nuevas de `cidre` (prohibido `am`/`private`/`full`, `Cargo.toml:219-230`). Si `core_graphics` no expone algo, usa `core_foundation`
     solo si ya viene transitivo; **no agregues dependencias** sin anotarlo en el reporte.
2. En `signal.rs` cambia la rama macOS para llamar `signal_macos::read_active_sources()` y declara el módulo con `#[cfg(target_os = "macos")]`.
3. Esta PC no compila macOS. Verifica que Windows siga compilando y testeando (`cargo test --lib meeting_bubble`). Deja en el reporte de la tarea la nota
   "pendiente build-macos.yml (verify.md manual[3])".
- Resultado esperado: el código macOS listo para el workflow manual. En Windows, sin cambios de comportamiento.

## Parte B — Preferencia, propiedad, servicio, cableado y telemetría

### B1. Preferencia `meeting_bubble_enabled`
1. En `audio/recording_preferences.rs` agrega a `RecordingPreferences` `#[serde(default = "default_meeting_bubble_enabled")] pub meeting_bubble_enabled: bool`,
   con `fn default_meeting_bubble_enabled() -> bool { true }`. Inclúyelo en el `Default` (:183 aprox.).
2. Tests:
   - un JSON viejo sin el campo deserializa con `meeting_bubble_enabled == true`;
   - un JSON con `false` se conserva.
3. En `src/types/audio.ts` (`RecordingPreferences`, :30-58) agrega `meeting_bubble_enabled?: boolean;`.
4. En `components/recording/RecordingSettings.tsx`, un `Switch` "Avisarme cuando entre a una reunión", con la descripción corta "Maity detecta cuando una app de
   llamadas usa tu micrófono y te ofrece grabar." Reusa EXACTAMENTE el patrón leer-fusionar-escribir del archivo (:228); nunca un objeto parcial, porque
   `set_recording_preferences` reemplaza el objeto entero. Un valor `undefined` se muestra como encendido.
- Resultado esperado: el interruptor persiste y el valor por defecto es ON.

### B2. Propiedad de la grabación
1. `meeting_bubble/ownership.rs`: `static OWNED: AtomicBool`, `pub fn set_owned(v: bool)`, `pub fn is_owned() -> bool`, `pub const BUBBLE_TRIGGER: &str = "meeting_bubble";`
   y `pub fn owned_for_trigger(trigger: Option<&str>) -> bool { trigger == Some(BUBBLE_TRIGGER) }`, que es la parte pura testeada.
   En `mod.rs`: `pub mod ownership;`.
2. En `audio/recording_helpers.rs`, en el punto donde el arranque ya fue exitoso (junto a la emisión de telemetría `RECORDING_STARTED` con `trigger`, ~:623):
   `crate::meeting_bubble::ownership::set_owned(crate::meeting_bubble::ownership::owned_for_trigger(trigger.as_deref()));`.
   Corre para TODO arranque exitoso, así que jornada, tray y manual dejan `false`. No toques `trigger_kind` (:564-567).
3. Tests:
   - `owned_for_trigger(Some("meeting_bubble"))` → true;
   - `"manual"`, `"scheduler"`, `"tray"` y `None` → false;
   - `"meeting_bubble"` no empieza con `"scheduler"` (fija la política de descarte del lote).
- Resultado esperado: el servicio (B3) sabe si la grabación actual es suya.

### C1. Geometría del coach-float (va antes de B3 por la apertura sin foco)
1. `coach/float_geometry.rs`, puro y en coordenadas LÓGICAS:
   - `pub struct Rect { x, y, w, h: f64 }`;
   - `pub struct Anchor { center_x: f64, bottom: f64 }`;
   - `pub const BOTTOM_MARGIN: f64 = 12.0`;
   - `pub fn default_anchor(work_area: Rect) -> Anchor`;
   - `pub fn place(anchor: Anchor, size: (f64, f64), work_area: Rect) -> (f64, f64)`: x = center_x − w/2 e y = bottom − h, con clamp para que la ventana quede entera dentro de `work_area`;
   - `pub fn anchor_of(pos: (f64, f64), size: (f64, f64)) -> Anchor`;
   - `pub fn anchor_is_visible(anchor: Anchor, work_areas: &[Rect]) -> bool`.
   - Tests (TDD):
     - centro abajo en 1920×1040 de área de trabajo;
     - drawer 352×420 crece hacia arriba (mismo bottom);
     - clamp en los bordes;
     - ancla fuera de todos los monitores → no visible;
     - layout `meeting` 440 queda centrado en el mismo `center_x`.
   - En `coach/mod.rs`: `pub mod float_geometry;`.
2. En `coach/commands.rs`:
   - Constantes `COACH_MEETING_W = 440.0` y `COACH_MEETING_H = COACH_COMPACT_H`. Junto a la regla :30-35, nota que el texto variable vive SOLO en el layout `meeting`.
   - Helper `fn work_area_logical(window) -> Option<Rect>` con `primary_monitor()` + `Monitor::work_area()` (tauri 2.11.2, `PhysicalRect`) / `scale_factor()`.
   - Helper `fn apply_layout(window, size)`:
     - calcula el ancla (la guardada si `anchor_is_visible`, si no `default_anchor`);
     - pone `PROGRAMMATIC_MOVE` (AtomicBool) en true;
     - `set_size` + `set_position(place(..))`;
     - suelta la bandera tras ~300 ms con un spawn.
   - `open_floating_coach` y la variante nueva usan `apply_layout` en lugar del bloque :357-375. Se elimina el posicionamiento abajo-derecha/arriba-derecha; el tamaño
     inicial no cambia.
   - Persistencia del ancla: en el builder, `.on_window_event` con `WindowEvent::Moved` → si `!PROGRAMMATIC_MOVE`, guarda con debounce de ~600 ms (generación
     atómica + spawn) el `anchor_of(pos, size)` en `widget-preferences.json`, clave `coach_float_anchor` (objeto `{centerX, bottom}`), con el mismo patrón
     de store que `save_coach_visibility_pref` (:529). Un error de store da `warn!`, nunca panic.
   - `pub async fn open_floating_coach_unfocused(app)`, para la burbuja (B3):
     - gate `has_session`;
     - si la ventana existe: `show()` SIN `set_focus()`;
     - si no: el mismo builder con `.focused(false)`, compacto.
     - `open_floating_coach` conserva su `set_focus()` actual para los clics del usuario.
   - `#[tauri::command] pub async fn coach_float_set_layout(app, layout: String)`: `"bar"` → 352×76, `"drawer"` → 352×420, `"meeting"` → 440×76, vía `apply_layout`.
     `coach_float_set_size(drawer)` pasa a delegar en él.
   - Mantén `.lock().map_err` (nunca `unwrap`) y los comentarios de iteración existentes.
3. En `lib.rs`, registra `coach::commands::coach_float_set_layout` junto a los demás `coach::commands::*` (:1842). Si `coach/mod.rs` re-exporta comandos (:22),
   respeta ese patrón.
- Importadores conocidos: `tray.rs:319`, `scheduled_recording/service.rs:1062`, `open_coach_on_login` :706 y frontend (`page.tsx` del coach-float vía `coach_float_set_size`).
  Sus firmas no cambian.
- Resultado esperado: `cargo test --lib coach` verde. Al abrir, el coach-float aparece abajo-centro y el drawer crece hacia arriba.

### B3. Servicio y comandos
1. En `events.rs` agrega `pub const MEETING_BUBBLE_STATE: &str = "meeting-bubble-state";`. En `src/lib/tauri-events.ts` agrega
   `MEETING_BUBBLE_STATE: 'meeting-bubble-state',` en una línea. Junto a la constante TS, exporta el tipo
   `MeetingBubbleState = { phase: 'idle' | 'detected' | 'recording_confirm' | 'ending'; app: string | null; source: 'desktop' | 'browser' | null; endsAtMs: number | null; seq: number }`;
   si el archivo solo lleva constantes, pon el tipo en `components/meeting-bubble/` en C3 y anótalo.
2. `meeting_bubble/service.rs`:
   - `pub struct MeetingBubbleService { tracker: Mutex<Tracker>, last_announced: Mutex<Option<(MeetingApp, i64)>> }`, registrado como estado de Tauri
     (`app.manage(Arc<..>)`), o un `OnceLock` global documentado.
   - `pub fn spawn(app: AppHandle)` arranca un `tokio::time::interval(2 s)` en `tauri::async_runtime::spawn`. Por tick:
     - si `MEETING_BUBBLE_KILL_SWITCH`, termina el loop (log una vez);
     - lee la preferencia con `load_recording_preferences(&app)`. Si `!meeting_bubble_enabled`, o `!has_session(&app).await`, o
       `!registration_completed(&app).await`, hace `tracker.reset()`; si el estado anterior ≠ idle emite `idle`, y `continue`.
       **Ningún guard de lock vivo cruza un `.await`** (ver el comentario de `scheduled_recording/service.rs` sobre el self-deadlock).
     - `let sources = tokio::task::spawn_blocking(signal::read_active_sources).await` (el registro, sysinfo y EnumWindows no van en el runtime).
     - `phase = recording_phase::current_phase()`. Si `phase == Idle`, `ownership::set_owned(false)`.
     - `tracker.tick(&sources, phase, ownership::is_owned(), now_ms)`.
     - Si `changed`:
       - si el estado nuevo es `detected` o `ending` y no existe la ventana `coach-float`, llama `coach::commands::open_floating_coach_unfocused` (C1);
       - después `app.emit_to("coach-float", events::MEETING_BUBBLE_STATE, state.clone())`.
     - Acción `AutoStop`: si `ownership::is_owned()` y la fase es Recording/Paused → `coach::commands::coach_float_stop_recording(app.clone()).await`
       (registra error si falla), luego `set_owned(false)`.
3. `meeting_bubble/commands.rs`:
   - `meeting_bubble_get_state` → `BubbleState`.
   - `meeting_bubble_start_recording`: si no hay sesión o registro → `Err` con mensaje amigable. Si no, emite `events::WIDGET_REQUEST_START_RECORDING` con
     `emit_to("main", …)` y payload `{"trigger":"meeting_bubble","meetingName":"Reunión de <label>"}` (claves camelCase).
     No toca el estado; el tracker pasa a idle al ver la fase Recording.
   - `meeting_bubble_dismiss` → `tracker.dismiss()` + `emit_to("coach-float", …)` si cambió.
   - `meeting_bubble_keep_recording` → `ownership::set_owned(false)` + `tracker.keep_recording()` + emit.
   - En `mod.rs`: `pub mod service; pub mod commands;`.
4. Tests: la lógica de decisión que no es E/S (p. ej. `fn should_open_window(phase, window_exists) -> bool` y `fn meeting_name(app) -> String`) va en
   funciones puras con tests. `recording_confirm` nunca abre ventana.
- Resultado esperado: `cargo test --lib meeting_bubble` y `lint-tauri-events` verdes. El servicio todavía no se registra ni arranca (B4).

### B4. Cableado en `lib.rs`
1. Registra en `invoke_handler` los 4 comandos `meeting_bubble::commands::*` cerca de los del detector viejo (:1789-1801), sin tocar esos.
2. En `setup()`, después de inicializar el scheduler (:1502+), llama `meeting_bubble::service::spawn(app_handle.clone())` (y `manage` si B3 lo eligió).
   Va con un comentario que remita a `docs/REGLAS_AUDIO_GRABACION.md` § Burbuja de reunión. NO depende de `DETECTOR_KILL_SWITCH`.
3. No toques el bloque del detector viejo (:1473-1500).
- Resultado esperado: los tests verdes, incluidos los 12 de `meeting_detector`.

### B5. Telemetría
1. `logging/telemetry/catalog.rs`: `pub const MEETING_DETECTED: &str = "meeting.detected";` y `pub const MEETING_BUBBLE_ACTION: &str = "meeting.bubble_action";`,
   en una sección `// ── Burbuja de reunión (emisor: Rust, meeting_bubble/) ──`.
2. `src/lib/telemetry-events.ts`: las dos entradas en una línea cada una (`MEETING_DETECTED: 'meeting.detected',`), con el mismo comentario de sección.
3. `docs/TELEMETRIA.md`: una tabla o filas `|event_type|Emisor|Cuándo|Payload clave|` con:
   - `meeting.detected`: payload `app`, `source`, `platform`, `bubble` (`offered|confirm|silent`); status `ok`;
   - `meeting.bubble_action`: payload `action` (`start|dismiss|timeout|keep_recording|auto_stop`), `app`, `secs_since_detected`; status `ok`, o `error` con
     mensaje si `auto_stop` falla.
4. Emisión con `logging::telemetry::emit::emit_event(&app, context::process_session_id(), CATALOG_CONST, payload, Some(TelemetryStatus::Ok|Error), err, None)`:
   - `Announced` y `Timeout` en `service.rs`;
   - `AutoStop` en `service.rs`, con el resultado del stop;
   - `start`, `dismiss` y `keep_recording` en `commands.rs`.
   - `secs_since_detected` sale del `last_announced` del servicio.
   - Nunca uses un status fuera de `TelemetryStatus` (dominio cerrado, `status.rs:20-37`).
- Resultado esperado: `lint-telemetry` → `OK (40 eventos, 12 legacy)`.

## Parte C — Frontend

### C2. Arranque con origen
1. `hooks/useRecordingStart.ts`:
   - `handleRecordingStart` (:368-399) acepta `opts?: { trigger?: string; meetingName?: string }` y llama `startRecordingFlow(opts?.trigger ?? 'manual', opts?.meetingName)`.
   - El resto del flujo (`checkTranscriptionReady`, `handleTranscriptionNotReady` con su `trigger`) usa el mismo trigger efectivo.
   - Revisa los demás llamadores de `handleRecordingStart`: deben seguir compilando sin argumentos.
2. `components/RecordingWidgetListener.tsx`:
   - `WidgetStartPayload` suma `trigger?: string | null; meetingName?: string | null`.
   - Tras los guards existentes, `handleRecordingStart(payload?.trigger ? { trigger: payload.trigger, meetingName: payload.meetingName ?? undefined } : undefined)`.
   - Los guards (`isRecording`, registro) quedan igual.
3. `components/RecordingWidgetListener.test.tsx` (TDD), tests nuevos:
   - payload `{trigger:'meeting_bubble', meetingName:'Reunión de Zoom'}` → `handleRecordingStart` recibe `{trigger:'meeting_bubble', meetingName:'Reunión de Zoom'}`;
   - payload `null` → sin argumentos;
   - payload con devices y sin trigger → igual que hoy.
- Resultado esperado: vitest verde y `tsc` limpio.

### C3. UI de la burbuja en el coach-float
1. `components/meeting-bubble/useMeetingBubble.ts`:
   - al montar, `invoke<MeetingBubbleState>('meeting_bubble_get_state')`;
   - se suscribe a `TauriEvent.MEETING_BUBBLE_STATE` con el helper de suscripción que ya usa el coach-float (`createSubscriptionGroup` de `@/lib/tauriSubscribe`),
     y descarta los payloads con `seq` menor al actual;
   - expone `{ state, start, dismiss, keepRecording, busy }`, que llaman los comandos de B3.
   - **Solo imports permitidos en aux**: `@tauri-apps/api/*`, `@/lib/tauri-events`, `@/lib/tauriSubscribe`, `@/lib/auxAnalytics`, React. Nada de sonner, contexts ni supabase.
2. `components/meeting-bubble/MeetingBubbleBar.tsx`:
   - Barra de 76 px con las clases del panel del coach-float (`bg-white dark:bg-[#0F1018] ...`, sin `backdropFilter`, `docs/UI_REGLAS.md:12`).
   - `detected`: punto verde, "Reunión detectada" / `<app>` en una segunda línea tenue, botón primario [Grabar] y X.
   - `recording_confirm`: punto rojo pulsante, "Grabando esta reunión · <app>", sin botones.
   - `ending`: "La reunión terminó · guardando en m:ss" (tick local de 1 s calculado desde `endsAtMs - Date.now()`, nunca negativo) y botón [Seguir grabando].
   - Animación de entrada solo con clases Tailwind (`transition-all duration-300`, opacidad y escala de 0.96 a 1). Sin framer-motion.
   - Cada botón va deshabilitado mientras `busy`. Si `start` falla, muestra un error en línea (igual que `errorMsg` del coach-float), no un toast.
   - Contenedor con `data-tauri-drag-region` y los botones fuera de la zona de arrastre (mismo criterio que `handleDragMouseDown` del coach-float).
3. `components/meeting-bubble/MeetingBubbleBar.test.tsx`:
   - renderiza los 3 estados;
   - [Grabar] llama `start`, X llama `dismiss` y [Seguir grabando] llama `keepRecording`;
   - la cuenta regresiva muestra `0:59` con `endsAtMs = now + 59_500` (fake timers);
   - `idle` no renderiza nada.
   - Mockea `@tauri-apps/api/core` como en `app/(aux)/coach-float/page.recordingStopped.test.tsx`.
4. `app/(aux)/coach-float/page.tsx`:
   - usa `useMeetingBubble()`;
   - si `state.phase !== 'idle'`, renderiza `<MeetingBubbleBar>` EN LUGAR del contenido de la barra compacta (la fila superior de 76 px). El drawer, si está
     abierto, queda debajo intacto;
   - efecto: al entrar a un estado ≠ idle con `drawerOpen === false` → `invoke('coach_float_set_layout', { layout: 'meeting' })`; al volver a idle →
     `invoke('coach_float_set_layout', { layout: drawerOpen ? 'drawer' : 'bar' })`. Con el drawer abierto no cambia el tamaño, y la barra trunca con `truncate`.
   - No muevas otra lógica del archivo (1008 líneas): solo el import, el hook, el efecto y el condicional del render.
- Resultado esperado: vitest verde (incluidos `app/(aux)/layout.test.ts`, `page.feedback.test.tsx` y `page.recordingStopped.test.tsx`), `tsc` limpio y los lints de ACL y de eventos en 0.

## Parte D — Docs

### D1. Documentación
1. `docs/REGLAS_AUDIO_GRABACION.md`: sección nueva "## Burbuja de reunión (mic en uso) — `meeting_bubble/` (oct-2026)", después de la del Meeting Detector (:143-161).
   Contenido:
   - la señal (ConsentStore / CoreAudio process objects) y por qué NO `ProcessMonitor`;
   - la allow-list exacta y los títulos de navegador, con la limitación de pestaña activa;
   - autoexclusión por nombre `maity-desktop.exe` + PFN + `com.maity.ai`, y por qué no por `current_exe()` (rutas dev/worktrees/NSIS/MSIX staging);
   - liveness contra `Stop == 0` rancio;
   - tiempos: 2 lecturas, 30 s, 3 s, 60 s;
   - `owned` por trigger `meeting_bubble` en `recording_helpers` y "nunca auto-detener lo ajeno";
   - `emit_to("coach-float")`, nunca broadcast;
   - `MEETING_BUBBLE_KILL_SWITCH` y la preferencia;
   - macOS ≥ 14 solo, sin fallback en 12-13;
   - archivos.
   - Agrega a la sección del Meeting Detector una línea que remita a la nueva ("la detección viva es la burbuja; este módulo sigue apagado").
2. `docs/UI_REGLAS.md`: un apartado sobre el coach-float con el ancla abajo-centro en `work_area`, el crecimiento hacia arriba, el ancla arrastrada persistida
   (`coach_float_anchor`), los movimientos programáticos que no la pisan, la apertura sin foco de la burbuja, el layout `meeting` de 440 (único lugar con texto variable)
   y que `setSize`/`setPosition` van por Rust.
3. `CLAUDE.md`:
   - fila `meeting_bubble/` en la tabla de módulos Rust;
   - una línea en "Reglas obligatorias del área" de audio (o junto al Meeting Detector en § Nube) con: señal = mic en uso, auto-stop solo de lo propio y kill-switch.
   - Sin duplicar el detalle: remite a la sección del doc.
- Resultado esperado: `rg` de AC-13 con hits en los tres, y `cargo test --lib meeting_detector` sigue verde (AC-12).

## Verificación

Ver `verify.md`. Cada tarea corre sus `verify`. Después, 2 refutadores independientes (0 si `risk: low`) intentan demostrar que no cumple sus `criteria`.
Hay una sola corrección por tarea. El código macOS solo se verifica con `verify.md` `manual[3]`.

## Commit

Un commit por tarea con el mensaje de `commit` (dos si `tdd: true`: `test:` y luego el de la tarea). **Sin `git push`**: lo hace Julio.
