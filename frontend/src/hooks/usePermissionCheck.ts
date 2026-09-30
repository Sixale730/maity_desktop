import { useState, useEffect, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { logger } from '@/lib/logger';

export interface PermissionStatus {
  hasMicrophone: boolean;
  hasSystemAudio: boolean;
  isChecking: boolean;
  error: string | null;
}

export function usePermissionCheck() {
  const [status, setStatus] = useState<PermissionStatus>({
    hasMicrophone: false,
    hasSystemAudio: false,
    isChecking: true,
    error: null,
  });

  const inFlight = useRef<Promise<{ hasMicrophone: boolean; hasSystemAudio: boolean }> | null>(null);
  const requestTimer = useRef<ReturnType<typeof setTimeout>>();

  const checkPermissions = useCallback((showChecking = true) => {
    if (inFlight.current) return inFlight.current;
    if (showChecking) setStatus(prev => ({ ...prev, isChecking: true, error: null }));

    const check = async () => {
      try {
        // Availability only, not permission consent. On Windows this reads WASAPI
        // endpoint properties without opening audio streams or enumerating cameras.
        const devices = await invoke<Array<{ name: string; device_type: 'Input' | 'Output' }>>('snapshot_audio_devices');

        // Check for microphone devices (Input)
        const inputDevices = devices.filter(d => d.device_type === 'Input');
        const hasMicrophone = inputDevices.length > 0;

        // Check for system audio devices (Output)
        // On macOS, we need ScreenCaptureKit devices for system audio
        const outputDevices = devices.filter(d => d.device_type === 'Output');
        const hasSystemAudio = outputDevices.length > 0;

        logger.debug('Permission check:', {
          hasMicrophone,
          hasSystemAudio,
          inputDevices: inputDevices.length,
          outputDevices: outputDevices.length
        });

        setStatus(prev => {
          if (prev.hasMicrophone === hasMicrophone &&
              prev.hasSystemAudio === hasSystemAudio && !prev.isChecking && !prev.error) {
            return prev;
          }
          return { hasMicrophone, hasSystemAudio, isChecking: false, error: null };
        });

        return { hasMicrophone, hasSystemAudio };
      } catch (error) {
        console.error('Failed to check audio permissions:', error);
        setStatus({
          hasMicrophone: false,
          hasSystemAudio: false,
          isChecking: false,
          error: error instanceof Error ? error.message : 'Failed to check permissions',
        });
        return { hasMicrophone: false, hasSystemAudio: false };
      }
    };
    inFlight.current = check().finally(() => { inFlight.current = null; });
    return inFlight.current;
  }, []);

  const requestPermissions = async () => {
    try {
      // Trigger audio permission by trying to access devices
      await invoke('get_audio_devices');

      // Recheck after triggering
      clearTimeout(requestTimer.current);
      requestTimer.current = setTimeout(() => {
        checkPermissions();
      }, 1000);
    } catch (error) {
      console.error('Failed to request permissions:', error);
    }
  };

  // Do not use navigator.mediaDevices/devicechange here: WebView2 enumerates
  // video inputs too, which can trigger Windows camera consent in the MSIX.
  // Reuse the native audio monitor's lightweight snapshot, including while idle.
  useEffect(() => {
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      await checkPermissions(false);
      if (!disposed) timer = setTimeout(poll, 5000);
    };
    void poll();

    return () => {
      disposed = true;
      clearTimeout(timer);
      clearTimeout(requestTimer.current);
    };
  }, [checkPermissions]);

  return {
    ...status,
    checkPermissions,
    requestPermissions,
  };
}
