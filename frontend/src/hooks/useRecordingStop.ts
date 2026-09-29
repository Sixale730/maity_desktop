import { useEffect, useCallback, useRef } from 'react';
import { useRouter } from 'next/navigation';
import { createSubscriptionGroup } from '@/lib/tauriSubscribe';
import { toast } from 'sonner';
import { TauriEvent } from '@/lib/tauri-events';
import { useTranscripts } from '@/contexts/TranscriptContext';
import { useSidebar } from '@/components/Sidebar/SidebarProvider';
import { useRecordingState, RecordingStatus } from '@/contexts/RecordingStateContext';
import { storageService } from '@/services/storageService';
import { recordingLogService } from '@/services/recordingLogService';
import Analytics from '@/lib/analytics';
import { useAuth } from '@/contexts/AuthContext';
import { useConfig } from '@/contexts/ConfigContext';
import { invoke } from '@tauri-apps/api/core';
import { supabase } from '@/lib/supabase';
import { logger } from '@/lib/logger';
import { logPoll } from '@/lib/diagnostics';
import { ANALYSIS_FEATURE } from '@/hooks/usePlanStatus';
import { beginPostStop, endPostStop } from '@/lib/postStopState';
import { LIVE_TRANSCRIPTION_DISABLED } from '@/lib/liveTranscriptionSwitch';
import type { Transcript } from '@/types';

type SummaryStatus = 'idle' | 'processing' | 'summarizing' | 'regenerating' | 'completed' | 'error';

/**
 * Overlay full-screen "Guardando tu reunión…" mostrado justo antes del hard
 * navigate post-stop. El browser conserva el ultimo frame del documento viejo
 * hasta el primer paint del nuevo, asi que este overlay cubre todo el teardown
 * y empalma visualmente con el SplashScreen (mismo fondo negro + logo
 * centrado) — la transicion se ve intencional en vez de un flashazo.
 *
 * DOM plano (no React): evita interaccion con unmounts durante la navegacion.
 * Estilos via CSSOM (el.style.x = ...) porque la CSP de Tauri bloquea los
 * atributos style="" parseados del HTML pero NO la manipulacion CSSOM en
 * runtime. No requiere cleanup: el hard navigate destruye el documento.
 */
function showSavingOverlay(): void {
  try {
    const overlay = document.createElement('div');
    Object.assign(overlay.style, {
      position: 'fixed',
      inset: '0',
      zIndex: '2147483647',
      background: '#000',
      display: 'flex',
      flexDirection: 'column',
      alignItems: 'center',
      justifyContent: 'center',
      gap: '20px',
    });

    const logo = document.createElement('img');
    logo.src = 'icon_128x128.png';
    logo.alt = 'Maity';
    logo.width = 56;
    logo.height = 56;
    logo.style.opacity = '0.9';

    const text = document.createElement('p');
    text.textContent = 'Guardando tu reunión…';
    Object.assign(text.style, {
      color: '#a1a1aa',
      fontSize: '14px',
      margin: '0',
      fontFamily: 'inherit',
    });

    overlay.appendChild(logo);
    overlay.appendChild(text);
    document.body.appendChild(overlay);
  } catch {
    // Cosmetico: si el DOM no esta disponible, la navegacion procede igual.
  }
}

/**
 * Claves de sessionStorage que describen la sesión de grabación que acaba de
 * parar. Se limpian JUNTAS en la rama de lote (F4): ahí no hay guardado que las
 * consuma, y dejarlas vivas haría que el siguiente stop en streaming heredara
 * carpeta/nombre/hora de una sesión ajena.
 */
const STOP_SESSION_KEYS = [
  'last_recording_folder_path',
  'last_recording_meeting_name',
  'last_recording_duration_seconds',
  'last_recording_started_at',
  'early_meeting_id',
  'active_recording_mode',
  'indexeddb_current_meeting_id',
  'last_recording_transcription_mode',
] as const;

/**
 * Lo que el stop necesita del `recording-stopped` de ESTA sesión (F4). La rama
 * lote/streaming se decide por este VALOR resuelto, nunca por sessionStorage:
 * la key `last_recording_transcription_mode` queda como espejo informativo.
 */
interface RecordingStoppedData {
  folderPath: string | null;
  transcriptionMode: 'batch' | 'streaming';
}

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
}

function createDeferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => {};
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

/**
 * Modo que se asume cuando no se sabe cómo grabó la sesión: el payload no trae
 * `transcription_mode` o no llegó un `recording-stopped` fresco. Con la
 * transcripción en vivo deshabilitada Rust graba TODO por lote, así que el
 * streaming (que guarda desde el webview y recupera checkpoints) sería el
 * camino equivocado; sin el switch, streaming es el camino histórico que guarda.
 */
function fallbackStopMode(): RecordingStoppedData['transcriptionMode'] {
  return LIVE_TRANSCRIPTION_DISABLED ? 'batch' : 'streaming';
}

/**
 * Tope de espera por el `recording-stopped` de la sesión en curso. Si vence, el
 * stop se trata con `fallbackStopMode()` y deja un warn. 3 s cubre de sobra el
 * hueco entre el `invoke('stop_recording')` resuelto y la entrega del evento
 * por el otro canal IPC.
 */
export const RECORDING_STOPPED_WAIT_MS = 3000;

/** `promise` o `null` si pasan `ms` antes; el timer se limpia en ambos casos. */
async function raceWithTimeout<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<null>((resolve) => {
    timer = setTimeout(() => resolve(null), ms);
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    clearTimeout(timer);
  }
}

interface UseRecordingStopReturn {
  handleRecordingStop: (callApi: boolean) => Promise<void>;
  isStopping: boolean;
  isProcessingTranscript: boolean;
  isSavingTranscript: boolean;
  summaryStatus: SummaryStatus;
  setIsStopping: (value: boolean) => void;
}

/**
 * Custom hook for managing recording stop lifecycle.
 * Local-first flow: Stop -> flush buffer (max 5s) -> save SQLite -> navigate -> enqueue cloud sync (fire-and-forget).
 * El feedback modal se muestra desde ConversationDetail leyendo
 * sessionStorage 'feedback_pending_meeting_id', sin bloquear la navegacion.
 */
export function useRecordingStop(
  setIsRecordingDisabled: (value: boolean) => void
): UseRecordingStopReturn {
  // Auth and config for Supabase save
  const { maityUser } = useAuth();
  const { transcriptModelConfig } = useConfig();

  // USE global state instead
  const recordingState = useRecordingState();
  const {
    status,
    setStatus,
    isStopping,
    isProcessing: isProcessingTranscript,
    isSaving: isSavingTranscript
  } = recordingState;

  const {
    transcriptsRef,
    flushBuffer,
    clearTranscripts,
    meetingTitle,
    markMeetingAsSaved,
  } = useTranscripts();

  const {
    refetchMeetings,
    setCurrentMeeting,
    setIsMeetingActive,
  } = useSidebar();

  const router = useRouter();

  // Guard to prevent duplicate/concurrent stop calls (e.g., from UI and tray simultaneously)
  const stopInProgressRef = useRef(false);

  // `recording-stopped` de la sesión EN CURSO (F4): UN deferred por sesión.
  // RECORDING_STARTED lo crea (descartando el de la sesión anterior), el
  // listener de RECORDING_STOPPED lo resuelve y `handleRecordingStop` lo
  // consume. Antes era una Promise que sólo se asignaba en el stop y nadie
  // reseteaba al arrancar: desde el segundo stop el await resolvía contra el
  // evento de la sesión ANTERIOR y la rama lote/streaming leía un modo rancio
  // de sessionStorage (lote con key ausente → rama B mezclaba checkpoints sobre
  // la carpeta del planner; key `batch` rancia + stop streaming → se saltaba el
  // guardado y encima marcaba IndexedDB como guardado).
  const recordingStoppedDataRef = useRef<Deferred<RecordingStoppedData> | null>(null);

  // Instancia montada a MITAD de una grabación (arrancó desde la bandeja o el
  // scheduler estando el usuario en otra ruta): nunca vio RECORDING_STARTED,
  // pero el stop de esta sesión sí debe esperar su `recording-stopped`. El
  // estado global (`isRecording`, sincronizado con Rust al montar) lo delata.
  const isRecordingNow = recordingState.isRecording;
  useEffect(() => {
    if (isRecordingNow && !recordingStoppedDataRef.current) {
      recordingStoppedDataRef.current = createDeferred();
    }
  }, [isRecordingNow]);

  // Set up recording-started / recording-stopped listeners for meeting navigation
  useEffect(() => {
    const subs = createSubscriptionGroup();

    const setupRecordingStoppedListener = async () => {
      try {
        logger.debug('Setting up recording-stopped listener for navigation...');

        // Nueva sesión: deferred nuevo. Lo que quedara del stop anterior
        // (resuelto o vencido) deja de ser alcanzable para el stop que viene.
        subs.on(TauriEvent.RECORDING_STARTED, () => {
          recordingStoppedDataRef.current = createDeferred();
          // El espejo del modo describe a la sesión anterior: fuera antes de que
          // nadie lo pueda leer como si fuera de ésta.
          sessionStorage.removeItem('last_recording_transcription_mode');
        });

        subs.on<{
          message: string;
          folder_path?: string;
          meeting_name?: string;
          duration_seconds?: number | null;
          started_at?: string | null;
          transcription_mode?: 'batch' | 'streaming';
        }>(TauriEvent.RECORDING_STOPPED, (event) => {
          const { folder_path, meeting_name, duration_seconds, started_at, transcription_mode } = event.payload;

          // Un valor explícito de Rust manda; sin campo ⇒ `fallbackStopMode()`.
          const transcriptionMode: RecordingStoppedData['transcriptionMode'] =
            transcription_mode === 'batch' || transcription_mode === 'streaming'
              ? transcription_mode
              : fallbackStopMode();

          // Espejo INFORMATIVO (DevTools/diagnóstico) del modo de la sesión que
          // acaba de parar. La decisión lote/streaming NO lo lee: va por el
          // deferred de abajo. Sobrescritura incondicional para que nunca
          // describa a otra sesión.
          sessionStorage.setItem('last_recording_transcription_mode', transcriptionMode);

          // Store folder_path and meeting_name for later use in handleRecordingStop
          if (folder_path) {
            sessionStorage.setItem('last_recording_folder_path', folder_path);
          }
          if (meeting_name) {
            sessionStorage.setItem('last_recording_meeting_name', meeting_name);
          }
          // Wall-clock duration capturada por Rust ANTES del teardown del manager.
          // Inmune al bug 2x de timestamps VAD/Deepgram cuando hay sample rate mismatch.
          if (typeof duration_seconds === 'number' && duration_seconds > 0) {
            sessionStorage.setItem('last_recording_duration_seconds', String(duration_seconds));
          }
          // Hora de arranque SELLADA por Rust al empezar a grabar. Sustituye a derivarla
          // restando la duración al cierre, que mentía en cuanto la máquina se suspendía
          // (#5 del piloto Dingler: 6h45 de "duración" para 67 min de audio).
          if (started_at) {
            sessionStorage.setItem('last_recording_started_at', started_at);
          }

          // Resolver el deferred de ESTA sesión, DESPUÉS de poblar las keys que
          // el stop lee (duración/carpeta). Si esta instancia no vio el
          // RECORDING_STARTED ni el `isRecording` (montó justo antes del stop),
          // se crea aquí mismo; `resolve` sobre uno ya resuelto es no-op.
          const deferred = recordingStoppedDataRef.current ?? createDeferred();
          recordingStoppedDataRef.current = deferred;
          deferred.resolve({ folderPath: folder_path ?? null, transcriptionMode });
        });
        logger.debug('Recording stopped listener setup complete');
      } catch (error) {
        console.error('Failed to setup recording stopped listener:', error);
      }
    };

    setupRecordingStoppedListener();

    return () => {
      logger.debug('Cleaning up recording stopped listener...');
      subs.dispose();
    };
    // El handler no lee router; sin deps evita resuscribirse en cada render (#65).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Main recording stop handler — LOCAL-FIRST flow
  const handleRecordingStop = useCallback(async (isCallApi: boolean) => {
    // Guard: prevent duplicate/concurrent stop calls (BEFORE any await)
    if (stopInProgressRef.current) {
      return;
    }
    stopInProgressRef.current = true;
    // Post-proceso en vuelo: el update NSIS se niega hasta que el `finally` lo
    // cierre (guardado streaming / lote). Va DESPUÉS del guard para que un stop
    // duplicado no incremente sin su `endPostStop()`.
    beginPostStop();

    // Set status to STOPPING immediately
    setStatus(RecordingStatus.STOPPING);
    setIsRecordingDisabled(true);
    const stopStartTime = Date.now();

    // `recording_stopped` lo emite Rust (stop_recording_reporting) con la
    // duración real — cubre también el stop headless de jornada/tray. El
    // transcript_count sigue viajando en los eventos de guardado de abajo.

    let wallClockDuration: number | null = null;

    try {
      // Esperar (con tope) el `recording-stopped` de ESTA sesión. Sin deferred
      // (esta instancia jamás vio la sesión: ni STARTED ni `isRecording`) no se
      // espera nada y se usa `fallbackStopMode()`.
      const deferred = recordingStoppedDataRef.current;
      const stoppedData = deferred
        ? await raceWithTimeout(deferred.promise, RECORDING_STOPPED_WAIT_MS)
        : null;
      // Consumido: pertenece a este stop. Se suelta DESPUÉS del await (mientras
      // se espera, el listener tiene que seguir viendo ESTE deferred para
      // resolverlo) y sólo si nadie arrancó otra sesión entre tanto.
      if (recordingStoppedDataRef.current === deferred) {
        recordingStoppedDataRef.current = null;
      }
      if (!stoppedData) {
        logger.warn(`[RecordingStop] Sin \`recording-stopped\` fresco de esta sesión: se asume ${fallbackStopMode()}`, {
          waited_ms: deferred ? RECORDING_STOPPED_WAIT_MS : 0,
          is_call_api: isCallApi,
        });
      }
      const stopMode = stoppedData?.transcriptionMode ?? fallbackStopMode();

      // Leer wall-clock duration de sessionStorage (poblada por el listener de
      // 'recording-stopped'). Rust la captura en recording_lifecycle.rs ANTES
      // de tomar/dropear el RECORDING_MANAGER, asi que refleja el Instant::elapsed
      // real, inmune al bug 2x de timestamps VAD por sample rate mismatch.
      const durationStr = sessionStorage.getItem('last_recording_duration_seconds');
      if (durationStr) {
        const parsed = Number(durationStr);
        if (Number.isFinite(parsed) && parsed > 0) {
          wallClockDuration = parsed;
          logger.debug('[RecordingStop] Wall-clock duration from event:', wallClockDuration);
        }
      }
      // Fallback: React state (puede estar nulificada por el listener, pero
      // si el evento aun no llego es lo mejor que tenemos).
      if (wallClockDuration === null && recordingState.activeDuration) {
        wallClockDuration = recordingState.activeDuration;
        logger.debug('[RecordingStop] Wall-clock duration from React state fallback:', wallClockDuration);
      }

      logger.debug('Post-stop processing (local-first)...', {
        stop_initiated_at: new Date(stopStartTime).toISOString(),
        current_transcript_count: transcriptsRef.current.length
      });

      // ── Modo LOTE (F4 de la migración) ──────────────────────────────────
      // La sesión grabó SÓLO audio: no hay transcripts que guardar, Rust ya
      // encoló el segmento en `batch_transcription_queue` y la reunión llegará
      // por `batch-transcription-status {ready, meetingId}` (lo escucha
      // RecordingPostProcessingProvider). Antes de esto el stop en lote caía
      // en la rama B: fusionaba checkpoints por duplicado con el planner y
      // avisaba "Reunión sin transcripción" — ese era el bug concreto de F4.
      //
      // Nada de `saveMeeting`, `has_audio_checkpoints`, `recover_audio_from_
      // checkpoints` ni `enqueueCloudSync`: todo eso es del planner al terminar.
      //
      // Se ramifica por el VALOR del evento de esta sesión, no por sessionStorage
      // (una key rancia de otra sesión fue el bug: ver `recordingStoppedDataRef`).
      if (stopMode === 'batch') {
        // Sin evento fresco no hay carpeta confiable (la key de sessionStorage
        // puede ser de otra sesión): sin ancla, el `ready` avisa por toast.
        const batchFolderPath = stoppedData?.folderPath ?? null;
        logger.debug('[RecordingStop] Stop en modo LOTE: el planner transcribe al cerrar', {
          folder_path: batchFolderPath,
          is_call_api: isCallApi,
        });

        // El registro IndexedDB de esta sesión es un fantasma por definición
        // (dueño = cola de Rust). Marcarlo ANTES de limpiar las keys: lee
        // `indexeddb_current_meeting_id` como fallback.
        await markMeetingAsSaved();
        for (const key of STOP_SESSION_KEYS) sessionStorage.removeItem(key);

        // Ancla para que el provider navegue al detalle cuando llegue `ready`
        // de ESTA carpeta (y no de un segmento de jornada cualquiera).
        if (batchFolderPath) {
          sessionStorage.setItem('batch_pending_navigation', batchFolderPath);
        }

        clearTranscripts();
        setIsMeetingActive(false);
        setStatus(RecordingStatus.IDLE);
        // El `return` de abajo se salta el `setIsRecordingDisabled(false)` del
        // final del flujo: sin esta línea el botón de grabar quedaría muerto.
        setIsRecordingDisabled(false);

        toast.success('Grabación guardada', {
          description: 'Se transcribirá al terminar; la verás en Conversaciones.',
          duration: 6000,
        });

        // Soft navigate a propósito (no `window.location.href`): en lote no hubo
        // STT ni sidecar que "envenene" el estado, y el provider debe seguir
        // vivo para recibir `processing`/`ready`.
        router.push('/conversations');
        return;
      }

      // Note: stop_recording is already called by RecordingControls.stopRecordingAction
      // This function only handles post-stop processing

      // Flush buffer with max 5s timeout — Parakeet already processed in real-time
      setStatus(RecordingStatus.PROCESSING_TRANSCRIPTS, 'Flushing transcript buffer...');
      logger.debug('Flushing transcript buffer...');

      flushBuffer();

      // Brief wait for React state to settle (500ms max)
      await new Promise(resolve => setTimeout(resolve, 500));

      logger.debug('Buffer flush completed', {
        total_time_since_stop: Date.now() - stopStartTime,
        final_transcript_count: transcriptsRef.current.length
      });
      recordingLogService.log('buffer_flush_completed', {
        flush_duration_ms: Date.now() - stopStartTime,
        final_transcript_count: transcriptsRef.current.length,
      }, 'success');

      // Save to SQLite
      if (isCallApi && transcriptsRef.current.length > 0) {

        setStatus(RecordingStatus.SAVING, 'Saving meeting to database...');
        recordingLogService.log('sqlite_save_attempted', {
          transcript_count: transcriptsRef.current.length,
        }, 'success');

        // Get fresh transcript state (ALL transcripts including late ones)
        const freshTranscripts = [...transcriptsRef.current];

        // Get folder_path and meeting_name from recording-stopped event
        const folderPath = sessionStorage.getItem('last_recording_folder_path');
        const savedMeetingName = sessionStorage.getItem('last_recording_meeting_name');
        const earlyMeetingId = sessionStorage.getItem('early_meeting_id');
        // Modo Ponente de ESTA sesión (lo escribió useRecordingStart al iniciar).
        // null/desconocido => 'conversation' (default seguro).
        const recordingMode: 'conversation' | 'presentation' =
          sessionStorage.getItem('active_recording_mode') === 'presentation'
            ? 'presentation'
            : 'conversation';

        logger.debug('Saving transcripts to database...', {
          transcript_count: freshTranscripts.length,
          meeting_name: savedMeetingName || meetingTitle,
          folder_path: folderPath,
          early_meeting_id: earlyMeetingId,
          recording_mode: recordingMode,
        });

        try {
          const responseData = await storageService.saveMeeting(
            savedMeetingName || meetingTitle || 'New Meeting',
            freshTranscripts,
            folderPath,
            earlyMeetingId,
            recordingMode
          );

          const meetingId = responseData.meeting_id;
          if (!meetingId) {
            console.error('No meeting_id in response:', responseData);
            throw new Error('No meeting ID received from save operation');
          }

          logger.debug('Successfully saved meeting with ID:', meetingId);
          recordingLogService.setMeetingId(meetingId);
          recordingLogService.log('sqlite_save_succeeded', {
            meeting_id: meetingId,
            transcript_count: freshTranscripts.length,
          }, 'success');

          // Mark meeting as saved in IndexedDB (for recovery system)
          await markMeetingAsSaved();

          // Clean up session storage
          sessionStorage.removeItem('last_recording_folder_path');
          sessionStorage.removeItem('last_recording_meeting_name');
          sessionStorage.removeItem('last_recording_duration_seconds');
          // Obligatorio: si el sello sobrevive, la SIGUIENTE grabación cuyo stop no lo emita
          // heredaría la hora de arranque de ésta — peor que el fallback derivado.
          sessionStorage.removeItem('last_recording_started_at');
          sessionStorage.removeItem('early_meeting_id');
          sessionStorage.removeItem('active_recording_mode');
          sessionStorage.removeItem('indexeddb_current_meeting_id');
          sessionStorage.removeItem('last_recording_transcription_mode');

          // Marcar que esta sesion debe pedir feedback. ConversationDetail lee
          // este flag al montarse y muestra el modal sobre la evaluacion. La
          // navegacion no espera al feedback — la evaluacion arranca de
          // inmediato.
          sessionStorage.setItem('feedback_pending_meeting_id', meetingId);

          // Persistir el toast para que la pagina destino lo muestre tras el
          // hard reload (sessionStorage sobrevive a window.location.href).
          sessionStorage.setItem('post_recording_toast', JSON.stringify({
            count: freshTranscripts.length,
            ts: Date.now(),
          }));

          // CRITICO: enqueueCloudSync debe completar ANTES del hard navigate.
          // Con router.push (soft) las lineas siguientes corren porque Next.js
          // mantiene el JS context vivo. Con window.location.href (hard) el
          // browser descarga el JS inmediatamente: si los invoke() a Rust no
          // han terminado, los jobs nunca llegan al sync_queue y la conversacion
          // queda solo local. await garantiza que las 3 jobs esten enqueued.
          await enqueueCloudSync(freshTranscripts, meetingId, savedMeetingName, wallClockDuration, recordingMode);

          // Native OS notification (fire-and-forget; el OS la maneja, sobrevive al unload).
          // Si la main window estaba minimizada al hacer stop, el flag global
          // KEEP_MAIN_MINIMIZED_AFTER_STOP la mantiene minimizada tras el hard navigate.
          // La notif accionable permite al usuario decidir si quiere revisar la reunión
          // ahora (click "Abrir Maity" → unminimize_and_focus_main) o más tarde (la
          // ventana queda minimizada y el modal feedback espera).
          import('@/lib/nativeNotification').then(({ sendNativeNotification }) =>
            sendNativeNotification({
              title: 'Grabación lista',
              body: `${freshTranscripts.length} segmentos guardados. Click para revisar tu reunión.`,
              actionTypeId: 'open-main-window',
            })
          ).catch(() => {});

          // Analytics fire-and-forget (no bloquea; puede no completar si el unload corta)
          trackMeetingAnalytics(freshTranscripts, meetingId, wallClockDuration).catch(e =>
            console.error('Failed to track meeting analytics:', e)
          );
          Analytics.trackPageView('conversations');

          logPoll('post_stop_hard_navigate', {
            meetingId,
            transcriptCount: freshTranscripts.length,
          });
          logger.debug(`[RecordingStop] Hard navigate to /conversations?localId=${meetingId}`);

          // Hard navigate — patron "supervised restart" (Slack/VS Code/Erlang OTP).
          // Mata el JS context, resetea el cliente Supabase, TanStack Query, Realtime
          // channels y cualquier estado envenenado tras grabacion larga + LLM coach +
          // sidecar. Es el equivalente automatico al "cerrar+abrir" que el usuario
          // hacia manual cuando el dashboard se colgaba post-stop.
          //
          // Las llamadas refetchMeetings(), setCurrentMeeting(), clearTranscripts() y
          // setStatus(IDLE) NO se hacen aqui porque el reload las hace innecesarias:
          // la pagina destino reconstruye estado al montar.
          //
          // El overlay se muestra AQUI (despues del enqueue, sin paths de error
          // restantes) para cubrir el teardown del documento viejo y empalmar
          // con el SplashScreen del nuevo.
          showSavingOverlay();
          window.location.href = `/conversations?localId=${meetingId}&source=recording`;

        } catch (saveError) {
          console.error('Failed to save meeting to database:', saveError);
          recordingLogService.log('sqlite_save_failed', null, 'error', saveError instanceof Error ? saveError.message : String(saveError));
          setStatus(RecordingStatus.ERROR, saveError instanceof Error ? saveError.message : 'Unknown error');
          toast.error('Error al guardar reunion', {
            description: saveError instanceof Error ? saveError.message : 'Error desconocido'
          });
          throw saveError;
        }
      } else {
        // No save needed — CRITICAL: log why.
        //
        // 0 transcripts NO significa "no hubo reunión". Si el motor STT nunca
        // cargó (modelo ausente o corrupto), el audio SÍ se grabó y vive en
        // .checkpoints/ — incremental_saver.rs lo escribe cada 30s pase lo que
        // pase (piloto Dingler, ago-2026: 4 reuniones perdidas así).
        //
        // Hasta ago-2026 aquí se dejaba savedToSQLite=false "para que el diálogo
        // de recuperación lo ofreciera al reiniciar". Era un callejón sin salida:
        // `recoverMeeting` rechaza reuniones sin transcripts, y el diálogo se
        // llenaba de entradas irrecuperables. Decisión de producto: una grabación
        // sin transcripts NO se recupera como reunión. Lo que SÍ se conserva es
        // el audio: se fusionan los checkpoints en `audio.mp4` aquí mismo (la
        // misma operación que haría `finalize()`), se marca el registro como
        // guardado, y se le dice al usuario dónde quedó con "Abrir carpeta".
        const folderPath = sessionStorage.getItem('last_recording_folder_path');
        let hasRecoverableAudio = false;

        if (transcriptsRef.current.length === 0 && folderPath) {
          try {
            hasRecoverableAudio = await invoke<boolean>('has_audio_checkpoints', {
              meetingFolder: folderPath,
            });
          } catch (error) {
            // Fail-safe: si no se puede comprobar, asumir que SÍ hay audio y
            // avisar dónde está la carpeta — cuesta un toast de más, nunca la reunión.
            hasRecoverableAudio = true;
            logger.warn('[RecordingStop] No se pudo verificar checkpoints; se asume audio en disco:', error);
          }

          if (hasRecoverableAudio) {
            // Best-effort: dejar un audio.mp4 usable en la carpeta. Si FFmpeg
            // falla, los chunks siguen en .checkpoints/ (no se borran).
            try {
              await invoke('recover_audio_from_checkpoints', {
                meetingFolder: folderPath,
                sampleRate: 48000,
              });
            } catch (error) {
              logger.warn('[RecordingStop] No se pudo fusionar el audio de checkpoints:', error);
            }
          }
        }

        if (isCallApi && transcriptsRef.current.length === 0) {
          recordingLogService.log(
            hasRecoverableAudio ? 'save_deferred_audio_only' : 'save_skipped_no_transcripts', // telemetry-allow: ternario de dos literales catalogados
            {
              is_call_api: isCallApi,
              transcript_count: 0,
              has_audio: hasRecoverableAudio,
            },
            'skipped',
          );

          // Clean up sessionStorage (no ghost to delete — meeting was never inserted).
          sessionStorage.removeItem('early_meeting_id');
          sessionStorage.removeItem('last_recording_meeting_name');
          sessionStorage.removeItem('last_recording_folder_path');
          sessionStorage.removeItem('last_recording_transcription_mode');
        }

        // Marcar como guardada SIEMPRE que haya 0 transcripts: ya no hay diálogo
        // que consuma un registro sin texto (useTranscriptRecovery los descarta).
        if (transcriptsRef.current.length === 0) {
          await markMeetingAsSaved();
        }

        if (hasRecoverableAudio && folderPath) {
          // Sin esto el usuario creería que su reunión desapareció.
          toast.info('Reunión sin transcripción', {
            description: 'No se generó texto; el audio quedó en la carpeta de la grabación.',
            action: {
              label: 'Abrir carpeta',
              onClick: () => {
                invoke('reveal_in_folder', { path: folderPath }).catch(() => {});
              },
            },
            duration: 10000,
          });
        }

        setStatus(RecordingStatus.IDLE);
      }

      setIsMeetingActive(false);
      setIsRecordingDisabled(false);

      // El sync del outbox a la nube lo hace la drenadora NATIVA
      // (logging/telemetry/drain.rs), que sobrevive al webview suspendido y a
      // la navegación dura de la rama de guardado — el syncToCloud() de JS que
      // vivía aquí solo llegaba a ejecutarse en la rama de 0 transcripts.
    } catch (error) {
      console.error('Error in handleRecordingStop:', error);
      setStatus(RecordingStatus.ERROR, error instanceof Error ? error.message : 'Unknown error');
      setIsRecordingDisabled(false);
    } finally {
      // Always reset the guard flag when done
      stopInProgressRef.current = false;
      endPostStop();
    }
  }, [
    setIsRecordingDisabled,
    setStatus,
    transcriptsRef,
    flushBuffer,
    clearTranscripts,
    meetingTitle,
    markMeetingAsSaved,
    refetchMeetings,
    setCurrentMeeting,
    setIsMeetingActive,
    router,
    maityUser,
    transcriptModelConfig,
  ]);

  // Fire-and-forget cloud sync enqueue
  const enqueueCloudSync = useCallback(async (
    freshTranscripts: Transcript[],
    meetingId: string,
    savedMeetingName: string | null,
    wallClockDurationSec: number | null,
    recordingMode: 'conversation' | 'presentation' = 'conversation',
  ) => {
    // Resolve effective user for cloud save (fallback if maityUser is null due to race)
    let effectiveMaityUser = maityUser;
    if (!effectiveMaityUser?.id && freshTranscripts.length > 0) {
      try {
        const { data: { session: currentSession } } = await supabase.auth.getSession();
        if (currentSession?.user) {
          const { data: userData } = await supabase
            .schema('maity')
            .from('users')
            .select('id, auth_id, first_name, last_name, email, status, created_at, updated_at')
            .eq('auth_id', currentSession.user.id)
            .single();
          if (userData) effectiveMaityUser = userData;
        }
      } catch (e) {
        console.warn('[RecordingStop] Fallback user fetch failed:', e);
      }
    }

    if (!effectiveMaityUser?.id || freshTranscripts.length === 0) return;

    try {
      // Sort chronologically: dual-channel (mic + system) chunks arrive out of order in
      // transcriptsRef. Sorting here guarantees transcript_text reads naturally and that
      // duration/started_at are computed off the real first/last samples.
      const sortedTranscripts = [...freshTranscripts].sort(
        (a, b) => (a.audio_start_time ?? 0) - (b.audio_start_time ?? 0)
      );

      const transcriptText = sortedTranscripts.map(t => {
        const speaker = t.source_type === 'user' ? 'Usuario' : 'Interlocutor';
        return `${speaker}: ${t.text}`;
      }).join('\n');

      // Preferir wall-clock de Rust (Instant::elapsed) sobre max(audio_end_time)
      // porque los timestamps de transcripts pueden estar inflados si el dispositivo
      // reporta mal su sample rate (ver bug 2x-drift en plan keen-snacking-hearth).
      // Fallback a max(audio_end_time) solo si wall-clock no esta disponible.
      const transcriptMaxEnd = sortedTranscripts.length > 0
        ? sortedTranscripts.reduce(
            (max, t) => Math.max(max, t.audio_end_time ?? t.audio_start_time ?? 0),
            0
          )
        : 0;

      const durationSec = wallClockDurationSec && wallClockDurationSec > 0
        ? Math.round(wallClockDurationSec)
        : Math.round(transcriptMaxEnd);

      // Diagnostico: detectar drift entre wall-clock y timestamps de transcripts.
      // Post-Level-2 esto deberia ser ~1.0; si dispara ~2.0, hay sample rate mismatch.
      if (wallClockDurationSec && wallClockDurationSec > 0 && transcriptMaxEnd > 0) {
        const driftRatio = transcriptMaxEnd / wallClockDurationSec;
        if (driftRatio > 1.3 || driftRatio < 0.7) {
          logger.warn('[RecordingStop] Timestamp drift detectado', {
            wall_clock_sec: wallClockDurationSec,
            transcript_max_end_sec: transcriptMaxEnd,
            drift_ratio: driftRatio,
          });
        }
      }

      const wordsCount = sortedTranscripts
        .map(t => t.text.split(/\s+/).length)
        .reduce((a, b) => a + b, 0);

      const now = new Date().toISOString();
      // `started_at` SELLADO por Rust al arrancar (`RecordingState::recording_start_wall`).
      // Antes se derivaba como `ahora - duración`, y como la duración viene de un reloj que en
      // Windows sigue corriendo con la máquina dormida, una grabación suspendida acababa con una
      // fecha de inicio de madrugada (#5 del piloto Dingler). El fallback derivado se conserva
      // sólo para el caso en que el evento no traiga el sello (versión vieja de Rust, o stop por
      // un camino que no lo emite).
      const sealedStartedAt = sessionStorage.getItem('last_recording_started_at');
      const startedAt = sealedStartedAt
        ?? (sortedTranscripts[0]?.audio_start_time !== undefined
          ? new Date(Date.now() - (durationSec * 1000)).toISOString()
          : now);

      const segments = sortedTranscripts.map((t, i) => ({
        segment_index: t.sequence_id ?? i,
        text: t.text,
        speaker: t.source_type === 'user' ? 'user' : 'interlocutor',
        speaker_id: t.source_type === 'user' ? 0 : 1,
        is_user: t.source_type === 'user',
        start_time: t.audio_start_time || 0,
        end_time: t.audio_end_time || 0,
      }));

      // Resolve (or create + persist) the cloud idempotency key for this
      // meeting. Reused across job retries so a network failure mid-INSERT
      // does NOT create duplicate rows in maity.omi_conversations (its
      // UNIQUE (idempotency_key) constraint collapses the second attempt
      // and we get the original conversation_id back).
      const idempotencyKey = await invoke<string>(
        'api_get_or_create_meeting_idempotency_key',
        { meetingId },
      );

      // Job 1: save_conversation
      const job1Id = await invoke<number>('sync_queue_enqueue', {
        jobType: 'save_conversation',
        meetingId,
        payload: JSON.stringify({
          user_id: effectiveMaityUser.id,
          title: savedMeetingName || meetingTitle || 'Nueva Reunion',
          started_at: startedAt,
          finished_at: now,
          transcript_text: transcriptText,
          source: 'maity_desktop',
          language: transcriptModelConfig?.language || 'es',
          words_count: wordsCount,
          duration_seconds: durationSec,
          idempotency_key: idempotencyKey,
        }),
      });

      // Job 2: save_transcript_segments (depends on Job 1)
      const job2Id = await invoke<number>('sync_queue_enqueue', {
        jobType: 'save_transcript_segments',
        meetingId,
        payload: JSON.stringify({
          user_id: effectiveMaityUser.id,
          segments,
        }),
        dependsOn: job1Id,
      });

      // Job 3: finalize_conversation (depends on Job 2)
      // recording_mode viaja al finalize de la nube; el endpoint lo guarda en
      // omi_conversations.recording_mode para que el análisis V4 no penalice al
      // ponente (ver issue Sixale730/maity#127).
      await invoke<number>('sync_queue_enqueue', {
        jobType: 'finalize_conversation',
        meetingId,
        payload: JSON.stringify({
          duration_seconds: durationSec,
          recording_mode: recordingMode,
        }),
        dependsOn: job2Id,
      });

      logger.debug(`[RecordingStop] Enqueued 3 cloud sync jobs for meeting ${meetingId}`);
      recordingLogService.log('cloud_sync_enqueued', {
        meeting_id: meetingId,
        job_count: 3,
      }, 'success');

      toast.info('Sincronizando con la nube...', { duration: 3000 });

      // Aviso informativo de cuota (fire-and-forget, DESPUÉS de encolar — el
      // finalize siempre se encola porque la minuta depende de él). No se
      // await-ea: hay un hard navigate inmediato que mata este contexto JS, así
      // que el resultado se deja en sessionStorage y lo muestra /conversations.
      void supabase
        .schema('public')
        .rpc('fn_check_quota', { p_feature_code: ANALYSIS_FEATURE })
        .then(({ data }) => {
          const row = Array.isArray(data) ? data[0] : data;
          if (row && row.can_use === false) {
            sessionStorage.setItem(
              'maity_quota_notice',
              JSON.stringify({ meetingId, at: Date.now() })
            );
          }
        })
        .then(undefined, () => {
          /* informativo: sin red o sin RPC, no hay aviso y no pasa nada */
        });
    } catch (err) {
      // Enqueue failure is non-fatal — local save already succeeded
      console.warn('[RecordingStop] Failed to enqueue cloud sync:', err);
      recordingLogService.log('cloud_sync_enqueue_failed', null, 'error',
        err instanceof Error ? err.message : String(err));
    }
  }, [maityUser, meetingTitle, transcriptModelConfig]);

  // Analytics tracking (fire-and-forget)
  const trackMeetingAnalytics = useCallback(async (
    freshTranscripts: Transcript[],
    meetingId: string,
    wallClockDurationSec: number | null,
  ) => {
    // Preferir wall-clock; fallback a audio_end_time del ultimo transcript.
    let durationSeconds = wallClockDurationSec && wallClockDurationSec > 0
      ? Math.round(wallClockDurationSec)
      : 0;
    if (!durationSeconds && freshTranscripts.length > 0 && freshTranscripts[0].audio_start_time !== undefined) {
      const lastTranscript = freshTranscripts[freshTranscripts.length - 1];
      durationSeconds = lastTranscript.audio_end_time || lastTranscript.audio_start_time || 0;
    }

    const transcriptWordCount = freshTranscripts
      .map(t => t.text.split(/\s+/).length)
      .reduce((a, b) => a + b, 0);

    const wordsPerMinute = durationSeconds > 0 ? transcriptWordCount / (durationSeconds / 60) : 0;
    const meetingsToday = await Analytics.getMeetingsCountToday();

    await Analytics.trackMeetingCompleted(meetingId, {
      duration_seconds: durationSeconds,
      transcript_segments: freshTranscripts.length,
      transcript_word_count: transcriptWordCount,
      words_per_minute: wordsPerMinute,
      meetings_today: meetingsToday
    });

    await Analytics.updateMeetingCount();

    const { Store } = await import('@tauri-apps/plugin-store');
    const store = await Store.load('analytics.json');
    const totalMeetings = await store.get<number>('total_meetings');

    // Keep user profile properties fresh so PostHog can segment recorders vs non-recorders
    const currentUserId = Analytics.getCurrentUserId();
    if (currentUserId) {
      await Analytics.identify(currentUserId, {
        has_recorded: 'true',
        total_recordings: (totalMeetings ?? 1).toString(),
      });
    }

    if (totalMeetings === 1) {
      const daysSinceInstall = await Analytics.calculateDaysSince('first_launch_date');
      await Analytics.track('user_activated', {
        meetings_count: '1',
        days_since_install: daysSinceInstall?.toString() || 'null',
        first_meeting_duration_seconds: durationSeconds.toString()
      });
    }
  }, []);

  // Expose handleRecordingStop function to window for Rust callbacks
  const handleRecordingStopRef = useRef(handleRecordingStop);
  useEffect(() => {
    handleRecordingStopRef.current = handleRecordingStop;
  });

  useEffect(() => {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any -- window API used by Rust callbacks
    (window as any).handleRecordingStop = (callApi: boolean = true) => {
      handleRecordingStopRef.current(callApi);
    };

    // Cleanup on unmount
    return () => {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any -- window API used by Rust callbacks
      delete (window as any).handleRecordingStop;
    };
  }, []);

  // Derive summaryStatus from RecordingStatus for backward compatibility
  const summaryStatus: SummaryStatus = status === RecordingStatus.PROCESSING_TRANSCRIPTS ? 'processing' : 'idle';

  return {
    handleRecordingStop,
    isStopping,
    isProcessingTranscript,
    isSavingTranscript,
    summaryStatus,
    setIsStopping: (value: boolean) => {
      setStatus(value ? RecordingStatus.STOPPING : RecordingStatus.IDLE);
    },
  };
}
