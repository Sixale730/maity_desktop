/**
 * `lib/transcriptionMode` con el kill-switch de la transcripción en vivo
 * ENCENDIDO (valor real de `liveTranscriptionSwitch.ts`, 2026-09-29): el único
 * modo es el lote, lea lo que lea de las preferencias — ni siquiera se
 * pregunta a Rust. Gemma deja de descargarse para todos
 * (`OnboardingContext.summaryModelNeeded`).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { LIVE_TRANSCRIPTION_DISABLED } from './liveTranscriptionSwitch';
import {
  getTranscriptionMode,
  isBatchTranscriptionMode,
  resetTranscriptionModeCache,
} from './transcriptionMode';

describe.runIf(LIVE_TRANSCRIPTION_DISABLED)('transcriptionMode con la transcripción en vivo deshabilitada', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    resetTranscriptionModeCache();
  });

  it('es batch sin leer las preferencias, aunque digan streaming o auto_save=false', async () => {
    invokeMock.mockResolvedValue({ transcription_mode: 'streaming', auto_save: false });
    expect(await getTranscriptionMode()).toBe('batch');
    expect(await isBatchTranscriptionMode()).toBe(true);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('un IPC caído no lo devuelve a streaming', async () => {
    invokeMock.mockRejectedValue(new Error('IPC caído'));
    expect(await getTranscriptionMode()).toBe('batch');
  });
});
