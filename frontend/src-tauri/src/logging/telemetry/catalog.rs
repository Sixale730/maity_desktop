//! Catálogo de los eventos de telemetría del desktop — FUENTE DE VERDAD de los
//! nombres que llegan a `maity.platform_logs` (`event_type`), emita quien emita.
//!
//! Espejo exacto de `frontend/src/lib/telemetry-events.ts`; lo verifica
//! `frontend/scripts/lint-telemetry.js` en el pre-build. Regla: **evento nuevo =
//! 3 entradas** (esta constante, su gemela TS y una fila en
//! `docs/TELEMETRIA.md`). El lint también exige que todo call site de
//! `platformLogger.log` / `recordingLogService.log` use un nombre catalogado.
//!
//! Naming: los eventos NUEVOS usan dot-namespacing (`device.profile`,
//! `app.error`). Los que llevan el marcador `// legacy` conservan el snake_case
//! del emisor JS original: renombrarlos rompería la serie histórica en la
//! tabla. NO renombrar; el marcador es lo que el lint acepta como excepción a
//! la regla de naming.
//!
//! Aquí viven también nombres que hoy solo emite JS: el catálogo es el
//! contrato, no el uso. Por eso el `allow(dead_code)`.
#![allow(dead_code)]

// ── Ciclo de vida de grabación (emisor: Rust, chokepoint `initialize_recording`) ──
pub const RECORDING_STARTED: &str = "recording_started"; // legacy
pub const RECORDING_START_FAILED: &str = "recording_start_failed"; // legacy
pub const RECORDING_STOPPED: &str = "recording_stopped"; // legacy

// ── Jornada: segmento descartado por contenido insuficiente (emisor: Rust,
//    `scheduled_recording/service.rs::finalize_segment_native`) ──
pub const RECORDING_SEGMENT_DISCARDED: &str = "recording.segment_discarded";

// ── Retención de audio local (emisor: Rust, `audio/audio_retention.rs`) ──
pub const AUDIO_RETENTION_SWEPT: &str = "audio.retention_swept";

// ── Integridad de checkpoints al cerrar una grabación (emisor: Rust,
//    `audio/recording_saver.rs::stop_and_save`; solo cierres anómalos) ──
pub const AUDIO_CHECKPOINT_INTEGRITY: &str = "audio.checkpoint_integrity";

// ── Ciclo de vida del motor STT local (emisor: Rust, `audio/transcription/engine.rs`) ──
pub const STT_ENGINE_LIFECYCLE: &str = "stt.engine_lifecycle";

// ── Transcripción por lote (emisor: Rust, `audio/transcription/batch/planner.rs`;
//    batch_job_started al reclamar, batch_job por job terminal, batch_deferred con latch) ──
pub const STT_BATCH_JOB: &str = "stt.batch_job";
pub const STT_BATCH_JOB_STARTED: &str = "stt.batch_job_started";
pub const STT_BATCH_DEFERRED: &str = "stt.batch_deferred";

// ── Auto-update silencioso del canal Store (emisor: Rust, `store_update.rs`) ──
pub const UPDATE_STORE_AUTO: &str = "update.store_auto";

// ── App / salud (emisor: platformLogger; `app.error` también Rust vía
//    panics.rs, `health.heartbeat` también Rust vía mem_sampler.rs;
//    `coach.session_summary` SOLO Rust vía coach/live_feedback.rs::stop) ──
pub const APP_OPEN: &str = "app.open";
pub const APP_CLOSE: &str = "app.close";
pub const APP_ERROR: &str = "app.error";
pub const HEALTH_HEARTBEAT: &str = "health.heartbeat";
pub const DEVICE_PROFILE: &str = "device.profile";
pub const NAV_PAGE_VIEW: &str = "nav.page_view";
pub const COACH_SESSION_SUMMARY: &str = "coach.session_summary";

// ── Bundle de incidente con consentimiento (emisor: Rust, `logging/incident.rs`) ──
pub const INCIDENT_DETECTED: &str = "incident.detected";
pub const INCIDENT_BUNDLE_UPLOADED: &str = "incident.bundle_uploaded";
pub const INCIDENT_UPLOAD_FAILED: &str = "incident.upload_failed";

// ── Ciclo de vida del proceso, sesión y jornada (emisor: Rust; #83, desde 0.2.62) ──
pub const APP_START: &str = "app.start";
pub const APP_EXIT: &str = "app.exit";
pub const APP_RESUMED: &str = "app.resumed";
pub const AUTOSTART_CHANGED: &str = "autostart.changed";
pub const AUTH_LOGOUT: &str = "auth.logout";
pub const AUTH_SESSION_LOST: &str = "auth.session_lost";
pub const JORNADA_SETTINGS_CHANGED: &str = "jornada.settings_changed";
pub const JORNADA_IDLE_REASON_CHANGED: &str = "jornada.idle_reason_changed";

// ── Quién mostró la main window y cuánto tardó el frontend (emisor: Rust,
//    logging/telemetry/window_shown.rs; #fixes-pre-0262, desde 0.2.62) ──
pub const APP_WINDOW_SHOWN: &str = "app.window_shown";

// ── Burbuja de reunión (emisor: Rust, meeting_bubble/) ──
pub const MEETING_DETECTED: &str = "meeting.detected";
pub const MEETING_BUBBLE_ACTION: &str = "meeting.bubble_action";

// ── Guardado post-grabación (emisor: recordingLogService, outbox `recording_logs`) ──
pub const MEETING_ID_GENERATED: &str = "meeting_id_generated"; // legacy
pub const BUFFER_FLUSH_COMPLETED: &str = "buffer_flush_completed"; // legacy
pub const SQLITE_SAVE_ATTEMPTED: &str = "sqlite_save_attempted"; // legacy
pub const SQLITE_SAVE_SUCCEEDED: &str = "sqlite_save_succeeded"; // legacy
pub const SQLITE_SAVE_FAILED: &str = "sqlite_save_failed"; // legacy
pub const SAVE_DEFERRED_AUDIO_ONLY: &str = "save_deferred_audio_only"; // legacy
pub const SAVE_SKIPPED_NO_TRANSCRIPTS: &str = "save_skipped_no_transcripts"; // legacy
pub const CLOUD_SYNC_ENQUEUED: &str = "cloud_sync_enqueued"; // legacy
pub const CLOUD_SYNC_ENQUEUE_FAILED: &str = "cloud_sync_enqueue_failed"; // legacy
