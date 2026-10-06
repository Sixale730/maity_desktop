import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, act } from '@testing-library/react';

const invokeMock = vi.fn((..._args: unknown[]) => Promise.resolve(undefined as unknown));
const listenMock = vi.fn((..._args: unknown[]) => Promise.resolve(() => {}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: (...args: unknown[]) => listenMock(...args),
}));

import { MeetingBubbleBar } from './MeetingBubbleBar';
import { useMeetingBubble } from './useMeetingBubble';
import type { MeetingBubbleState } from '@/lib/tauri-events';

const base: MeetingBubbleState = {
  phase: 'idle',
  app: null,
  source: null,
  endsAtMs: null,
  seq: 1,
};

function setup(state: MeetingBubbleState, extra: Partial<{ busy: boolean; error: string | null }> = {}) {
  const onStart = vi.fn();
  const onDismiss = vi.fn();
  const onKeepRecording = vi.fn();
  const utils = render(
    <MeetingBubbleBar
      state={state}
      onStart={onStart}
      onDismiss={onDismiss}
      onKeepRecording={onKeepRecording}
      {...extra}
    />,
  );
  return { onStart, onDismiss, onKeepRecording, ...utils };
}

describe('MeetingBubbleBar', () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it('idle no renderiza nada', () => {
    const { container } = setup(base);
    expect(container.firstChild).toBeNull();
  });

  it('detected: texto, Grabar y X', () => {
    const { onStart, onDismiss } = setup({ ...base, phase: 'detected', app: 'Zoom', source: 'desktop' });
    expect(screen.getByText('Reunión detectada')).toBeTruthy();
    expect(screen.getByText('Zoom')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Grabar' }));
    expect(onStart).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: 'Descartar' }));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('recording_confirm: texto y sin botones', () => {
    setup({ ...base, phase: 'recording_confirm', app: 'Microsoft Teams', endsAtMs: Date.now() + 3000 });
    expect(screen.getByText(/Grabando esta reunión · Microsoft Teams/)).toBeTruthy();
    expect(screen.queryAllByRole('button')).toHaveLength(0);
  });

  it('ending: cuenta regresiva 0:59 y Seguir grabando', () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-10-06T12:00:00Z'));
    const { onKeepRecording } = setup({
      ...base,
      phase: 'ending',
      app: 'Zoom',
      endsAtMs: Date.now() + 59_500,
    });
    expect(screen.getByText(/La reunión terminó · guardando en/)).toBeTruthy();
    expect(screen.getByText('0:59')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Seguir grabando' }));
    expect(onKeepRecording).toHaveBeenCalledTimes(1);
    act(() => {
      vi.advanceTimersByTime(2000);
    });
    expect(screen.getByText('0:57')).toBeTruthy();
  });

  it('la cuenta regresiva nunca es negativa', () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-10-06T12:00:00Z'));
    setup({ ...base, phase: 'ending', app: 'Zoom', endsAtMs: Date.now() - 5000 });
    expect(screen.getByText('0:00')).toBeTruthy();
  });

  it('busy deshabilita los botones y el error se muestra en línea', () => {
    setup({ ...base, phase: 'detected', app: 'Zoom' }, { busy: true, error: 'Inicia sesión para grabar la reunión.' });
    expect((screen.getByRole('button', { name: 'Grabar' }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByRole('alert').textContent).toContain('Inicia sesión');
  });
});

describe('useMeetingBubble', () => {
  beforeEach(() => {
    invokeMock.mockClear();
    listenMock.mockClear();
  });
  afterEach(() => cleanup());

  function Probe() {
    const { state, start } = useMeetingBubble();
    return (
      <div>
        <span data-testid="phase">{state.phase}</span>
        <button onClick={() => void start()}>go</button>
      </div>
    );
  }

  it('lee el estado inicial y llama el comando de inicio', async () => {
    invokeMock.mockImplementation((...args: unknown[]) =>
      Promise.resolve(
        args[0] === 'meeting_bubble_get_state'
          ? { ...base, phase: 'detected', app: 'Zoom', seq: 4 }
          : undefined,
      ),
    );
    render(<Probe />);
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByTestId('phase').textContent).toBe('detected');
    fireEvent.click(screen.getByText('go'));
    await act(async () => {
      await Promise.resolve();
    });
    expect(invokeMock).toHaveBeenCalledWith('meeting_bubble_start_recording');
    invokeMock.mockImplementation(() => Promise.resolve(undefined));
  });
});
