/**
 * Fitness test: el kill-switch de la transcripción en vivo tiene el MISMO
 * valor en Rust (la verdad) y en el webview (el espejo).
 *
 * Si divergen, la UI miente: con Rust en lote y el webview creyendo streaming,
 * `useRecordingStop` sin evento fresco tomaría la rama streaming (`saveMeeting` +
 * recuperación de checkpoints) sobre una grabación que Rust transcribe por lote,
 * y Ajustes volvería a ofrecer un switch de guardado que Rust ignora. Al revés,
 * Rust grabaría en vivo mientras el webview oculta la vista y no descarga Gemma.
 *
 * Reactivar el streaming = cambiar los DOS consts a `false`.
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { describe, it, expect } from 'vitest';
import { LIVE_TRANSCRIPTION_DISABLED } from './liveTranscriptionSwitch';

const RUST_FILE = path.resolve(
  __dirname,
  '..',
  '..',
  'src-tauri',
  'src',
  'audio',
  'recording_preferences.rs',
);

describe('kill-switch de la transcripción en vivo', () => {
  it('el espejo TS coincide con LIVE_TRANSCRIPTION_KILL_SWITCH de Rust', () => {
    const rust = readFileSync(RUST_FILE, 'utf8');
    const match = rust.match(/pub const LIVE_TRANSCRIPTION_KILL_SWITCH:\s*bool\s*=\s*(true|false)\s*;/);
    expect(match, 'no se encontró LIVE_TRANSCRIPTION_KILL_SWITCH en recording_preferences.rs').not.toBeNull();
    expect(LIVE_TRANSCRIPTION_DISABLED).toBe(match![1] === 'true');
  });
});
