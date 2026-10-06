'use client';

import React, { useEffect, useState } from 'react';
import { X } from 'lucide-react';
import type { MeetingBubbleState } from '@/lib/tauri-events';

// Contenido de la barra de 76 px del coach-float cuando hay una reunión
// (layout "meeting" de 440 px). Es el ÚNICO lugar del coach-float con texto de
// ancho variable. Sin framer-motion ni backdropFilter (docs/UI_REGLAS.md).

export interface MeetingBubbleBarProps {
  state: MeetingBubbleState;
  onStart: () => void;
  onDismiss: () => void;
  onKeepRecording: () => void;
  busy?: boolean;
  /** Error en línea del último comando. */
  error?: string | null;
}

/** Segundos restantes hasta `endsAtMs`, nunca negativos. */
export function secondsLeft(endsAtMs: number | null, nowMs: number): number {
  if (endsAtMs == null) return 0;
  return Math.max(0, Math.floor((endsAtMs - nowMs) / 1000));
}

export function formatCountdown(secs: number): string {
  const s = Math.max(0, secs);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [active]);
  return now;
}

const PRIMARY_BTN =
  'shrink-0 h-9 px-4 rounded-full bg-indigo-50 hover:bg-indigo-500 text-indigo-600 hover:text-[#ffffff] border border-indigo-200 hover:border-indigo-500 dark:border-transparent dark:bg-white dark:hover:bg-indigo-500 dark:text-black dark:hover:text-[#ffffff] disabled:opacity-50 text-xs font-semibold transition-all';

export function MeetingBubbleBar({
  state,
  onStart,
  onDismiss,
  onKeepRecording,
  busy = false,
  error = null,
}: MeetingBubbleBarProps) {
  const { phase } = state;
  const now = useNow(phase === 'ending');
  // Entrada animada solo con clases: opacidad + escala de 0.96 a 1.
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const id = requestAnimationFrame(() => setShown(true));
    return () => cancelAnimationFrame(id);
  }, []);

  if (phase === 'idle') return null;

  const appLabel = state.app ?? 'Reunión';
  const enter = shown ? 'opacity-100 scale-100' : 'opacity-0 scale-[0.96]';

  return (
    <div
      className={`flex-1 min-w-0 flex items-center gap-3 pl-2 pr-3 transition-all duration-300 ${enter}`}
      data-testid="meeting-bubble-bar"
      data-phase={phase}
    >
      <img
        src="/logo-collapsed.png"
        alt="Maity"
        className="w-7 h-7 rounded-md shrink-0 select-none pointer-events-none"
        draggable={false}
      />

      {phase === 'detected' && (
        <>
          <span className="shrink-0 h-2.5 w-2.5 rounded-full bg-emerald-500" aria-hidden />
          <div className="flex-1 min-w-0 leading-tight">
            <div className="text-sm font-semibold truncate">Reunión detectada</div>
            <div
              className="text-[11px] truncate text-slate-500 dark:text-white/55"
              title={appLabel}
            >
              {appLabel}
            </div>
          </div>
          <button
            type="button"
            onClick={onStart}
            disabled={busy}
            className={PRIMARY_BTN}
            aria-label="Grabar"
          >
            Grabar
          </button>
          <button
            type="button"
            onClick={onDismiss}
            disabled={busy}
            className="shrink-0 p-1.5 rounded-full text-slate-400 hover:text-slate-700 hover:bg-slate-100 dark:text-white/40 dark:hover:text-slate-50 dark:hover:bg-white/10 disabled:opacity-50 transition-colors"
            title="Descartar"
            aria-label="Descartar"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </>
      )}

      {phase === 'recording_confirm' && (
        <>
          <span className="relative shrink-0 flex h-2.5 w-2.5" aria-hidden>
            <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-red-500 opacity-75" />
            <span className="relative inline-flex rounded-full h-2.5 w-2.5 bg-red-500" />
          </span>
          <div className="flex-1 min-w-0 text-sm font-semibold truncate" title={appLabel}>
            Grabando esta reunión · {appLabel}
          </div>
        </>
      )}

      {phase === 'ending' && (
        <>
          <span className="shrink-0 h-2.5 w-2.5 rounded-full bg-amber-500" aria-hidden />
          <div className="flex-1 min-w-0 text-sm font-semibold truncate">
            La reunión terminó · guardando en{' '}
            <span className="tabular-nums">
              {formatCountdown(secondsLeft(state.endsAtMs, now))}
            </span>
          </div>
          <button
            type="button"
            onClick={onKeepRecording}
            disabled={busy}
            className={PRIMARY_BTN}
            aria-label="Seguir grabando"
          >
            Seguir grabando
          </button>
        </>
      )}

      {error && (
        <div
          className="absolute -bottom-5 left-3 right-3 text-[9px] text-red-500 dark:text-red-400 truncate"
          title={error}
          role="alert"
        >
          {error}
        </div>
      )}
    </div>
  );
}
