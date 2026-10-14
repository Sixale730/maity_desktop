import { useEffect, useRef, useState, type ReactNode } from 'react';
import { convertFileSrc } from '@tauri-apps/api/core';
import { Loader2, Play, Square, Users } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { useDiarization } from '../../hooks/useDiarization';
import {
  diarizationReason,
  diarizationService,
  speakerLabel,
  type DiarizationChannels,
  type DiarizationSpeaker,
  type DiarizationTurn,
} from '../../services/diarization.service';
import { DiarizedTranscript, transcriptTime } from './DiarizedTranscript';

interface SavedRecordingTranscriptProps {
  meetingId: string;
  ownerId: string;
  sourceHighlight?: number;
  children: ReactNode;
}

function SpeakerName({ speaker, disabled, onSave }: {
  speaker: DiarizationSpeaker;
  disabled: boolean;
  onSave: (name: string) => Promise<void>;
}) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(speakerLabel(speaker));
  if (!editing) {
    return <Button size="sm" variant="outline" disabled={disabled} onClick={() => {
      setName(speakerLabel(speaker));
      setEditing(true);
    }} aria-label={`Renombrar ${speakerLabel(speaker)}`}>
      {speakerLabel(speaker)} · {speaker.channel === 'microphone' ? 'Micrófono' : 'Sistema'}
    </Button>;
  }
  return (
    <form className="flex flex-wrap items-center gap-2" onSubmit={async (event) => {
      event.preventDefault();
      if (!name.trim() || disabled) return;
      try {
        await onSave(name.trim());
        setEditing(false);
      } catch { /* The action error is displayed by the parent. */ }
    }}>
      <input className="w-44 rounded-md border border-border bg-background px-2 py-1 text-sm text-foreground"
        aria-label={`Nombre de ${speakerLabel(speaker)}`} value={name} maxLength={80} autoFocus
        onChange={(event) => setName(event.target.value)} disabled={disabled} />
      <Button size="sm" type="submit" disabled={disabled || !name.trim()}>Guardar</Button>
      <Button size="sm" type="button" variant="ghost" disabled={disabled} onClick={() => setEditing(false)}>Cancelar</Button>
    </form>
  );
}

export function SavedRecordingTranscript({ meetingId, ownerId, sourceHighlight, children }: SavedRecordingTranscriptProps) {
  const { status, result, resultError, refetchResult, action } = useDiarization(meetingId, ownerId);
  const [channels, setChannels] = useState<DiarizationChannels>('both');
  const [showSource, setShowSource] = useState(false);
  const [playbackError, setPlaybackError] = useState(false);
  const [playingTurn, setPlayingTurn] = useState<number | null>(null);
  const audioRef = useRef<HTMLAudioElement>(null);
  const audioPathRef = useRef<string | null>(null);
  const pendingTurnRef = useRef<DiarizationTurn | null>(null);
  const playbackRequestRef = useRef(0);

  useEffect(() => {
    if (sourceHighlight !== undefined) setShowSource(true);
  }, [sourceHighlight]);

  useEffect(() => {
    const audio = audioRef.current;
    setPlayingTurn(null);
    return () => {
      playbackRequestRef.current += 1;
      pendingTurnRef.current = null;
      audioPathRef.current = null;
      audio?.pause();
      audio?.removeAttribute('src');
      audio?.load();
    };
  }, [result?.id]);

  function stopPlayback() {
    playbackRequestRef.current += 1;
    pendingTurnRef.current = null;
    audioRef.current?.pause();
    setPlayingTurn(null);
  }

  async function beginPlayback() {
    const audio = audioRef.current;
    const turn = pendingTurnRef.current;
    const request = playbackRequestRef.current;
    if (!audio || !turn) return;
    try {
      audio.currentTime = turn.start;
      await audio.play();
    } catch {
      if (request === playbackRequestRef.current) {
        setPlaybackError(true);
        setPlayingTurn(null);
      }
    }
  }

  async function playTurn(turn: DiarizationTurn, index: number) {
    stopPlayback();
    setPlaybackError(false);
    const request = ++playbackRequestRef.current;
    try {
      // Resolve authorization and file availability on every request; retention
      // may have deleted the audio since the result was computed.
      const path = await diarizationService.audioPath(meetingId);
      if (request !== playbackRequestRef.current) return;
      const audio = audioRef.current;
      if (!path || !audio) throw new Error('Audio unavailable');
      pendingTurnRef.current = turn;
      setPlayingTurn(index);
      if (audioPathRef.current !== path) {
        audioPathRef.current = path;
        audio.src = convertFileSrc(path);
        audio.load();
      } else if (audio.readyState > 0) {
        await beginPlayback();
      }
    } catch {
      if (request === playbackRequestRef.current) {
        setPlaybackError(true);
        setPlayingTurn(null);
      }
    }
  }

  const data = status.isError ? undefined : status.data;
  const active = data?.job?.status === 'pending' || data?.job?.status === 'processing';
  const downloading = data?.model.state === 'downloading';
  const busy = action.isPending;
  const canStart = data?.available && data.model.state === 'ready' && !active && !busy;
  const jobFailed = data?.job?.status === 'failed' || data?.job?.status === 'skipped';
  const needsModels = data?.model.state === 'missing' || data?.model.state === 'failed';
  const canInstall = data?.available || data?.unavailable_reason === 'model_missing' || data?.unavailable_reason === 'model_corrupt';
  const speakerNames = new Map(result?.speakers.map((speaker) => [speaker.id, speakerLabel(speaker)]));

  return (
    <>
      <section className="space-y-3 border-b border-border p-4" aria-label="Identificación local de hablantes">
        <div className="flex items-center gap-2 text-sm font-medium text-foreground"><Users className="h-4 w-4" />Hablantes</div>
        <p className="text-xs text-muted-foreground">Identifica voces en este equipo. Los nombres se guardan solo para esta grabación.</p>
        {status.isPending ? <p role="status" className="text-sm text-muted-foreground">Comprobando disponibilidad…</p> : null}
        {status.isError ? <div role="alert" className="text-sm text-muted-foreground">
          No se pudo consultar la identificación local.
          <Button size="sm" variant="ghost" onClick={() => void status.refetch()}>Volver a consultar</Button>
        </div> : null}
        {data && !data.available ? <p className="text-sm text-muted-foreground">{diarizationReason(data.unavailable_reason)}</p> : null}
        {needsModels && canInstall ? <div className="space-y-2">
          <p className="text-xs text-muted-foreground">Descarga inicial de modelos. Después funcionan sin conexión.</p>
          {data?.model.state === 'failed' ? <p role="alert" className="text-sm text-muted-foreground">No se completó la descarga de los modelos.</p> : null}
          <Button size="sm" variant="outline" disabled={busy} onClick={() => action.mutate({ type: 'install' })}>
            {busy ? 'Iniciando descarga…' : data?.model.state === 'failed' ? 'Reintentar descarga' : 'Instalar modelos'}
          </Button>
        </div> : null}
        {downloading ? <div role="status" className="space-y-1 text-sm text-muted-foreground">
          <span className="flex items-center gap-2"><Loader2 className="h-4 w-4 animate-spin" />Descargando modelos…</span>
          {data.model.download_bytes > 0 ? <progress className="w-full" aria-label="Descarga de modelos"
            max={data.model.download_bytes} value={Math.min(data.model.downloaded_bytes, data.model.download_bytes)} /> : null}
        </div> : null}
        {data?.model.state === 'ready' && data.available ? <div className="flex flex-wrap items-center gap-2">
          <label className="text-sm text-foreground" htmlFor={`diarization-channels-${meetingId}`}>Audio</label>
          <select id={`diarization-channels-${meetingId}`} value={channels} disabled={busy || active}
            onChange={(event) => setChannels(event.target.value as DiarizationChannels)}
            className="rounded-md border border-border bg-background p-2 text-sm text-foreground">
            <option value="both">Micrófono y sistema</option>
            <option value="microphone">Micrófono · reunión presencial</option>
            <option value="system">Sistema · participantes remotos</option>
          </select>
          <Button size="sm" disabled={!canStart} onClick={() => action.mutate({ type: 'start', channels, reprocess: Boolean(result) })}>
            {result ? 'Volver a identificar' : jobFailed || data.job?.status === 'cancelled' ? 'Reintentar identificación' : 'Identificar hablantes'}
          </Button>
        </div> : null}
        {result && canStart ? <p className="text-xs text-muted-foreground">Volver a identificar puede cambiar los hablantes y restablecer sus nombres.</p> : null}
        {active ? <div className="flex flex-wrap items-center gap-2">
          <p role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="h-4 w-4 animate-spin" />
            {data?.job?.status === 'processing' ? 'Identificando hablantes…' : data?.job?.error_code ? diarizationReason(data.job.error_code) : 'En espera de recursos para identificar hablantes…'}
          </p>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => action.mutate({ type: 'cancel' })}>Cancelar identificación</Button>
        </div> : null}
        {jobFailed ? <p role="alert" className="text-sm text-muted-foreground">{diarizationReason(data?.job?.error_code)}</p> : null}
        {data?.job?.status === 'cancelled' ? <p role="status" className="text-sm text-muted-foreground">Identificación cancelada.</p> : null}
        {action.isError ? <p role="alert" className="text-sm text-muted-foreground">No se pudo realizar la acción. Vuelve a intentarlo.</p> : null}
        {resultError ? <div role="alert" className="text-sm text-muted-foreground">
          No se pudieron cargar los hablantes guardados.
          <Button size="sm" variant="ghost" onClick={() => void refetchResult()}>Volver a cargar</Button>
        </div> : null}
        {result ? <>
          <div className="flex flex-wrap gap-2">
            {result.speakers.map((speaker) => <SpeakerName key={`${result.id}:${speaker.id}`} speaker={speaker} disabled={busy}
              onSave={(displayName) => action.mutateAsync({ type: 'rename', resultId: result.id, speakerId: speaker.id, displayName })} />)}
          </div>
          {result.speakers.length === 0 ? <p className="text-sm text-muted-foreground">No se detectaron voces en los canales seleccionados.</p> : null}
          <p className="text-xs text-muted-foreground">Estas etiquetas son locales. La minuta y el análisis conservan la atribución original por canal.</p>
          <div className="flex gap-2" role="group" aria-label="Vista de transcripción">
            <Button size="sm" variant={showSource ? 'outline' : 'default'} aria-pressed={!showSource} onClick={() => setShowSource(false)}>Hablantes locales</Button>
            <Button size="sm" variant={showSource ? 'default' : 'outline'} aria-pressed={showSource} onClick={() => setShowSource(true)}>Por canal</Button>
          </div>
          {result.turns.length > 0 ? <details>
            <summary className="cursor-pointer text-sm text-foreground">Escuchar turnos ({result.turns.length})</summary>
            <div className="mt-2 max-h-64 space-y-1 overflow-y-auto">
              {result.turns.map((turn, index) => <div key={`${turn.speaker_id}:${turn.start}:${index}`} className="flex items-center gap-2">
                <Button size="sm" variant="ghost" aria-label={`${playingTurn === index ? 'Detener' : 'Escuchar'} ${speakerNames.get(turn.speaker_id) ?? 'hablante'} a ${transcriptTime(turn.start)}`}
                  onClick={() => playingTurn === index ? stopPlayback() : void playTurn(turn, index)}>
                  {playingTurn === index ? <Square className="h-3 w-3" /> : <Play className="h-3 w-3" />}
                </Button>
                <span className="text-xs text-muted-foreground">{transcriptTime(turn.start)}–{transcriptTime(turn.end)} · {speakerNames.get(turn.speaker_id)} · {turn.channel === 'microphone' ? 'Micrófono' : 'Sistema'}</span>
              </div>)}
            </div>
          </details> : null}
        </> : null}
        {playbackError ? <p role="alert" className="text-sm text-muted-foreground">No se pudo reproducir el audio. Es posible que ya no esté guardado en este equipo.</p> : null}
        <audio ref={audioRef} preload="none" onLoadedMetadata={() => void beginPlayback()} onTimeUpdate={() => {
          if (pendingTurnRef.current && audioRef.current && audioRef.current.currentTime >= pendingTurnRef.current.end) stopPlayback();
        }} onEnded={stopPlayback} onError={() => { stopPlayback(); setPlaybackError(true); }} />
      </section>
      {result && !showSource ? <DiarizedTranscript result={result} /> : children}
    </>
  );
}
