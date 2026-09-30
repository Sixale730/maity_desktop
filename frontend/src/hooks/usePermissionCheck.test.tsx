import { act, renderHook, cleanup } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { usePermissionCheck } from './usePermissionCheck';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const mic = { name: 'Microphone', device_type: 'Input' };
const speaker = { name: 'Speakers', device_type: 'Output' };

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(invoke).mockReset();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('usePermissionCheck native device monitoring', () => {
  it('detects idle disconnect/reconnect without touching browser media devices', async () => {
    const browserMedia = vi.fn(() => { throw new Error('Browser camera enumeration forbidden'); });
    const original = Object.getOwnPropertyDescriptor(navigator, 'mediaDevices');
    Object.defineProperty(navigator, 'mediaDevices', { configurable: true, get: browserMedia });
    try {
      vi.mocked(invoke).mockResolvedValueOnce([mic, speaker])
        .mockResolvedValueOnce([speaker]).mockResolvedValueOnce([mic, speaker]);
      const { result } = renderHook(() => usePermissionCheck());
      await act(async () => {});
      expect(result.current.hasMicrophone).toBe(true);

      await act(() => vi.advanceTimersByTimeAsync(5000));
      expect(result.current.hasMicrophone).toBe(false);
      expect(result.current.hasSystemAudio).toBe(true);

      await act(() => vi.advanceTimersByTimeAsync(5000));
      expect(result.current.hasMicrophone).toBe(true);
      expect(result.current.isChecking).toBe(false);
      expect(browserMedia).not.toHaveBeenCalled();
      expect(vi.mocked(invoke).mock.calls.every(([command]) => command === 'snapshot_audio_devices')).toBe(true);
    } finally {
      if (original) Object.defineProperty(navigator, 'mediaDevices', original);
      else Reflect.deleteProperty(navigator, 'mediaDevices');
    }
  });

  it('does not overlap slow checks or restart polling after unmount', async () => {
    let resolve!: (devices: typeof mic[]) => void;
    vi.mocked(invoke).mockReturnValue(new Promise(r => { resolve = r; }));
    const { result, unmount } = renderHook(() => usePermissionCheck());
    await act(() => vi.advanceTimersByTimeAsync(15000));
    void result.current.checkPermissions();
    expect(invoke).toHaveBeenCalledTimes(1);
    unmount();
    await act(async () => { resolve([mic]); });
    await act(() => vi.advanceTimersByTimeAsync(15000));
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('recovers on the next poll after a native query fails', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.mocked(invoke).mockRejectedValueOnce(new Error('Audio service unavailable'))
      .mockResolvedValue([mic, speaker]);
    const { result, unmount } = renderHook(() => usePermissionCheck());
    await act(async () => {});
    expect(result.current.error).toBe('Audio service unavailable');
    await act(() => vi.advanceTimersByTimeAsync(5000));
    expect(result.current.error).toBeNull();
    expect(result.current.hasMicrophone).toBe(true);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });
});
