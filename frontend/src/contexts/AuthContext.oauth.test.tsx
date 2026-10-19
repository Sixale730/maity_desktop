import React from 'react'
import { act, renderHook, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { AuthProvider, useAuth } from './AuthContext'
import { TauriEvent } from '@/lib/tauri-events'

const mocks = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => unknown>(),
  invoke: vi.fn(),
  getSession: vi.fn(),
  exchange: vi.fn(),
  signInWithOAuth: vi.fn(),
  setSession: vi.fn(),
  verifyOtp: vi.fn(),
  getCurrent: vi.fn(),
  onOpenUrl: vi.fn(),
  single: vi.fn(),
  log: vi.fn(),
}))

vi.mock('@/lib/supabase', () => ({
  SUPABASE_URL: 'https://example.supabase.co', SUPABASE_ANON_KEY: 'public',
  supabase: {
    auth: {
      getSession: mocks.getSession, exchangeCodeForSession: mocks.exchange,
      signInWithOAuth: mocks.signInWithOAuth,
      setSession: mocks.setSession, verifyOtp: mocks.verifyOtp,
      onAuthStateChange: () => ({ data: { subscription: { unsubscribe: vi.fn() } } }),
    },
    realtime: { setAuth: vi.fn() },
    schema: () => ({ from: () => ({ select: () => ({ eq: () => ({ single: mocks.single }) }) }) }),
  },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@tauri-apps/plugin-deep-link', () => ({ getCurrent: mocks.getCurrent, onOpenUrl: mocks.onOpenUrl }))
vi.mock('@/lib/fileLogger', () => ({ fileLogger: { info: mocks.log, warn: mocks.log, error: mocks.log } }))
vi.mock('@/lib/tauriSubscribe', () => ({
  createSubscriptionGroup: () => {
    const owned: string[] = []
    return {
      on: (name: string, handler: (event: { payload: unknown }) => unknown) => {
        owned.push(name)
        mocks.listeners.set(name, handler)
      },
      dispose: () => owned.forEach((name) => mocks.listeners.delete(name)),
    }
  },
}))

const session = {
  user: { id: 'existing-user', email: 'test@example.org' },
  access_token: 'existing-access', refresh_token: 'existing-refresh', expires_at: 2_000_000_000,
}
const wrapper = ({ children }: { children: React.ReactNode }) => <AuthProvider>{children}</AuthProvider>

async function emit(name: string, payload: unknown) {
  await act(async () => { await mocks.listeners.get(name)?.({ payload }) })
}

async function mount() {
  const hook = renderHook(() => useAuth(), { wrapper })
  await waitFor(() => expect(hook.result.current.isLoading).toBe(false))
  return hook
}

beforeEach(() => {
  vi.clearAllMocks()
  mocks.listeners.clear()
  mocks.invoke.mockResolvedValue(null)
  mocks.getSession.mockResolvedValue({ data: { session: null }, error: null })
  mocks.exchange.mockResolvedValue({ data: { session }, error: null })
  mocks.signInWithOAuth.mockResolvedValue({ data: { url: 'https://example.org/oauth' }, error: null })
  mocks.verifyOtp.mockResolvedValue({ data: { session }, error: null })
  mocks.setSession.mockResolvedValue({ data: { session }, error: null })
  mocks.getCurrent.mockResolvedValue(null)
  mocks.onOpenUrl.mockResolvedValue(() => {})
  mocks.single.mockResolvedValue({ data: { id: 'maity-user' }, error: null })
  mocks.log.mockResolvedValue(undefined)
})

describe('external OAuth callbacks use PKCE exclusively', () => {
  it.each([
    ['google', 'signInWithGoogle'], ['apple', 'signInWithApple'], ['azure', 'signInWithAzure'],
  ] as const)('preserves localhost and deep-link redirects for %s', async (provider, method) => {
    const { result } = await mount()
    mocks.invoke.mockImplementation(async (name: string) => name === 'start_oauth_server' ? 17823 : null)
    await act(async () => { await result.current[method]() })
    expect(mocks.signInWithOAuth).toHaveBeenLastCalledWith(expect.objectContaining({
      provider, options: expect.objectContaining({ redirectTo: 'http://127.0.0.1:17823/auth/callback' }),
    }))
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === 'start_oauth_server') throw new Error('port unavailable')
      return null
    })
    await act(async () => { await result.current[method]() })
    expect(mocks.signInWithOAuth).toHaveBeenLastCalledWith(expect.objectContaining({
      provider, options: expect.objectContaining({ redirectTo: 'maity://auth/callback' }),
    }))
    expect(mocks.invoke).toHaveBeenCalledWith('open_external_url', { url: 'https://example.org/oauth' })
  })

  it.each([
    '#access_token=foreign&refresh_token=foreign-refresh',
    '?access_token=foreign&refresh_token=foreign-refresh',
    '#access_token=foreign', '#refresh_token=foreign', '', '?code=',
    '#access_token=foreign?code=foreign-code',
  ])('rejects legacy or empty callback %s without replacing an existing session', async (suffix) => {
    mocks.getSession.mockResolvedValue({ data: { session }, error: null })
    const { result } = await mount()
    await emit(TauriEvent.DEEP_LINK_RECEIVED, `maity://auth/callback${suffix}`)
    expect(result.current.session).toEqual(session)
    expect(result.current.error).toContain('Vuelve a iniciarlo desde Maity')
    expect(mocks.setSession).not.toHaveBeenCalled()
    expect(mocks.exchange).not.toHaveBeenCalled()
    expect(mocks.listeners.has('auth-tokens-received')).toBe(false)
    expect(mocks.invoke).not.toHaveBeenCalledWith('get_pending_auth_tokens')
    expect(JSON.stringify(mocks.log.mock.calls)).not.toContain('foreign')
    // Rejection must release the guard for the next real callback.
    await emit(TauriEvent.DEEP_LINK_RECEIVED, 'maity://auth/callback?code=valid')
    expect(mocks.exchange).toHaveBeenCalledWith('valid')
  })

  it.each(['maity://auth/callback-extra?code=x', 'maity://auth/confirm-extra?token_hash=x', 'https://auth/callback?code=x'])('ignores an unrelated route %s', async (url) => {
    const { result } = await mount()
    await emit(TauriEvent.DEEP_LINK_RECEIVED, url)
    expect(result.current.error).toBeNull()
    expect(mocks.exchange).not.toHaveBeenCalled()
    expect(mocks.verifyOtp).not.toHaveBeenCalled()
    expect(mocks.setSession).not.toHaveBeenCalled()
  })

  it('uses only the code when a callback also contains foreign tokens', async () => {
    const { result } = await mount()
    await emit(TauriEvent.DEEP_LINK_RECEIVED, 'maity://auth/callback?code=valid#access_token=foreign&refresh_token=foreign')
    expect(mocks.exchange).toHaveBeenCalledExactlyOnceWith('valid')
    expect(mocks.setSession).not.toHaveBeenCalled()
    expect(result.current.session).toEqual(session)
  })

  it('receives a localhost PKCE code through the existing native event', async () => {
    const { result } = await mount()
    await emit(TauriEvent.AUTH_CODE_RECEIVED, { code: 'local-code' })
    expect(mocks.exchange).toHaveBeenCalledWith('local-code')
    expect(result.current.isAuthenticated).toBe(true)
  })

  it('recovers a pending localhost code and a cold-start deep link', async () => {
    mocks.invoke.mockImplementation(async (name: string) => name === 'get_pending_auth_code' ? 'pending-code' : null)
    const first = await mount()
    await waitFor(() => expect(mocks.exchange).toHaveBeenCalledWith('pending-code'))
    first.unmount()
    mocks.invoke.mockResolvedValue(null)
    mocks.getCurrent.mockResolvedValue(['maity://auth/callback?code=cold-code'])
    await mount()
    await waitFor(() => expect(mocks.exchange).toHaveBeenCalledWith('cold-code'))
  })

  it('prioritizes provider errors and never logs the supplied description', async () => {
    const { result } = await mount()
    await emit(TauriEvent.DEEP_LINK_RECEIVED, 'maity://auth/callback?error=denied&error_description=secret&code=unused')
    expect(result.current.error).toContain('cancelled or rejected')
    expect(mocks.exchange).not.toHaveBeenCalled()
    expect(JSON.stringify(mocks.log.mock.calls)).not.toContain('secret')
  })

  it('handles rejected codes and releases the guard to retry', async () => {
    const { result } = await mount()
    mocks.exchange.mockResolvedValueOnce({ data: { session: null }, error: { message: 'expired or already used' } })
    await emit(TauriEvent.AUTH_CODE_RECEIVED, { code: 'expired' })
    expect(result.current.session).toBeNull()
    expect(result.current.error).toBeTruthy()
    await emit(TauriEvent.AUTH_CODE_RECEIVED, { code: 'fresh' })
    expect(result.current.session).toEqual(session)
    expect(mocks.setSession).not.toHaveBeenCalled()
  })

  it('preserves the established session if Supabase rejects a replay', async () => {
    const { result } = await mount()
    await emit(TauriEvent.AUTH_CODE_RECEIVED, { code: 'once' })
    mocks.exchange.mockResolvedValueOnce({ data: { session: null }, error: { message: 'already used' } })
    await emit(TauriEvent.AUTH_CODE_RECEIVED, { code: 'once' })
    expect(result.current.session).toEqual(session)
    expect(result.current.error).toBeTruthy()
    expect(mocks.setSession).not.toHaveBeenCalled()
  })

  it('preserves email verification via verifyOtp', async () => {
    const { result } = await mount()
    await emit(TauriEvent.DEEP_LINK_RECEIVED, 'maity://auth/confirm?token_hash=one-time&type=signup')
    expect(mocks.verifyOtp).toHaveBeenCalledWith({ token_hash: 'one-time', type: 'signup' })
    expect(result.current.session).toEqual(session)
    expect(mocks.setSession).not.toHaveBeenCalled()
  })

  it('still adopts the internally refreshed tokens from Rust', async () => {
    await mount()
    await emit(TauriEvent.CLOUD_SESSION_REFRESHED, { accessToken: 'rotated-access', refreshToken: 'rotated-refresh', expiresAt: 2_000_000_000 })
    expect(mocks.setSession).toHaveBeenCalledWith({ access_token: 'rotated-access', refresh_token: 'rotated-refresh' })
  })
})
