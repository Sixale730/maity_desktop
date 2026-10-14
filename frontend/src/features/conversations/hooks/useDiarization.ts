import { useEffect } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { subscribeTauriEvent } from '@/lib/tauriSubscribe';
import { TauriEvent } from '@/lib/tauri-events';
import { diarizationService, type DiarizationChannels, type DiarizationStatusEvent } from '../services/diarization.service';

export type DiarizationAction =
  | { type: 'install' }
  | { type: 'start'; channels: DiarizationChannels; reprocess: boolean }
  | { type: 'cancel' }
  | { type: 'rename'; resultId: string; speakerId: string; displayName: string };

export function useDiarization(meetingId: string, ownerId: string) {
  const queryClient = useQueryClient();
  useEffect(() => subscribeTauriEvent<DiarizationStatusEvent>(TauriEvent.DIARIZATION_STATUS, ({ payload }) => {
    if (payload.user_id !== ownerId || payload.meeting_id !== meetingId) return;
    // Events are hints only: persisted reads enforce generation, transcript
    // revision and ownership again, including delayed events after navigation.
    void queryClient.invalidateQueries({ queryKey: ['local-diarization', ownerId, meetingId] });
  }), [meetingId, ownerId, queryClient]);

  const status = useQuery({
    queryKey: ['local-diarization', ownerId, meetingId, 'status'],
    queryFn: () => diarizationService.status(meetingId),
    // IPC remains available offline. Do not let the browser's network state
    // pause local model/result reads or cancellation.
    networkMode: 'always',
    retry: false,
    gcTime: 0,
    refetchOnMount: 'always',
    refetchInterval: (query) => {
      const data = query.state.data;
      return data?.model.state === 'downloading' ||
        data?.job?.status === 'pending' || data?.job?.status === 'processing'
        ? 1500 : false;
    },
  });

  const result = useQuery({
    queryKey: ['local-diarization', ownerId, meetingId, 'result', status.data?.result?.id],
    queryFn: () => diarizationService.result(meetingId),
    enabled: Boolean(status.data?.result?.id) && !status.isError,
    networkMode: 'always',
    retry: false,
    gcTime: 0,
    refetchOnMount: 'always',
  });

  const action = useMutation({
    mutationKey: ['local-diarization', ownerId, meetingId],
    networkMode: 'always',
    mutationFn: async (request: DiarizationAction) => {
      switch (request.type) {
        case 'install': return diarizationService.installModels();
        case 'start': return diarizationService.start(meetingId, request.channels, request.reprocess);
        case 'cancel': return diarizationService.cancel(meetingId);
        case 'rename': return diarizationService.rename(meetingId, request.resultId, request.speakerId, request.displayName);
      }
    },
    onSuccess: async (_, request) => {
      await status.refetch();
      if (request.type === 'rename') await result.refetch();
    },
  });

  return {
    status,
    // A failed ownership/status check must never leave the previous result visible.
    result: status.isError || result.isError ? null : result.data ?? null,
    resultError: result.isError,
    refetchResult: result.refetch,
    action,
  };
}
