import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { createMockSupabaseClient } from '@/test/mocks/supabase';
import { getOmiConversation, type OmiConversation } from './conversations.service';

const mockSupabase = createMockSupabaseClient('public');
vi.mock('@/lib/supabase', () => ({ get supabase() { return mockSupabase.client; } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@/lib/fileLogger', () => ({ fileLogger: { info: vi.fn(), error: vi.fn(), warn: vi.fn() } }));
vi.mock('@/lib/diagnostics', () => ({ logPoll: vi.fn() }));

const cloud = {
  id: 'cloud-uuid', user_id: 'owner-1', source: 'maity_desktop',
  idempotency_key: 'recording-sync-key', title: 'Reunión guardada',
  transcript_text: 'Texto original',
} as OmiConversation;

beforeEach(() => {
  mockSupabase.reset();
  vi.mocked(invoke).mockReset().mockResolvedValue(null);
});

describe('cloud detail local recording identity', () => {
  it('recovers the SQLite ID for a direct cloud URL using the exact idempotency key', async () => {
    mockSupabase.setTableResult('omi_conversations', { data: cloud, error: null });
    vi.mocked(invoke).mockResolvedValue('sqlite-meeting-id');

    const detail = await getOmiConversation('cloud-uuid');

    expect(invoke).toHaveBeenCalledWith('api_resolve_local_meeting_id', { idempotencyKey: 'recording-sync-key' });
    expect(detail).toEqual({ ...cloud, _localId: 'sqlite-meeting-id' });
    expect(cloud._localId).toBeUndefined();
    expect(mockSupabase.schemaOf('omi_conversations')).toBe('maity');
  });

  it('keeps local identity when a fresh cloud row replaces the previous detail', async () => {
    vi.mocked(invoke).mockResolvedValue('sqlite-meeting-id');
    mockSupabase.setTableResult('omi_conversations', { data: cloud, error: null });
    const initial = await getOmiConversation('cloud-uuid');
    mockSupabase.setTableResult('omi_conversations', { data: { ...cloud, title: 'Título actualizado', analysis_status: 'completed' }, error: null });
    const refreshed = await getOmiConversation('cloud-uuid');

    expect(initial?._localId).toBe('sqlite-meeting-id');
    expect(refreshed?._localId).toBe('sqlite-meeting-id');
    expect(refreshed?.title).toBe('Título actualizado');
    expect(refreshed?.id).toBe('cloud-uuid');
  });

  it('leaves a cloud-only conversation unlinked when no exact local match exists', async () => {
    mockSupabase.setTableResult('omi_conversations', { data: cloud, error: null });
    const detail = await getOmiConversation('cloud-uuid');
    expect(detail?._localId).toBeUndefined();
    expect(detail?.id).toBe('cloud-uuid');
  });

  it.each([null, undefined, ''])('does not guess a local UUID or timestamp for missing key %s', async (key) => {
    mockSupabase.setTableResult('omi_conversations', { data: { ...cloud, idempotency_key: key }, error: null });
    const detail = await getOmiConversation('cloud-uuid');
    expect(invoke).not.toHaveBeenCalled();
    expect(detail?._localId).toBeUndefined();
  });

  it('keeps cloud detail available if the optional native lookup fails', async () => {
    mockSupabase.setTableResult('omi_conversations', { data: cloud, error: null });
    vi.mocked(invoke).mockRejectedValue(new Error('SQLite unavailable'));
    const warning = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const detail = await getOmiConversation('cloud-uuid');
    expect(detail).toEqual(cloud);
    expect(warning).toHaveBeenCalledWith('Could not resolve the local recording for this conversation.');
    warning.mockRestore();
  });

  it('does not query local identity for an absent cloud row', async () => {
    mockSupabase.setTableResult('omi_conversations', { data: null, error: null });
    expect(await getOmiConversation('absent-cloud-uuid')).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });
});
