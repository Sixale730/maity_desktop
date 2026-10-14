/**
 * Constantes de TODOS los eventos Tauri (emit/emitTo/listen/once).
 *
 * ESPEJO EXACTO de `src-tauri/src/events.rs` — el lint pre-build
 * (`scripts/lint-tauri-events.js`) falla si los sets de strings divergen, y
 * también si un call site usa un string literal inline en vez de estas
 * constantes.
 *
 * Los eventos DOM custom (`sync-status-changed`, `finalize-completed`, etc.)
 * NO van aquí: son otro bus (window.dispatchEvent), no eventos Tauri.
 *
 * Convención de nombres: kebab-case del evento → SCREAMING_SNAKE_CASE.
 */
export const TauriEvent = {
  // ── App / lifecycle ───────────────────────────────────────────────────────
  APP_READY: 'app-ready',
  DB_INIT_FAILED: 'db-init-failed',
  DATABASE_INITIALIZED: 'database-initialized',
  FIRST_LAUNCH_DETECTED: 'first-launch-detected',
  DEEP_LINK_RECEIVED: 'deep-link-received',
  INCIDENT_DETECTED: 'incident-detected',

  // ── Auth (OAuth localhost server) ─────────────────────────────────────────
  AUTH_CODE_RECEIVED: 'auth-code-received',
  AUTH_SERVER_STOPPED: 'auth-server-stopped',

  // ── Grabación ─────────────────────────────────────────────────────────────
  RECORDING_STARTED: 'recording-started',
  RECORDING_STOPPED: 'recording-stopped',
  RECORDING_PAUSED: 'recording-paused',
  RECORDING_RESUMED: 'recording-resumed',
  RECORDING_ERROR: 'recording-error',
  RECORDING_SAVED: 'recording-saved',
  RECORDING_AUDIO_LEVELS: 'recording-audio-levels',
  RECORDING_SHUTDOWN_PROGRESS: 'recording-shutdown-progress',
  RECORDING_START_COMPLETE: 'recording-start-complete',
  RECORDING_STOP_COMPLETE: 'recording-stop-complete',
  RECORDING_PAUSED_REMINDER: 'recording-paused-reminder',
  TRAY_RECORDING_STARTED: 'tray-recording-started',
  AUDIO_LEVELS: 'audio-levels',
  SPEECH_DETECTED: 'speech-detected',
  MICROPHONE_FALLBACK: 'microphone-fallback',
  MIC_LOOPBACK_WARNING: 'mic-loopback-warning',
  MIC_SILENCE_WARNING: 'mic-silence-warning',
  /**
   * Falla clasificada al abrir un dispositivo de captura.
   * Payload: `AudioDeviceErrorPayload` (ver abajo).
   *
   * Ramificar SIEMPRE por `code`, nunca por substring de `raw`: Windows
   * traduce sus mensajes de error, así que un `includes('microphone')`
   * funciona en inglés y falla en español.
   */
  AUDIO_DEVICE_ERROR: 'audio-device-error',
  BLUETOOTH_MIC_AVOIDED: 'bluetooth-mic-avoided',
  DEVICE_PICKER_SELECTED: 'device-picker-selected',
  SYSTEM_AUDIO_STARTED: 'system-audio-started',
  SYSTEM_AUDIO_STOPPED: 'system-audio-stopped',

  // ── Widget flotante / coach-float (ventanas secundarias) ─────────────────
  WIDGET_REQUEST_START_RECORDING: 'widget-request-start-recording',
  RECORDING_WIDGET_VISIBILITY_CHANGED: 'recording-widget-visibility-changed',
  COACH_FLOAT_VISIBILITY_CHANGED: 'coach-float-visibility-changed',

  // ── Transcripción ─────────────────────────────────────────────────────────
  TRANSCRIPT_UPDATE: 'transcript-update',
  TRANSCRIPTION_ERROR: 'transcription-error',
  TRANSCRIPTION_WARNING: 'transcription-warning',
  TRANSCRIPTION_PROGRESS: 'transcription-progress',
  TRANSCRIPTION_BACKPRESSURE: 'transcription-backpressure',
  TRANSCRIPTION_LAG_WARNING: 'transcription-lag-warning',
  TRANSCRIPTION_LAG_UPDATE: 'transcription-lag-update',
  TRANSCRIPTION_FINISHING: 'transcription-finishing',
  TRANSCRIPTION_QUEUE_COMPLETE: 'transcription-queue-complete',
  TRANSCRIPTION_SUMMARY: 'transcription-summary',
  TRANSCRIPTION_COMPLETE: 'transcription-complete',
  TRANSCRIPTION_PRELOAD_COMPLETED: 'transcription-preload-completed',
  TRANSCRIPT_CHUNK_LOSS_DETECTED: 'transcript-chunk-loss-detected',
  DIARIZATION_STATUS: 'diarization-status',

  // ── Coach (live feedback + evaluación + setup) ────────────────────────────
  COACH_TIP_UPDATE: 'coach-tip-update',
  // Solo ttfb_first_tip_ms (sin listener); el session-summary va por el outbox nativo.
  COACH_METRICS: 'coach-metrics',
  COACH_ENGINE_READY: 'coach-engine-ready',
  COACH_EVAL_COMPLETE: 'coach-eval-complete',
  COACH_EVAL_ERROR: 'coach-eval-error',
  COACH_SETUP_PROGRESS: 'coach-setup-progress',
  COACH_GGUF_DOWNLOAD_PROGRESS: 'coach-gguf-download-progress',
  COACH_GGUF_DOWNLOAD_COMPLETE: 'coach-gguf-download-complete',
  COACH_GGUF_DOWNLOAD_ERROR: 'coach-gguf-download-error',
  MEETING_METRICS: 'meeting-metrics',

  // ── Cloud sync (sesión Supabase viva en Rust) ─────────────────────────────
  // Rust refrescó el par de tokens headless; AuthContext lo propaga a
  // supabase-js con setSession (el refresh_token rota: sin propagar, el
  // siguiente refresh del cliente JS daría invalid_grant → logout espontáneo).
  CLOUD_SESSION_REFRESHED: 'cloud-session-refreshed',
  // El refresh_token murió (invalid_grant); Rust ya limpió su copia.
  CLOUD_SESSION_EXPIRED: 'cloud-session-expired',
  // Transición de un job de sync_queue en el loop consumidor de Rust.
  // cloudSyncWorker.ts lo reenvía al bus DOM como CustomEvent('sync-status-changed').
  // Payload: { meetingId, jobType, status: 'completed'|'retrying'|'failed', error? }.
  CLOUD_SYNC_STATUS_CHANGED: 'cloud-sync-status-changed',

  // ── Meeting detector ──────────────────────────────────────────────────────
  MEETING_DETECTED: 'meeting-detected',
  START_RECORDING_FROM_DETECTOR: 'start-recording-from-detector',

  // ── Burbuja de reunión (meeting_bubble/, mic en uso) ──────────────────────
  // Solo Rust → coach-float (emit_to). Payload: MeetingBubbleState.
  MEETING_BUBBLE_STATE: 'meeting-bubble-state',

  // ── Grabación programada (scheduler) ──────────────────────────────────────
  SCHEDULED_RECORDING_STATUS: 'scheduled-recording-status',
  SCHEDULED_RECORDING_SKIPPED: 'scheduled-recording-skipped',
  // Rotación por hora (Incremento 4): resetear buffer + encolar sync SIN navegar.
  SCHEDULED_SEGMENT_ROTATED: 'scheduled-segment-rotated',
  // Cierre por hora fija headless (gap #54): Rust ya guardó; solo limpiar buffer.
  SCHEDULED_JORNADA_CLOSED: 'scheduled-jornada-closed',
  // Estado de la transcripción por lote (F3): pending/processing/ready/discarded/failed.
  BATCH_TRANSCRIPTION_STATUS: 'batch-transcription-status',

  // ── Modelos: Whisper (nombres genéricos legacy) + config ─────────────────
  MODEL_LOADING_STARTED: 'model-loading-started',
  MODEL_LOADING_COMPLETED: 'model-loading-completed',
  MODEL_LOADING_FAILED: 'model-loading-failed',
  MODEL_DOWNLOAD_PROGRESS: 'model-download-progress',
  MODEL_DOWNLOAD_COMPLETE: 'model-download-complete',
  MODEL_DOWNLOAD_ERROR: 'model-download-error',
  MODEL_CONFIG_UPDATED: 'model-config-updated',

  // ── Modelos: Parakeet ─────────────────────────────────────────────────────
  PARAKEET_MODEL_LOADING_STARTED: 'parakeet-model-loading-started',
  PARAKEET_MODEL_LOADING_COMPLETED: 'parakeet-model-loading-completed',
  PARAKEET_MODEL_LOADING_FAILED: 'parakeet-model-loading-failed',
  PARAKEET_MODEL_DOWNLOAD_PROGRESS: 'parakeet-model-download-progress',
  PARAKEET_MODEL_DOWNLOAD_COMPLETE: 'parakeet-model-download-complete',
  PARAKEET_MODEL_DOWNLOAD_ERROR: 'parakeet-model-download-error',

  // ── Modelos: Moonshine ────────────────────────────────────────────────────
  MOONSHINE_MODEL_LOADING_STARTED: 'moonshine-model-loading-started',
  MOONSHINE_MODEL_LOADING_COMPLETED: 'moonshine-model-loading-completed',
  MOONSHINE_MODEL_LOADING_FAILED: 'moonshine-model-loading-failed',
  MOONSHINE_MODEL_DOWNLOAD_PROGRESS: 'moonshine-model-download-progress',
  MOONSHINE_MODEL_DOWNLOAD_COMPLETE: 'moonshine-model-download-complete',
  MOONSHINE_MODEL_DOWNLOAD_ERROR: 'moonshine-model-download-error',

  // ── Modelos: Canary ───────────────────────────────────────────────────────
  CANARY_MODEL_LOADING_STARTED: 'canary-model-loading-started',
  CANARY_MODEL_LOADING_COMPLETED: 'canary-model-loading-completed',
  CANARY_MODEL_LOADING_FAILED: 'canary-model-loading-failed',
  CANARY_MODEL_DOWNLOAD_PROGRESS: 'canary-model-download-progress',
  CANARY_MODEL_DOWNLOAD_COMPLETE: 'canary-model-download-complete',
  CANARY_MODEL_DOWNLOAD_ERROR: 'canary-model-download-error',

  // ── Modelos: Ollama ───────────────────────────────────────────────────────
  OLLAMA_MODEL_DOWNLOAD_PROGRESS: 'ollama-model-download-progress',
  OLLAMA_MODEL_DOWNLOAD_COMPLETE: 'ollama-model-download-complete',
  OLLAMA_MODEL_DOWNLOAD_ERROR: 'ollama-model-download-error',

  // ── Modelos: Built-in AI (summary engine sidecar) ─────────────────────────
  BUILTIN_AI_DOWNLOAD_PROGRESS: 'builtin-ai-download-progress',
} as const

/** Nombre de evento Tauri válido (uno de los valores de TauriEvent). */
export type TauriEventName = (typeof TauriEvent)[keyof typeof TauriEvent]

/**
 * Estado de un segmento en la cola de transcripción por lote (F3/F4).
 *
 * `pending → processing → ready | discarded | failed`. OJO: `processing → pending`
 * también ocurre — es un reintento del planner, no un retroceso de la UI.
 */
export type BatchTranscriptionStatus =
  | 'pending'
  | 'processing'
  | 'ready'
  | 'discarded'
  | 'failed'

/** Quién originó el segmento (espejo de `trigger_kind` en `batch_transcription_queue`). */
export type BatchTranscriptionTrigger =
  | 'manual'
  | 'rotation'
  | 'auto_close'
  | 'crash_recovery'

/**
 * Payload de `TauriEvent.BATCH_TRANSCRIPTION_STATUS`.
 *
 * `meetingId` sólo existe en `ready` (la reunión se crea al terminar el job);
 * `trigger` es aditivo y sirve SÓLO para textos/decisiones de UI.
 */
export interface BatchTranscriptionStatusPayload {
  meetingId: string | null
  folderPath: string
  status: BatchTranscriptionStatus
  trigger?: BatchTranscriptionTrigger | null
  /** Por qué espera un `pending` (aditivo, 0.2.64): memoria, CPU o modo apagado. */
  deferred?: 'memory' | 'cpu' | 'mode_off' | null
  /** Motivo de un `discarded`/`failed` (p. ej. `no_speech`); aditivo. */
  reason?: string | null
}

/** Fase de la burbuja de reunión (espejo de `meeting_bubble::tracker::BubblePhase`). */
export type MeetingBubblePhase =
  | 'idle'
  | 'detected'
  | 'recording_confirm'
  | 'ending'

/**
 * Payload de `TauriEvent.MEETING_BUBBLE_STATE` y respuesta de
 * `meeting_bubble_get_state` (espejo de `meeting_bubble::tracker::BubbleState`).
 *
 * `endsAtMs` es epoch en ms (reloj de pared): plazo del aviso `detected`
 * (30 s), de `recording_confirm` (3 s) o de la cuenta regresiva de `ending`
 * (60 s). `seq` sube en cada cambio de estado.
 */
export interface MeetingBubbleState {
  phase: MeetingBubblePhase
  app: string | null
  source: 'desktop' | 'browser' | null
  endsAtMs: number | null
  seq: number
}

/** Acción de remediación sugerida por Rust para un error de dispositivo. */
export type AudioDeviceRemediation =
  | 'open_microphone_privacy_settings'
  | 'open_device_picker'

/**
 * Payload de `TauriEvent.AUDIO_DEVICE_ERROR`.
 *
 * Espejo de `audio::device_errors::AudioDeviceErrorPayload` (Rust).
 * `raw` es el texto del sistema, ya localizado: sirve para logs y reportes,
 * nunca para decidir. La lógica va por `code`.
 */
export interface AudioDeviceErrorPayload {
  code:
    | 'mic_permission_denied'
    | 'mic_not_found'
    | 'mic_in_use'
    | 'mic_format_unsupported'
    | 'audio_unknown'
  userMessage: string
  actionable: boolean
  remediation: AudioDeviceRemediation | null
  raw: string
}
