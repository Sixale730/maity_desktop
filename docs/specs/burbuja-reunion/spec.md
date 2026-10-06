---
slug: burbuja-reunion
repo: maity_desktop
status: executed
base_commit: e02a5ac
approved_at: 2026-10-06
---

# Spec: burbuja de reunión estilo Wispr Flow — el coach-float se expande al detectar una llamada (mic en uso) y graba con un clic

## Contexto

Wispr Flow tiene una píldora mínima abajo al centro. Al entrar a una reunión se expande a "Meeting detected · Now · [Start Notetaker]".
Julio quiere lo mismo en Maity. El detector de reuniones de Maity (`meeting_detector/`) está APAGADO por `DETECTOR_KILL_SWITCH`
desde ago-2026. La causa: detectaba **procesos abiertos**, no reuniones. Si Teams estaba abierto en segundo plano, ya "había reunión", y los avisos falsos fueron diarios.
La señal correcta, la que usan Wispr y Granola, es **qué app está usando el micrófono AHORA**. En Windows esa señal está en el registro
`CapabilityAccessManager\ConsentStore\microphone`, que es lo que enciende el ícono de micrófono de la barra de tareas. En macOS ≥ 14 está en los process
objects de CoreAudio. Esta spec construye un monitor nuevo con esa señal y convierte la barra compacta del `coach-float` (la única
ventana flotante viva) en la burbuja: se expande con la reunión, ofrece grabar, confirma si ya se graba y, si ella arrancó la
grabación, la detiene sola cuando termina la llamada.

### Decisiones tomadas con el usuario (Julio, 2026-10-06)
1. **Señal = app usando el micrófono ahora**, nunca procesos abiertos. Cuentan las apps de escritorio Teams, Zoom, Webex y Slack, y los navegadores
   **Chrome y Edge SOLO si el título de alguna de sus ventanas es de reunión** (Meet, Zoom web, Teams web). Se excluye a Maity misma.
   Es una allow-list: cualquier otra app con el mic (WhatsApp, OBS, Wispr Flow, dictado) se ignora.
2. **Si ya hay una grabación (de jornada o de cualquier origen)** al empezar la reunión, la burbuja se expande 3 s con "Grabando esta reunión ·
   <App>", sin botón, y se encoge.
3. **Auto-stop SOLO para la grabación que arrancó la burbuja.** Si la app suelta el micrófono 60 s seguidos, se muestra "La reunión terminó ·
   guardando en 0:59" con cuenta regresiva y el botón "Seguir grabando". Al llegar a 0 se detiene y guarda por la ruta normal. Nunca toca grabaciones
   de jornada ni manuales.
4. **La burbuja vive en el `coach-float`**, no en un WebView nuevo. Motivo: RAM en equipos de ≤ 8 GB (incidente Dingler). El `recording-widget`
   resultó ser código muerto (nadie lo abre desde el commit `45a4cbd`) y **no se revive**. Julio eligió esta opción tras conocer ese dato.
5. **Posición por defecto abajo al centro**, como Wispr, sobre el área de trabajo real del monitor (no el tamaño total). Si el usuario arrastra la
   ventana, se respeta su posición. Toda expansión crece **hacia arriba** sin moverse de su ancla inferior.
6. **Interruptor en Ajustes › Grabación**, "Avisarme cuando entre a una reunión", **ON por defecto**: campo nuevo de `RecordingPreferences` con
   `#[serde(default = ...)]`. Además lleva un kill-switch compilado propio, `MEETING_BUBBLE_KILL_SWITCH = false`, independiente del JSON, para apagarlo
   sin release de datos si vuelve a haber falsos positivos.
7. **Windows y macOS en este ciclo.** macOS ≥ 14 usa process objects de CoreAudio vía `cidre`. En macOS 12-13 la API no existe: **sin detección**, y no hay
   fallback heurístico porque sería volver a los falsos positivos.
8. Decisiones de planeo (del líder, en la línea de 1-7; Julio las ve en la compuerta):
   - Si el coach-float está cerrado y hay que mostrar `detected` o `ending`, se abre **compacto y sin robar el foco**. El interruptor del punto 6 es la salida para quien no lo quiera.
   - El aviso ignorado se encoge a los 30 s. La X lo suprime solo para esa reunión.
9. **Enmienda posterior a la ejecución (2026-10-06, prueba del MSIX).** Con un Meet abierto en Opera GX y el mic silenciado la burbuja no apareció, mientras que Wispr Flow detectaba la sala de espera. Julio decidió:
   - **todos los navegadores Chromium + Firefox** (Chrome, Edge, Opera/Opera GX, Brave, Vivaldi, Arc, Firefox);
   - **en navegadores basta el título de reunión, sin mic**, para Meet, Zoom web y Teams web; acepta el riesgo de que Teams web en un chat dispare.

   Se corrigió además un bug: Meet titula hoy `Meet: código` (dos puntos), no `Meet - …`. El título se volvió estricto: Meet solo con código de sala, sin la portada "Google Meet" ni "Zoom Workplace".

   Esto **modifica AC-1** (lista de navegadores y patrones de título), **AC-3** (Windows: los navegadores salen de `EnumWindows` + exe del dueño, no del ConsentStore) y **AC-4** (macOS: ídem con CGWindowList + bundle del dueño). Las apps de escritorio no cambian. Detalle en `docs/REGLAS_AUDIO_GRABACION.md` § Burbuja de reunión.

### Hechos ya verificados durante el planeo (no re-investigar)

**Señal de Windows (verificada en la PC de Julio con PowerShell, 2026-10-06)**
- Clave: `HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone`.
  - Subclaves directas: **apps empaquetadas por Package Family Name**, p. ej. `5319275A.WhatsAppDesktop_cv1g1gvanyjgm` y `Microsoft.OutlookForWindows_8wekyb3d8bbwe`.
    El Teams nuevo es `MSTeams_8wekyb3d8bbwe`.
  - Subclave `NonPackaged`: una subclave por **ruta de exe con `\` → `#`**, p. ej. `C:#Program Files#Google#Chrome#Application#chrome.exe`
    y `C:#Users#jagv1#AppData#Local#WisprFlow#app-1.5.1095#Wispr Flow.exe`.
  - Valores `LastUsedTimeStart` y `LastUsedTimeStop`: REG_QWORD FILETIME (ticks de 100 ns desde 1601). Hay subclaves sin valores, que nunca usaron el mic.
  - En uso ⇔ `LastUsedTimeStop == 0 && LastUsedTimeStart != 0`. Una app que murió con el mic abierto puede dejar `Stop == 0` rancio, por eso hay que
    confirmar que el proceso vive.
- **Maity aparece en `NonPackaged` con MUCHAS rutas**: `C:#maity_desktop#target#debug#maity-desktop.exe`, worktrees de agentes,
  `C:#Users#jagv1#AppData#Local#Maity#maity-desktop.exe` (NSIS) y hasta el staging del MSIX. La autoexclusión va por **nombre de archivo
  `maity-desktop.exe`** (case-insensitive) y por el PFN **`Sixale.Maity_q5b9hqhck1xz0`** (fallback de `utils.rs:224-251` `current_aumid()`).
  No se compara solo `current_exe()`.
- Lectura de registro con `winreg = "0.56"` (`frontend/src-tauri/Cargo.toml:316`). Patrones a copiar:
  - `autostart_state.rs:213-231`: `RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(.., KEY_READ)` + `get_value`, emparejado con
    la función pura `classify_from_registry_snapshot` (:238) para tests.
  - `logging/commands.rs:462-483`: parse puro + lectura `#[cfg(windows)]` + stub no-Windows.
  - `utils.rs:39` `filetime_ticks_to_rfc3339`.
- `windows = "0.58"` (`Cargo.toml:277-312`) **NO** tiene `Win32_UI_WindowsAndMessaging`, que hace falta para `EnumWindows`, `GetWindowTextW`,
  `GetWindowThreadProcessId` e `IsWindowVisible`. **Sí** tiene `Win32_System_Threading` (`OpenProcess`, `QueryFullProcessImageNameW`) y
  `Win32_Foundation`. Nadie en el repo enumera ventanas hoy. `sysinfo = "0.32"` (`Cargo.toml:180`) ya mapea PID → exe.
- Nombres de exe ya catalogados (exact match en minúsculas): `meeting_detector/process_monitor.rs:103-166`. Zoom `zoom.exe`, Teams
  `teams.exe`/`ms-teams.exe`/`msteams.exe`, Webex `webexmta.exe`/`ciscowebexstart.exe`/`webex.exe`, Slack `slack.exe`. Navegadores en
  `get_browser_processes()` :193 (código muerto). **No se reusa `ProcessMonitor`**: se copian solo las listas al clasificador nuevo.

**Señal de macOS**
- `cidre` (git `a9587fa`, `Cargo.toml:231-241`, features incl. `core_audio`, `app`, `macos_15_0`; **prohibido** activar `am`/`private`/`full`, regla
  `Cargo.toml:219-230`) ya envuelve `ca::System::processes()`, `Process::pid()`, `Process::bundle_id()` y `Process::is_running_input()`
  (`~/.cargo/git/checkouts/cidre-*/a9587fa/cidre/src/core_audio/hardware.rs:257-373`).
- Plantilla casi exacta: `audio/system_detector.rs:358-379` `list_system_audio_using_apps()`, que itera `ca::System::processes()` con
  `is_running_output()`. Hay que cambiarlo a `is_running_input()` + `bundle_id()`. Los stubs no-macOS están en :381-399.
- `core-graphics = "0.24"` está declarado (`Cargo.toml:218`) y no se usa. `core_graphics::window::copy_window_info` + `kCGWindowName`/`kCGWindowOwnerPID`
  dan títulos. Sin permiso de Grabación de pantalla los títulos llegan vacíos, y `audio/permissions.rs:18-25` devuelve `true` fijo (no hay preflight real).
- `minimumSystemVersion = "12.3"` (`tauri.conf.json:139`). Los process objects son de macOS 14+: en 12-13 `processes()` devuelve `Err`, que se trata como "sin detección".
- **En esta PC Windows no se puede compilar código macOS.** Solo se verifica con `build-macos.yml` (`workflow_dispatch`) y E2E en Mac.

**Ventana flotante (coach-float)**
- `coach/commands.rs`:
  - Constantes en :36-46: `COACH_COMPACT_W/H = 352/76`, `COACH_DRAWER_H = 420`, `COACH_EXPANDED_W/H = 320/540`.
  - **Regla :30-35**: no meter texto de ancho variable en la barra de 352 ni bajar ese ancho. Por eso el estado de reunión usa un layout propio más ancho.
- `open_floating_coach(app, start_compact)` :284-386:
  - Gate `has_session` :291.
  - Si existe: `show()` + **`set_focus()`** :298-302.
  - Si no: builder :315-350 con `always_on_top`, `decorations(false)`, `resizable(true)`, `transparent`, `shadow(false)` y `visible(false)` + `on_page_load`.
  - Posiciona con `primary_monitor()` usando `monitor.size()` (monitor completo, no área de trabajo) :357-375. Compacto = abajo-derecha con márgenes fijos 80/110.
  - Al final `wait_first_page_load` + `show()` :380-381.
  - Llamadores: `open_coach_on_login` :706 (login, compacto), `tray.rs:319` (None), `scheduled_recording/service.rs:1062` (None) y `(main)/page.tsx:286` / `LiveFeedbackPanel.tsx:24` (sin args).
- `coach_float_set_size(drawer: bool)` :738-752: solo `set_size`, sin reposicionar. Hoy crece hacia abajo desde la esquina superior izquierda.
- `coach_float_stop_recording` :474-511:
  - Snapshot de minimizado de main en `KEEP_MAIN_MINIMIZED_AFTER_STOP`.
  - Llama a `stop_recording_reporting` y emite `RECORDING_STOP_COMPLETE` con `won`.
  - **Es la ruta de stop que reusa el auto-stop.**
- `coach_float_request_start` / `_with_devices` :434-459 emiten `events::WIDGET_REQUEST_START_RECORDING` a main.
- Pref de visibilidad `coach_float_visible` en `widget-preferences.json` (:47-48, :517-529). Su interruptor está en `components/settings/PreferenceSettings.tsx:52-84, 406-431`.
- `tauri 2.11.2` (Cargo.lock) **tiene `Monitor::work_area()`** (`tauri-2.11.2/src/window/mod.rs:96`, `&PhysicalRect<i32,u32>`). Nadie lo usa hoy.
- Nadie usa `.focused(false)`, `focusable` ni `set_ignore_cursor_events`.
- `app/(aux)/coach-float/page.tsx` (1008 líneas):
  - Estado `drawerOpen` :138, que llama `coach_float_set_size {drawer}` (:252, :266, :279, :394).
  - Barra compacta + drawer en un solo return desde ~:615 (`barClipPath` :630).
  - Polling `is_recording` y listeners de start/stop :219-290.
  - Tests existentes: `page.feedback.test.tsx` y `page.recordingStopped.test.tsx`.
- Restricciones aux:
  - `app/(aux)/layout.test.ts:43-47`: el grafo de imports aux NO puede alcanzar `lib/supabase.ts`, `lib/platformLogger.ts`, `lib/analytics.ts`, `contexts/` ni `app/(main)/`, ni `sonner`, `@tanstack/react-query`, `@supabase/supabase-js`, `@radix-ui/` o `next/font/`.
  - `scripts/lint-aux-bundle.js`: ≤ 450 KB ejecutados por ventana aux.
  - `lib/auxTheme.ts:34` `useAuxThemeSync`. Los colores son clases `bg-white dark:bg-[#0F1018]`, sin `backdropFilter` (`docs/UI_REGLAS.md:12, :52`).
- ACL: las capabilities viven inline en `tauri.conf.json:44-122`, y coach-float tiene `core:event:default`, `core:window:default`, `core:app:default` y
  `allow-start-dragging` (:90-100). Los comandos propios (`invoke`) NO pasan por ACL. **`setSize`/`setPosition` desde JS no están permitidos**: todo
  redimensionado o posicionado va por comando Rust.

**Arranque y paro de grabación**
- El frontend escucha `WIDGET_REQUEST_START_RECORDING` en `components/RecordingWidgetListener.tsx:90-132` (montado en `(main)/layout.tsx:585`).
  - Payload `WidgetStartPayload {micDevice?, sysDevice?}` :27-30.
  - Guards: `isRecording` :105 y `registrationFormCompleted !== true` :108.
  - Al final llama `handleRecordingStart()` :129.
  - Test existente: `components/RecordingWidgetListener.test.tsx` (5 tests).
- `hooks/useRecordingStart.ts`: `handleRecordingStart` :368-399 llama `startRecordingFlow('manual')` (:388). `startRecordingFlow(trigger: string, meetingNameOverride?)`
  :262-336 manda `trigger` a `recordingService.startRecordingWithDevices` (:309), y este a `start_recording_with_devices_and_meeting`
  (`recording_lifecycle.rs:345`, `trigger: Option<String>`).
- `audio/recording_helpers.rs`:
  - `initialize_recording` :410 (gates `has_session` :436 y `registration_completed` :443).
  - `trigger_kind` :564-567: `"rotation"` si el trigger empieza con `"scheduler"`, si no `"manual"`. Por eso el trigger nuevo **no debe empezar con `scheduler`**.
  - Telemetría `RECORDING_STARTED` con `trigger` en :623 (punto donde la grabación ya arrancó).
- `audio/recording_phase.rs`:
  - `RecordingPhase { Idle, Starting, Recording, Paused, Stopping }` :38-44.
  - `current_phase()` :140 (lock-free).
  - `is_session_active()` :61 = Recording|Paused.
- `state.rs:33` `has_session(app)` y `state.rs:47` `registration_completed(app)` (fail-closed).
- La jornada graba por su cuenta (`scheduled_recording/service.rs`, trigger `"scheduler"` :1038). Su `owned` es privado (:453), **pero no hace falta**:
  la burbuja solo necesita saber si ELLA arrancó la grabación actual.

**Contratos de eventos y telemetría**
- Evento Tauri nuevo = gemelos en `src-tauri/src/events.rs` (`pub const X: &str = "kebab";`, p. ej. :73) y en `src/lib/tauri-events.ts`
  (`X: 'kebab',` en una línea, p. ej. :60). Lo valida `scripts/lint-tauri-events.js`: sin literales en `emit/listen/emit_to`, escape `// event-allow:`.
- Los emits del detector viejo usan `emit_to("main", …)` A PROPÓSITO (`detector.rs:288-305`): un broadcast montó N diálogos e inició 5 grabaciones.
  La burbuja emite con `emit_to("coach-float", …)`.
- Telemetría nueva = 3 entradas:
  - `frontend/src/lib/telemetry-events.ts` (formato `KEY: 'a.b',` en una línea, ej. :29).
  - `logging/telemetry/catalog.rs` (`pub const KEY: &str = "a.b";`, ej. :30).
  - Fila en `docs/TELEMETRIA.md` (tabla `|event_type|Emisor|Cuándo|Payload clave|`, ej. :243).
  - Emisión Rust: `logging/telemetry/emit.rs:41` `emit_event(app, session_id, event_type, payload, status: Option<TelemetryStatus>, error, meeting_id)`
    con `context::process_session_id()`.
  - `TelemetryStatus` (`status.rs:20-37`) es un dominio cerrado: usar `Ok` o `Error`.
  - Hoy hay 38 eventos.

**Preferencias**
- `audio/recording_preferences.rs:14-52` `RecordingPreferences`. Todo campo nuevo lleva `#[serde(default = "...")]`.
- `set_recording_preferences` reemplaza el objeto ENTERO (:298-315, :351). El control nuevo va DENTRO de `components/recording/RecordingSettings.tsx`
  (Switch en :294/:347), que hace leer-fusionar-escribir (:228).
- Tipo TS en `src/types/audio.ts:30-58`. `load_recording_preferences(app)` está en :255.

**Detector viejo (no se toca)**
- `meeting_detector/mod.rs:24` `DETECTOR_KILL_SWITCH = true`. Lo fija el test `kill_switch_is_on` (`detector.rs:365-384`).
- `scheduled_recording/service.rs:769, :928-929` usa `ProcessMonitor::is_meeting_active()` para la gracia del cierre por hora.
- Setup: `lib.rs:1473-1500` arranca el detector viejo y el scheduler arranca en :1502+. Los comandos del detector viejo están en `lib.rs:1789-1801`, los del coach en :1842 y los del widget en :1857-1864.

## Alcance

### Dentro
- Módulo Rust nuevo `meeting_bubble/` con:
  - clasificador puro;
  - máquina de estados pura (tracker);
  - señal Windows (registro + liveness + títulos);
  - señal macOS (cidre + core-graphics);
  - servicio (loop de 2 s, gates, emisión, auto-stop, propiedad de la grabación);
  - comandos;
  - kill-switch propio.
- Preferencia `meeting_bubble_enabled` (Rust + TS + interruptor en `RecordingSettings.tsx`).
- Geometría del coach-float:
  - ancla abajo-centro sobre el área de trabajo;
  - expansión hacia arriba;
  - posición arrastrada persistida;
  - layout `meeting` de 440×76;
  - apertura sin foco;
  - comando `coach_float_set_layout`.
- Paso del `trigger` y `meetingName` desde la burbuja a `useRecordingStart` (payload del evento de inicio).
- UI de la burbuja en el coach-float (componente + hook aparte; el `page.tsx` solo los monta).
- 2 eventos de telemetría (`meeting.detected`, `meeting.bubble_action`), 1 evento Tauri (`meeting-bubble-state`).
- Docs: `docs/REGLAS_AUDIO_GRABACION.md`, `docs/UI_REGLAS.md`, `docs/TELEMETRIA.md` (en B4) y `CLAUDE.md`.

### Fuera
- El detector viejo (`meeting_detector/`): no se reactiva, no se borra, no se edita. `MeetingDetectionDialog` sigue sin montarse.
- Revivir o borrar el `recording-widget`, código muerto; su limpieza va en otro ciclo.
- Navegadores distintos de Chrome/Edge (Brave, Opera, Firefox, Arc): agregarlos es una línea en el clasificador, pero no se decidió.
- Detección de Meet en una pestaña de fondo. Solo se ve el título de la pestaña ACTIVA de cada ventana; es una limitación documentada.
- Heurísticas para macOS 12-13.
- Nombrar la reunión con el título del calendario. Se usa "Reunión de <App>".
- Cambiar la jornada (`scheduled_recording`) o su gracia por `ProcessMonitor`.
- Rediseñar el drawer del coach-float. Solo cambia su anclaje: crece hacia arriba.

## Criterios de aceptación

- **AC-1** — Clasificador puro (`meeting_bubble/classify.rs`):
  - Mapea a una app de reunión con su etiqueta: exe de Windows (Zoom, Microsoft Teams clásico y nuevo, Webex, Slack, Chrome, Edge), PFN `MSTeams_8wekyb3d8bbwe`
    y bundle ids de macOS por prefijo (`us.zoom.xos`, `com.microsoft.teams`/`teams2`, `com.cisco.webex`/`com.webex`, `com.tinyspeck.slackmacgap`,
    `com.google.Chrome`, `com.microsoft.edgemac`).
  - Excluye `maity-desktop.exe` (cualquier ruta), `Sixale.Maity_q5b9hqhck1xz0` y `com.maity.ai`.
  - Devuelve `None` para cualquier otra app (WhatsApp, OBS, `Wispr Flow.exe`, `Code.exe`, `brave.exe`, `opera.exe`).
  - Para navegadores, `classify_browser_title` reconoce Meet (`Meet - …`, `Meet – …`, `Google Meet`), Teams web (`| Microsoft Teams`) y Zoom web
    (`Zoom Meeting`, `Reunión de Zoom`, `Zoom Workplace`). Es case-insensitive y rechaza, p. ej., `Gmail - Google Chrome` y `meet the team - Docs`.
  - Evidencia: `cd /c/maity_burbuja/frontend/src-tauri && cargo test --lib meeting_bubble::classify` → ok, con un test por regla y por rechazo.
- **AC-2** — Máquina de estados pura (`meeting_bubble/tracker.rs`, sin E/S, con `now` inyectado):
  - Una reunión se confirma tras 2 lecturas consecutivas con fuente activa.
  - Se anuncia UNA vez por sesión de reunión. La sesión termina tras 60 s sin fuente, y las ausencias < 60 s no la cortan.
  - Si al anunciar la fase de grabación es `Idle`, el estado es `detected`, que expira a 30 s. Si es `Recording`/`Paused`, es `recording_confirm` por 3 s.
    Si es `Starting`/`Stopping`, se pospone a la siguiente lectura.
  - `dismiss` suprime la sesión. Si la grabación arranca por otra vía estando en `detected`, se pasa a `idle`.
  - Con la grabación propia de la burbuja (`owned`) y la fuente ausente, el estado pasa a `ending` con plazo de 60 s. Si la fuente vuelve, regresa a `idle`.
    Al vencer el plazo se emite la acción `AutoStop`.
  - `keep_recording` pone `owned=false` y cancela.
  - Evidencia: `cargo test --lib meeting_bubble::tracker` → ok, con un test por transición.
- **AC-3** — Señal de Windows (`meeting_bubble/signal_windows.rs`):
  - Lee el ConsentStore (empaquetadas + `NonPackaged`). En uso ⇔ `Stop==0 && Start!=0`.
  - Descarta las entradas cuyo proceso no vive: ruta de exe para `NonPackaged`, nombre de proceso conocido para empaquetadas.
  - Solo devuelve fuentes que el clasificador acepta. Un navegador cuenta solo si alguna ventana top-level visible de ese proceso tiene título de reunión.
  - La enumeración de ventanas corre SOLO si hay un navegador usando el mic.
  - El parseo del snapshot es puro y tiene tests con los nombres reales de los Hechos. La lectura y la enumeración son `#[cfg(windows)]` con stub.
  - Se agrega la feature `Win32_UI_WindowsAndMessaging` a `windows` en `Cargo.toml`.
  - Evidencia: `cargo test --lib meeting_bubble::signal` → ok.
- **AC-4** — Señal de macOS (`meeting_bubble/signal_macos.rs`):
  - Itera `ca::System::processes()` con `is_running_input()` + `bundle_id()` y clasifica con AC-1.
  - Un `Err` (macOS < 14) da lista vacía sin log de error repetido: se registra una vez.
  - Los títulos de navegador salen de `core_graphics::window::copy_window_info`. Un título vacío (sin permiso) se trata como "no es reunión".
  - Sin features nuevas de `cidre`.
  - Evidencia: la compilación en Windows sigue verde (stub) y `manual[3]` de `verify.md`.
- **AC-5** — Preferencia y kill-switch:
  - `RecordingPreferences.meeting_bubble_enabled: bool` con `#[serde(default = "default_meeting_bubble_enabled")]` = `true`. Un JSON viejo sin el campo
    deserializa a `true` (test).
  - Hay un interruptor "Avisarme cuando entre a una reunión" en `RecordingSettings.tsx`, que lee-fusiona-escribe.
  - `MEETING_BUBBLE_KILL_SWITCH: bool = false` en `meeting_bubble/mod.rs`, con un test que fija su valor.
  - Evidencia: `cargo test --lib audio::recording_preferences` y `cargo test --lib meeting_bubble` → ok, `npx tsc --noEmit` exit 0.
- **AC-6** — Servicio (`meeting_bubble/service.rs`) + comandos (`meeting_bubble/commands.rs`):
  - Loop de 2 s. Cada tick sale temprano si el kill-switch está activo, `meeting_bubble_enabled=false`, falta sesión o falta registro; en ese caso resetea
    el tracker y, si no estaba en `idle`, emite `idle` una vez.
  - Emite `MEETING_BUBBLE_STATE` SOLO con `emit_to("coach-float", …)` y solo cuando el estado cambia.
  - Si hay que mostrar `detected` o `ending` y el coach-float no existe, lo abre compacto y sin foco (AC-8). `recording_confirm` no abre ventana.
  - Comandos registrados en `lib.rs`: `meeting_bubble_get_state`, `meeting_bubble_start_recording`, `meeting_bubble_dismiss` y `meeting_bubble_keep_recording`.
  - `meeting_bubble_start_recording` emite `WIDGET_REQUEST_START_RECORDING` a main con `{trigger:"meeting_bubble", meetingName:"Reunión de <App>"}`.
  - `AutoStop` llama `coach::commands::coach_float_stop_recording` SOLO si `owned` y la fase es `Recording`/`Paused`.
  - El servicio arranca en `setup()` de `lib.rs` después del scheduler.
  - Evidencia: `cargo test --lib meeting_bubble` → ok y `node scripts/lint-tauri-events.js` exit 0.
- **AC-7** — Propiedad de la grabación:
  - `meeting_bubble::ownership::set_owned(bool)`/`is_owned()` (atómico).
  - En `recording_helpers.rs`, en el punto donde la grabación ya arrancó (junto a la telemetría `RECORDING_STARTED`, ~:623), se llama
    `set_owned(trigger.as_deref() == Some("meeting_bubble"))` en TODO arranque exitoso. Una jornada, el tray o un arranque manual dejan `owned=false`.
  - El servicio pone `owned=false` al ver la fase `Idle`.
  - `trigger_kind` de la cola del lote queda `"manual"` para `meeting_bubble`.
  - Evidencia: test unitario de `ownership` + `cargo test --lib audio::recording_helpers` ok, y `recording_helpers.rs` muestra la llamada.
- **AC-8** — Geometría del coach-float (`coach/float_geometry.rs` puro + uso en `coach/commands.rs`):
  - El ancla por defecto es el centro horizontal del `work_area` del monitor primario, con el borde inferior 12 px lógicos sobre el área de trabajo.
  - TODA apertura y TODO cambio de tamaño colocan la ventana con ese ancla (centro horizontal + borde inferior), con clamp dentro del área de trabajo.
    El drawer crece hacia arriba.
  - Una posición arrastrada por el usuario se guarda (ancla en `widget-preferences.json`, clave `coach_float_anchor`) y se respeta si cae dentro de algún monitor.
    Si no, se usa el ancla por defecto.
  - Los movimientos programáticos no sobrescriben el ancla guardada.
  - Comando nuevo `coach_float_set_layout { layout: "bar" | "drawer" | "meeting" }`, con `meeting` = 440×76. `coach_float_set_size {drawer}` queda como envoltura compatible.
  - Hay una variante de apertura sin foco (`.focused(false)` y sin `set_focus()`) para la burbuja.
  - Evidencia: `cargo test --lib coach::float_geometry` → ok.
- **AC-9** — Paso de origen al arranque:
  - `WidgetStartPayload` acepta `trigger?: string` y `meetingName?: string`. `RecordingWidgetListener` los pasa a `handleRecordingStart({ trigger, meetingName })`.
  - Sin ellos el comportamiento es idéntico al de hoy (`'manual'`, sin nombre).
  - Evidencia: `npm run test` con `RecordingWidgetListener.test.tsx` ampliado (payload con trigger → `handleRecordingStart` recibe `{trigger:'meeting_bubble', meetingName}`;
    sin payload → sin argumentos o `'manual'`), y `npx tsc --noEmit` exit 0.
- **AC-10** — UI de la burbuja:
  - `components/meeting-bubble/useMeetingBubble.ts` lee `meeting_bubble_get_state` al montar y escucha `MEETING_BUBBLE_STATE`.
  - `components/meeting-bubble/MeetingBubbleBar.tsx` renderiza:
    - `detected`: "Reunión detectada · <App>" + [Grabar] + X;
    - `recording_confirm`: "Grabando esta reunión · <App>";
    - `ending`: "La reunión terminó · guardando en m:ss" + [Seguir grabando], con cuenta regresiva calculada desde `endsAtMs`.
  - Los botones llaman los comandos de AC-6. La expansión se anima con CSS (keyframes de ancho/opacidad, sin framer-motion).
  - `coach-float/page.tsx` monta la barra en lugar del contenido de la barra compacta cuando el estado ≠ `idle`. Con el drawer cerrado llama
    `coach_float_set_layout {layout:"meeting"}` y vuelve a `bar` al terminar. Con el drawer abierto no cambia el tamaño.
  - El grafo aux sigue limpio.
  - Evidencia: `npm run test` → `components/meeting-bubble/MeetingBubbleBar.test.tsx` ok, y `app/(aux)/layout.test.ts` y los tests existentes del coach-float siguen verdes.
- **AC-11** — Telemetría:
  - `meeting.detected` con payload `app`, `source` (`desktop`|`browser`), `platform`, `bubble` (`offered`|`confirm`|`silent`).
  - `meeting.bubble_action` con payload `action` (`start`|`dismiss`|`timeout`|`keep_recording`|`auto_stop`), `app`, `secs_since_detected`.
  - Status `ok`. Un `auto_stop` que falla va con `error` y el mensaje.
  - Emitidos desde Rust y con las 3 entradas del contrato.
  - Evidencia: `node scripts/lint-telemetry.js` → `OK (40 eventos, 12 legacy)`.
- **AC-12** — Detector viejo intacto:
  - `git diff <base_commit> -- frontend/src-tauri/src/meeting_detector frontend/src-tauri/src/scheduled_recording` vacío.
  - `cargo test --lib meeting_detector` sigue ok (12 tests, `kill_switch_is_on` incluido).
- **AC-13** — Docs:
  - `docs/REGLAS_AUDIO_GRABACION.md` tiene una sección nueva "Burbuja de reunión (mic en uso)" con la señal, la allow-list, la autoexclusión por nombre, la liveness,
    los tiempos (2 lecturas, 30 s, 3 s, 60 s), el `owned` por trigger, el kill-switch y por qué NO se reusa `ProcessMonitor`.
  - `docs/UI_REGLAS.md` documenta el ancla abajo-centro, la expansión hacia arriba, la apertura sin foco y el layout `meeting`.
  - `CLAUDE.md` menciona el módulo `meeting_bubble/` en la tabla de módulos y una línea de reglas.
  - Evidencia: `rg -n "meeting_bubble|Burbuja de reunión" docs/REGLAS_AUDIO_GRABACION.md docs/UI_REGLAS.md CLAUDE.md` con hits en los tres.
- **AC-14** — E2E: Julio corre `manual[2]` (Windows, MSIX) y `manual[3]` (macOS) de `verify.md` y observa lo descrito.
- **AC-15** — Deuda de tipos saldada (agregado 2026-10-06; decisión de Julio tras la corrida `wf_d0b55566-ee9`):
  - `npx tsc --noEmit` sale con exit 0 en todo el proyecto. En la base había 34 errores, todos en `*.test.ts(x)`; la lista exacta está en `plan.md` § Parte 0.
  - Solo cambian los 8 archivos de test listados: ni código de producción ni aserciones debilitadas, y `npm run test` conserva el mismo número de tests verdes.
  - Evidencia: `cd /c/maity_burbuja/frontend && npx tsc --noEmit` → exit 0, sin salida. `npm run test` → 0 failed, con ≥ 606 tests. En
    `git diff -- '*.test.ts' '*.test.tsx'` ningún `expect(` borrado o relajado.

## Qué NO hacer
- **No reactivar ni editar `meeting_detector/`**, ni bajar `DETECTOR_KILL_SWITCH`. No reusar `ProcessMonitor` para la señal: "proceso abierto" es justo el bug.
- No detectar por subcadenas genéricas (`contains("zoom")`). Para exes se usa nombre de archivo exacto y para macOS prefijo de bundle id con punto.
  Los títulos solo valen como confirmación para navegadores, nunca solos.
- No emitir `MEETING_BUBBLE_STATE` en broadcast (`app.emit`): solo `emit_to("coach-float", …)`. El precedente es un broadcast que inició 5 grabaciones.
- No arrancar la grabación desde Rust en la burbuja. Se pide a main por `WIDGET_REQUEST_START_RECORDING`, igual que el coach-float, para pasar por
  `useRecordingStart` (motor listo, modo, gates).
- No auto-detener grabaciones que la burbuja no arrancó (jornada, tray, manual). Ante la duda, `owned=false`.
- No crear una ventana nueva ni revivir `recording-widget`. No usar `setSize`/`setPosition` desde JS: no hay permiso ACL y va por comando Rust.
- No llamar `set_focus()` en la ruta de la burbuja.
- No meter supabase, platformLogger, sonner, contexts ni framer-motion en el grafo del coach-float. La telemetría de la burbuja sale de Rust.
- No activar features `am`/`private`/`full` de `cidre`.
- No cambiar `MIN_SEGMENT_WORDS`, la cola del lote ni `trigger_kind`: el trigger nuevo no empieza con `scheduler`.
- No `git push`: lo hace Julio.
