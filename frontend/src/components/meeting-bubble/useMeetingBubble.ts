import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { TauriEvent, type MeetingBubbleState } from '@/lib/tauri-events';
import { createSubscriptionGroup } from '@/lib/tauriSubscribe';

// Burbuja de reunión (meeting_bubble/, mic en uso) — lado coach-float.
// Solo imports permitidos en el grafo aux: @tauri-apps/api/*, @/lib/tauri-events,
// @/lib/tauriSubscribe, React. Nada de supabase/sonner/contexts/analytics: la
// telemetría de la burbuja sale de Rust.

export const IDLE_BUBBLE_STATE: MeetingBubbleState = {
  phase: 'idle',
  app: null,
  source: null,
  endsAtMs: null,
  seq: 0,
};

function isBubbleState(value: unknown): value is MeetingBubbleState {
  return (
    !!value &&
    typeof value === 'object' &&
    typeof (value as MeetingBubbleState).phase === 'string' &&
    typeof (value as MeetingBubbleState).seq === 'number'
  );
}

function errorText(err: unknown, fallback: string): string {
  if (typeof err === 'string' && err) return err;
  if (err instanceof Error && err.message) return err.message;
  return fallback;
}

export interface UseMeetingBubble {
  state: MeetingBubbleState;
  /** [Grabar]: pide la grabación a la ventana principal (vía Rust). */
  start: () => Promise<void>;
  /** X: suprime el aviso solo para esta reunión. */
  dismiss: () => Promise<void>;
  /** [Seguir grabando]: cancela el auto-stop. */
  keepRecording: () => Promise<void>;
  busy: boolean;
  /** Error en línea del último comando (null si no hay). */
  error: string | null;
}

export function useMeetingBubble(): UseMeetingBubble {
  const [state, setState] = useState<MeetingBubbleState>(IDLE_BUBBLE_STATE);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Último seq aplicado: descarta payloads atrasados (get_state vs evento).
  const seqRef = useRef(-1);

  const apply = useCallback((next: MeetingBubbleState) => {
    if (next.seq < seqRef.current) return;
    seqRef.current = next.seq;
    setState(next);
    if (next.phase === 'idle') setError(null);
  }, []);

  useEffect(() => {
    let cancelled = false;
    const subs = createSubscriptionGroup();
    subs.on<MeetingBubbleState>(TauriEvent.MEETING_BUBBLE_STATE, (e) => {
      if (isBubbleState(e.payload)) apply(e.payload);
    });
    Promise.resolve(invoke<MeetingBubbleState>('meeting_bubble_get_state'))
      .then((s) => {
        if (!cancelled && isBubbleState(s)) apply(s);
      })
      .catch(() => {
        /* sin estado inicial: se queda en idle hasta el primer evento */
      });
    return () => {
      cancelled = true;
      subs.dispose();
    };
  }, [apply]);

  const run = useCallback(async (command: string, fallback: string) => {
    setBusy(true);
    setError(null);
    try {
      await invoke(command);
    } catch (err) {
      setError(errorText(err, fallback));
    } finally {
      setBusy(false);
    }
  }, []);

  const start = useCallback(
    () => run('meeting_bubble_start_recording', 'No se pudo iniciar la grabación.'),
    [run],
  );
  const dismiss = useCallback(
    () => run('meeting_bubble_dismiss', 'No se pudo descartar el aviso.'),
    [run],
  );
  const keepRecording = useCallback(
    () => run('meeting_bubble_keep_recording', 'No se pudo cancelar el cierre.'),
    [run],
  );

  return { state, start, dismiss, keepRecording, busy, error };
}
