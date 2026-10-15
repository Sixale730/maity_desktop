import { invoke } from '@tauri-apps/api/core';

export type DiarizationChannel = 'microphone' | 'system';
export type DiarizationChannels = DiarizationChannel | 'both';
export type SpeakerAssignment = 'assigned' | 'mixed' | 'unknown';

export interface DiarizationStatusEvent {
  user_id: string;
  meeting_id: string;
  job_id: string;
  generation: number;
  state: 'pending' | 'processing' | 'done' | 'failed' | 'cancelled' | 'skipped';
  stage: 'validating' | 'decoding' | 'inference' | 'aligning' | 'idle';
}

export interface DiarizationSpeaker {
  id: string;
  channel: DiarizationChannel;
  display_order: number;
  display_name: string | null;
}

export interface DiarizationTurn {
  speaker_id: string;
  channel: DiarizationChannel;
  start: number;
  end: number;
}

export interface DiarizationResult {
  id: string;
  meeting_id: string;
  generation: number;
  transcript_fingerprint: string;
  audio_fingerprint: string;
  config_fingerprint: string;
  engine_version: string;
  model_version: string;
  alignment_version: string;
  duration: number;
  completed_at: string;
  speakers: DiarizationSpeaker[];
  turns: DiarizationTurn[];
  assignments: {
    transcript_id: string;
    assignment: SpeakerAssignment;
    speaker_id: string | null;
    coverage: number;
  }[];
  // These are the exact SQLite rows validated against the result fingerprint.
  // Cloud segment IDs/order are independent and must never be used to join them.
  transcripts: {
    id: string;
    text: string;
    source_type: string | null;
    start: number | null;
    end: number | null;
  }[];
}

export interface DiarizationStatus {
  available: boolean;
  unavailable_reason: string | null;
  model: {
    state: 'missing' | 'downloading' | 'ready' | 'failed';
    download_bytes: number;
    downloaded_bytes: number;
    error?: string | null;
  };
  job: {
    id: string;
    generation: number;
    status: 'pending' | 'processing' | 'done' | 'failed' | 'cancelled' | 'skipped';
    error_code: string | null;
  } | null;
  result: { id: string; generation: number } | null;
}

export const diarizationService = {
  status: (meetingId: string) => invoke<DiarizationStatus>('get_diarization_status', { meetingId }),
  result: (meetingId: string) => invoke<DiarizationResult | null>('get_diarization_result', { meetingId }),
  installModels: () => invoke<void>('install_diarization_models'),
  start: (meetingId: string, channels: DiarizationChannels, reprocess = false) =>
    invoke<void>('start_diarization', { meetingId, channels, reprocess }),
  cancel: (meetingId: string) => invoke<void>('cancel_diarization', { meetingId }),
  rename: (meetingId: string, resultId: string, speakerId: string, displayName: string) =>
    invoke<void>('rename_diarization_speaker', { meetingId, resultId, speakerId, displayName }),
  audioPath: (meetingId: string) => invoke<string | null>('get_diarization_audio_path', { meetingId }),
};

export function speakerLabel(speaker: DiarizationSpeaker): string {
  return speaker.display_name || `Hablante ${speaker.display_order}`;
}

/** Only bounded public codes become UI copy; never echo paths/native errors. */
export function diarizationReason(code: string | null | undefined): string {
  switch (code) {
    case 'unsupported_platform': return 'Identificar hablantes está disponible en Windows.';
    case 'audio_missing':
    case 'audio_unavailable':
    case 'missing_audio': return 'El audio ya no está guardado en este equipo. Las etiquetas existentes se conservan.';
    case 'unknown_channel_mapping':
    case 'unavailable_channel_mapping':
    case 'channel_mapping_unavailable': return 'Esta grabación no conserva información fiable de sus canales.';
    case 'unsupported_duration': return 'Esta función admite grabaciones de hasta 90 minutos.';
    case 'transcript_not_finalized':
    case 'transcript_unavailable':
    case 'transcript_pending': return 'Disponible cuando termine la transcripción.';
    case 'recording_active': return 'En espera de que termine la grabación.';
    case 'asr_pending':
    case 'asr_priority':
    case 'asr_active': return 'En espera de que termine la transcripción pendiente.';
    case 'low_memory':
    case 'memory_pressure': return 'En espera de memoria disponible.';
    case 'user_active': return 'En espera de que el equipo esté libre.';
    case 'user_returned': return 'En espera de que el equipo esté libre.';
    case 'waiting_resources': return 'En espera de recursos disponibles en el equipo.';
    case 'model_missing':
    case 'models_missing_or_corrupt':
    case 'model_corrupt': return 'Instala los modelos para identificar hablantes en este equipo.';
    case 'helper_missing':
    case 'helper_unavailable': return 'Esta instalación no incluye el motor de identificación de hablantes.';
    case 'stale_audio': return 'El audio cambió. Vuelve a identificar los hablantes.';
    case 'stale_transcript':
    case 'stale_input':
    case 'transcript_changed': return 'La transcripción cambió. Vuelve a identificar los hablantes.';
    case 'stale_config': return 'La identificación se actualizó. Vuelve a identificar los hablantes con la nueva versión.';
    case 'retry_exhausted': return 'No se pudo completar después de varios intentos. Puedes reintentar.';
    case 'timeout':
    case 'watchdog_timeout':
    case 'process_timeout': return 'La identificación tardó demasiado. Puedes reintentar.';
    case 'disk_full': return 'No hay espacio suficiente en el equipo para identificar hablantes.';
    default: return 'No se pudo completar la identificación de hablantes. Puedes reintentar.';
  }
}
