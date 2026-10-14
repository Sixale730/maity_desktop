import { invoke } from '@tauri-apps/api/core';
import { supabase } from '@/lib/supabase';
import { fileLogger } from '@/lib/fileLogger';
import { logPoll } from '@/lib/diagnostics';

// ─── V4 Analysis Types ──────────────────────────────────────────────

export interface SubPuntaje {
  puntaje_1_5: number;
  puntaje_0_100?: number;
  que_mide?: string;
}

export interface Hallazgo {
  tipo: string;
  texto: string;
  cita?: string;
  alternativa?: string;
  por_que?: string;
}

export interface DimensionBase {
  puntaje: number;
  nivel: string;
  que_mide: string;
  tu_resultado: string;
  hallazgos?: Hallazgo[];
  datos_tecnicos?: Record<string, unknown>;
  dato_clave?: string;
}

export interface DimensionObjetivo extends DimensionBase {
  tipo_intencion?: string;
  sub_puntajes: {
    especificidad: SubPuntaje;
    accion: SubPuntaje;
    temporalidad: SubPuntaje;
    responsable: SubPuntaje;
    verificabilidad: SubPuntaje;
  };
  evidencia_positiva?: string[];
  evidencia_negativa?: string[];
}

export interface EmotionRadar {
  alegria: number;
  confianza: number;
  miedo: number;
  sorpresa: number;
  tristeza: number;
  disgusto: number;
  ira: number;
  anticipacion: number;
}

export interface SpeakerEmotion extends EmotionRadar {
  dominante: string;
  dominante_pct?: number;
  subtexto?: string;
}

export interface DimensionEmociones {
  tono_general: string;
  polaridad: number;
  subjetividad: number;
  intensidad: number;
  emocion_dominante: string;
  radar: EmotionRadar;
  por_hablante: Record<string, SpeakerEmotion>;
  lectura_emocional?: string;
}

export interface DimensionMuletillas {
  que_mide: string;
  tu_resultado: string;
  total: number;
  frecuencia: string;
  nivel: string;
  dominante: string;
  detalle: Record<string, number>;
}

export interface DimensionAdaptacion extends DimensionBase {
  brechas: {
    formalidad: number;
    complejidad: number;
    persuasion: number;
    longitud_turno: number;
    promedio: number;
  };
}

export interface Recomendacion {
  prioridad: number;
  titulo: string;
  texto_mejorado: string;
  descripcion?: string;
  texto_original?: string;
  impacto?: string;
  por_que?: string;
}

export interface MeetingInsight {
  dato: string;
  por_que: string;
  sugerencia: string;
}

export interface MeetingPatron {
  actual: string;
  evolucion: string;
  senales: string[];
  que_cambiaria: string;
}

export interface TimelineSegmento {
  tipo: string;
  pct: number;
  descripcion?: string;
}

export interface MomentoClave {
  nombre: string;
  minuto: number;
}

export interface MeetingTimeline {
  segmentos: TimelineSegmento[];
  momentos_clave: MomentoClave[];
  lectura?: string;
}

export interface MeetingMeta {
  formato: string;
  tipo: string;
  hablantes: string[];
  palabras_totales: number;
  oraciones_totales: number;
  turnos_totales: number;
  duracion_minutos: number;
  palabras_por_hablante: Record<string, number>;
  fecha: string;
}

export interface PuertaDetalleV4 {
  quien: string;
  minuto: number;
  cita: string;
  respuesta: string;
  explorada: boolean;
  alternativa?: string;
}

export interface MeetingRadiografiaV4 {
  muletillas_total: number;
  muletillas_detalle: Record<string, number>;
  muletillas_frecuencia: string;
  ratio_habla: number;
  preguntas: Record<string, number>;
  calidad_global: number;
  mejor_dimension: { nombre: string; puntaje: number };
  peor_dimension: { nombre: string; puntaje: number };
  participacion_pct: Record<string, number>;
  puertas_emocionales?: { momentos_vulnerabilidad: number; abiertas: number; exploradas: number; no_exploradas: number };
  puertas_detalle?: PuertaDetalleV4[];
}

export interface MeetingResumenV4 {
  puntuacion_global: number;
  nivel: string;
  descripcion: string;
  fortaleza: string;
  fortaleza_hint: string;
  mejorar: string;
  mejorar_hint: string;
}

export interface SpeakerProfileV4 {
  palabras: number;
  oraciones: number;
  muestra_insuficiente?: boolean;
  resumen: string;
  claridad: { puntaje: number; nivel: string };
  persuasion: { puntaje: number; nivel: string };
  formalidad: { puntaje: number; nivel: string };
  emociones: { dominante: string; polaridad: number };
  pos?: {
    sustantivos_pct: number;
    verbos_pct: number;
    adjetivos_pct: number;
    adverbios_pct: number;
    pronombres_pct: number;
  };
}

export interface AntiEmpatia {
  tipo: string;
  descripcion: string;
  penalizacion: number;
}

export interface EmpatiaProfileV4 {
  evaluable: boolean;
  puntaje: number;
  nivel: string;
  que_mide?: string;
  tu_resultado: string;
  reconocimiento_emocional?: number;
  escucha_activa?: number;
  tono_empatico?: number;
  anti_empatia?: AntiEmpatia[];
  hallazgos?: Hallazgo[];
}

export interface CalidadGlobalV4 {
  puntaje: number;
  nivel: string;
  que_mide?: string;
  tu_resultado?: string;
  formula_usada: string;
  componentes: {
    claridad: number;
    estructura: number;
    persuasion: number;
    proposito: number;
    adaptacion: number | null;
    empatia: number | null;
  };
  fortaleza: string;
  fortaleza_hint: string;
  mejorar: string;
  mejorar_hint: string;
}

export interface MeetingDimensionesV4 {
  claridad: DimensionBase;
  proposito: DimensionObjetivo;
  emociones: DimensionEmociones;
  estructura: DimensionBase;
  persuasion: DimensionBase;
  formalidad: DimensionBase;
  muletillas: DimensionMuletillas;
  adaptacion: DimensionAdaptacion;
}

/**
 * Rúbrica 6.1 (#147): sobre qué se calculó el puntaje. Lo estampa el código de
 * la web a partir de mediciones, nunca el modelo. Filas anteriores a ago-2026
 * no traen la clave. `nivel === 'baja'` es la ÚNICA bandera que los consumidores
 * miran para dejar de contar la fila en agregados (ver `isLowConfidenceV4`).
 */
export interface CalidadInsumo {
  duracion_total_min: number;
  tramos_densos_min: number;
  tramos?: { inicio_min: number; fin_min: number }[];
  ratio_alucinacion: number;
  palabras_descartadas: number;
  hablantes_detectados?: number;
  confianza_atribucion?: 'alta' | 'baja' | null;
  nivel: 'alta' | 'baja';
}

export interface CommunicationFeedbackV4 {
  meta: MeetingMeta;
  resumen: MeetingResumenV4;
  radiografia: MeetingRadiografiaV4;
  insights: MeetingInsight[];
  patron: MeetingPatron;
  timeline: MeetingTimeline;
  dimensiones: MeetingDimensionesV4;
  por_hablante: Record<string, SpeakerProfileV4>;
  empatia: Record<string, EmpatiaProfileV4>;
  calidad_global: CalidadGlobalV4;
  recomendaciones: Recomendacion[];
  // ─── Marcadores auto-descriptivos estampados por código (rúbrica 6.x) ───
  /** Dimensiones que no se midieron (modo ponente / monólogo). El radar las omite. */
  dimensiones_no_aplica?: string[];
  /** Marcador previo a `dimensiones_no_aplica` (análisis anteriores a ago-2026). */
  recording_mode?: 'presentation' | string;
  calidad_insumo?: CalidadInsumo;
  analysis_version?: string;
}

// ─── Analysis Skipped Types ─────────────────────────────────────────

/**
 * Mediciones que el gate de calidad de insumo de la web (#142/#147) deja en el
 * marcador skipped. Son números de código, no del modelo.
 */
export interface AnalysisSkippedMetrics {
  duracion_total_min: number;
  tramos_densos_min: number;
  tramos?: { inicio_min: number; fin_min: number }[];
  ratio_alucinacion?: number;
  palabras_totales?: number;
  palabras_descartadas?: number;
  palabras_usuario_evaluadas?: number;
  hablantes_etiquetados?: number;
  idioma_dominante?: string;
}

/**
 * Marcador que la web escribe en `communication_feedback_v4` cuando decide NO
 * analizar (antes de cobrar cuota). Dos razones conocidas:
 * - `insufficient_user_words`: el usuario no llegó a `min_required` palabras.
 * - `no_evaluable_speech` (#147): habló bastante en total, pero en ningún tramo
 *   de 5 min hubo conversación continua (bloque de jornada con "mm-hmm").
 * Los fallos de proveedor ya NO usan este marcador (escriben `null` +
 * `analysis_status='failed'`), pero queda alguna fila legacy con
 * `reason:'all_providers_failed'`. `speakers`/`metrics` llegan desde ago-2026.
 */
export interface AnalysisSkipped {
  status: 'skipped';
  reason: 'insufficient_user_words' | 'no_evaluable_speech' | 'all_providers_failed' | (string & {});
  user_words?: number;
  min_required?: number;
  speakers?: number;
  metrics?: AnalysisSkippedMetrics;
}

export function isAnalysisSkipped(v4: unknown): v4 is AnalysisSkipped {
  return v4 !== null && typeof v4 === 'object' && 'status' in (v4 as Record<string, unknown>) && (v4 as Record<string, unknown>).status === 'skipped';
}

export function isFullAnalysis(v4: unknown): v4 is CommunicationFeedbackV4 {
  if (v4 === null || typeof v4 !== 'object') return false;
  const obj = v4 as Record<string, unknown>;
  // Acepta el shape viejo (con `resumen` top-level) Y el nuevo del prompt
  // actualizado (con `calidad_global` top-level y los datos de resumen
  // anidados ahí). El adapter `cloudV4ToDashboardV1` se encarga de derivar.
  return 'resumen' in obj || 'calidad_global' in obj;
}

// ─── Meeting Minutes Types ──────────────────────────────────────────

export interface MinutaParticipante {
  nombre: string;
  rol: string;
  presente: boolean;
}

export interface MinutaDistribucion {
  nombre: string;
  porcentaje: number;
}

export interface MinutaMeta {
  titulo: string;
  tipo_reunion: string;
  tipo_secundario: string | null;
  categoria_interlocutor: string;
  fecha: string;
  hora_inicio: string | null;
  hora_fin: string | null;
  duracion_minutos: number | null;
  participantes: MinutaParticipante[];
  total_palabras: number;
  distribucion_participacion: MinutaDistribucion[];
}

export interface MinutaTema {
  id: string | number;
  titulo?: string;
  nombre?: string;
  etiqueta_cierre?: string;
  puntos_clave?: string[];
  resumen: string;
}

export interface MinutaDecision {
  id: string | number;
  descripcion: string;
  clasificacion?: 'CONFIRMADA' | 'TENTATIVA' | 'DIFERIDA';
  titulo?: string;
  decidio?: string;
  responsable?: string | null;
  cita?: string;
  cita_textual?: string;
  razonamiento?: string;
  condiciones?: string | null;
  fecha_resolucion?: string | null;
  voto?: string | null;
  estado?: string;
}

export interface MinutaAccionCompleta {
  id: string | number;
  responsable: string;
  fecha_limite: string | null;
  prioridad: string;
  estado: string;
  dependencias?: string[];
  criterio_exito?: string;
  descripcion?: string;
  accion?: string;
}

export interface MinutaSeguimientoReunion {
  fecha: string;
  hora: string;
  lugar: string;
  proposito: string;
}

export interface MinutaPreparacionItem {
  participante: string;
  preparacion: string;
}

export interface MinutaQuienLoDijo {
  nombre: string;
  rol?: string | null;
  contexto?: string;
}

export interface MinutaComponenteEfectividadV7 {
  valor: number;
  peso: number;
  justificacion: string;
}

export interface MinutaSeguimientoData {
  proxima_reunion?: string | MinutaSeguimientoReunion | null;
  evento_adicional?: string | null;
  agenda_sugerida?: string[] | null;
  agenda_preliminar?: string[] | null;
  preparacion_requerida?: MinutaPreparacionItem[] | string[];
  distribucion_minuta?: string[];
  preparacion?: string[];
  distribucion?: string[];
}

export interface MinutaAccionIncompleta {
  id: string | number;
  cita?: string;
  descripcion?: string;
  compromiso?: string;
  falta?: string[];
  que_falta?: string;
  sugerencia?: string;
  quien_lo_dijo?: string | { nombre: string; rol?: string | null; contexto?: string };
}

export interface MinutaComponenteEfectividad {
  nombre: string;
  score: number;
  justificacion: string;
  peso?: number;
}

export interface MinutaEfectividad {
  score_global: number;
  etiqueta: string;
  componentes: MinutaComponenteEfectividad[] | Record<string, { valor: number; peso: number; justificacion: string }>;
  veredicto: string;
}

export interface MinutaGraficas {
  participacion?: Array<{ nombre: string; valor: number }>;
  efectividad_componentes?: Array<{ nombre: string; valor: number }>;
  prioridad_acciones?: Array<{ nombre: string; valor: number }>;
  participacion_kpi?: { principal: { nombre: string; porcentaje: number }; interlocutores_porcentaje: number };
  efectividad_desglose?: Array<{ componente: string; valor: number; emoji: string }>;
}

export interface MeetingMinutesData {
  meta: MinutaMeta;
  temas: MinutaTema[];
  decisiones: MinutaDecision[];
  acciones: {
    lista: MinutaAccionCompleta[];
    seguimiento: MinutaSeguimientoData;
  };
  acciones_incompletas: MinutaAccionIncompleta[];
  efectividad: MinutaEfectividad;
  graficas: MinutaGraficas;
}

// ─── Meeting Minutes v2 (Fireflies-style) ──────────────────────────

export interface MinutaV2Meta {
  titulo: string;
  tipo_reunion: string;
  categoria_interlocutor: string;
  fecha: string;
  duracion_minutos: number | null;
  participantes: { nombre: string; rol: string }[];
  idioma: 'es' | 'en';
}

export interface MinutaV2ChapterBullet {
  texto: string;
  segment_ref: number | null;
}

export interface MinutaV2Chapter {
  id: number;
  titulo: string;
  start_segment: number | null;
  start_time_sec: number | null;
  bullets: MinutaV2ChapterBullet[];
}

export interface MinutaV2Decision {
  id: number;
  titulo: string;
  descripcion: string;
  decidio: string;
  estado: 'confirmada' | 'tentativa' | 'diferida';
  condiciones: string | null;
  fecha_resolucion: string | null;
  cita: string;
  segment_ref: number | null;
}

export interface MinutaV2Accion {
  id: number;
  accion: string;
  responsable: string | null;
  fecha_limite: string | null;
  prioridad: 'alta' | 'media' | 'baja' | null;
  completa: boolean;
  falta: Array<'dueño' | 'fecha'> | null;
  cita: string | null;
  segment_ref: number | null;
}

export interface MinutaV2ProximaReunion {
  fecha: string | null;
  hora: string | null;
  proposito: string | null;
}

export interface MinutaV2Seguimiento {
  proxima_reunion: MinutaV2ProximaReunion | null;
  agenda_preliminar: string[];
  preparacion_requerida: MinutaPreparacionItem[];
  distribucion: string[];
}

export interface MeetingMinutesDataV2 {
  $schema: 'Minuta_v2';
  minuta_version: string;
  generado: string;
  meta: MinutaV2Meta;
  tldr: string;
  keywords: string[];
  chapters: MinutaV2Chapter[];
  decisiones: MinutaV2Decision[];
  acciones: MinutaV2Accion[];
  seguimiento: MinutaV2Seguimiento | null;
  efectividad?: MinutaEfectividad | null;
}

export type AnyMeetingMinutesData = MeetingMinutesData | MeetingMinutesDataV2;

export function isMeetingMinutesV2(data: unknown): data is MeetingMinutesDataV2 {
  return (
    typeof data === 'object' &&
    data !== null &&
    (data as { $schema?: unknown }).$schema === 'Minuta_v2'
  );
}

// ─── Conversation Types ─────────────────────────────────────────────

export interface OmiConversation {
  id: string;
  user_id: string | null;
  firebase_uid: string | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
  title: string;
  overview: string;
  emoji: string | null;
  category: string | null;
  action_items: ActionItem[] | null;
  events: OmiEvent[] | null;
  transcript_text: string | null;
  source: string | null;
  language: string | null;
  status: string | null;
  words_count: number | null;
  duration_seconds: number | null;
  communication_feedback: CommunicationFeedback | null;
  communication_feedback_v4: CommunicationFeedbackV4 | AnalysisSkipped | null;
  meeting_minutes_data: AnyMeetingMinutesData | null;
  /** Explicit analysis status field — source of truth for polling */
  analysis_status?: 'pending' | 'processing' | 'completed' | 'failed' | 'skipped' | 'quota_skipped' | null;
  /** Last DB write timestamp. Backend writes a heartbeat every 30s during async analysis,
   *  so when status='processing' this acts as a liveness signal: stale updated_at = stuck. */
  updated_at?: string | null;
  /** Description of the most recent analysis failure (set by backend when status='failed'). */
  analysis_error_message?: string | null;
  /** Stripe-style dedup key. UNIQUE on omi_conversations — present on cloud
   *  rows that were created via the idempotent save_conversation flow.
   *  Local rows expose the same value via cloud_idempotency_key (alias). */
  idempotency_key?: string | null;
  /** Local SQLite meeting ID (present when loaded from local storage) */
  _localId?: string;
  /** Estado REAL de la cola `sync_queue` para esta reunión (solo filas locales).
   *  Lo calcula Rust en `api_get_meetings_overview` con prioridad
   *  failed > in_progress > pending > completed; `none` = sin jobs.
   *  Campo aditivo: `mergeConversations` lo descarta con el spread `{...match}`
   *  al fusionar con la nube, que es lo correcto — ahí manda `analysis_status`. */
  _syncState?: LocalSyncState;
  /** `last_error` del job fallido más reciente, con su prefijo (`quota:`,
   *  `auth:`, `network:`, `dependency_failed:`…). Solo con `_syncState='failed'`. */
  _syncError?: string | null;
  /** Issue #05 fase 2: marca las filas que vinieron de la proyección ligera
   *  de `getOmiConversations` (`LIST_COLUMNS`) — ahí los 5 campos pesados
   *  (`communication_feedback`, `communication_feedback_v4`,
   *  `meeting_minutes_data`, `transcript_text`, `events`) llegan en `null` a
   *  propósito y las señales derivadas viven en los `_list*` de abajo.
   *  `undefined` en toda fila COMPLETA (`getOmiConversation`, local,
   *  `getOmiConversationsForAnalysis`) — ahí sí manda el JSONB real. */
  _projection?: 'list';
  /** Estado de análisis resuelto EN EL QUERY para la proyección ligera —
   *  espejo de `isFullAnalysis`/`isAnalysisSkipped`, pero sin necesitar el
   *  JSONB completo. Solo válido cuando `_projection === 'list'`. */
  _listAnalysis?: 'full' | 'skipped' | 'none';
  /** ¿Tiene minuta? derivado de `meeting_minutes_data->meta->>titulo`, no de
   *  `!!meeting_minutes_data` — ese truthiness pinta el badge "Minuta" a 3
   *  filas que solo traen `{"error": "..."}` sin minuta real (medido contra
   *  producción, ver CLAUDE.md issue #05). Solo válido con `_projection==='list'`. */
  _listHasMinuta?: boolean;
  /** `getCommScore` ya resuelto en el query (mismas reglas: `null` si
   *  skipped o `calidad_insumo.nivel==='baja'`). Solo válido con
   *  `_projection==='list'`; en fila completa `getCommScore` recalcula del
   *  JSONB real. */
  _listCommScore?: number | null;
}

/** Estado agregado de la cola de sync de una reunión local. */
export type LocalSyncState = 'pending' | 'in_progress' | 'failed' | 'completed' | 'none';

export interface ActionItem {
  description: string;
  completed?: boolean;
  assignee?: string;
  priority?: string;  // 'high' | 'medium' | 'low'
}

export interface OmiEvent {
  title: string;
  description?: string;
  start_time?: string;
  end_time?: string;
}

export interface CommunicationObservations {
  clarity?: string;
  structure?: string;
  objections?: string;
  calls_to_action?: string;
}

export interface CommunicationFeedback {
  // Scores numéricos (pueden no existir en todos los análisis)
  overall_score?: number;
  clarity?: number;
  engagement?: number;
  structure?: number;
  empatia?: number;
  vocabulario?: number;
  objetivo?: number;
  adaptacion?: number;
  // Textos
  feedback?: string;
  summary?: string;
  strengths?: string[];
  areas_to_improve?: string[];
  // Insights detallados por categoría
  observations?: CommunicationObservations;
  // Contadores y métricas detalladas
  counters?: {
    pero_count?: number;
    filler_words?: Record<string, number>;
    objection_words?: Record<string, number>;
    objections_made?: string[];
    objections_received?: string[];
  };
  radiografia?: {
    ratio_habla?: number;
    palabras_usuario?: number;
    palabras_otros?: number;
    muletillas_total?: number;
    muletillas_detectadas?: Record<string, number>;
    muletillas_frecuencia?: string;
  };
  preguntas?: {
    total_usuario?: number;
    total_otros?: number;
    preguntas_usuario?: string[];
    preguntas_otros?: string[];
  };
  temas?: {
    temas_tratados?: string[];
    acciones_usuario?: (string | { descripcion: string; tiene_fecha: boolean })[];
    temas_sin_cerrar?: (string | { tema: string; razon: string })[];
  };
  meeting_minutes?: string;
  patron?: {
    actual: string;
    evolucion: string;
    senales: string[];
    que_cambiaria: string;
  };
  insights?: Array<{
    dato: string;
    por_que: string;
    sugerencia: string;
  }>;
}

export interface OmiTranscriptSegment {
  id: string;
  conversation_id: string;
  segment_index: number;
  text: string;
  speaker: string | null;
  speaker_id: number | null;
  is_user: boolean | null;
  start_time: number;
  end_time: number;
}

/** Tope por defecto de `getOmiConversations` (issue #05 fase 2, D1). Antes la
 *  lista traía TODAS las filas del usuario sin límite (hasta 578 en producción,
 *  cada una con 3 JSONB pesados) — 200 filas ligeras cubre la lectura normal
 *  y el resto queda detrás de "Cargar más" en `ConversationsList`. */
export const LIST_DEFAULT_LIMIT = 200;

/**
 * Columnas de la proyección ligera de la lista (issue #05 fase 2, D1).
 * Sintaxis PostgREST `alias:columna->>clave` / `alias:columna->clave` — los
 * `->>` bajan texto, los `->` conservan el tipo JSONB original (para
 * `v4_calidad_global`, que puede ser objeto `{puntaje}` o número suelto).
 *
 * A propósito NO incluye `transcript_text`, `communication_feedback`,
 * `communication_feedback_v4`, `meeting_minutes_data` ni `events` — son los 5
 * campos pesados (fila promedio 8.5 KB, máx 99 KB en producción) que la lista
 * nunca renderiza completos. `action_items` SÍ se queda: pesa 141 B de media
 * (máx 2.8 KB), TasksList lo necesita íntegro y separarlo no compensa.
 */
const LIST_COLUMNS = [
  'id',
  'user_id',
  'firebase_uid',
  'created_at',
  'started_at',
  'finished_at',
  'updated_at',
  'title',
  'overview',
  'emoji',
  'category',
  'source',
  'language',
  'status',
  'words_count',
  'duration_seconds',
  'analysis_status',
  'analysis_error_message',
  'idempotency_key',
  'action_items',
  'v4_status:communication_feedback_v4->>status',
  'v4_reason:communication_feedback_v4->>reason',
  'v4_insumo_nivel:communication_feedback_v4->calidad_insumo->>nivel',
  'v4_calidad_global:communication_feedback_v4->calidad_global',
  'v4_resumen_puntuacion:communication_feedback_v4->resumen->puntuacion_global',
  'v1_overall_score:communication_feedback->overall_score',
  'minuta_titulo:meeting_minutes_data->meta->>titulo',
].join(',');

/** Fila cruda que devuelve Supabase para `LIST_COLUMNS` — los alias JSONB
 *  llegan sueltos (nombre de columna = alias), listos para `toListRow`. */
interface ListRowRaw {
  id: string;
  user_id: string | null;
  firebase_uid: string | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
  updated_at: string | null;
  title: string | null;
  overview: string | null;
  emoji: string | null;
  category: string | null;
  source: string | null;
  language: string | null;
  status: string | null;
  words_count: number | null;
  duration_seconds: number | null;
  analysis_status: string | null;
  analysis_error_message: string | null;
  idempotency_key: string | null;
  action_items: ActionItem[] | null;
  v4_status: string | null;
  v4_reason: string | null;
  v4_insumo_nivel: string | null;
  /** `->` (no `->>`): puede llegar como objeto `{puntaje: number, ...}` O
   *  como número suelto — ambos shapes conviven en producción. */
  v4_calidad_global: unknown;
  v4_resumen_puntuacion: number | null;
  v1_overall_score: number | null;
  minuta_titulo: string | null;
}

/**
 * Mapea una fila de `LIST_COLUMNS` al mismo shape ligero que ya produce
 * `getLocalConversations` (pesados en `null`), con las 4 señales derivadas
 * (`_list*`) que reemplazan a `isFullAnalysis`/`isAnalysisSkipped`/
 * `!!meeting_minutes_data`/`getCommScore` cuando la fila viene de aquí.
 *
 * `_listHasMinuta` usa `minuta_titulo != null` en vez de la vieja
 * `!!meeting_minutes_data`: medido contra producción, detecta 709/712 minutas
 * reales — las 3 que no detecta tienen `meeting_minutes_data =
 * {"error": "..."}` (sin minuta real), así que es una MEJORA, no una
 * regresión (ver CLAUDE.md issue #05).
 */
function toListRow(raw: ListRowRaw): OmiConversation {
  const skipped = raw.v4_status === 'skipped';
  const hasScoreSignal = raw.v4_calidad_global != null || raw.v4_resumen_puntuacion != null;
  const full = !skipped && (hasScoreSignal || raw.analysis_status === 'completed');

  // `v4_calidad_global` puede venir como objeto `{puntaje}` (shape nuevo) o
  // como número suelto (shape viejo) — mismo defensive-parsing que
  // `utils/scoring.ts::getCommScore` para el JSONB completo.
  let calidadGlobalPuntaje: number | null = null;
  const cg = raw.v4_calidad_global;
  if (typeof cg === 'number') {
    calidadGlobalPuntaje = cg;
  } else if (cg && typeof cg === 'object' && typeof (cg as Record<string, unknown>).puntaje === 'number') {
    calidadGlobalPuntaje = (cg as Record<string, unknown>).puntaje as number;
  }

  const isLowConfidence = raw.v4_insumo_nivel === 'baja';
  const listCommScore =
    skipped || isLowConfidence
      ? null
      : calidadGlobalPuntaje ?? raw.v4_resumen_puntuacion ?? (raw.v1_overall_score != null ? raw.v1_overall_score * 10 : null);

  return {
    id: raw.id,
    user_id: raw.user_id,
    firebase_uid: raw.firebase_uid,
    created_at: raw.created_at,
    started_at: raw.started_at,
    finished_at: raw.finished_at,
    title: raw.title ?? '',
    overview: raw.overview ?? '',
    emoji: raw.emoji,
    category: raw.category,
    action_items: raw.action_items,
    events: null,
    transcript_text: null,
    source: raw.source,
    language: raw.language,
    status: raw.status,
    words_count: raw.words_count,
    duration_seconds: raw.duration_seconds,
    communication_feedback: null,
    communication_feedback_v4: null,
    meeting_minutes_data: null,
    analysis_status: normalizeAnalysisStatus(raw.analysis_status),
    updated_at: raw.updated_at,
    analysis_error_message: raw.analysis_error_message,
    idempotency_key: raw.idempotency_key,
    _projection: 'list',
    _listAnalysis: skipped ? 'skipped' : full ? 'full' : 'none',
    _listHasMinuta: raw.minuta_titulo != null,
    _listCommScore: listCommScore,
  };
}

export async function getOmiConversations(
  userId?: string,
  opts: { limit?: number } = {}
): Promise<OmiConversation[]> {
  if (!userId) return [];

  const limit = opts.limit ?? LIST_DEFAULT_LIMIT;
  const t0 = Date.now();
  const userIdSuffix = userId.slice(-8);
  void fileLogger.info('conversations_service', 'getOmiConversations start', { userIdSuffix, limit });
  // Dual-emit a [POLL] para correlacionar en DevTools con el resto del flow
  // del polling. Critico para diagnosticar el bug "lista se cuelga post-stop":
  // si vemos start sin ok ni error, el cliente Supabase quedo envenenado.
  logPoll('getOmiConversations_start', { userIdSuffix, limit });

  const { data, error } = await supabase
    .schema('maity')
    .from('omi_conversations')
    .select(LIST_COLUMNS)
    .eq('user_id', userId)
    .eq('deleted', false)
    .order('created_at', { ascending: false })
    .limit(limit);

  const elapsedMs = Date.now() - t0;

  if (error) {
    const errShape = error as { code?: string; message?: string; details?: string; hint?: string };
    console.error('Error fetching omi conversations:', error);
    logPoll('getOmiConversations_error', {
      elapsedMs,
      limit,
      code: errShape.code ?? null,
      message: errShape.message ?? null,
      details: errShape.details ?? null,
      hint: errShape.hint ?? null,
    });
    void fileLogger.error('conversations_service', 'getOmiConversations fail', {
      code: error.code,
      message: error.message,
      durationMs: elapsedMs,
      limit,
    });
    throw error;
  }

  const rawRows = (data || []) as unknown as ListRowRaw[];
  const rows = rawRows.map(toListRow);
  // Bytes de la respuesta CRUDA (antes de proyectar) — es la métrica que
  // importa para comparar antes/después del recorte de columnas de D1.
  let bytes = 0;
  try {
    bytes = new Blob([JSON.stringify(data ?? [])]).size;
  } catch {
    // Blob no disponible (no debería pasar en el webview) — no bloquea el log.
  }
  logPoll('getOmiConversations_ok', { rows: rows.length, elapsedMs, limit, bytes });
  void fileLogger.info('conversations_service', 'getOmiConversations ok', {
    rows: rows.length,
    durationMs: elapsedMs,
    limit,
    bytes,
  });
  return rows;
}

/**
 * Proyección ligera para gamificación (issue #05 fase 1, C5).
 *
 * Gamificación es el único consumidor de la lista de conversaciones que NO
 * puede vivir con un `limit` (necesita filas legacy viejas para el radar y
 * las gráficas de progreso — `useProgressChartsData` promedia sobre
 * `communication_feedback` de cualquier antigüedad), así que no puede
 * compartir la queryKey `['omi-conversations', userId]` que la fase 2 va a
 * acotar. Comparte los MISMOS filtros/orden que `getOmiConversations`, pero
 * con un `select` explícito que excluye los tres campos pesados que
 * gamificación nunca mira: `transcript_text`, `meeting_minutes_data` y
 * `events` (juntos, ~7 de los 15 MB de la tabla).
 *
 * A propósito SIN `limit`: el fix real de fondo sería un RPC agregado en
 * Postgres (`get_user_progress_charts`) que calcule el radar/tendencia en el
 * servidor en vez de traer todas las filas al cliente — queda fuera de
 * alcance de este issue.
 */
export async function getOmiConversationsForAnalysis(userId?: string): Promise<OmiConversation[]> {
  if (!userId) return [];

  const t0 = Date.now();
  const userIdSuffix = userId.slice(-8);
  void fileLogger.info('conversations_service', 'getOmiConversationsForAnalysis start', { userIdSuffix });

  const { data, error } = await supabase
    .schema('maity')
    .from('omi_conversations')
    .select(
      'id,user_id,title,overview,emoji,category,created_at,duration_seconds,words_count,analysis_status,communication_feedback,communication_feedback_v4'
    )
    .eq('user_id', userId)
    .eq('deleted', false)
    .order('created_at', { ascending: false });

  const elapsedMs = Date.now() - t0;

  if (error) {
    console.error('Error fetching omi conversations (analysis projection):', error);
    void fileLogger.error('conversations_service', 'getOmiConversationsForAnalysis fail', {
      code: error.code,
      message: error.message,
      durationMs: elapsedMs,
    });
    throw error;
  }

  const rows = (data || []) as OmiConversation[];
  void fileLogger.info('conversations_service', 'getOmiConversationsForAnalysis ok', {
    rows: rows.length,
    durationMs: elapsedMs,
  });
  return rows;
}

// ─── Local SQLite Types ────────────────────────────────────────────

interface LocalMeetingMetadata {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  folder_path?: string | null;
  cloud_idempotency_key?: string | null;
}

/**
 * Fila de `api_get_meetings_overview` (Rust: `api::meetings_overview`).
 * Trae ya agregados palabras/duración y el estado real de la cola de sync,
 * así que la lista no necesita N llamadas de metadata ni inventar nulls.
 */
interface LocalMeetingOverview extends LocalMeetingMetadata {
  words_count: number;
  duration_seconds: number;
  sync_state: LocalSyncState;
  sync_error?: string | null;
  /** `analysis_status` que devolvió la nube en el finalize (leído del
   *  `result_data` del job completado). `quota_skipped` es la señal de que el
   *  plan agotó la cuota: el sync salió bien, lo que falta es el análisis. */
  analysis_status?: string | null;
}

/** Valores de `analysis_status` que el resto del código sabe interpretar
 *  (`derivePhase`, `ConversationDetail`). Un valor desconocido de la nube se
 *  descarta en vez de propagarse: mejor `null` (fila sin señal) que un estado
 *  que nadie sabe pintar. */
const KNOWN_ANALYSIS_STATUSES = [
  'pending',
  'processing',
  'completed',
  'failed',
  'skipped',
  'quota_skipped',
] as const;

function normalizeAnalysisStatus(
  raw: string | null | undefined
): OmiConversation['analysis_status'] {
  if (!raw) return null;
  return (KNOWN_ANALYSIS_STATUSES as readonly string[]).includes(raw)
    ? (raw as NonNullable<OmiConversation['analysis_status']>)
    : null;
}

interface LocalMeetingTranscript {
  id: string;
  text: string;
  timestamp: string;
  audio_start_time?: number | null;
  audio_end_time?: number | null;
  duration?: number | null;
  source_type?: string | null;
}

interface LocalMeetingDetails {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  transcripts: LocalMeetingTranscript[];
}

// ─── Local-first Conversations ─────────────────────────────────────

/**
 * Get conversations from local SQLite, mapped to OmiConversation format.
 * Fields not available locally (emoji, category, analysis, etc.) are null.
 */
export async function getLocalConversations(): Promise<OmiConversation[]> {
  try {
    // UN solo invoke: `api_get_meetings_overview` ya agrega palabras, duración y
    // estado de la cola en Rust. Antes eran `api_get_meetings` + N ×
    // `api_get_meeting_metadata` y los agregados se hardcodeaban a null, así que
    // la lista mostraba "0 palabras / Duración: --" con los datos ya en SQLite.
    const meetings = await invoke<LocalMeetingOverview[]>('api_get_meetings_overview');
    if (!meetings || meetings.length === 0) return [];

    return meetings.map((meeting) => ({
      id: meeting.id,
      user_id: null,
      firebase_uid: null,
      created_at: meeting.created_at,
      started_at: meeting.created_at,
      finished_at: null,
      title: meeting.title || 'Sin título',
      overview: '',
      emoji: null,
      category: null,
      action_items: null,
      events: null,
      transcript_text: null,
      source: 'local',
      language: null,
      status: null,
      words_count: meeting.words_count > 0 ? meeting.words_count : null,
      duration_seconds: meeting.duration_seconds > 0 ? meeting.duration_seconds : null,
      communication_feedback: null,
      communication_feedback_v4: null,
      meeting_minutes_data: null,
      idempotency_key: meeting.cloud_idempotency_key ?? null,
      // Se rellena el campo REAL (no uno aditivo) a propósito: `derivePhase` y
      // `ConversationDetail` ya saben leer `analysis_status`, y en las filas
      // fusionadas el spread de `mergeConversations` lo pisa con el de la nube,
      // que es la versión fresca. Un `_analysisStatus` paralelo obligaría a
      // enseñarle el campo nuevo a cada consumidor.
      analysis_status: normalizeAnalysisStatus(meeting.analysis_status),
      _localId: meeting.id,
      _syncState: meeting.sync_state ?? 'none',
      _syncError: meeting.sync_error ?? null,
    }));
  } catch (err) {
    console.warn('Error fetching local conversations:', err);
    return [];
  }
}

/**
 * Get full meeting details from local SQLite, mapped to OmiConversation format.
 * Includes transcript text built from local transcript segments.
 */
export async function getLocalMeetingDetail(meetingId: string): Promise<OmiConversation | null> {
  try {
    const details = await invoke<LocalMeetingDetails>('api_get_meeting', { meetingId, authToken: null });
    if (!details) return null;

    const transcriptText = details.transcripts
      .map((t) => {
        const speaker = t.source_type === 'user' ? 'Usuario' : 'Interlocutor';
        return `${speaker}: ${t.text}`;
      })
      .join('\n');

    const wordCount = details.transcripts.reduce((acc, t) => acc + t.text.split(/\s+/).length, 0);

    // Estimate duration from transcripts
    let durationSeconds: number | null = null;
    if (details.transcripts.length > 0) {
      const lastTranscript = details.transcripts[details.transcripts.length - 1];
      if (lastTranscript.audio_end_time) {
        durationSeconds = Math.round(lastTranscript.audio_end_time);
      }
    }

    return {
      id: meetingId,
      user_id: null,
      firebase_uid: null,
      created_at: details.created_at,
      started_at: details.created_at,
      finished_at: null,
      title: details.title || 'Sin título',
      overview: '',
      emoji: null,
      category: null,
      action_items: null,
      events: null,
      transcript_text: transcriptText || null,
      source: 'local',
      language: null,
      status: null,
      words_count: wordCount > 0 ? wordCount : null,
      duration_seconds: durationSeconds,
      communication_feedback: null,
      communication_feedback_v4: null,
      meeting_minutes_data: null,
    };
  } catch (err) {
    console.warn('Error fetching local meeting detail:', err);
    return null;
  }
}

/**
 * Merge local and cloud conversations.
 *
 * Primary path: deterministic match by `idempotency_key` (Stripe pattern).
 * Local rows carry the same UUID that was used as the UNIQUE key on the
 * cloud INSERT, so a key match means same conversation — no heuristics.
 *
 * Fallback: legacy rows (created before this fix) lack a key on either
 * side, so we fall back to started_at proximity (2 min). The match-by-title
 * approach was removed earlier because LLM-generated titles mutate post-analysis.
 */
export function mergeConversations(
  local: OmiConversation[],
  cloud: OmiConversation[]
): OmiConversation[] {
  const merged = new Map<string, OmiConversation>();

  // Index cloud by id and by idempotency_key for O(1) deterministic lookup.
  const cloudByKey = new Map<string, OmiConversation>();
  for (const c of cloud) {
    merged.set(c.id, c);
    if (c.idempotency_key) cloudByKey.set(c.idempotency_key, c);
  }

  for (const loc of local) {
    // 1. Deterministic match by idempotency_key
    if (loc.idempotency_key && cloudByKey.has(loc.idempotency_key)) {
      const match = cloudByKey.get(loc.idempotency_key)!;
      merged.set(match.id, { ...match, _localId: loc._localId ?? loc.id });
      continue;
    }

    // 2. Legacy fallback: started_at proximity within 2 min (only triggers
    // when neither side has the idempotency_key — i.e. rows created before
    // this fix landed).
    const heuristicMatch = cloud.find((c) => {
      if (c.idempotency_key || loc.idempotency_key) return false;
      const cloudTime = new Date(c.started_at || c.created_at).getTime();
      const localTime = new Date(loc.started_at || loc.created_at).getTime();
      return Math.abs(cloudTime - localTime) < 2 * 60 * 1000;
    });

    if (heuristicMatch) {
      merged.set(heuristicMatch.id, { ...heuristicMatch, _localId: loc._localId ?? loc.id });
    } else {
      const localId = loc._localId || loc.id;
      merged.set(`local:${localId}`, loc);
    }
  }

  // Sort by created_at descending
  return Array.from(merged.values()).sort(
    (a, b) => new Date(b.created_at).getTime() - new Date(a.created_at).getTime()
  );
}

export async function getOmiConversation(conversationId: string): Promise<OmiConversation | null> {
  const t0 = performance.now();
  const { data, error } = await supabase
    .schema('maity')
    .from('omi_conversations')
    .select('*')
    .eq('id', conversationId)
    .single();
  const elapsedMs = Math.round(performance.now() - t0);

  if (error) {
    // PostgrestError shape: { code, message, details, hint }; the underlying
    // HTTP status is not always exposed by supabase-js, but `code` covers
    // RLS denial (401/403 -> "PGRST301" o similar) y network blips.
    const errShape = error as { code?: string; message?: string; details?: string; hint?: string };
    logPoll('getOmiConversation_error', {
      conversationId,
      elapsedMs,
      code: errShape.code ?? null,
      message: errShape.message ?? null,
      details: errShape.details ?? null,
      hint: errShape.hint ?? null,
    });
    console.error('Error fetching omi conversation:', error);
    throw error;
  }

  const conversation = data as OmiConversation | null;
  // Detail loads (?id=, post-sync navigation and live refreshes) bypass the
  // merged list. Recover the SQLite identity using only the exact sync key;
  // a cloud UUID is never a local meeting ID. Rust scopes this lookup to the
  // active account and rejects ambiguous matches.
  if (conversation?.idempotency_key) {
    try {
      const localId = await invoke<string | null>('api_resolve_local_meeting_id', {
        idempotencyKey: conversation.idempotency_key,
      });
      if (localId) return { ...conversation, _localId: localId };
    } catch {
      // Cloud reading remains usable if local storage is temporarily unavailable.
      console.warn('Could not resolve the local recording for this conversation.');
    }
  }
  return conversation;
}

/**
 * Lightweight status check — only fetches analysis_status, not the full V4 JSON.
 * Used by the polling service to avoid downloading heavy payloads every cycle.
 */
export async function checkAnalysisStatus(
  conversationId: string
): Promise<string | null> {
  const { data, error } = await supabase
    .schema('maity')
    .from('omi_conversations')
    .select('analysis_status')
    .eq('id', conversationId)
    .single();

  if (error || !data) return null;
  return (data as { analysis_status: string | null }).analysis_status ?? null;
}

export async function getOmiTranscriptSegments(conversationId: string): Promise<OmiTranscriptSegment[]> {
  const { data, error } = await supabase
    .schema('maity')
    .from('omi_transcript_segments')
    .select('*')
    .eq('conversation_id', conversationId)
    .order('segment_index', { ascending: true });

  if (error) {
    console.error('Error fetching transcript segments:', error);
    throw error;
  }

  return data || [];
}

// `getOmiStats`/`OmiStats` se eliminaron en ago-2026 (#74): no tenían consumidores
// y leían `resumen.puntuacion_global` + dimensiones (`emociones`, `formalidad`,
// `muletillas`) que la rúbrica 6.x ya no escribe → habrían devuelto ceros.
// Para puntajes agregados usar `utils/scoring.ts::getCommScore`.

// --- Save / Update interfaces and functions ---

export interface SaveConversationData {
  user_id: string;
  title?: string;
  started_at: string;
  finished_at: string;
  transcript_text: string;
  source?: string;
  language?: string;
  words_count?: number;
  duration_seconds?: number;
  /** Stripe-style key. With UNIQUE (idempotency_key) on omi_conversations,
   * a retry of save_conversation collapses to the original row. */
  idempotency_key?: string;
}

export interface SaveSegmentData {
  segment_index: number;
  text: string;
  speaker: string;
  speaker_id: number;
  is_user: boolean;
  start_time: number;
  end_time: number;
}

export interface UpdateEvaluationData {
  title?: string;
  overview?: string;
  emoji?: string;
  category?: string;
  action_items?: ActionItem[];
  communication_feedback?: CommunicationFeedback;
}

/**
 * ESPEJO EN RUST: el shape de `row` (y el de `saveTranscriptSegments` más abajo)
 * está replicado 1:1 en `src-tauri/src/cloud_sync/executors.rs`, que es quien
 * hace estas dos escrituras cuando el consumidor de `sync_queue` corre headless
 * (ventana oculta en el tray, WebView2 suspende este JS). Cualquier cambio de
 * keys/defaults debe ir en AMBOS lados — el golden test de `executors.rs` falla
 * si divergen.
 */
export async function saveConversationToSupabase(
  data: SaveConversationData
): Promise<string> {
  const row = {
    user_id: data.user_id,
    title: data.title ?? null,
    started_at: data.started_at,
    finished_at: data.finished_at,
    transcript_text: data.transcript_text,
    source: data.source ?? 'maity_desktop',
    language: data.language ?? null,
    words_count: data.words_count ?? null,
    duration_seconds: data.duration_seconds ?? null,
    ...(data.idempotency_key ? { idempotency_key: data.idempotency_key } : {}),
  };

  // When an idempotency_key is provided, use UPSERT on its UNIQUE constraint
  // so retries return the original row's id (no duplicate INSERTs). This is
  // the canonical pattern Stripe uses for safe POST retries.
  // Ref: https://stripe.com/docs/api/idempotent_requests
  const query = data.idempotency_key
    ? supabase
        .schema('maity')
        .from('omi_conversations')
        .upsert(row, { onConflict: 'idempotency_key', ignoreDuplicates: false })
    : supabase.schema('maity').from('omi_conversations').insert(row);

  const { data: inserted, error } = await query.select('id').single();

  if (error) {
    console.error('Error saving conversation to Supabase:', error);
    throw error;
  }

  return inserted.id;
}

export async function saveTranscriptSegments(
  conversationId: string,
  userId: string,
  segments: SaveSegmentData[]
): Promise<void> {
  if (segments.length === 0) return;

  const rows = segments.map((seg) => ({
    conversation_id: conversationId,
    user_id: userId,
    segment_index: seg.segment_index,
    text: seg.text,
    speaker: seg.speaker,
    speaker_id: seg.speaker_id,
    is_user: seg.is_user,
    start_time: seg.start_time,
    end_time: seg.end_time,
  }));

  const { error } = await supabase
    .schema('maity')
    .from('omi_transcript_segments')
    .insert(rows);

  if (error) {
    console.error('Error saving transcript segments:', error);
    throw error;
  }
}

/**
 * Server-side regeneration of meeting minutes for a conversation.
 *
 * Calls the cloud `POST /api/conversations { action: 'generate-minutes' }`
 * via a Tauri command (so the request goes from the Rust process and CORS
 * doesn't apply). The endpoint is owner-or-admin gated and rate-limited
 * per non-admin user (default 10 distinct conversations regenerated / 24h).
 *
 * On success the cloud has already persisted the new payload into Supabase,
 * so the caller can either refetch the conversation or use the returned
 * `meeting_minutes_data` directly.
 */
export async function regenerateMinutes(
  conversationId: string
): Promise<AnyMeetingMinutesData> {
  const { invoke } = await import('@tauri-apps/api/core');

  const { data: { session } } = await supabase.auth.getSession();
  if (!session?.access_token) {
    throw new Error('No hay sesión activa. Por favor inicia sesión de nuevo.');
  }

  const result = await invoke<{
    ok: boolean;
    conversation_id?: string;
    meeting_minutes_data?: AnyMeetingMinutesData;
    processing_time_ms?: number;
    error?: string;
  }>('regenerate_minutes_cloud', {
    conversationId,
    accessToken: session.access_token,
  });

  if (!result.ok || !result.meeting_minutes_data) {
    throw new Error(result.error || 'No se pudo regenerar la minuta');
  }

  return result.meeting_minutes_data;
}

/**
 * Resultado de `retryAnalysisCloud`.
 * `status === 'processing'` → el análisis quedó despachado (202).
 * `skipped` → la fila ya estaba `completed`/`skipped`, no-op del servidor (200).
 */
export interface RetryAnalysisResult {
  status?: string;
  skipped?: string;
}

/**
 * Re-dispara el análisis en la nube vía `POST /api/conversations
 * { action: 'retry_analysis' }` (a través de Rust, sin CORS).
 *
 * Es el camino para recuperar el análisis V4 de una conversación que se quedó
 * en `quota_skipped` porque el plan no daba: desde ese estado el servidor
 * **cobra la unidad** del plan vigente y despacha SOLO `communication` — la
 * minuta ya existe y regenerarla pisaría una que el usuario pudo rehacer a
 * mano (issues Sixale730/maity#138 y #69 de este repo).
 *
 * NO confundir con `reanalyzeConversation`, que llama a `finalize`: ese camino
 * re-despacha también la minuta y no pasa por la política de cobro
 * (`decideRetryPlan`) del servidor.
 *
 * Un 403 por cuota agotada llega como `Error('quota:{json}')` — parsearlo con
 * `parseQuotaError` de `@/lib/quotaErrors`.
 */
export async function retryAnalysisCloud(
  conversationId: string
): Promise<RetryAnalysisResult> {
  const { invoke } = await import('@tauri-apps/api/core');

  const { data: { session } } = await supabase.auth.getSession();
  if (!session?.access_token) {
    throw new Error('No hay sesión activa. Por favor inicia sesión de nuevo.');
  }

  const result = await invoke<{
    ok: boolean;
    conversation_id?: string;
    status?: string;
    skipped?: string;
    error?: string;
  }>('retry_analysis_cloud', {
    conversationId,
    accessToken: session.access_token,
  });

  if (!result.ok) {
    throw new Error(result.error || 'No se pudo reintentar el análisis');
  }

  return { status: result.status, skipped: result.skipped };
}

export async function reanalyzeConversation(
  conversationId: string,
  _transcriptText: string, // No longer used — finalize reads segments from Supabase
  _language: string = 'es'
): Promise<OmiConversation> {
  const { invoke } = await import('@tauri-apps/api/core');

  // 1. Get current session JWT
  const { data: { session } } = await supabase.auth.getSession();
  if (!session?.access_token) {
    throw new Error('No hay sesión activa. Por favor inicia sesión de nuevo.');
  }

  // 2. Get conversation to read duration_seconds
  const conversation = await getOmiConversation(conversationId);
  if (!conversation) {
    throw new Error('Conversación no encontrada');
  }

  // 3. Call finalize endpoint via Rust (no CORS)
  const result = await invoke<{ ok: boolean; error?: string }>('finalize_conversation_cloud', {
    conversationId,
    durationSeconds: conversation.duration_seconds || 0,
    accessToken: session.access_token,
  });

  if (!result.ok) {
    throw new Error(result.error || 'Error al analizar la conversación');
  }

  // 4. Re-fetch and return updated conversation (finalize already wrote to Supabase)
  const updated = await getOmiConversation(conversationId);
  if (!updated) {
    throw new Error('No se pudo obtener la conversación actualizada');
  }

  return updated;
}

export async function toggleActionItemCompleted(
  conversationId: string,
  itemIndex: number,
  completed: boolean
): Promise<void> {
  // Fetch current action_items
  const conversation = await getOmiConversation(conversationId);
  if (!conversation || !conversation.action_items) {
    throw new Error('Conversación o action_items no encontrados');
  }

  const updatedItems = [...conversation.action_items];
  if (itemIndex < 0 || itemIndex >= updatedItems.length) {
    throw new Error('Índice de action_item fuera de rango');
  }

  updatedItems[itemIndex] = { ...updatedItems[itemIndex], completed };

  const { error } = await supabase
    .schema('maity')
    .from('omi_conversations')
    .update({ action_items: updatedItems })
    .eq('id', conversationId);

  if (error) {
    console.error('Error toggling action item:', error);
    throw error;
  }
}

export async function updateConversationEvaluation(
  conversationId: string,
  data: UpdateEvaluationData
): Promise<void> {
  const updatePayload: Record<string, unknown> = {};

  if (data.title !== undefined) updatePayload.title = data.title;
  if (data.overview !== undefined) updatePayload.overview = data.overview;
  if (data.emoji !== undefined) updatePayload.emoji = data.emoji;
  if (data.category !== undefined) updatePayload.category = data.category;
  if (data.action_items !== undefined) updatePayload.action_items = data.action_items;
  if (data.communication_feedback !== undefined) {
    updatePayload.communication_feedback = data.communication_feedback;
  }

  const { error } = await supabase
    .schema('maity')
    .from('omi_conversations')
    .update(updatePayload)
    .eq('id', conversationId);

  if (error) {
    console.error('Error updating conversation evaluation:', error);
    throw error;
  }
}

// ============================================================================
// FORM RESPONSES (self-assessment questionnaire)
// ============================================================================

export interface FormResponse {
  q5?: string; q6?: string;   // Claridad
  q7?: string; q8?: string;   // Adaptación
  q9?: string; q10?: string;  // Persuasión
  q11?: string; q12?: string; // Estructura
  q13?: string; q14?: string; // Propósito
  q15?: string; q16?: string; // Empatía
}

export async function getFormResponses(userId: string): Promise<FormResponse | null> {
  const { data, error } = await supabase
    .schema('maity')
    .from('form_responses')
    .select('q5, q6, q7, q8, q9, q10, q11, q12, q13, q14, q15, q16')
    .eq('user_id', userId)
    .order('updated_at', { ascending: false })
    .limit(1)
    .maybeSingle();
  if (error || !data) return null;
  return data;
}
