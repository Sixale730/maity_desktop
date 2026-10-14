// events.rs
//
// Constantes de TODOS los eventos Tauri del proceso (emit/emit_to/listen).
// Fuente de verdad única: el espejo TS vive en `src/lib/tauri-events.ts` y
// AMBOS archivos deben contener exactamente el mismo set de strings — el lint
// pre-build (`scripts/lint-tauri-events.js`) falla si divergen, y también si
// un call site usa un string literal inline en vez de estas constantes.
//
// Motivación (jul-2026): 90 eventos duplicados a mano entre Rust y TS
// produjeron 4 listeners huérfanos (incluido el typo `transcript-error` vs
// `transcription-error`) y una constante definida dos veces.
//
// Convención de nombres: kebab-case del evento → SCREAMING_SNAKE_CASE.

// ── App / lifecycle ─────────────────────────────────────────────────────────
pub const APP_READY: &str = "app-ready";
pub const DB_INIT_FAILED: &str = "db-init-failed";
pub const DATABASE_INITIALIZED: &str = "database-initialized";
pub const FIRST_LAUNCH_DETECTED: &str = "first-launch-detected";
pub const DEEP_LINK_RECEIVED: &str = "deep-link-received";
/// Incidente con consentimiento (#61): Rust detectó un umbral crítico de RAM
/// sostenido, un panic del proceso anterior, o el usuario lo pidió. Payload
/// `{ kind: "app-rss-critical"|"system-memory-pressure"|"rust-panic"|"manual",
/// ts_ms, message, detail }`. Push best-effort: el mismo incidente queda en
/// `take_pending_incident` (pull) porque WebView2 suspende el JS oculto.
pub const INCIDENT_DETECTED: &str = "incident-detected";

// ── Auth (OAuth localhost server) ───────────────────────────────────────────
pub const AUTH_CODE_RECEIVED: &str = "auth-code-received";
pub const AUTH_SERVER_STOPPED: &str = "auth-server-stopped";

// ── Grabación ───────────────────────────────────────────────────────────────
pub const RECORDING_STARTED: &str = "recording-started";
pub const RECORDING_STOPPED: &str = "recording-stopped";
pub const RECORDING_PAUSED: &str = "recording-paused";
pub const RECORDING_RESUMED: &str = "recording-resumed";
pub const RECORDING_ERROR: &str = "recording-error";
pub const RECORDING_SAVED: &str = "recording-saved";
pub const RECORDING_AUDIO_LEVELS: &str = "recording-audio-levels";
pub const RECORDING_SHUTDOWN_PROGRESS: &str = "recording-shutdown-progress";
pub const RECORDING_START_COMPLETE: &str = "recording-start-complete";
pub const RECORDING_STOP_COMPLETE: &str = "recording-stop-complete";
pub const RECORDING_PAUSED_REMINDER: &str = "recording-paused-reminder";
pub const TRAY_RECORDING_STARTED: &str = "tray-recording-started";
pub const AUDIO_LEVELS: &str = "audio-levels";
pub const SPEECH_DETECTED: &str = "speech-detected";
pub const MICROPHONE_FALLBACK: &str = "microphone-fallback";
pub const MIC_LOOPBACK_WARNING: &str = "mic-loopback-warning";
/// Watchdog: el mic lleva N s sin audio durante grabación activa. Payload:
/// `{ device: string|null, silenceSecs: number, mode: "silent"|"stalled" }`.
/// Latch: una alerta por episodio; se rearma cuando vuelve audio audible.
pub const MIC_SILENCE_WARNING: &str = "mic-silence-warning";
/// Falla clasificada al abrir un dispositivo de captura. Payload:
/// `{ code: string, userMessage: string, actionable: boolean,
/// remediation: "open_microphone_privacy_settings"|"open_device_picker"|null,
/// raw: string }`.
///
/// El `code` sale de `audio::device_errors`, que clasifica por HRESULT y NO por
/// el mensaje del sistema (Windows lo traduce). La UI debe ramificar por `code`
/// —nunca por substring de `raw`— y ofrecer `remediation` como acción.
pub const AUDIO_DEVICE_ERROR: &str = "audio-device-error";
/// Se evitó grabar con el micrófono de unos audífonos Bluetooth para no
/// conmutarlos de A2DP a HFP (ver `audio::bluetooth_guard`). Payload:
/// `{ outputDevice: string, bluetoothMic: string, substituteMic: string|null,
/// applied: boolean }`. `applied:false` = no había alterno y se grabará con el
/// Bluetooth igual (el audio del usuario sonará en mono).
pub const BLUETOOTH_MIC_AVOIDED: &str = "bluetooth-mic-avoided";
pub const DEVICE_PICKER_SELECTED: &str = "device-picker-selected";
pub const SYSTEM_AUDIO_STARTED: &str = "system-audio-started";
pub const SYSTEM_AUDIO_STOPPED: &str = "system-audio-stopped";

// ── Widget flotante / coach-float (ventanas secundarias) ───────────────────
pub const WIDGET_REQUEST_START_RECORDING: &str = "widget-request-start-recording";
pub const RECORDING_WIDGET_VISIBILITY_CHANGED: &str = "recording-widget-visibility-changed";
pub const COACH_FLOAT_VISIBILITY_CHANGED: &str = "coach-float-visibility-changed";

// ── Transcripción ───────────────────────────────────────────────────────────
pub const TRANSCRIPT_UPDATE: &str = "transcript-update";
pub const TRANSCRIPTION_ERROR: &str = "transcription-error";
pub const TRANSCRIPTION_WARNING: &str = "transcription-warning";
pub const TRANSCRIPTION_PROGRESS: &str = "transcription-progress";
pub const TRANSCRIPTION_BACKPRESSURE: &str = "transcription-backpressure";
pub const TRANSCRIPTION_LAG_WARNING: &str = "transcription-lag-warning";
pub const TRANSCRIPTION_LAG_UPDATE: &str = "transcription-lag-update";
pub const TRANSCRIPTION_FINISHING: &str = "transcription-finishing";
pub const TRANSCRIPTION_QUEUE_COMPLETE: &str = "transcription-queue-complete";
pub const TRANSCRIPTION_SUMMARY: &str = "transcription-summary";
pub const TRANSCRIPTION_COMPLETE: &str = "transcription-complete";
pub const TRANSCRIPTION_PRELOAD_COMPLETED: &str = "transcription-preload-completed";
pub const TRANSCRIPT_CHUNK_LOSS_DETECTED: &str = "transcript-chunk-loss-detected";
/// Owner-scoped persisted job notification. UI refetches status/results.
pub const DIARIZATION_STATUS: &str = "diarization-status";

// ── Coach (live feedback + evaluación + setup) ─────────────────────────────
pub const COACH_TIP_UPDATE: &str = "coach-tip-update";
/// Solo `{ttfb_first_tip_ms}` (diagnóstico local, sin listener). El
/// `session_summary` YA NO viaja aquí: `live_feedback::stop()` lo escribe al
/// outbox como `coach.session_summary` (sobrevive al webview dormido).
pub const COACH_METRICS: &str = "coach-metrics";
pub const COACH_ENGINE_READY: &str = "coach-engine-ready";
pub const COACH_EVAL_COMPLETE: &str = "coach-eval-complete";
pub const COACH_EVAL_ERROR: &str = "coach-eval-error";
pub const COACH_SETUP_PROGRESS: &str = "coach-setup-progress";
pub const COACH_GGUF_DOWNLOAD_PROGRESS: &str = "coach-gguf-download-progress";
pub const COACH_GGUF_DOWNLOAD_COMPLETE: &str = "coach-gguf-download-complete";
pub const COACH_GGUF_DOWNLOAD_ERROR: &str = "coach-gguf-download-error";
pub const MEETING_METRICS: &str = "meeting-metrics";

// ── Cloud sync (sesión Supabase viva en Rust) ───────────────────────────────
/// Rust refrescó el par de tokens por su cuenta (la ventana puede estar oculta
/// en el tray). El frontend DEBE propagarlo con `supabase.auth.setSession`: el
/// refresh_token de Supabase rota, así que sin esto el cliente JS se quedaría
/// con el viejo y su próximo refresh daría `invalid_grant` → logout espontáneo.
/// Payload: `{ accessToken: string, refreshToken: string, expiresAt: number }`.
pub const CLOUD_SESSION_REFRESHED: &str = "cloud-session-refreshed";
/// El refresh_token dejó de ser válido (`invalid_grant`); Rust ya limpió su
/// copia de la sesión y no volverá a intentar hasta una nueva siembra. Payload: `{}`.
pub const CLOUD_SESSION_EXPIRED: &str = "cloud-session-expired";
/// Un job de `sync_queue` cambió de estado en el loop consumidor headless.
/// `cloudSyncWorker.ts` lo reenvía al bus DOM como `CustomEvent('sync-status-changed')`,
/// que es lo que escuchan `useCloudSyncStatuses`, `/conversations` y `PlanIndicator`.
/// Payload: `{ meetingId: string, jobType: string, status: "completed"|"retrying"|"failed",
/// error?: string }` — las 3 primeras keys son las que ya emitía el ejecutor JS;
/// `error` es aditivo.
pub const CLOUD_SYNC_STATUS_CHANGED: &str = "cloud-sync-status-changed";

// ── Meeting detector ────────────────────────────────────────────────────────
pub const MEETING_DETECTED: &str = "meeting-detected";
pub const START_RECORDING_FROM_DETECTOR: &str = "start-recording-from-detector";

// ── Burbuja de reunión (meeting_bubble/, mic en uso) ────────────────────────
/// Estado de la burbuja. SOLO `emit_to("coach-float", …)`, nunca broadcast (un
/// broadcast del detector viejo montó N diálogos e inició 5 grabaciones).
/// Payload: `meeting_bubble::tracker::BubbleState` =
/// `{ phase: "idle"|"detected"|"recording_confirm"|"ending", app: string|null,
/// source: "desktop"|"browser"|null, endsAtMs: number|null, seq: number }`.
pub const MEETING_BUBBLE_STATE: &str = "meeting-bubble-state";

// ── Grabación programada (scheduler) ────────────────────────────────────────
pub const SCHEDULED_RECORDING_STATUS: &str = "scheduled-recording-status";
pub const SCHEDULED_RECORDING_SKIPPED: &str = "scheduled-recording-skipped";
/// Emitido tras rotar el segmento por hora (Incremento 4). El frontend lo usa para
/// resetear su buffer de transcripción y encolar la sync del segmento cerrado, SIN
/// navegar (a diferencia de `recording-stop-complete`). Payload: `{ meetingId, meetingName }`.
pub const SCHEDULED_SEGMENT_ROTATED: &str = "scheduled-segment-rotated";
/// Emitido tras el cierre por hora fija headless-safe (gap #54): Rust ya guardó el último
/// segmento (local + outbox cloud). El frontend SOLO limpia su buffer, sin navegar. Se
/// emite XOR con `recording-stop-complete` (fallback cuando el finalize headless no
/// persistió nada). Payload: `{ meetingId, meetingName }`.
pub const SCHEDULED_JORNADA_CLOSED: &str = "scheduled-jornada-closed";
/// Estado de la transcripción por LOTE de un segmento (F3 de la migración).
/// Emisores: el stop (`pending`) y el planner (`processing`/`ready`/`discarded`/
/// `failed`). Payload: `{ meetingId: string|null, folderPath, status, trigger }` —
/// `meetingId` solo existe desde `ready` (el lote crea la reunión al finalizar);
/// `trigger` (F4, aditivo, solo para textos de la UI) es el `trigger_kind` de la
/// fila — `"manual"|"rotation"|"auto_close"|"crash_recovery"` — cuando lo emite el
/// planner, y `null` en el `pending` del stop (la fila aún no se releyó).
pub const BATCH_TRANSCRIPTION_STATUS: &str = "batch-transcription-status";

// ── Modelos: Whisper (nombres genéricos legacy) + config ────────────────────
pub const MODEL_LOADING_STARTED: &str = "model-loading-started";
pub const MODEL_LOADING_COMPLETED: &str = "model-loading-completed";
pub const MODEL_LOADING_FAILED: &str = "model-loading-failed";
pub const MODEL_DOWNLOAD_PROGRESS: &str = "model-download-progress";
pub const MODEL_DOWNLOAD_COMPLETE: &str = "model-download-complete";
pub const MODEL_DOWNLOAD_ERROR: &str = "model-download-error";
pub const MODEL_CONFIG_UPDATED: &str = "model-config-updated";

// ── Modelos: Parakeet ───────────────────────────────────────────────────────
pub const PARAKEET_MODEL_LOADING_STARTED: &str = "parakeet-model-loading-started";
pub const PARAKEET_MODEL_LOADING_COMPLETED: &str = "parakeet-model-loading-completed";
pub const PARAKEET_MODEL_LOADING_FAILED: &str = "parakeet-model-loading-failed";
pub const PARAKEET_MODEL_DOWNLOAD_PROGRESS: &str = "parakeet-model-download-progress";
pub const PARAKEET_MODEL_DOWNLOAD_COMPLETE: &str = "parakeet-model-download-complete";
pub const PARAKEET_MODEL_DOWNLOAD_ERROR: &str = "parakeet-model-download-error";

// ── Modelos: Moonshine ──────────────────────────────────────────────────────
pub const MOONSHINE_MODEL_LOADING_STARTED: &str = "moonshine-model-loading-started";
pub const MOONSHINE_MODEL_LOADING_COMPLETED: &str = "moonshine-model-loading-completed";
pub const MOONSHINE_MODEL_LOADING_FAILED: &str = "moonshine-model-loading-failed";
pub const MOONSHINE_MODEL_DOWNLOAD_PROGRESS: &str = "moonshine-model-download-progress";
pub const MOONSHINE_MODEL_DOWNLOAD_COMPLETE: &str = "moonshine-model-download-complete";
pub const MOONSHINE_MODEL_DOWNLOAD_ERROR: &str = "moonshine-model-download-error";

// ── Modelos: Canary ─────────────────────────────────────────────────────────
pub const CANARY_MODEL_LOADING_STARTED: &str = "canary-model-loading-started";
pub const CANARY_MODEL_LOADING_COMPLETED: &str = "canary-model-loading-completed";
pub const CANARY_MODEL_LOADING_FAILED: &str = "canary-model-loading-failed";
pub const CANARY_MODEL_DOWNLOAD_PROGRESS: &str = "canary-model-download-progress";
pub const CANARY_MODEL_DOWNLOAD_COMPLETE: &str = "canary-model-download-complete";
pub const CANARY_MODEL_DOWNLOAD_ERROR: &str = "canary-model-download-error";

// ── Modelos: Ollama ─────────────────────────────────────────────────────────
pub const OLLAMA_MODEL_DOWNLOAD_PROGRESS: &str = "ollama-model-download-progress";
pub const OLLAMA_MODEL_DOWNLOAD_COMPLETE: &str = "ollama-model-download-complete";
pub const OLLAMA_MODEL_DOWNLOAD_ERROR: &str = "ollama-model-download-error";

// ── Modelos: Built-in AI (summary engine sidecar) ───────────────────────────
pub const BUILTIN_AI_DOWNLOAD_PROGRESS: &str = "builtin-ai-download-progress";
