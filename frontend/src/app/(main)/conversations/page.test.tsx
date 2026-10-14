import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import type { OmiConversation } from '@/features/conversations/services/conversations.service';
import { getLocalMeetingDetail, getOmiConversation } from '@/features/conversations';
import ConversationsPage from './page';

const navigation = vi.hoisted(() => ({ params: '', router: { replace: vi.fn() } }));
vi.mock('next/navigation', () => ({
  useSearchParams: () => new URLSearchParams(navigation.params),
  useRouter: () => navigation.router,
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@/lib/diagnostics', () => ({ logPoll: vi.fn() }));
vi.mock('@/features/conversations', () => ({
  getLocalMeetingDetail: vi.fn(),
  getOmiConversation: vi.fn(),
  isAnalysisSkipped: () => false,
  isFullAnalysis: () => false,
  ConversationsList: () => <p>Lista</p>,
  ConversationDetail: ({ conversation, onConversationUpdate }: {
    conversation: OmiConversation;
    onConversationUpdate: (updated: OmiConversation) => void;
  }) => (
    <>
      <div data-testid="conversation-detail">{conversation.id}:{conversation._localId ?? 'cloud-only'}</div>
      <button onClick={() => onConversationUpdate({ ...conversation, title: 'Updated', _localId: undefined })}>Refresh cloud detail</button>
      <button onClick={() => onConversationUpdate({ ...conversation, user_id: 'other-owner', _localId: undefined })}>Switch account detail</button>
    </>
  ),
}));

beforeEach(() => {
  navigation.params = '';
  navigation.router.replace.mockReset();
  vi.mocked(getLocalMeetingDetail).mockReset();
  vi.mocked(getOmiConversation).mockReset();
  vi.mocked(invoke).mockReset().mockResolvedValue(null);
  sessionStorage.clear();
});

describe('saved recording navigation', () => {
  it('preserves the proven local ID when a finalized recording swaps to its cloud detail', async () => {
    navigation.params = 'localId=sqlite-meeting&source=recording';
    vi.mocked(getLocalMeetingDetail).mockResolvedValue({ id: 'sqlite-meeting', source: 'local' } as OmiConversation);
    vi.mocked(invoke).mockResolvedValue(JSON.stringify({ ok: true, conversation_id: 'cloud-uuid' }));
    // Deliberately omit _localId: the finalization association must survive
    // even if the optional native lookup in getOmiConversation is unavailable.
    vi.mocked(getOmiConversation).mockResolvedValue({ id: 'cloud-uuid', user_id: 'owner-1', source: 'maity_desktop' } as OmiConversation);

    const view = render(<ConversationsPage />);
    navigation.router.replace.mockImplementation((url: string) => {
      navigation.params = url.split('?')[1] ?? '';
      view.rerender(<ConversationsPage />);
    });

    await waitFor(() => expect(screen.getByTestId('conversation-detail')).toHaveTextContent('cloud-uuid:sqlite-meeting'));
    expect(invoke).toHaveBeenCalledWith('sync_queue_get_finalize_result', { meetingId: 'sqlite-meeting' });
    expect(getOmiConversation).toHaveBeenCalledWith('cloud-uuid');
    expect(navigation.router.replace).toHaveBeenCalledWith('/conversations?id=cloud-uuid');

    // router.replace triggers a second cloud read. A transient native lookup
    // failure must not discard the association just established by finalize.
    expect(navigation.params).toBe('id=cloud-uuid');
    await waitFor(() => expect(getOmiConversation).toHaveBeenCalledTimes(2));
    expect(await screen.findByTestId('conversation-detail')).toHaveTextContent('cloud-uuid:sqlite-meeting');
    fireEvent.click(screen.getByRole('button', { name: 'Refresh cloud detail' }));
    expect(screen.getByTestId('conversation-detail')).toHaveTextContent('cloud-uuid:sqlite-meeting');
    fireEvent.click(screen.getByRole('button', { name: 'Switch account detail' }));
    expect(screen.getByTestId('conversation-detail')).toHaveTextContent('cloud-uuid:cloud-only');
  });

  it('passes the resolved local identity through a direct cloud URL reload', async () => {
    navigation.params = 'id=cloud-uuid';
    vi.mocked(getOmiConversation).mockResolvedValue({ id: 'cloud-uuid', source: 'maity_desktop', _localId: 'sqlite-meeting' } as OmiConversation);
    render(<ConversationsPage />);
    expect(await screen.findByTestId('conversation-detail')).toHaveTextContent('cloud-uuid:sqlite-meeting');
    expect(getLocalMeetingDetail).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it('keeps genuinely cloud-only detail unlinked', async () => {
    navigation.params = 'id=cloud-only-uuid';
    vi.mocked(getOmiConversation).mockResolvedValue({ id: 'cloud-only-uuid', source: 'web' } as OmiConversation);
    render(<ConversationsPage />);
    expect(await screen.findByTestId('conversation-detail')).toHaveTextContent('cloud-only-uuid:cloud-only');
    expect(invoke).not.toHaveBeenCalled();
  });

  it('does not carry a local ID onto a different cloud conversation when navigating', async () => {
    navigation.params = 'id=cloud-uuid';
    vi.mocked(getOmiConversation).mockResolvedValue({ id: 'cloud-uuid', source: 'maity_desktop', _localId: 'sqlite-meeting' } as OmiConversation);
    const view = render(<ConversationsPage />);
    expect(await screen.findByTestId('conversation-detail')).toHaveTextContent('cloud-uuid:sqlite-meeting');

    navigation.params = 'id=other-cloud-uuid';
    vi.mocked(getOmiConversation).mockResolvedValue({ id: 'other-cloud-uuid', source: 'web' } as OmiConversation);
    view.rerender(<ConversationsPage />);
    await waitFor(() => expect(screen.getByTestId('conversation-detail')).toHaveTextContent('other-cloud-uuid:cloud-only'));
  });
});
