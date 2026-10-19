-- =====================================================================================
-- /piloto-analisis — consultas Q-1…Q11b (Supabase, schema maity). Ejecutar con
-- mcp__supabase__execute_sql pegando el ENCABEZADO + la Q deseada. Las Q que abren su propio
-- `with` (Q4, Q11, Q11b) se encadenan cambiando ese `with` por una coma. Todas leen tablas
-- directo: los RPC de equipo (get_team_engagement_summary, team_conversation_scores,
-- get_form_responses_by_company) son SECURITY DEFINER gateados por auth.uid() y desde
-- execute_sql devuelven {"error":"UNAUTHORIZED"}.
--
-- Parámetros (editar el CTE `p`):
--   company_id   uuid de maity.companies
--   d_from/d_to  ventana por created_at, en hora local (tz)
--   excluir      nombres de pila en minúscula fuera de las métricas de equipo (managers)
--   j_ini/j_fin  jornada de referencia para cobertura (default 09:00–18:00)
--   j_desde/j_hasta  días hábiles que cuentan en el denominador de cobertura
--   feriados     días inhábiles entre j_desde y j_hasta (16-sep, 20-nov…); no hay tabla de feriados
--
-- Antes de editar el CTE, correr Q-1 (sin encabezado): la última corrida registrada en
-- maity.pilot_report_runs dice desde qué periodo y corte seguir. Al publicar, Q10 registra la nueva.
--
-- Reglas que estas queries ya aplican (no relajar):
--   * v4 = analysis_status='completed' con calidad_global y calidad_insumo.nivel <> 'baja'
--     (mismo predicado que getCommScore en frontend/src/features/conversations/utils/scoring.ts).
--   * Una dimensión es NO evaluable si puntaje nulo, nivel 'no evaluable' o está en
--     dimensiones_no_aplica. Q1/Q2b/Q6 devuelven DOS medias: `media_eval` (solo evaluables,
--     va al reporte A) y `media_all` (todo puntaje REAL, va al reporte B). Decisión del
--     usuario 2026-09-07: en B empatía/adaptación se promedian de todos modos, como las demás.
--     GOTCHA verificado 2026-09-07 (Dingler, 84 V4): cuando el modelo NO puede evaluar
--     empatía/adaptación (un solo hablante) el V4 escribe `puntaje: 0` + `nivel: 'no evaluable'`
--     como RELLENO, no como medición (68 de 84 filas, todas exactamente 0). Un avg() ingenuo
--     daba 11/100. Por eso `media_all` excluye `no_evaluable and puntaje = 0`: en la práctica
--     coincide con media_eval y su n (16 de 84); lo que cambia en B es la PRESENTACIÓN (se
--     pinta como las otras cuatro, sin párrafo-excusa), no el número.
--   * Se excluyen conversaciones deleted o discarded.
-- Verificado 2026-08-28 contra producción con Dingler (f983ab57-c097-4637-a5cf-d24ecd6238c7).
-- =====================================================================================

-- ============================ ENCABEZADO (pegar antes de cada Q) ============================
with p as (
  select 'f983ab57-c097-4637-a5cf-d24ecd6238c7'::uuid company_id,
         (timestamp '2026-08-13 00:00' at time zone 'America/Mexico_City') d_from,
         (timestamp '2026-08-28 09:30' at time zone 'America/Mexico_City') d_to,
         'America/Mexico_City' tz,
         array['karen'] excluir,
         time '09:00' j_ini, time '18:00' j_fin,
         date '2026-08-14' j_desde, date '2026-08-27' j_hasta,
         array[]::date[] feriados   -- días inhábiles fuera del denominador de cobertura (p. ej. date '2026-09-16')
),
team as (
  select u.id, u.auth_id, u.email,
         lower(split_part(trim(u.first_name),' ',1)) who,
         initcap(split_part(trim(u.first_name),' ',1)) nombre
  from maity.users u, p
  where u.company_id = p.company_id
    and lower(split_part(trim(u.first_name),' ',1)) <> all (p.excluir)
),
conv as (
  -- Ventana por started_at (cuándo se habló), corte por created_at (qué había subido al corte).
  -- Con created_at en los dos lados, una grabación recuperada días después cae en el periodo
  -- equivocado (2026-09-23: dos del 28-ago subieron el 4-sep y entraban al corte de septiembre).
  -- ended_at: least(finished_at, inicio + duración). finished_at NO es confiable tras un crash:
  -- la recuperación lo sella con la hora de recuperación (María 14-sep, 11 min → +71.6 h), y
  -- con coalesce(finished_at, …) su cobertura salía 25 % en vez de 8 %.
  select c.*, t.who, t.nombre,
         least(coalesce(c.finished_at, 'infinity'::timestamptz),
               c.started_at + make_interval(secs => coalesce(c.duration_seconds,0))) ended_at,
         (c.started_at at time zone p.tz)::date dia
  from maity.omi_conversations c join team t on t.id = c.user_id, p
  where c.started_at >= p.d_from and c.created_at < p.d_to
    and coalesce(c.deleted,false) = false and coalesce(c.discarded,false) = false
),
v4 as (
  select id conv_id, who, nombre, dia, title, communication_feedback_v4 v,
         coalesce((communication_feedback_v4->'calidad_insumo'->>'hablantes_detectados')::int,
                  (communication_feedback_v4->'radiografia'->>'hablantes_detectados')::int, 1) hablantes
  from conv
  where analysis_status = 'completed'
    and communication_feedback_v4 ? 'calidad_global'
    and coalesce(communication_feedback_v4->'calidad_insumo'->>'nivel','alta') <> 'baja'
),
dims as (
  select v.who, v.nombre, v.conv_id, v.hablantes, d.key dim,
         (d.value->>'puntaje')::numeric puntaje, d.value->>'nivel' nivel,
         d.value->>'tu_resultado' tu_resultado, d.value->'hallazgos' hallazgos,
         (d.value->>'puntaje' is null or d.value->>'nivel' = 'no evaluable'
          or coalesce(v.v->'dimensiones_no_aplica','[]'::jsonb) @> to_jsonb(d.key)) no_evaluable
  from v4 v, jsonb_each(v.v->'dimensiones') d
),
minuta as (
  select c.id conv_id, c.who, c.nombre, c.dia, c.duration_seconds, c.meeting_minutes_data m,
         m->'meta'->>'tipo_reunion' tipo, m->'meta'->>'categoria_interlocutor' interlocutor,
         (m->'efectividad'->>'score_global')::numeric efectividad,
         m->'efectividad'->'componentes' componentes,
         coalesce(m->'acciones','[]'::jsonb) acciones, coalesce(m->'decisiones','[]'::jsonb) decisiones,
         coalesce(m->'keywords','[]'::jsonb) keywords, coalesce(m->'meta'->>'titulo', c.title) titulo,
         coalesce(m->'meta'->>'titulo','') ~* 'informal|sin agenda|sin contenido|sin tema|fragment|breve|sin acuerdos|sin objetivo' informal
  from conv c, lateral (select c.meeting_minutes_data m) x
  where c.meeting_minutes_data ? 'meta'
),
fr as (select distinct on (user_id) * from maity.form_responses order by user_id, submitted_at desc)
-- ============================ FIN ENCABEZADO ============================

-- Q-1 · Corridas anteriores de esta empresa (Paso 0; NO lleva el encabezado). La última fila da
--       el periodo y el corte desde donde seguir, las exclusiones y las cifras para comparar.
select r.period_from, r.period_to, (r.data_cutoff at time zone 'America/Mexico_City') corte_cdmx,
       r.manager_label, r.manager_artifact_url, r.internal_artifact_url, r.local_files, r.excluded,
       r.metrics, r.notes
from maity.pilot_report_runs r
where r.company_id = 'f983ab57-c097-4637-a5cf-d24ecd6238c7'
order by r.data_cutoff desc limit 3;

-- Q0 · Roster + actividad + pendientes de backfill (confirmar exclusiones con el usuario)
select t.nombre, t.who, fr.q4 puesto, fr.q17 reto, count(c.id) conv,
       round(coalesce(sum(c.duration_seconds),0)/3600.0,1) horas,
       count(*) filter (where c.analysis_status='completed') completed,
       count(*) filter (where c.analysis_status='skipped') skipped,
       count(*) filter (where c.analysis_status in ('quota_skipped','failed')) pendientes,
       count(*) filter (where c.meeting_minutes_data ? 'meta') minutas,
       max(c.dia) ultima
from team t left join fr on fr.user_id = t.id left join conv c on c.who = t.who
group by 1,2,3,4 order by conv desc;

-- Q1 · Seis competencias del equipo: media_eval (A) y media_all (B), con n y distribución de niveles.
--      Para B usar media_all/n_all y los niveles *_all (por puntaje, no por `nivel`, porque el V4 etiqueta
--      'no evaluable' en vez de un nivel cuando hay un solo hablante).
select dim, count(*) n_total,
       count(*) filter (where not no_evaluable) n_eval, round(avg(puntaje) filter (where not no_evaluable),1) media_eval,
       count(*) filter (where real) n_all, round(avg(puntaje) filter (where real),1) media_all,
       count(*) filter (where real and puntaje < 40) critico_all,
       count(*) filter (where real and puntaje >= 40 and puntaje < 60) desarrollo_all,
       count(*) filter (where real and puntaje >= 60) competente_mas_all,
       count(distinct who) filter (where real) personas
from (select *, (puntaje is not null and not (no_evaluable and puntaje = 0)) real from dims) d
group by dim order by media_all desc;

-- Q1b · "Por qué" del equipo: fortaleza/mejorar más citadas con sus hints + recomendaciones por frecuencia
select 'mejorar' k, v->'calidad_global'->>'mejorar' dim, count(*) n,
       left(string_agg(distinct v->'calidad_global'->>'mejorar_hint', ' || '), 700) hints from v4 group by 2
union all
select 'fortaleza', v->'calidad_global'->>'fortaleza', count(*),
       left(string_agg(distinct v->'calidad_global'->>'fortaleza_hint', ' || '), 500) from v4 group by 2
union all
select 'reco', lower(regexp_replace(r->>'titulo','[.]$','')), count(*),
       left(string_agg(distinct r->>'por_que', ' || '), 300) from v4, jsonb_array_elements(v->'recomendaciones') r group by 2
order by 1, 3 desc;

-- Q1c · Citas por dimensión para `competencias[].ejemplos[]` (B pide 3 por competencia, CON nombre:
--       "si son 50 conversaciones, un ejemplo no basta"). Devuelve hasta 5 candidatas por dimensión de
--       personas DISTINTAS (una por persona), priorizando ≥2 hablantes. LEER cada cita antes de publicar.
select dim, nivel, puntaje, hablantes, nombre, left(hh->>'cita',150) cita, left(hh->>'alternativa',180) alternativa,
       left(tu_resultado, 260) tu_resultado
from (
  select d.*, hh.hh,
         row_number() over (partition by d.dim, d.nombre order by d.hablantes desc, d.puntaje) rn_p
  from dims d, jsonb_array_elements(coalesce(d.hallazgos,'[]'::jsonb)) with ordinality hh(hh,i)
  where i = 1 and d.puntaje is not null
) x where rn_p = 1
order by dim, hablantes desc, puntaje
limit 5 * 6;

-- Q2 · Tarjeta por persona (cabecera): n, tier de lectura, modas, conversaciones con dos partes
select nombre, count(*) n,
       case when count(*)>=5 then 'consistente' when count(*)>=2 then 'preliminar' else 'una sola' end lectura,
       round(avg((v->'calidad_global'->>'puntaje')::numeric),0) media,
       mode() within group (order by v->'calidad_global'->>'fortaleza') fortaleza,
       mode() within group (order by v->'calidad_global'->>'mejorar') mejorar,
       mode() within group (order by v->'patron'->>'actual') patron,
       mode() within group (order by v->'patron'->>'que_cambiaria') que_cambiaria,
       count(*) filter (where hablantes >= 2) dos_partes,
       round(avg((v->'radiografia'->>'muletillas_total')::numeric),0) muletillas,
       left(string_agg(distinct lower(regexp_replace(v->'recomendaciones'->0->>'titulo','[.]$','')), ' | '), 400) recos_p1
from v4 group by nombre order by n desc;

-- Q2b · Medias por dimensión por persona — alimenta el radar de la tarjeta (B usa media_all / n_all)
select nombre, dim, count(*) n,
       count(*) filter (where not no_evaluable) n_eval, round(avg(puntaje) filter (where not no_evaluable),0) media_eval,
       count(*) filter (where real) n_all, round(avg(puntaje) filter (where real),0) media_all
from (select *, (puntaje is not null and not (no_evaluable and puntaje = 0)) real from dims) d group by 1,2 order by 1,2;

-- Q2c · Cita + alternativa de la dimensión "a mejorar" de cada persona (hasta 4 candidatas, de
--       conversaciones DISTINTAS; B pinta 2–3 en `personas[].ejemplos[]`). LEER cada cita.
select nombre, dim, puntaje, hablantes, left(title,60) titulo, cita, alternativa from (
  select v.nombre, v.v->'calidad_global'->>'mejorar' dim, (v.v->'calidad_global'->>'puntaje')::numeric puntaje, v.hablantes, v.title,
         left(hh->>'cita',160) cita, left(hh->>'alternativa',200) alternativa,
         row_number() over (partition by v.nombre order by v.hablantes desc, (v.v->'calidad_global'->>'puntaje')::numeric desc) rn
  from v4 v, jsonb_array_elements(coalesce(v.v->'dimensiones'->(v.v->'calidad_global'->>'mejorar')->'hallazgos','[]'::jsonb)) with ordinality hh(hh,i)
  where i = 1
) x where rn <= 4 order by nombre, rn;

-- Q3 · Qué conversaciones tienen: tipo × interlocutor, cómo salen, cuántas son "informales"
select tipo, interlocutor, count(*) n, round(sum(duration_seconds)/3600.0,1) horas, round(avg(duration_seconds)/60.0,0) min_prom,
       round(avg(efectividad),0) efectividad,
       round(avg((componentes->'agenda_adherence'->>'valor')::numeric),0) agenda,
       round(avg((componentes->'action_completeness'->>'valor')::numeric),0) acciones_completas,
       round(avg((componentes->'closure_rate'->>'valor')::numeric),0) cierre,
       sum(jsonb_array_length(acciones)) acciones, sum(jsonb_array_length(decisiones)) decisiones,
       count(*) filter (where informal) informales, string_agg(distinct nombre, ', ') quienes
from minuta group by 1,2 order by n desc;

-- Q3b · Acciones sin dueño / sin fecha, decisiones por estado, reuniones informales por persona, temas
select 'acciones' k, nombre, count(*) n,
       count(*) filter (where nullif(a->>'responsable','') is null or coalesce(a->'falta','[]'::jsonb) @> '"dueño"' or coalesce(a->'falta','[]'::jsonb) @> '"dueno"') sin_dueno,
       count(*) filter (where nullif(a->>'fecha_limite','') is null or coalesce(a->'falta','[]'::jsonb) @> '"fecha"') sin_fecha,
       count(*) filter (where (a->>'completa')::boolean) completas, null::text extra
from minuta, jsonb_array_elements(acciones) a group by nombre
union all
select 'decisiones', nombre, count(*), count(*) filter (where d->>'estado'='confirmada'), count(*) filter (where d->>'estado'='tentativa'), count(*) filter (where d->>'estado'='diferida'), null
from minuta, jsonb_array_elements(decisiones) d group by nombre
union all
select 'informales', nombre, count(*), count(*) filter (where informal), null, null, null from minuta group by nombre
union all
select 'keywords', null, count(*), null, null, null, kw from (select lower(kw) kw from minuta, jsonb_array_elements_text(keywords) kw) x group by kw
order by 1, 3 desc limit 80;

-- Q4 · Cobertura de jornada por persona: ∩ con la ventana j_ini–j_fin de cada día hábil ÷ (días hábiles × horas de jornada).
--      "analizada" = la conversación pasó el filtro de calidad (analysis_status='completed').
--      OJO: least/greatest de Postgres IGNORAN NULL → el `case when c.id is null` es obligatorio,
--      si no, quien no grabó sale con 100 % (bug real del 2026-08-28).
with dias as (select d::date dia from p, generate_series(p.j_desde, p.j_hasta, interval '1 day') d where extract(isodow from d) <= 5 and d::date <> all (p.feriados)),
win as (select dia, (dia + p.j_ini) at time zone p.tz w_ini, (dia + p.j_fin) at time zone p.tz w_fin, extract(epoch from (p.j_fin - p.j_ini)) seg_j from dias, p),
ov as (
  select t.nombre, w.dia, w.seg_j, (c.analysis_status = 'completed') analizada,
         case when c.id is null then 0
              else greatest(0, extract(epoch from (least(c.ended_at, w.w_fin) - greatest(c.started_at, w.w_ini)))) end seg
  from team t cross join win w
  left join conv c on c.nombre = t.nombre and coalesce(c.duration_seconds,0) > 0 and c.started_at < w.w_fin and c.ended_at > w.w_ini
)
select nombre, count(distinct dia) dias_habiles, count(distinct dia) filter (where seg > 0) dias_con_maity,
       round(100 * least(1, sum(seg) / (count(distinct dia) * max(seg_j)))) cobertura_pct,
       round(100 * sum(seg) filter (where analizada) / (count(distinct dia) * max(seg_j))) cobertura_analizada_pct,
       round(sum(seg)/3600.0,1) h_jornada, round(sum(seg) filter (where analizada)/3600.0,1) h_analizadas
from ov group by nombre order by cobertura_pct desc;

-- Q5 · Uso más allá de grabar: juegos (sin el `tiempo_que_queda` del onboarding), roleplay, chat, días con la app, vistas
select t.nombre,
  (select count(*) from maity.game_sessions g, p where g.user_id = t.id and g.completed_at is not null and g.completed_at >= p.d_from and g.game_type <> 'tiempo_que_queda') juegos,
  (select string_agg(distinct g.game_type, ', ') from maity.game_sessions g, p where g.user_id = t.id and g.completed_at >= p.d_from) tipos_juego,
  (select count(*) from maity.voice_sessions s where s.user_id = t.id) roleplays,
  (select count(*) from maity.chat_threads ct where ct.user_id = t.id) chats,
  (select count(distinct (coalesce((l.event_data->'ctx'->>'occurred_at')::timestamptz, l.created_at) at time zone p.tz)::date)
     from maity.platform_logs l, p where l.user_id in (t.id, t.auth_id) and l.platform='desktop' and l.event_type='app.open' and l.created_at >= p.d_from and l.created_at < p.d_to) dias_app,
  (select count(*) from maity.platform_logs l, p where l.user_id in (t.id, t.auth_id) and l.platform='desktop' and l.event_type='conversation_detail_viewed' and l.created_at >= p.d_from and l.created_at < p.d_to) vistas_conv,
  (select count(*) from maity.platform_logs l, p where l.user_id in (t.id, t.auth_id) and l.platform='desktop' and l.event_type='analysis_viewed' and l.created_at >= p.d_from and l.created_at < p.d_to) vistas_analisis,
  (select count(*) from maity.platform_logs l, p where l.user_id in (t.id, t.auth_id) and l.event_type='nav.page_view' and l.event_data->>'path' like '/skills-arena%' and l.created_at >= p.d_from and l.created_at < p.d_to) vistas_arena
from team t order by 1;

-- Q6 · Autoevaluación del registro (Likert 1–5 ×20, mapeo de useGamifiedDashboardDataV2.ts:386-394) vs medido por Maity
with auto as (
  select t.nombre, x.dim, x.val autoeval from team t join fr on fr.user_id = t.id, lateral (values
    ('claridad',(fr.q5::int+fr.q6::int)*10),('adaptacion',(fr.q7::int+fr.q8::int)*10),('persuasion',(fr.q9::int+fr.q10::int)*10),
    ('estructura',(fr.q11::int+fr.q12::int)*10),('proposito',(fr.q13::int+fr.q14::int)*10),('empatia',(fr.q15::int+fr.q16::int)*10)) x(dim,val)),
med as (select nombre, dim, count(*) filter (where not no_evaluable) n_eval, round(avg(puntaje) filter (where not no_evaluable),0) medido_eval,
               count(*) filter (where real) n_all, round(avg(puntaje) filter (where real),0) medido_all
        from (select *, (puntaje is not null and not (no_evaluable and puntaje = 0)) real from dims) d group by 1,2)
select a.nombre, a.dim, a.autoeval, m.medido_all medido, m.n_all n, m.medido_eval, m.n_eval, (a.autoeval - m.medido_all) brecha
from auto a left join med m using (nombre, dim) order by a.nombre, a.dim;   -- B: dims[dim] = {medido: medido_all, n: n_all, auto: autoeval}

-- Q7 · Serie por día (para la gráfica) y explicación de picos (qué juntas, quién, qué temas)
select dia, to_char(dia,'Dy') dow, round(sum(duration_seconds)/3600.0,1) horas,
       round(sum(duration_seconds) filter (where analysis_status='completed')/3600.0,1) h_analizadas,
       count(*) conv, count(*) filter (where analysis_status='completed') analizadas, count(distinct nombre) personas,
       count(*) filter (where meeting_minutes_data->'meta'->>'categoria_interlocutor' = 'Cliente externo') clientes,
       count(*) filter (where meeting_minutes_data->'meta'->>'categoria_interlocutor' = 'Equipo interno') equipo,
       count(*) filter (where meeting_minutes_data->'meta'->>'categoria_interlocutor' = 'Individual (1:1)') uno_a_uno,
       (select string_agg(nombre||' '||h, ', ' order by h desc) from (select nombre, round(sum(duration_seconds)/3600.0,1) h from conv x where x.dia = conv.dia group by nombre) z) personas_h
from conv group by dia order by dia;

-- Q7b · Top días: composición por tipo × interlocutor, temas y títulos con contenido
select t.dia, t.horas,
  (select string_agg(tipo||' × '||interlocutor||' ('||n||', '||h||' h)', '; ' order by h desc) from (
     select coalesce(tipo,'sin minuta') tipo, coalesce(interlocutor,'—') interlocutor, count(*) n, round(sum(duration_seconds)/3600.0,1) h
     from minuta m where m.dia = t.dia group by 1,2) y) juntas,
  (select string_agg(kw||' ('||n||')', ', ' order by n desc) from (
     select lower(kw) kw, count(*) n from minuta m, jsonb_array_elements_text(m.keywords) kw where m.dia = t.dia group by 1 order by n desc limit 6) k) temas,
  (select left(string_agg(distinct titulo, ' | '), 400) from minuta m where m.dia = t.dia and not m.informal) titulos_con_contenido
from (select dia, round(sum(duration_seconds)/3600.0,1) horas from conv group by dia order by horas desc limit 4) t order by t.horas desc;

-- Q8 · Salud técnica (SOLO reporte A) — reusar los bloques de docs/PILOTO_DINGLER_2026-08-28.md:
--      app.error / recording_start_failed por persona y día, [MEM] system-memory-pressure,
--      coach.session_summary (tips_from_llm, sidecar_*), device.profile (memory_gb, performance_tier, build_channel, app_version).
select l.event_type, count(*) n, count(distinct l.user_id) usuarios, min(l.created_at)::date desde, max(l.created_at)::date hasta
from maity.platform_logs l join team t on l.user_id in (t.id, t.auth_id), p
where l.created_at >= p.d_from and l.created_at < p.d_to group by 1 order by 2 desc;

-- Q9 · Candidatos a backfill (correr ANTES de Q1–Q8; si hay filas, ver SKILL.md → Backfill)
select id, nombre, words_count, analysis_status, started_at from conv
where analysis_status in ('quota_skipped','failed') or (analysis_status is null and coalesce(words_count,0) >= 100)
order by words_count desc;

-- Q11 · Foto por persona: versión, arranque, salida, sesión, autostart, jornada y último motivo
--       (SOLO reporte A; B recibe la versión de la tarjeta y la acción). Una fila por persona del equipo.
--       Lectura en SKILL.md → "Por qué no graba cada quien". Q11b da el porqué día por día.
--       * Toda hora es coalesce(ctx.occurred_at, created_at): el app.exit de un apagado se sube en el
--         arranque siguiente y el latido nativo se encola sin red, así que created_at miente.
--       * Arranque, salida, logout, jornada y motivo existen desde 0.2.62 (maity_desktop#83); en
--         versiones anteriores salen null y se usa la lectura vieja (latidos, fase, fallos al grabar).
--       * `version` es la última que la app REPORTÓ al correr: la Store actualiza sola en segundo plano.
--         `instalada` = device.profile.package_installed_at (instalada o actualizada por última vez).
--       * `ultima_salida`: si el último arranque es posterior al último app.exit, gana su prev_exit_reason
--         (la fila de salida pudo no llegar y el arranque ya la resolvió: external_close → update).
--       * No existe evento de desinstalación.
with ev as (
  select t.id uid, l.event_type et, l.event_data d,
         coalesce((l.event_data->'ctx'->>'occurred_at')::timestamptz, l.created_at) ts,
         coalesce(nullif(l.app_version,'unknown'), nullif(l.event_data->'ctx'->>'app_version','unknown')) ver
  from maity.platform_logs l
  join team t on case when l.event_data->>'maity_user_id' is not null   -- auth.* traen al dueño en el payload
                      then l.event_data->>'maity_user_id' = t.id::text
                      else l.user_id in (t.id, t.auth_id) end
  where l.platform = 'desktop'
),
ult as (   -- último evento de cada tipo por persona
  select distinct on (uid, et) uid, et, d, ts from ev
  where et in ('device.profile', 'health.heartbeat', 'app.start', 'app.exit', 'autostart.changed')
  order by uid, et, ts desc
),
lo as (select distinct on (uid) uid, et, d, ts from ev where et in ('auth.logout', 'auth.session_lost') order by uid, ts desc),
ir as (    -- último motivo de la jornada: transición del outbox o latido ≥ 0.2.62 (idle_reason null = grabando)
  select distinct on (uid) uid, ts,
         coalesce(case when et = 'jornada.idle_reason_changed' then d->>'to' else d->>'idle_reason' end, 'grabando') motivo
  from ev where et = 'jornada.idle_reason_changed' or (et = 'health.heartbeat' and d ? 'idle_reason')
  order by uid, ts desc
),
jo as (    -- horario configurado: el último jornada.settings_changed o device.profile.jornada
  select distinct on (uid) uid, coalesce(d->'to', d->'jornada') j from ev
  where et = 'jornada.settings_changed' or (et = 'device.profile' and jsonb_typeof(d->'jornada') = 'object')
  order by uid, ts desc
)
select t.nombre,
  (select ver from ev where ev.uid = t.id and ver ~ '^[0-9]+\.' order by ts desc limit 1) version,
  (select (max(ts) at time zone p.tz)::date from ev where ev.uid = t.id and ver ~ '^[0-9]+\.') version_vista,
  ((dp.d->>'package_installed_at')::timestamptz at time zone p.tz)::date instalada,
  dp.d->>'build_channel' canal, dp.d->>'memory_gb' ram_gb,
  (select coalesce(e.d->>'to', e.d->>'autostart_state') from ev e
    where e.uid = t.id and (e.et = 'autostart.changed' or e.d ? 'autostart_state') order by e.ts desc limit 1) autostart,
  coalesce((ac.d->>'from') || '→' || (ac.d->>'to') || ' · ' || to_char(ac.ts at time zone p.tz, 'YYYY-MM-DD'),
           'apagado el ' || to_char((dp.d->>'autostart_disabled_at')::timestamptz at time zone p.tz, 'YYYY-MM-DD')) autostart_cambio,
  to_char(st.ts at time zone p.tz, 'YYYY-MM-DD HH24:MI')
    || case when (st.d->>'started_at_boot')::boolean then ' · con Windows' else ' · a mano' end
    || case when (st.d->>'prev_exit_clean')::boolean is false then ' · tras ' || (st.d->>'prev_exit_reason') else '' end ultimo_arranque,
  case when st.ts > coalesce(ex.ts, '-infinity') and st.d->>'prev_exit_reason' is not null
       then (st.d->>'prev_exit_reason') || coalesce('/' || (st.d->>'prev_exit_detail'), '') || ' · '
            || to_char((st.d->>'prev_last_alive_at')::timestamptz at time zone p.tz, 'YYYY-MM-DD HH24:MI')
       else (ex.d->>'reason') || coalesce('/' || (ex.d->>'detail'), '') || ' · ' || to_char(ex.ts at time zone p.tz, 'YYYY-MM-DD HH24:MI')
  end ultima_salida,
  case lo.et when 'auth.logout' then 'cerró sesión (' || coalesce(lo.d->>'surface', '?') || ')'
             when 'auth.session_lost' then 'sesión perdida (' || coalesce(lo.d->>'source', '?') || ')' end
    || ' · ' || to_char(lo.ts at time zone p.tz, 'YYYY-MM-DD HH24:MI') ultimo_logout,
  case when jo.j is null then null
       when not coalesce((jo.j->>'enabled')::boolean, false) and not coalesce((jo.j->>'configured_by_user')::boolean, false) then 'sin configurar'
       when not coalesce((jo.j->>'enabled')::boolean, false) then 'apagada'
       else 'encendida' end
    || coalesce(' · ' || (select string_agg((select string_agg(substr('LMXJVSD', dd::int, 1), '' order by dd::int)
                                             from jsonb_array_elements_text(w->'days_of_week') dd)
                                            || ' ' || (w->>'start_time') || '–' || (w->>'end_time'), ', ')
                          from jsonb_array_elements(jo.j->'windows') w), '') jornada,   -- hora LOCAL de la PC
  ir.motivo || ' · ' || to_char(ir.ts at time zone p.tz, 'YYYY-MM-DD HH24:MI') ultimo_motivo,
  to_char(hb.ts at time zone p.tz, 'YYYY-MM-DD HH24:MI') ultimo_latido, hb.d->>'phase' ultima_fase,
  (select (max(c.started_at) at time zone p.tz)::date from maity.omi_conversations c
    where c.user_id = t.id and not coalesce(c.deleted, false)) ultima_conversacion,
  (select count(distinct (ts at time zone p.tz)::date) from ev where ev.uid = t.id and et = 'health.heartbeat'
     and ts >= p.d_from and ts < p.d_to) dias_app_abierta,
  (select count(*) from ev where ev.uid = t.id and et = 'health.heartbeat' and ts >= p.d_from and ts < p.d_to
     and d->>'phase' in ('recording', 'starting', 'stopping')) hb_grabando,
  (select count(*) from ev where ev.uid = t.id and et = 'health.heartbeat' and ts >= p.d_from and ts < p.d_to
     and d->>'phase' = 'paused') hb_pausa,
  (select string_agg(x.c || '×' || x.n, ', ') from (
     select coalesce(d->>'code', d->>'reason', 'sin_codigo') c, count(*) n from ev
     where ev.uid = t.id and et = 'recording_start_failed' and ts >= p.d_from and ts < p.d_to
     group by 1 order by 2 desc) x) fallos_al_grabar
from team t cross join p
left join ult dp on dp.uid = t.id and dp.et = 'device.profile'
left join ult hb on hb.uid = t.id and hb.et = 'health.heartbeat'
left join ult st on st.uid = t.id and st.et = 'app.start'
left join ult ex on ex.uid = t.id and ex.et = 'app.exit'
left join ult ac on ac.uid = t.id and ac.et = 'autostart.changed'
left join lo on lo.uid = t.id
left join ir on ir.uid = t.id
left join jo on jo.uid = t.id
order by hb.ts desc nulls last;

-- Q11b · ¿Por qué no grabó? — persona × día hábil (SOLO reporte A; desde 0.2.62, maity_desktop#83).
--       Copia de "¿Por qué no grabó? — persona × día hábil" de docs/TELEMETRIA.md del desktop, encadenada
--       al encabezado: reusa `p` (días j_desde…j_hasta menos feriados), `team` (une por user_id, no por
--       nombre) y `conv` (el mismo universo de Q0–Q7). Causas y acciones: SKILL.md → "Por qué no graba
--       cada quien". Diferencias con la del desktop (validadas en prod el 2026-10-19):
--         * `external_close` el mismo día = "cerrada para actualizar": en prod 6 de 6 fueron updates de la
--           Store (el app.start siguiente dice update/store_api|store_auto con version_changed=true).
--         * `external_close` sin arranque posterior no es "crash": cae a "silencio reciente" (o a "posible
--           desinstalación" pasados 7 días), porque Restart Manager también cierra Maity al desinstalar.
--       Resumen persona × causa (tabla de A): cambiar el select final por
--         select nombre, causa, count(*) dias from g11 group by 1, 2 order by 1, 3 desc
with k as (
  select array[0,2,62]::int[] v_nueva,     -- primera versión con los eventos de #83
         interval '30 days' lookback,      -- cuánto mirar antes de j_desde para el último estado conocido
         interval '7 days' silencio        -- silencio mínimo para "posible desinstalación"
),
raw as (
  select l.id, l.user_id, l.event_type, l.event_data, l.app_version, l.created_at
  from maity.platform_logs l, p, k
  where l.platform = 'desktop'
    and l.created_at >= (p.j_desde::timestamp at time zone p.tz) - k.lookback
),
ev0 as (
  -- hora real = ctx.occurred_at; atribución: maity_user_id del payload (auth.*) gana a la columna
  -- user_id (el RPC la resuelve al drenar); versión comparada como int[], nunca como texto
  select t.id uid, r.event_type et, r.event_data d,
         r.event_data->'ctx'->>'session_id' sid,
         coalesce((r.event_data->'ctx'->>'occurred_at')::timestamptz, r.created_at) ts,
         coalesce(string_to_array(substring(coalesce(nullif(r.app_version,'unknown'), r.event_data->'ctx'->>'app_version')
                  from '^[0-9]+\.[0-9]+\.[0-9]+'), '.')::int[], array[0]) >= k.v_nueva nueva,
         row_number() over (partition by t.id, r.event_data->'ctx'->>'session_id', r.event_type,
                                         r.event_data->'ctx'->>'occurred_at',
                                         case when r.event_data->'ctx'->>'occurred_at' is null then r.id end
                            order by r.id) rn
  from raw r cross join k
  join team t on case when r.event_data->>'maity_user_id' is not null
                      then r.event_data->>'maity_user_id' = t.id::text
                      else r.user_id in (t.id, t.auth_id) end
),
ev as (   -- dedupe por (ctx.session_id, event_type, ctx.occurred_at)
  select uid, et, d, sid, ts, nueva,
         case when et = 'jornada.idle_reason_changed' then d->>'to'
              when et = 'health.heartbeat' then d->>'idle_reason' end ir
  from ev0 where rn = 1
),
tl as (   -- línea de tiempo del motivo: transiciones del outbox, cortadas por arranques y salidas
  select uid, sid, ts s0, ir, lead(ts) over (partition by uid order by ts) s1
  from ev where et in ('jornada.idle_reason_changed', 'app.start', 'app.exit')
),
dias as (
  select d::date dia, (d::date::timestamp at time zone p.tz) t0,
         ((d::date + 1)::timestamp at time zone p.tz) t1, extract(isodow from d)::int dow
  from p, generate_series(p.j_desde, p.j_hasta, interval '1 day') d
  where extract(isodow from d) <= 5 and d::date <> all (p.feriados)
),
cdia as (select user_id uid, dia, count(*) n from conv group by 1, 2),
f as (
  select t.id uid, t.nombre, d.dia, d.dow, coalesce(cv.n, 0) conv_n, x.*, tw.*,
         ant.ts ant_ts, coalesce(ant.nueva, false) ant_nueva,
         hb_ant.ts hb_ant_ts, lo_ant.ts logout_ant_ts, ir_ant.ir ir_ant,
         coalesce(sig.d->>'prev_exit_reason',
                  case when sal_ant.et = 'app.exit' then sal_ant.d->>'reason' end) prev_salida,
         (vivo.x is not null) vivo_todo_el_dia, (susp.x is not null) suspendida,
         aut.estado autostart, jor.j horario, (post.x is not null) hay_senal_despues
  from team t cross join dias d
  left join cdia cv on cv.uid = t.id and cv.dia = d.dia
  cross join lateral (
    select count(*) n_ev,
           count(*) filter (where e.et = 'recording_started') rec_started,
           count(*) filter (where e.et = 'recording.segment_discarded') seg_desc,
           count(*) filter (where e.et = 'health.heartbeat') hb,
           count(*) filter (where e.et = 'health.heartbeat' and e.d->>'phase' in ('recording','starting','stopping')) hb_rec,
           count(*) filter (where e.et = 'health.heartbeat' and e.d->>'phase' = 'paused') hb_pausa,
           mode() within group (order by e.ir)
             filter (where e.et = 'health.heartbeat' and e.ir not in ('pending','initializing')) motivo_hb,
           count(*) filter (where e.et = 'recording_start_failed'
                              and e.d->>'code' in ('mic_not_found','mic_permission_denied')) fallo_mic,
           count(*) filter (where e.et = 'recording_start_failed'
                              and coalesce(e.d->>'code','') not in ('mic_not_found','mic_permission_denied')) fallo_arranque,
           count(*) filter (where e.et in ('auth.logout','auth.session_lost')) logout,
           (array_agg(e.d->>'reason' order by e.ts desc) filter (where e.et = 'app.exit'))[1] salida_dia,
           count(*) filter (where e.et = 'app.start'
                              and e.d->>'prev_exit_reason' in ('unclean','crash_panic')) arranque_sucio,
           count(*) filter (where e.et = 'app.resumed') resumed,
           coalesce(bool_or(e.nueva), false) nueva
    from ev e where e.uid = t.id and e.ts >= d.t0 and e.ts < d.t1
  ) x
  left join lateral (   -- segundos por idle_reason dentro del día (solo tramos de un proceso vivo ese día)
    select (array_agg(z.ir order by z.secs desc))[1] motivo_tl,
           coalesce(sum(z.secs) filter (where z.ir = 'paused_by_user'), 0) s_pausa,
           coalesce(sum(z.secs) filter (where z.ir = 'stopped_by_user'), 0) s_detenida,
           coalesce(sum(z.secs) filter (where z.ir = 'closed_for_day'), 0) s_cerrada
    from (select s.ir, sum(extract(epoch from least(coalesce(s.s1, now()), d.t1) - greatest(s.s0, d.t0))) secs
          from tl s
          where s.uid = t.id and s.ir is not null and s.ir not in ('pending','initializing')
            and s.s0 < d.t1 and coalesce(s.s1, now()) > d.t0
            and (s.s0 >= d.t0 or exists (select 1 from ev e2 where e2.uid = t.id and e2.sid = s.sid
                                                        and e2.ts >= d.t0 and e2.ts < d.t1))
          group by s.ir) z
  ) tw on true
  left join lateral (select e.ts, e.nueva, e.sid from ev e where e.uid = t.id and e.ts < d.t0
                     order by e.ts desc limit 1) ant on true
  left join lateral (select max(e.ts) ts from ev e where e.uid = t.id and e.ts < d.t0
                       and e.et = 'health.heartbeat') hb_ant on true
  left join lateral (select max(e.ts) ts from ev e where e.uid = t.id and e.ts < d.t0
                       and e.et in ('auth.logout','auth.session_lost')) lo_ant on true
  left join lateral (select e.ir from ev e where e.uid = t.id and e.ts < d.t0
                       and e.et = 'jornada.idle_reason_changed' order by e.ts desc limit 1) ir_ant on true
  left join lateral (select e.et, e.d from ev e where e.uid = t.id and e.ts < d.t0
                       and e.et in ('app.start','app.exit') order by e.ts desc limit 1) sal_ant on true
  left join lateral (select e.d from ev e where e.uid = t.id and e.ts >= d.t0 and e.et = 'app.start'
                     order by e.ts limit 1) sig on true
  left join lateral (   -- el mismo proceso siguió vivo todo el día (mismo ctx.session_id después, o su marcador)
    select 1 x from ev e where e.uid = t.id and e.sid = ant.sid and e.ts >= d.t1
    union all
    select 1 from ev e where e.uid = t.id and e.et = 'app.start' and e.ts >= d.t1
      and e.d->>'prev_session_id' = ant.sid and (e.d->>'prev_last_alive_at')::timestamptz >= d.t1
    limit 1) vivo on true
  left join lateral (select 1 x from ev e where e.uid = t.id and e.et = 'app.resumed'
                       and (e.d->>'suspended_at')::timestamptz < d.t1
                       and (e.d->>'resumed_at')::timestamptz > d.t0 limit 1) susp on true
  left join lateral (select coalesce(e.d->>'to', e.d->>'autostart_state') estado from ev e
                     where e.uid = t.id and e.ts < d.t1
                       and (e.et = 'autostart.changed' or e.d ? 'autostart_state')
                     order by e.ts desc limit 1) aut on true
  left join lateral (select coalesce(e.d->'to', e.d->'jornada') j from ev e
                     where e.uid = t.id and e.ts < d.t1
                       and (e.et = 'jornada.settings_changed'
                            or (e.et = 'device.profile' and jsonb_typeof(e.d->'jornada') = 'object'))
                     order by e.ts desc limit 1) jor on true
  left join lateral (select 1 x from ev e where e.uid = t.id and e.ts >= d.t1
                     union all
                     select 1 from maity.omi_conversations c where c.user_id = t.id and c.started_at >= d.t1
                       and not coalesce(c.deleted, false)
                     limit 1) post on true
),
g as (
  select f.*, coalesce(motivo_tl, motivo_hb) motivo,
         case when s_pausa >= 600 or hb_pausa > 0 then 'pausada'
              when s_detenida >= 600 then 'detenida por el usuario'
              when s_cerrada >= 600 or salida_dia = 'tray_quit' then 'cerrada temprano'
         end motivo_parcial
  from f
),
g11 as (
  select nombre, dia,
    case
      -- 1) grabó (parcial = pausada / detenida / cerrada temprano)
      when conv_n > 0 or seg_desc > 0 or rec_started > 0 or hb_rec > 0
        then case when motivo_parcial is null then 'grabó' else 'grabó parcial' end
      -- 2) sin ninguna señal ese día: una causa explícita previa gana a "posible desinstalación"
      when n_ev = 0 and (logout_ant_ts > coalesce(hb_ant_ts, '-infinity')
                         or (vivo_todo_el_dia and ir_ant = 'no_session')) then 'sesión de Maity cerrada'
      when n_ev = 0 and prev_salida = 'tray_quit' then 'cerrada por el usuario'
      when n_ev = 0 and prev_salida in ('update','rival_install') then 'cerrada para actualizar'
      when n_ev = 0 and (suspendida or vivo_todo_el_dia) then 'PC apagada / suspendida / sin sesión de Windows'
      when n_ev = 0 and not hay_senal_despues
           and (ant_ts is null or now() - ant_ts >= (select silencio from k)) then 'posible desinstalación'
      when n_ev = 0 and prev_salida in ('os_session_end','os_restart_unclean','os_session_end_unclean')
        then case when autostart in ('enabled','enabledByPolicy') then 'PC apagada / suspendida / sin sesión de Windows'
                  else 'sin arranque con Windows' end
      when n_ev = 0 and prev_salida is not null and prev_salida <> 'external_close' then 'crash / cierre forzado'
      when n_ev = 0 and not hay_senal_despues then 'silencio reciente'
      when n_ev = 0 and not ant_nueva then 'versión < 0.2.62'
      when n_ev = 0 then 'sin señal (causa no identificada)'
      -- 3) Maity corrió pero no grabó
      when motivo = 'jornada_unconfigured' then 'jornada sin configurar'
      when motivo = 'jornada_off' then 'jornada apagada'
      when motivo in ('outside_window','closed_for_day')
           or (coalesce((horario->>'windows_count')::int, 0) = 1
               and not coalesce(horario->'windows'->0->'days_of_week' @> to_jsonb(dow), true)) then 'fuera de horario'
      when motivo = 'no_session' or logout > 0 then 'sesión de Maity cerrada'
      when motivo = 'no_registration' then 'registro incompleto'
      when motivo = 'update_pending' then 'actualización obligatoria en curso'
      when motivo in ('mic_not_found','mic_permission_denied') or fallo_mic > 0 then 'sin micrófono / permiso'
      when motivo = 'paused_by_user' or hb_pausa > 0 then 'pausada'
      when motivo = 'stopped_by_user' then 'detenida por el usuario'
      when salida_dia = 'tray_quit' then 'cerrada por el usuario'
      when motivo = 'session_ending' or salida_dia = 'os_session_end' or resumed > 0
        then 'PC apagada / suspendida / sin sesión de Windows'
      when salida_dia in ('update','external_close') then 'cerrada para actualizar'
      when arranque_sucio > 0 then 'crash / cierre forzado'
      when motivo in ('mic_in_use','start_failed','scheduler_stopped') or fallo_arranque > 0 then 'falla al arrancar'
      when not nueva then 'versión < 0.2.62'
      when hb = 0 then 'abierta sin grabar (sin latido: sin red)'
      else 'abierta sin grabar (causa no identificada)'
    end causa,
    motivo_parcial, motivo, conv_n, n_ev, hb, hb_rec, hb_pausa, fallo_mic, salida_dia, prev_salida, autostart
  from g
)
select * from g11 order by nombre, dia;

-- Q10 · Registrar la corrida (Paso 7; con mcp__supabase-write__execute_sql, SIN encabezado).
--       Una fila por reporte publicado. `metrics` = cifras agregadas del equipo, nunca citas.
--       Una regeneración con el mismo periodo y corte actualiza su fila (update … where id = …)
--       en vez de insertar otra.
insert into maity.pilot_report_runs
  (company_id, period_from, period_to, data_cutoff, manager_artifact_url, manager_label,
   internal_artifact_url, local_files, excluded, metrics, notes, created_by)
values ('<company_id>', '<YYYY-MM-DD>', '<YYYY-MM-DD>', timestamptz '<YYYY-MM-DD HH:MM> America/Mexico_City',
        '<url B>', '<label B>', '<url interno o null>',
        '{"data_json": "C:/maity/docs/piloto/<empresa>-<fecha>.data.json", "md": "C:/maity/docs/PILOTO_<EMPRESA>_<fecha>.md"}',
        array['<manager1>','<manager2>'],
        '{"conversaciones": 0, "horas": 0, "analisis": 0, "minutas": 0, "personas_grabaron": 0, "equipo": 0,
          "competencias": {"claridad": 0, "proposito": 0, "estructura": 0, "persuasion": 0, "empatia": 0, "adaptacion": 0},
          "acciones_sin_dueno_o_fecha_pct": 0, "juntas_clientes_pct": 0, "cobertura_media_pct": 0,
          "estado_app": {"<Nombre>": {"version": "0.2.xx", "visto": "YYYY-MM-DD", "diagnostico": "<Q11 + causa dominante de Q11b en una frase>"}}}',
        '<qué cambió respecto a la corrida anterior, en una o dos frases>', '<quién>')
returning id;
