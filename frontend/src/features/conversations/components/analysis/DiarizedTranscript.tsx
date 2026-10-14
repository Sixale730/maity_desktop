import { useMemo } from 'react';
import type { DiarizationResult } from '../../services/diarization.service';
import { speakerLabel } from '../../services/diarization.service';

export function transcriptTime(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return '—';
  return `${Math.floor(seconds / 60)}:${Math.floor(seconds % 60).toString().padStart(2, '0')}`;
}

export function DiarizedTranscript({ result }: { result: DiarizationResult }) {
  const speakers = useMemo(() => new Map(result.speakers.map((speaker) => [speaker.id, speaker])), [result.speakers]);
  const assignments = useMemo(() => new Map(result.assignments.map((assignment) => [assignment.transcript_id, assignment])), [result.assignments]);

  return (
    <div className="space-y-3 p-4" aria-label="Transcripción con hablantes locales">
      {result.transcripts.map((transcript) => {
        const assignment = assignments.get(transcript.id);
        const speaker = assignment?.speaker_id ? speakers.get(assignment.speaker_id) : undefined;
        const label = assignment?.assignment === 'assigned' && speaker
          ? speakerLabel(speaker)
          : assignment?.assignment === 'mixed' ? 'Varios hablantes' : 'Hablante sin identificar';
        return (
          <div key={transcript.id} className="rounded-lg border border-border p-3" data-assignment={assignment?.assignment ?? 'unknown'}>
            <div className="mb-1 flex flex-wrap items-center gap-2 text-xs">
              <span className="font-medium text-foreground">{label}</span>
              <span className="text-muted-foreground">
                {transcript.source_type === 'user' ? 'Micrófono' : transcript.source_type === 'interlocutor' ? 'Sistema' : 'Canal desconocido'}
              </span>
              <span className="text-muted-foreground">{transcriptTime(transcript.start)}</span>
            </div>
            <p className="whitespace-pre-wrap text-sm text-foreground">{transcript.text}</p>
          </div>
        );
      })}
      {result.transcripts.length === 0 ? <p className="text-sm text-muted-foreground">Sin segmentos de transcripción.</p> : null}
    </div>
  );
}
