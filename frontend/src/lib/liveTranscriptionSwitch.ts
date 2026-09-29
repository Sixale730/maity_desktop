/**
 * Kill-switch de la transcripción EN VIVO (2026-09-29, decisión de producto).
 *
 * Espejo EXACTO de `LIVE_TRANSCRIPTION_KILL_SWITCH` en
 * `src-tauri/src/audio/recording_preferences.rs`, que es la verdad: con `true`
 * Rust manda TODA grabación (botón, tray, jornada, rotación) por lote, para
 * todos los usuarios, admins incluidos, e ignora `auto_save=false` (el lote
 * transcribe desde los checkpoints, así que el audio se guarda siempre). Este
 * espejo solo decide la UI y los fallbacks del webview:
 * - `lib/transcriptionMode.ts`: el modo es `batch` sin preguntar (Gemma no se descarga).
 * - `RecordingSettings`: oculta el select de modo y el switch "Guardar grabaciones".
 * - `useRecordingStop`: sin `recording-stopped` fresco asume lote, no streaming.
 * - `useRecordingStart`: valida Parakeet en disco, el motor del lote, sin mirar el provider.
 * - `TranscriptPanel`: nunca monta la vista en vivo.
 *
 * Módulo propio (y no un export de `transcriptionMode.ts`) para que los tests
 * puedan mockearlo y cubrir los dos valores. Guard de paridad con Rust:
 * `liveTranscriptionSwitch.fitness.test.ts`.
 */
export const LIVE_TRANSCRIPTION_DISABLED = true;
