import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { SavedRecordingTranscript } from './SavedRecordingTranscript';
import { TranscriptSection } from './TranscriptSection';
import { DiarizedTranscript } from './DiarizedTranscript';
import { diarizationService, type DiarizationResult, type DiarizationStatus } from '../../services/diarization.service';
import { subscribeTauriEvent } from '@/lib/tauriSubscribe';
import { TauriEvent } from '@/lib/tauri-events';

vi.mock('@/lib/tauriSubscribe', () => ({ subscribeTauriEvent: vi.fn(() => vi.fn()) }));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  convertFileSrc: (path: string) => `https://asset.localhost/${encodeURIComponent(path)}`,
}));

vi.mock('../../services/diarization.service', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../services/diarization.service')>();
  return { ...actual, diarizationService: {
    status: vi.fn(), result: vi.fn(), start: vi.fn(), cancel: vi.fn(),
    installModels: vi.fn(), rename: vi.fn(), audioPath: vi.fn(),
  } };
});

const ready: DiarizationStatus = {
  available: true, unavailable_reason: null,
  model: { state: 'ready', download_bytes: 100, downloaded_bytes: 100 },
  job: null, result: null,
};

const result: DiarizationResult = {
  id: 'result-1', meeting_id: 'local-1', generation: 1,
  transcript_fingerprint: 'transcript-hash', audio_fingerprint: 'audio-hash', config_fingerprint: 'config-hash',
  engine_version: 'test', model_version: 'test', alignment_version: 'test', duration: 20, completed_at: '2026-10-14',
  speakers: [
    { id: 'mic-0', channel: 'microphone', display_order: 1, display_name: null },
    { id: 'sys-0', channel: 'system', display_order: 2, display_name: 'Ana' },
  ],
  turns: [
    { speaker_id: 'mic-0', channel: 'microphone', start: 1, end: 3 },
    { speaker_id: 'sys-0', channel: 'system', start: 3, end: 4 },
  ],
  assignments: [
    { transcript_id: 'sqlite-1', assignment: 'assigned', speaker_id: 'mic-0', coverage: 1 },
    { transcript_id: 'sqlite-2', assignment: 'mixed', speaker_id: null, coverage: 1 },
    { transcript_id: 'sqlite-3', assignment: 'unknown', speaker_id: null, coverage: 0 },
  ],
  transcripts: [
    { id: 'sqlite-1', text: 'Texto original, sin cambios.', source_type: 'user', start: 1, end: 3 },
    { id: 'sqlite-2', text: 'Varios en un bloque.', source_type: 'interlocutor', start: 3, end: 10 },
    { id: 'sqlite-3', text: 'Sin tiempo.', source_type: 'user', start: null, end: null },
  ],
};

function wrapper({ children }: { children: React.ReactNode }) {
  return <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })}>{children}</QueryClientProvider>;
}

function renderPanel() {
  return render(<SavedRecordingTranscript meetingId="local-1" ownerId="owner-1"><p>Transcripción original</p></SavedRecordingTranscript>, { wrapper });
}

beforeEach(() => {
  vi.mocked(diarizationService.status).mockReset().mockResolvedValue(ready);
  vi.mocked(diarizationService.result).mockReset().mockResolvedValue(null);
  vi.mocked(diarizationService.start).mockReset().mockResolvedValue();
  vi.mocked(diarizationService.cancel).mockReset().mockResolvedValue();
  vi.mocked(diarizationService.installModels).mockReset().mockResolvedValue();
  vi.mocked(diarizationService.rename).mockReset().mockResolvedValue();
  vi.mocked(diarizationService.audioPath).mockReset().mockResolvedValue(null);
  vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, 'load').mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue();
});

describe('saved recording diarization', () => {
  it('refreshes persisted state only for status events of this account and meeting', async () => {
    renderPanel();
    await screen.findByRole('button', { name: 'Identificar hablantes' });
    const [event, listener] = vi.mocked(subscribeTauriEvent).mock.calls.at(-1)!;
    expect(event).toBe(TauriEvent.DIARIZATION_STATUS);
    const count = vi.mocked(diarizationService.status).mock.calls.length;
    const payload = { user_id: 'other-owner', meeting_id: 'local-1', job_id: 'job-1', generation: 1, state: 'processing', stage: 'inference' };
    act(() => listener({ event, id: 1, payload }));
    act(() => listener({ event, id: 1, payload: { ...payload, user_id: 'owner-1', meeting_id: 'other-meeting' } }));
    expect(diarizationService.status).toHaveBeenCalledTimes(count);
    act(() => listener({ event, id: 1, payload: { ...payload, user_id: 'owner-1' } }));
    await waitFor(() => expect(diarizationService.status).toHaveBeenCalledTimes(count + 1));
  });

  it('requests the selected channel only after an explicit action', async () => {
    renderPanel();
    const start = await screen.findByRole('button', { name: 'Identificar hablantes' });
    expect(diarizationService.start).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('Audio'), { target: { value: 'system' } });
    fireEvent.click(start);
    await waitFor(() => expect(diarizationService.start).toHaveBeenCalledWith('local-1', 'system', false));
  });

  it('offers model installation without starting inference', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, model: { ...ready.model, state: 'missing' } });
    renderPanel();
    fireEvent.click(await screen.findByRole('button', { name: 'Instalar modelos' }));
    await waitFor(() => expect(diarizationService.installModels).toHaveBeenCalledOnce());
    expect(diarizationService.start).not.toHaveBeenCalled();
    expect(screen.getByText('Transcripción original')).toBeInTheDocument();
  });

  it('shows real download byte progress and indeterminate inference with cancellation', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready,
      job: { id: 'job-1', generation: 1, status: 'pending', error_code: 'low_memory' },
    });
    renderPanel();
    expect(await screen.findByText('En espera de memoria disponible.')).toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancelar identificación' }));
    await waitFor(() => expect(diarizationService.cancel).toHaveBeenCalledWith('local-1'));
  });

  it('renders a real download progress value', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready,
      model: { state: 'downloading', download_bytes: 1000, downloaded_bytes: 250 },
    });
    renderPanel();
    expect(await screen.findByRole('progressbar')).toHaveAttribute('value', '250');
    expect(screen.getByRole('progressbar')).toHaveAttribute('max', '1000');
  });

  it('retains an existing result during retry and distinguishes mixed and unknown text', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, result: { id: result.id, generation: 1 },
      job: { id: 'job-2', generation: 2, status: 'processing', error_code: null },
    });
    vi.mocked(diarizationService.result).mockResolvedValue(result);
    renderPanel();
    expect(await screen.findByText('Texto original, sin cambios.')).toBeInTheDocument();
    expect(screen.getByText('Varios hablantes')).toBeInTheDocument();
    expect(screen.getByText('Hablante sin identificar')).toBeInTheDocument();
    expect(screen.getByText('Identificando hablantes…')).toBeInTheDocument();
    expect(screen.queryByText('Tú')).not.toBeInTheDocument();
    expect(screen.queryByText('Transcripción original')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Por canal' }));
    expect(screen.getByText('Transcripción original')).toBeInTheDocument();
  });

  it('renames against the active result with a trimmed name, rendered as text', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, result: { id: result.id, generation: 1 } });
    vi.mocked(diarizationService.result).mockResolvedValue(result);
    vi.mocked(diarizationService.rename).mockImplementation(async (_meeting, _result, _speaker, displayName) => {
      vi.mocked(diarizationService.result).mockResolvedValue({ ...result, speakers: [
        { ...result.speakers[0], display_name: displayName }, result.speakers[1],
      ] });
    });
    renderPanel();
    fireEvent.click(await screen.findByRole('button', { name: 'Renombrar Hablante 1' }));
    fireEvent.change(screen.getByLabelText('Nombre de Hablante 1'), { target: { value: '  <b>Julio</b>  ' } });
    fireEvent.click(screen.getByRole('button', { name: 'Guardar' }));
    await waitFor(() => expect(diarizationService.rename).toHaveBeenCalledWith('local-1', 'result-1', 'mic-0', '<b>Julio</b>'));
    expect(await screen.findByRole('button', { name: 'Renombrar <b>Julio</b>' })).toBeInTheDocument();
    expect(screen.getByText('<b>Julio</b>')).toBeInTheDocument();
  });

  it('explains name reset and creates a new generation only on explicit reprocessing', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, result: { id: result.id, generation: 1 } });
    vi.mocked(diarizationService.result).mockResolvedValue(result);
    renderPanel();
    const reprocess = await screen.findByRole('button', { name: 'Volver a identificar' });
    expect(screen.getByText(/restablecer sus nombres/)).toBeInTheDocument();
    fireEvent.click(reprocess);
    await waitFor(() => expect(diarizationService.start).toHaveBeenCalledWith('local-1', 'both', true));
  });

  it('seeks to the original turn timestamp and stops at its end', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, result: { id: result.id, generation: 1 } });
    vi.mocked(diarizationService.result).mockResolvedValue(result);
    vi.mocked(diarizationService.audioPath).mockResolvedValue('C:/recordings/audio.mp4');
    const { container } = renderPanel();
    fireEvent.click(await screen.findByText('Escuchar turnos (2)'));
    fireEvent.click(screen.getByRole('button', { name: 'Escuchar Hablante 1 a 0:01' }));
    await screen.findByRole('button', { name: 'Detener Hablante 1 a 0:01' });
    const audio = container.querySelector('audio')!;
    fireEvent.loadedMetadata(audio);
    expect(audio.currentTime).toBe(1);
    expect(HTMLMediaElement.prototype.play).toHaveBeenCalled();
    audio.currentTime = 3;
    fireEvent.timeUpdate(audio);
    expect(HTMLMediaElement.prototype.pause).toHaveBeenCalled();
    expect(screen.getByRole('button', { name: 'Escuchar Hablante 1 a 0:01' })).toBeInTheDocument();
  });

  it('never shows a previous account result when its IPC response arrives late', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, result: { id: result.id, generation: 1 } });
    let resolveOldResult: (value: DiarizationResult) => void = () => {};
    vi.mocked(diarizationService.result).mockReturnValue(new Promise((resolve) => { resolveOldResult = resolve; }));
    const view = render(<TranscriptSection localMeetingId="local-1" ownerId="owner-1" segments={[]} loading={false} fallbackText="Original" />, { wrapper });
    await waitFor(() => expect(diarizationService.result).toHaveBeenCalled());
    vi.mocked(diarizationService.status).mockRejectedValue(new Error('Access denied'));
    view.rerender(<TranscriptSection localMeetingId="local-1" ownerId="owner-2" segments={[]} loading={false} fallbackText="Original" />);
    resolveOldResult(result);
    await screen.findByText('No se pudo consultar la identificación local.');
    expect(screen.queryByText('Texto original, sin cambios.')).not.toBeInTheDocument();
    expect(screen.getByText('Original')).toBeInTheDocument();
  });

  it('does not load audio until a turn is clicked, and preserves labels after retention', async () => {
    vi.mocked(diarizationService.status).mockResolvedValue({ ...ready, available: false, unavailable_reason: 'audio_missing', result: { id: result.id, generation: 1 } });
    vi.mocked(diarizationService.result).mockResolvedValue(result);
    renderPanel();
    expect(await screen.findByText('Texto original, sin cambios.')).toBeInTheDocument();
    expect(diarizationService.audioPath).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('Escuchar turnos (2)'));
    fireEvent.click(screen.getByRole('button', { name: 'Escuchar Hablante 1 a 0:01' }));
    await waitFor(() => expect(diarizationService.audioPath).toHaveBeenCalledWith('local-1'));
    expect(await screen.findByText(/No se pudo reproducir el audio/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Volver a identificar' })).not.toBeInTheDocument();
  });

  it('falls back to the base transcript on status or result read errors', async () => {
    vi.mocked(diarizationService.status).mockRejectedValue(new Error('private local path must not render'));
    renderPanel();
    expect(await screen.findByText('No se pudo consultar la identificación local.')).toBeInTheDocument();
    expect(screen.getByText('Transcripción original')).toBeInTheDocument();
    expect(screen.queryByText(/private local path/)).not.toBeInTheDocument();
  });

  it('does not call local commands for a cloud-only transcript', () => {
    render(<TranscriptSection segments={[]} loading={false} fallbackText="Cloud transcript" ownerId="owner-1" />, { wrapper });
    expect(screen.getByText('Cloud transcript')).toBeInTheDocument();
    expect(diarizationService.status).not.toHaveBeenCalled();
  });

  it('joins assignments by SQLite ID rather than display position and escapes names', () => {
    const reordered = { ...result,
      transcripts: [result.transcripts[2], result.transcripts[0]],
      speakers: [{ ...result.speakers[0], display_name: '<script>alert(1)</script>' }],
    };
    const { container } = render(<DiarizedTranscript result={reordered} />);
    expect(screen.getByText('Sin tiempo.').parentElement).toHaveAttribute('data-assignment', 'unknown');
    expect(screen.getByText('Texto original, sin cambios.').parentElement).toHaveAttribute('data-assignment', 'assigned');
    expect(screen.getByText('<script>alert(1)</script>')).toBeInTheDocument();
    expect(container.querySelector('script')).toBeNull();
    expect(screen.getByText('—')).toBeInTheDocument();
  });
});
