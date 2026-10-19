# Nube, cuentas y sincronización: Supabase, roles, sync queue, análisis V4

> Extraído de CLAUDE.md (sep-2026) para adelgazar el contexto. **Leer la sección correspondiente ANTES de tocar el cliente Supabase, roles, sync queue, la lista de conversaciones o el análisis V4** — cada bloque documenta un bug real de producción y decisiones que NO deben revertirse.

## Cliente Supabase: el default es `public`, y todo call site dice su schema (ago-2026)

`frontend/src/lib/supabase.ts` crea el cliente con **`db: { schema: 'public' }`**. Antes era `'maity'` (desde `230b807`, feb-2026) y eso puso **5 RPC del desktop en 403** cuando el hardening de la DB (issue web #143) cerró el schema `maity` a los roles de cliente: `authenticated` solo puede ejecutar `maity.submit_chat_bug_report`. Issue #70.

**Lo grave no fue el 403, fue que ninguno se vio.** `insert_platform_log` tenía un `catch {}` vacío que ni siquiera inspeccionaba `.error`; `calculate_user_streak`/`get_my_xp_summary` caían a **cero** (indistinguible de cuenta nueva); `insert_user_feedback` solo hacía `console.warn`; y `get_user_role` devolvía `null` → el heurístico por dominio de email, o sea **un `manager` fuera de `@asertio.mx`/`@maity.cloud` se degradaba a `user` en silencio**. Meses en producción sin una sola señal.

Reglas, todas deliberadas:

- **`public` es el perímetro mediado.** Los clientes entran por wrappers `public.*` (SECURITY DEFINER); ahí vive la autorización. `calculate_user_streak` es el caso testigo: **nunca** se va a conceder `maity.calculate_user_streak` a `authenticated`, porque el gate está en el wrapper `public` (migración `20260814000000` de la web) — la interna la llaman el dashboard de equipo, el leaderboard y `award_xp_for_session` sobre ids de OTROS usuarios vía `LATERAL`, y un gate adentro rompería al manager.
- **Las TABLAS de `maity` no se tocaron** — siguen accesibles vía RLS y se piden con **`.schema('maity')` explícito**. Nunca por el default. Los 16 `.from()` que dependían de él (conversaciones, `users` de `AuthContext`, `form_responses`, diagnostics) ya están explícitos.
- **Dos guardias, porque los dos modos de falla no son simétricos.** Un `.rpc()` mal ruteado da **403 silencioso**; un `.from()` mal ruteado da `PGRST205`, que es ruidoso. La regla `no-restricted-syntax` de `frontend/.eslintrc.json` cubre `.rpc()` pelón (error, con el fix en el mensaje); el test `frontend/src/lib/supabase.test.ts` cubre **además** `.from()`, parseando todo `src/` con el TS Compiler API (mismo patrón que `app/layout.test.ts`) y verificando que el default del cliente siga siendo `public`. Ambos se verificaron rompiéndolos a propósito.
- **`src/shared/maity-shared/**` está exento del lint**: es el árbol copiado zero-drift de `Sixale730/maity` y sus `.rpc()` pelones son correctos ahora que el default es `public`. Su `api/client/supabase.ts` era un Proxy que forzaba `.schema('public')`; quedó en no-op y se adelgazó a un **re-export**. El archivo se conserva (es el seam de import del árbol copiado), la lógica no.
- **El mock de tests `src/test/mocks/supabase.ts` es schema-aware.** Su `.schema()` era `vi.fn(function () { return this })` — un passthrough que tiraba el schema pedido, así que **ningún test podía detectar una regresión de ruteo**. Hoy `.schema(x)` devuelve una superficie nueva y registra cada llamada (`schemaCalls`, `schemaOf(name)`). No volver a "simplificarlo".
- **Realtime es independiente**: `GlobalConversationNotifier.tsx` hardcodea `schema: 'maity'` en el filtro `postgres_changes`. Realtime no lee `db.schema` — está bien así, no tocarlo.

## Nada de `await` de supabase-js dentro de `onAuthStateChange` (sep-2026, incidente del piloto 0.2.59)

**Síntoma:** ~1 h después de arrancar la app, TODO lo que pasa por supabase-js en el webview se queda colgado para siempre: la lista de conversaciones no refresca, el detalle de una grabación se queda en "Analizando con Maity…" (el swap local→nube nunca resuelve), Realtime cierra al expirar el JWT y no se resuscribe, y el `setSession` del evento `cloud-session-refreshed` tampoco entra. Cerrar y abrir lo "arregla". Rust no se entera (sesión propia): los jobs de sync y el finalize siguen funcionando, así que el análisis SÍ existe en la nube — la UI es la que no lo ve. Fue así desde `3fbbc91` (feb-2026); es la causa del "bug intermitente" que motivó el watchdog de `useConversationLive` y, muy probablemente, del "Sincronizando… por horas" que llevó a portar el worker de sync a Rust.

**Causa:** `AuthContext` hacía `await fetchOrCreateMaityUser(...)` (consulta a `maity.users`) DENTRO del callback de `supabase.auth.onAuthStateChange`. auth-js (2.93) ejecuta los callbacks **dentro de su lock de sesión** (`navigator.locks`) mientras procesa `TOKEN_REFRESHED`/`SIGNED_IN` (`_autoRefreshTokenTick → _acquireLock → _callRefreshToken → _notifyAllSubscribers`, que espera a cada callback). La consulta pasa por `_getAccessToken → getSession() → _acquireLock`, cuya rama re-entrante se encola detrás de `pendingInLock[last]`… que es el propio holder. Espera circular y sin timeout (la rama re-entrante ignora `lockAcquireTimeout`). Es el footgun documentado por Supabase en la referencia de `onAuthStateChange`.

**Firma en el log local** (`%LOCALAPPDATA%\Maity\logs\maity.<fecha>.log`): `[auth_context] fetchOrCreateMaityUser start` **sin** su `ok` justo en el primer refresh horario (≈58 min tras arrancar); después ningún `getOmiConversations ok`, `local_to_cloud_swap_start` sin `ok/error`, `realtime_subscribe_status CLOSED` + `realtime_reconnect_scheduled` sin `SUBSCRIBED`. En los auth logs de Supabase, desde ese momento solo refresca Rust (`cloud_sync: refrescando sesión`).

Reglas:

- **El callback de `onAuthStateChange` es síncrono y no hace `await` de nada de supabase-js.** El trabajo que necesita la librería se difiere con `setTimeout(() => { void fn() }, 0)` (corre cuando auth-js ya soltó el lock). Guard: regla `no-restricted-syntax` en `frontend/.eslintrc.json` (`CallExpression[callee.property.name='onAuthStateChange'] AwaitExpression`), que corre dentro de `next build`.
- **`fetchRow()` va acotado con `withTimeout` (30 s).** Si alguien reintroduce el `await`, el cuelgue infinito se vuelve `fetchOrCreateMaityUser exception` a los 30 s, el callback termina y auth-js suelta el lock (la sesión ya quedó guardada antes del notify). No quitarlo "porque ya no hace falta".
- **Reproducir en 2 s, sin esperar una hora:** DevTools → `await window.__pollDebug.forceTokenRefresh()` (`supabase.auth.refreshSession()`, mismo camino que el refresh horario). Con el bug la promesa nunca resuelve; con el fix resuelve y el log muestra `fetchOrCreateMaityUser start` → `ok`.
- Los demás `await fetchOrCreateMaityUser(...)` (`exchangePkceCode`, `handleDeepLinkCallback`) corren FUERA del callback, después de que `exchangeCodeForSession`/`setSession` resolvieron → no aplican.

## Todo logout pasa por AuthContext.signOut (sep-2026, #83)

**Síntoma:** el botón "Cerrar sesión" del sidebar del chat (`shared/components/shell-v5/SidebarFooterV5.tsx`) llamaba al signOut de supabase-js directo: se saltaba `logout_cleanup` y `cloud_sync_clear_session`, así que una grabación activa perdía el segmento (terminaba `Failed` por falta de `current_user_id` en Rust) y el sync headless seguía con el token de la cuenta que se iba.

- **Regla:** todo botón de logout usa `useAuth().signOut()`. Solo `contexts/AuthContext.tsx` llama al signOut de supabase-js, y lo hace DESPUÉS de `logout_cleanup` (detiene y guarda la grabación) y `cloud_sync_clear_session`.
- **Guard:** `frontend/src/contexts/authSignOut.fitness.test.ts` recorre `src/` (sin comentarios, excluye tests, `shared/maity-shared/` y `test/mocks/`) y falla ante cualquier `.auth.signOut(` fuera de `AuthContext`.
- **`signOut` es re-entrante:** si ya hay un logout en curso devuelve ese mismo promise (un doble clic no lanza dos `logout_cleanup`). El guard va ANTES de `isSigningOut.current = true`.
- **`shell-v5` es una adaptación desktop:** la web lo borró (`Sixale730/maity b0f8de1e`); la copia de aquí es un fork, no re-sincronizarlo desde la web.

### Recargar el webview NO suelta al usuario en Rust (#83, AC-18)

**Síntoma:** Rust sobrevive a una recarga del webview (F5, `ChunkErrorRecovery`, `ErrorBoundary`, HMR), pero el webview vuelve a montar con `maityUser = null` mientras `getSession` restaura la sesión. Antes, el efecto de sincronización de `AuthContext` llamaba `clear_current_user` + `cloud_sync_clear_session` en ESE primer render: Rust se quedaba sin `current_user_id`, la jornada veía `has_session == false`, el STT se descargaba, y un segmento que se cerrara en el hueco terminaba `Failed` ("sin usuario logueado").

**Regla — `shouldReleaseRustUser(prevId, nextId, authReady)`** (`frontend/src/lib/authRelease.ts:23-31`, función pura sin imports de React/Tauri/supabase, testeada en `authRelease.test.ts`):
- `nextId` presente → nunca soltar (hay usuario; el efecto hace `set_current_user`).
- `prevId` presente y `nextId` ausente → sí soltar (transición real Some→None: logout o sesión perdida).
- Ninguno de los dos (arranque/recarga sin usuario aún) → solo si `authReady` ya es `true`.

`authReady` (`AuthContext.tsx:139`) es `!isLoading && !user && !bootSessionUncertainRef.current`: se mira `user`, no `session`, porque una `fetchOrCreateMaityUser` que falla con sesión viva (recargar sin red) sigue siendo la misma cuenta. `bootSessionUncertainRef` lo marca `isBootSessionUncertain` (`authRelease.ts:44-51`) cuando el arranque sin sesión pudo ser por red caída (error reintentable u offline) — ese caso tampoco suelta, porque la misma cuenta vuelve en cuanto hay red.

El efecto que consume la regla vive en `AuthContext.tsx:148-183`.

### Sesión perdida a media grabación (#83, AC-19 / S5)

**Qué cuenta como pérdida real** (`frontend/src/lib/authSessionLost.ts`), nunca la red caída:
- `webview_signed_out`: `SIGNED_OUT` espontáneo de supabase-js con la app viva (refresh rechazado, sesión revocada) y SIN que el usuario esté cerrando sesión (`signedOutSessionLostSource`, `authSessionLost.ts:21-29`).
- `boot_no_session`: arranque sin sesión cuyo `getSession` NO falló por red (`shouldReportBootNoSession`, `authSessionLost.ts:32-41`); Rust exige además una marca de último login (`should_emit_session_lost`, `logging/telemetry/auth.rs:104-111`: sin marca no emite — primer arranque o el anterior cerró sesión limpio).
- Un autostart antes de que suba el Wi-Fi con el token vencido da `session: null` con error reintentable y NO cuenta.

**Orden** (`AuthContext.tsx:553-565`, dentro del listener de `onAuthStateChange`, que es síncrono):
1. `sessionLostCleanupRef.current` se asigna SÍNCRONAMENTE con una `Promise` (antes de que el `setMaityUser(null)` de más abajo dispare el efecto de liberación), para que ese efecto la vea y espere.
2. Dentro de un `setTimeout(…, 0)` (fuera del lock de auth-js): `telemetry_auth_session_lost` (captura `recording_was_active` ANTES del stop) y, encadenado, `session_lost_cleanup` (comando Rust, `lib.rs:223-244`).
3. `session_lost_cleanup` envuelve `graceful_shutdown_before_exit` con timeout de 30 s (best-effort, nunca falla) y detiene/guarda la grabación activa mientras `current_user_id` sigue vivo; pone un hold `SessionEnd` a la jornada que libera `clear_current_user` o un `set_current_user` de re-login.
4. El efecto de liberación (`AuthContext.tsx:162-182`) espera esa promesa antes de llamar `clear_current_user` + `cloud_sync_clear_session`; si el usuario volvió a entrar mientras se guardaba (carrera), NO lo suelta.

**Tests:** `authRelease.test.ts` (6 casos), `authSessionLost.test.ts` (4 casos), `logging/telemetry/auth.rs` (`:278-330`). **AC-20 de #83** (repro con `__pollDebug.forceTokenRefresh()`) sigue **manual**, no automatizado.

## Sistema de Roles: `admin` / `manager` / `user`, siempre desde la DB (ago-2026)

El rol lo decide **la base de datos**, nunca el dominio del correo. `lib/roles.ts` → `getUserRoleFromRPC()` llama a `public.get_user_role` (wrapper SECURITY DEFINER; la version `maity.*` no esta concedida a `authenticated`). El enum en la DB es exactamente `admin|manager|user` y el trigger `maity_users_ensure_role` le pone `'user'` a toda alta nueva, asi que **un NULL de esa RPC ya es una anomalia real**, no el caso normal.

**`useUserRole` es fail-closed (issue #68).** Hasta ago-2026 hacia `rpcRole ?? getUserRoleFromEmail(email)`, o sea que **cualquier** fallo de la RPC repartia UI de admin a `@asertio.mx`/`@maity.cloud` y degradaba en silencio a todos los demas. No era teorico: #70 dejo esa misma RPC en 403 desde el 13-ago 05:00 UTC, asi que el fallback fue el **camino principal** de todo el desktop, no la excepcion.

Reglas, todas deliberadas:

- **`ADMIN_DOMAINS` y `getUserRoleFromEmail` se eliminaron por completo**, no se "invirtieron a `user`". Contrastado contra produccion, el heuristico estaba mal para **8 de 249 usuarios**: 2 admins y 4 managers de dominio externo (los degradaba a `user`) y 2 cuentas internas que NO son admin (les regalaba `admin`). Hay un test que falla si alguien vuelve a exportarlos.
- **`role` es `UserRole | null`**: `null` = **desconocido**, jamas "es user". `roleKnown` los distingue. `isAdmin` es `false` mientras carga **y** si la RPC falla. El intercambio es a proposito: un fallo ahora **esconde** UI de admin en vez de regalarla.
- **`ConfigContext` NO actua con el rol desconocido.** Su migracion a Parakeet **persiste** (`invoke('api_save_transcript_config')`), asi que forzar sin saber el rol le pisaria la configuracion a un admin de forma permanente. La rama de estado estable esta gateada con `roleKnown && !isAdmin`; la migracion one-time no depende del rol y corre igual.
- **El reset de pestaña en `settings/page.tsx` va gateado con `!roleLoading`** — si no, un admin que entre por deep-link a una pestaña de admin sale expulsado a General antes de que resuelva la RPC.
- **Los fallos se loguean con `fileLogger`, no con `platformLogger`**: este ultimo es *el mismo* una RPC de Supabase, asi que si `get_user_role` falla por sesion/RLS/403, `insert_platform_log` falla por lo mismo y la señal se pierde justo cuando importa.
- **Dedupe de la RPC in-flight** en `useUserRole` (llaveado por email): hay tres consumidores y cada uno monta su propio efecto. Colapsa llamadas concurrentes, **no** cachea el resultado — un fallo transitorio no debe quedar pegado toda la sesion.

**Alcance: visibilidad de UI, no acceso a datos.** Del lado servidor manda RLS. Consumidores reales: `settings/page.tsx` (pestañas Transcripcion/Resumen/Pipeline + badge Admin + boton de preview), `components/transcript/TranscriptSettings.tsx` (opcion Canary) y `contexts/ConfigContext.tsx`. La ruta `app/dev/dashboard-v1/page.tsx` **no tiene guard propio**: el gate vive solo en el boton que enlaza.

**El Sidebar NO filtra nada por rol.** `components/Sidebar/index.tsx` no importa `useUserRole` ni `roles.ts`; pinta Inicio/Conversaciones/Notas/Tareas/Chat para todos, y Gamificacion ni siquiera aparece ahi (vive embebida en `app/page.tsx`).

Archivos: `lib/roles.ts`, `hooks/useUserRole.ts`, `settings/page.tsx`, `components/transcript/TranscriptSettings.tsx`, `ConfigContext.tsx`. Pendiente: espejar el arreglo en el repo movil (mismo bug con la misma lista de dominios).

**Codigo muerto eliminado en el mismo cambio:** `AuthContext` insertaba en `maity.users` desde el cliente. Esa tabla **no tiene ninguna policy de INSERT** (verificado: 3 de SELECT y 1 de UPDATE), asi que siempre fallaba con `42501` — el alta funciona por el trigger `on_auth_user_created`, no por ese insert. Con el se fue `TRUSTED_DOMAINS`, una **tercera** copia de la lista de dominios que decidia `ACTIVE` vs `PENDING_APPROVAL`, y la rama de refetch tras `23505`, que solo existia para una carrera de ese insert imposible. La rama `PGRST116` pasa a reintento acotado (3 intentos, 300/600/1200 ms): si la fila no esta, solo puede ser timing del trigger.

## La cola de sync se PODA vaciando `payload`, jamás borrando filas completadas (sep-2026, #26 de la auditoría)

Cada job completado conservaba su `payload` para siempre (`save_conversation` lleva el `transcript_text`, `save_transcript_segments` todos los segmentos: 36 % de la DB de desarrollo, 50-100 MB/año en jornada). Hoy `database/maintenance.rs` (tarea propia, molde `audio_retention.rs`: 120 s de retraso y luego cada 24 h) llama a `SyncQueueRepository::trim_completed_payloads(pool, 7)`, que hace `UPDATE … SET payload='{}'` sobre los `completed` con `completed_at` ≥ 7 días. **La auditoría proponía llamar a `cleanup_old_completed(7)`, que era un `DELETE`, y eso habría roto tres cosas**: (1) el barrido de audio de #27 exige un `finalize_conversation` completado de ≥ `audio_retention_days` (default 30) → sin la fila, cero candidatas para siempre; (2) `api_get_meetings_overview` deriva `sync_state` del `MAX(status)` y el badge "Cuota agotada" del `result_data` del finalize completado; (3) un `finalize` diferido por cuota (`defer_job`, semanas en el piloto Dingler) necesita el `result_data` de su padre — con la FK `ON DELETE SET NULL`, borrar al padre lo vuelve "listo" sin `conversation_id` → `validation:` permanente y esa conversación no se finaliza nunca. Por eso `cleanup_old_completed` se BORRÓ (era código muerto y una trampa). Un job completado nunca se re-ejecuta, así que los 7 días son ventana forense, no funcional; el `result_data` (chico) se conserva. Ni en el `block_on` de `reset_stale_jobs` del arranque (hilo principal) ni en el tick del worker (se gatea por sesión y esto no necesita usuario). SQLite reutiliza las páginas liberadas: el archivo deja de crecer, no se encoge; los backups con `VACUUM INTO` sí. Tests: `trim_*` en `sync_queue.rs` (incluido el que un `DELETE` reprobaría) y `la_poda_de_payloads_no_borra_lo_que_lee_la_lista` en `meetings_overview.rs`.

## La lista de conversaciones va PROYECTADA, no `select('*')` (sep-2026, #05 de la auditoría)

`getOmiConversations` traía `transcript_text` + `communication_feedback` + `communication_feedback_v4` + `meeting_minutes_data` de TODAS las conversaciones, sin `limit`: 3 MB por fetch en p95, 6-9 MB de heap retenidos toda la sesión y ~180 MB/día de red. Medido en producción: fila promedio **8.5 KB**, máx 99 KB, hasta **578 filas** en un usuario, y esos cuatro campos son ~10.3 de los 15 MB de la tabla. Piezas, todas deliberadas:
1. **`LIST_COLUMNS` es una lista explícita de columnas + escalares del JSONB** con la sintaxis de PostgREST (`alias:columna->>clave`). Los pesados NO viajan: en su lugar van `v4_status`, `v4_calidad_global`, `v4_resumen_puntuacion`, `v4_insumo_nivel`, `v1_overall_score` y `minuta_titulo` (juntos ~1.2 KB en una fila analizada). `action_items` **sí se queda entero** — 141 B de media, sale más caro un fetch aparte. `idempotency_key` y `started_at` son **obligatorios**: sin ellos `mergeConversations` no casa la fila local con la de la nube y se duplican conversaciones. Hay un test (`conversations.service.test.ts`) que falla si alguien vuelve a `select('*')`.
2. **La fila proyectada se marca con `_projection: 'list'`** y trae los derivados `_listAnalysis` / `_listHasMinuta` / `_listCommScore`, campos aditivos al estilo de `_syncState` (el spread de `mergeConversations` los propaga solo). **`getCommScore` y `derivePhase` ramifican por `_projection` ANTES de mirar los JSONB.** El de `derivePhase` no es cosmético: sin él una fila legacy proyectada devuelve `'stalled'`, y eso dispara `reanalyzeConversation` → **quema cuota del usuario**.
3. **`isFullAnalysis` se aproxima con tres señales** (`calidad_global` presente, `resumen.puntuacion_global` presente, o `analysis_status === 'completed'`) porque el predicado real es "existe la clave", y pedir la clave traería justo el peso que se quiere evitar. Medido contra producción: **0 filas de 1,893** quedan fuera. La sonda de minuta `meeting_minutes_data->meta->>titulo` detecta 709 de 712, y las 3 que no son `{"error": "..."}` sin minuta — o sea es **más correcta** que el `!!meeting_minutes_data` anterior, que les pintaba un badge que prometía algo inexistente.
4. **Tope de 200 filas + "Cargar más"** (`LIST_DEFAULT_LIMIT`), sin cursor: un cursor por `updated_at` sobre una lista ordenada por `created_at` no es estable, y refetchear 200 filas ligeras en una acción explícita del usuario es más barato que `useInfiniteQuery`. El `limit` entra en la queryKey → **`['omi-conversations', userId, { limit }]`, de TRES elementos**. `/notes` y `/tasks` deben usar esa misma key con `{ limit: LIST_DEFAULT_LIMIT }` o crean una caché paralela con el mismo contenido; y todo lector que use `getQueryState` necesita la key exacta (a diferencia de `invalidateQueries`, que matchea por prefijo).
5. **El Sidebar ya NO consulta conversaciones.** Estaba montado en toda la app, así que su observer nunca quedaba inactivo: `gcTime` no corría jamás y cada invalidación se volvía un fetch real estuviera el usuario donde estuviera — todo para alimentar un filtro de búsqueda **inerte** desde que se quitó el input. No reintroducir un `useQuery` ahí: si vuelve la búsqueda, que lea la caché existente.
6. **`GlobalConversationNotifier` parchea la fila, no invalida la lista.** El backend escribe un heartbeat en `updated_at` cada 30 s mientras `analysis_status='processing'`; antes cada uno disparaba un `select('*')` completo. Hoy compara contra la caché **antes** de escribir (si se compara dentro del updater de `setQueriesData` y se devuelve `prev`, TanStack despacha igual el evento `updated` y el observer del QueryCache vuelve a iterar las N filas). Solo una fila ausente de la caché justifica un `invalidateQueries`, y va throttleado a 1 cada 30 s. El **detalle** sí se sigue invalidando siempre.
7. **El `refetchInterval` de 15 s ahora cuelga de `derivePhase`, no de `analysis_status == null`.** El 43 % de las filas de producción (813 de 1,893) tiene ese campo en `null`, así que el predicado viejo dejaba el poll encendido **permanentemente** en cualquier cuenta real, no "a veces".
8. **Gamificación tiene su propia key** (`['omi-conversations-analysis', userId]` + `getOmiConversationsForAnalysis`, `staleTime` 10 min). Es el único consumidor que necesita los JSONB de análisis **completos** y de las filas **más viejas** (`useProgressChartsData` lee `communication_feedback.radiografia.*` y filtra por `overall_score != null`), así que ni tolera la proyección ni un tope por recencia. Si se le devuelve a la key compartida, se le vacían el radar y las gráficas **en silencio**.

Pendiente anotado: `sync-status-changed` sigue invalidando `['omi-conversations']` por prefijo en **cada** transición de job del worker de sync (~12 por grabación), y Realtime sigue empujando la fila COMPLETA por el WebSocket en cada heartbeat — esto último no se arregla desde el cliente (haría falta una column list en la `PUBLICATION`).

## Rúbrica 6.x del V4 en el desktop (ago-2026, #72-#74)

La web cambió el contrato del JSONB `communication_feedback_v4` el 21-ago-2026 (Sixale730/maity #142/#147). Reglas espejo, todas deliberadas:
1. **"Tiene análisis" = `isFullAnalysis(v4)`, nunca truthiness.** El marcador skipped (`{status:'skipped', reason, user_words, min_required, speakers, metrics}`) es un objeto truthy: con `v4 &&` una grabación omitida lucía el badge "Análisis" en la lista y dejaba `isAnalyzing` pegado en `app/conversations/page.tsx`. Skipped es terminal (`derivePhase`). Los fallos de proveedor NO usan el marcador: escriben `null` + `analysis_status='failed'`.
2. **La tarjeta skipped ramifica por `reason` y no inventa cifras** (`AnalysisSkippedCard`): `insufficient_user_words` ("no dijiste `min_required` palabras", sin default — el `?? 15` viejo estaba obsoleto, el umbral es 100) vs `no_evaluable_speech` (#147: "grabaste 60 min pero en ningún tramo de 5 min hubo conversación continua" — el bloque de jornada; en el piloto fue ~1 de cada 4 grabaciones). Reason desconocido → texto genérico. Ninguno consume cuota; la minuta sí se genera.
3. **Todo agregado de puntajes pasa por `utils/scoring.ts::getCommScore`**, que devuelve `null` para skipped Y para `calidad_insumo.nivel === 'baja'` (`isLowConfidenceV4`: ruido transcrito o atribución de hablantes adivinada). Mismo predicado que `maity.team_conversation_scores` y `getNormalizedScores` de la web; NULL-safe para filas anteriores a #147. El detalle sí muestra el puntaje `baja`, con aviso ámbar (`InputQualityNotice`, leído del raw con `readCalidadInsumo` — el adapter no conserva `calidad_insumo`).
4. **Un componente `null` o listado en `dimensiones_no_aplica` NUNCA se pinta como 0.** `dashboard-v1/adapter.ts` lo traduce a `calidad_global.no_aplica` (fuentes, en orden: `dimensiones_no_aplica` → `recording_mode==='presentation'` para filas pre ago-2026 → `componentes[k] === null`), `RadarCalidad` omite el eje y `TuRadarCard` explica la nota. `componentes` sigue numérico (0) para no romper KPI/Hallazgos. Tests: `adapter.test.ts`, `scoring.test.ts`, `AnalysisSkippedCard.test.tsx`, `InputQualityNotice.test.tsx`.
5. `getOmiStats`/`OmiStats` se borraron: leían `resumen.puntuacion_global` y dimensiones (`emociones`, `formalidad`, `muletillas`) que 6.x no escribe. `DashboardV1Preview.tsx` (ruta admin `/dev/dashboard-v1`) sigue con niveles viejos a propósito: es fixture, no contrato.

## Recuperar el análisis de una conversación en `quota_skipped` (ago-2026)

Desde el issue web #138, `quota_skipped` **dejó de ser un estado sin salida**: tras un upgrade el dueño puede recuperar el V4 desde el detalle de la conversación (botón "Analizar ahora" junto a "Ver planes").

Camino: `ConversationDetail.tsx` → `retryAnalysisCloud` (`conversations.service.ts`) → comando `retry_analysis_cloud` (`src-tauri/src/api/retry_analysis.rs`) → `POST /api/conversations { action: 'retry_analysis', conversation_id }`.

- **NO colgar este botón de `reanalyzeMutation` / `reanalyzeConversation`.** Ese camino llama a `action: 'finalize'`, que re-despacha **también la minuta** (pisando una que el usuario pudo regenerar a mano) y no pasa por `decideRetryPlan`, la política del servidor que decide qué despachar y **cobra la unidad** al recuperar desde `quota_skipped`. Por eso son dos mutaciones separadas.
- **El botón se pinta siempre y el 403 se maneja** — no se consulta la cuota antes. Contrato del endpoint: **202** `{status:'processing'}` (despachado, cobra 1 unidad, solo `communication`), **403** `QUOTA_EXCEEDED` si el plan sigue agotado, **200** `{skipped:"not retryable from status=..."}` si la fila ya está `completed`/`skipped`.
- **`quota_skipped` sigue siendo terminal en `derivePhase`** y `AnalysisStatusBanner` lo sigue silenciando — es el estado de reposo correcto. Lo que reanuda el polling es el `onMutate` que escribe `analysis_status:'processing'` optimistamente en la caché: `refetchInterval` de `useConversationLive` es una **función**, TanStack la re-evalúa tras cada escritura y un row no-terminal devuelve el piso de 3 s. Si el retry termina en 403, el refetch devuelve la fila a `quota_skipped` y el polling se apaga solo.
- **El 403 de cuota se detecta por el campo `error`, no `code`.** `ApiError.send()` de la web responde `{ error: 'QUOTA_EXCEEDED', message, details }`; hasta ago-2026 `finalize.rs` leía `code` (inexistente) y clasificaba TODO 403 de cuota como problema de ownership → el usuario veía "No tienes permiso para analizar esta conversación". El parseo vive ahora en un único helper `api::finalize::parse_quota_403` (con tests), compartido por `finalize.rs` y `retry_analysis.rs`; debe seguir devolviendo el payload con prefijo `quota:` porque es el contrato que leen `parseQuotaError` (`lib/quotaErrors.ts`) y `quota_period` (`cloud_sync/worker.rs`).

## Verificación de email (signup desktop) — flujo cross-app

El signup con email/password (`signUpWithEmail`, `AuthContext.tsx`) manda `emailRedirectTo: 'https://www.maity.cloud/auth/confirm'`. El correo (armado por el Send Email Hook del repo web) trae un link a esa página con `?token_hash=...&type=signup` — **sin pasar por `/auth/v1/verify` de GoTrue** (issues web Sixale730/maity#135/#136). La página intenta abrir `maity://auth/confirm?token_hash=...&type=signup`:

- **Con app instalada**: el deep link llega a `handleDeepLinkCallback` (`AuthContext.tsx`), que hace `supabase.auth.verifyOtp({ token_hash, type: 'signup' })` → confirma la cuenta Y deja la sesión en el desktop. Cold start cubierto con `getCurrent()` del plugin deep-link al montar (single-instance solo reenvía a instancias ya vivas). El canal Store requiere el protocolo declarado en `frontend/Package.appxmanifest` (`<uap:Protocol Name="maity"/>` — bajo MSIX el `register()` en runtime queda virtualizado y no crea la asociación). El mismo handler procesa el **fallback del OAuth social** `maity://auth/callback` (cuando `start_oauth_server` no pudo hacer `bind` — p. ej. sandbox de App Store, que exige `com.apple.security.network.server` en `entitlements-appstore.plist`, #76): acepta `?code=` (PKCE, canjeado con `exchangeCodeForSession` — aquí SÍ es canjeable porque el `code_verifier` vive en este webview) y `?error=`. Los tokens del fragment legacy se rechazan; reiniciar el login desde Maity. Parsers puros con tests en `lib/authCallbackUrl.ts`. En macOS `register("maity")` no se llama (devuelve "unsupported platform"; el esquema va por `CFBundleURLTypes`) — #78.
- **Sin app (celular/otra PC)**: la página hace el `verifyOtp` en el navegador (fallback tras ~2.5 s sin blur) y muestra "cuenta verificada"; el desktop entra solo por el poll de `useAwaitEmailConfirmation.ts` (device-flow, issue #58).

Reglas: NO cambiar `emailRedirectTo` a localhost/deep-link (el correo se abre "casi siempre en el celular"); el token es de un solo uso — si `verifyOtp` falla pero ya hay sesión (el poll o la web ganaron la carrera), se ignora en silencio. El flujo PKCE `?code=` NUNCA es canjeable fuera del webview que inició el signup (el `code_verifier` vive ahí) — no intentar `exchangeCodeForSession` en otra superficie.

## Handoff de Pagos

- El desktop no tiene Stripe directamente; al elegir Pro, `useCreateCheckoutSession` construye la URL `https://www.maity.cloud/auth/handoff#access_token=...&next=/billing/plans?checkout=pro`
- `openExternalUrl` (via `lib/planLinks.ts`) abre el navegador externo del SO via `invoke('open_external_url')`
- Prerequisito: la web debe desplegar `/auth/handoff` (issue Sixale730/maity#133)
- Enterprise/anual → `/agenda` interceptado en router-compat (sin patch adicional)
- **CTA "Ver planes" dentro de la app → ruta interna `/billing/plans`, NO `PRICING_URL`.** `https://www.maity.cloud/pricing` es la landing de anónimos: a un usuario con sesión activa en el navegador lo redirige fuera. Como `layout.tsx` excluye el Sidebar en `/billing/plans`, esa página lleva un botón "Volver" (`router.back()`) que solo se pinta si `window.history.length > 1` — sin él, entrar desde dentro de la app deja al usuario atrapado; con la condición, no aparece un botón muerto en el gate de registro (que entra ahí en frío).

## Deepgram vía Cloudflare Worker Proxy — gotchas

La transcripcion en la nube usa Deepgram a traves de un Cloudflare Worker proxy. **La API key de Deepgram nunca llega al cliente**: el token lo emite Vercel `GET /api/conversations?action=deepgram-token` (JWT de 5 min) y el Worker `maity-deepgram-proxy` es el único que conoce la key.

**Ruta del token (sep-2026, #82)**: antes era `/api/deepgram-token`; la web la retiró para liberar un slot de función de Vercel Hobby y NO mantiene alias. Por el rewrite catch-all de `vercel.json` de la web, la ruta vieja no da 404 sino **200 con el HTML de la SPA** — en un build anterior al fix el fallback de Deepgram falla con `server:Respuesta del servidor inválida`, no con un error claro. La respuesta de la ruta nueva es idéntica (`{ mode: 'proxy', ws_url, config }`, JWT en el query `token` de `ws_url`; 401/429/5xx iguales).

**Config por defecto**: Nova-3, idioma `es-419` (espanol latinoamericano). Persiste en tabla `transcript_settings` de SQLite. Modelos disponibles: `nova-3` (recomendado), `nova-2`, `nova-2-phonecall`, `nova-2-meeting`. Idiomas: `es-419` (LATAM), `es` (Espana), `en`, `multi` (auto-deteccion).

| Archivo | Descripcion |
|---------|-------------|
| `frontend/src/lib/deepgram.ts` | Cliente TS para obtener proxy config de Vercel API |
| `frontend/src/hooks/useRecordingStart.ts` | Obtiene proxy config antes de iniciar grabacion |
| `frontend/src-tauri/src/audio/transcription/deepgram_commands.rs` | Comandos Tauri para proxy config en cache |
| `frontend/src-tauri/src/audio/transcription/deepgram_provider.rs` | Proveedor que conecta via proxy WebSocket |
| `frontend/src-tauri/src/audio/transcription/engine.rs` | Inicializacion del motor de transcripcion |

**Gotchas de seguridad**:
- JWT tiene TTL de 5 minutos, se valida solo al conectar el WebSocket
- Conexiones activas sobreviven mas alla del TTL (validacion solo al inicio)
- Ambas conexiones WS (mic + system) usan el mismo JWT simultaneamente
- Reconexion despues de expirar el JWT (>5 min) fallara gracefully
- Usuario debe estar autenticado con Supabase (login con Google)

## Sin edge functions de Supabase en este repo (ago-2026, #67)

Existían `deepgram-token` y `deepseek-evaluate` en `supabase/functions/`; eran código muerto (cero call sites en desktop/web/móvil, cero tráfico en el gateway) y las versiones desplegadas —subidas por dashboard, divergentes del repo— devolvían la `DEEPGRAM_API_KEY` cruda a cualquier JWT válido. Se borraron del repo y del proyecto `nhlrtflkxoojvhbyocet` (vía Management API con el PAT del `.mcp.json`; el MCP no tiene delete ni secrets), junto con los secrets `DEEPGRAM_API_KEY`/`DEEPSEEK_API_KEY`; la rotación de keys (Deepgram en Worker + móvil, DeepSeek) es housekeeping operativo (runbook en el issue). **No recrear `supabase/` ni re-desplegarlas**: el token de Deepgram lo emite Vercel `GET /api/conversations?action=deepgram-token` (JWT de 5 min) y el Worker `maity-deepgram-proxy` es el único que conoce la key; el análisis va por Vercel `conversations-finalize` (`api/finalize.rs`). Una función Supabase nueva vive en el repo web, con gate server-side (`maity.fn_check_quota`/rol, nunca `users.status`). La regla `no-restricted-syntax` de `frontend/.eslintrc.json` bloquea `supabase.functions.invoke(` en `frontend/src`.


### OAuth PKCE exclusivo (sep-2026)

El callback externo solo entrega un código que el mismo webview canjea con su
verificador PKCE. Se retiraron POST/OPTIONS /auth/tokens, el IPC de tokens pendientes
y el evento auth-tokens-received. Las peticiones a esa ruta dan 404 y no consumen
el callback legítimo. Un callback sin código válido da 400; el navegador no lee
tokens del fragment. Los deep links aceptan solo las rutas exactas auth/callback
y auth/confirm; el fragment nunca establece una sesión. No restaurar el flujo
implícito como fallback: el fallback soportado es maity://auth/callback?code=.

Se conservan verifyOtp para confirmación de correo y CLOUD_SESSION_REFRESHED para
la rotación interna de tokens de Rust. No invalidar sesiones existentes ni borrar
sus credenciales al actualizar. Los logs de entrada omiten URLs y argumentos
completos para no persistir códigos, tokens o token_hash.
