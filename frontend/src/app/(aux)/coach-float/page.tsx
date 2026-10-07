'use client';

import React, { useEffect, useMemo, useRef, useState } from 'react';
import { createSubscriptionGroup } from '@/lib/tauriSubscribe';
import { invoke } from '@tauri-apps/api/core';
import {
  Sparkles, AlertTriangle, ChevronLeft, ChevronRight,
  ChevronDown, ChevronUp, X, Timer, ThumbsUp, ThumbsDown,
  Play, Pause, Square, Mic, Volume2,
} from 'lucide-react';
import { useCoachTips } from '@/hooks/useCoachTips';
import { useMeetingMetrics } from '@/hooks/useMeetingMetrics';
import { HealthGauge } from '@/components/coach/HealthGauge';
import { TalkSplitBar } from '@/components/coach/TalkSplitBar';
import { getPriorityColor, getCategoryMeta, PRIORITY_META } from '@/components/coach/tipMeta';
import { AudioLevelBars } from '@/components/audio/AudioLevelBars';
// Telemetría de producto por vía nativa (#23): NO importar @/lib/analytics ni
// @/lib/supabase aquí — ambos arrastran supabase-js al bundle de esta ventana
// (fitness test: app/(aux)/layout.test.ts).
import { trackAux } from '@/lib/auxAnalytics';
import { TauriEvent } from '@/lib/tauri-events';
import { useAuxThemeSync } from '@/lib/auxTheme';
import { useMeetingBubble } from '@/components/meeting-bubble/useMeetingBubble';
import { MeetingBubbleBar } from '@/components/meeting-bubble/MeetingBubbleBar';

type TipFeedback = 'like' | 'dislike' | null;

// AudioBars (3 barras) + MIC_SCALES/SYS_SCALES eliminados en iter 11. Solo
// se usaban en el expanded antiguo que reemplazamos por el drawer panel.
// AudioBars5 (5 barras, barra superior) se movió a
// `@/components/audio/AudioLevelBars` en el issue #07 (auditoría de
// recursos): antes leía `rms` del `useState` de niveles de ESTA página, así
// que cada tick de audio (10-20 Hz) re-renderizaba el árbol completo debajo
// del backdrop-filter. Ahora consume el store módulo-level directo y es la
// ÚNICA parte de la página que re-renderiza en cada tick. Si en V12
// reintroducimos el dashboard completo, restaurar el AudioBars viejo desde
// git history.

// Idle empty state del drawer (iter 13): cuando el user abre el drawer sin
// haber empezado a grabar (y sin tips de sesion previa), mostramos esta
// pantalla en lugar de HealthGauge+Timer+TalkSplit con valores stale. El
// gradient del icon ring replica el `linear-gradient(135deg, ${tipColor}1a ...)`
// del tip card para reforzar la coherencia visual del overlay.
function CoachFloatIdleEmptyState({
  onStart,
  busy,
  errorMsg,
}: {
  onStart: () => void;
  busy: boolean;
  errorMsg: string | null;
}) {
  return (
    <div className="flex-1 flex flex-col items-center justify-center px-6 py-4 text-center">
      <img
        src="/logo-collapsed.png"
        alt="Maity"
        className="w-14 h-14 rounded-xl mb-4 select-none shadow-lg shadow-black/10 dark:shadow-black/40"
        draggable={false}
      />
      <h2 className="text-sm font-semibold text-slate-900 dark:text-white mb-1.5">
        Listo para tu próxima sesión
      </h2>
      <p className="text-[11px] text-slate-500 dark:text-white/55 leading-snug mb-4 max-w-[240px]">
        Inicia una grabación para recibir coaching y métricas en tiempo real
      </p>
      <button
        onClick={onStart}
        disabled={busy}
        className="flex items-center gap-2 px-4 py-2 rounded-full bg-indigo-50 hover:bg-indigo-500 text-indigo-600 hover:text-white border border-indigo-200 hover:border-indigo-500 dark:border-transparent dark:bg-white dark:hover:bg-indigo-500 dark:text-black dark:hover:text-white disabled:opacity-50 text-xs font-semibold transition-all shadow-sm dark:shadow-lg dark:shadow-white/10"
        aria-label="Iniciar grabación"
      >
        {busy ? (
          <div className="w-3 h-3 border-2 border-current border-t-transparent rounded-full animate-spin" />
        ) : (
          <Play className="w-3.5 h-3.5 fill-current" />
        )}
        Iniciar grabación
      </button>
      {errorMsg && (
        <p className="mt-3 text-[10px] text-red-400 max-w-[260px]" title={errorMsg}>
          {errorMsg}
        </p>
      )}
    </div>
  );
}

// healthColor() removido en iter 5 — el modo compact era el único que lo usaba
// para colorear el número de health (75 → verde). El nuevo compact no muestra
// health, así que la función quedó huérfana. Si el expanded layout llega a
// necesitarlo, restaurar y reusar; mientras tanto, lo dejamos fuera.

function formatDuration(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  const pad = (n: number) => n.toString().padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

// Glass style del coach-float — el fix del body transparent en layout.tsx
// deja que la ventana Tauri (transparent: true) muestre el blur del SO
// debajo de este div. Antes el body con `bg-background` (negro sólido)
// tapaba el efecto.
//
// Iter 11: eliminamos `GLASS_STYLE` original (era del expanded antiguo). El
// drawer panel ahora usa estilos inline propios. Solo queda GLASS_STYLE_COMPACT
// para la barra superior. Removemos también el `border` y boxShadow grueso —
// el boxShadow inset se aplica directamente en el JSX por barra/drawer.
//
// Issue #07 (auditoría de recursos, decisión explícita del usuario): SIN
// backdrop-filter. El blur forzaba recomposición por CPU en equipos sin GPU
// dedicada cada vez que las barras de nivel cambiaban de altura (11/20
// usuarios del piloto). Fondo opaco #0F1018 (equivalente sin alpha de
// rgba(15,16,24,*)) en vez de blur — el `clipPath` sigue dando las esquinas
// redondeadas sobre la ventana Tauri `transparent: true`.
//
// Tema (sep-2026): el fondo va por clases (`SURFACE_CLASS`, claro con `dark:`)
// porque sigue el tema de la barra lateral vía useAuxThemeSync.
const SURFACE_CLASS = 'bg-white text-slate-900 dark:bg-[#0F1018] dark:text-white';

export default function CoachFloatPage() {
  useAuxThemeSync();
  const { tips } = useCoachTips(50);
  const { metrics, isWaitingForAudio } = useMeetingMetrics();
  // Iter 11: cambio de "compact vs expanded" a "drawer open vs closed".
  //
  // - drawerOpen=false → ventana 352×76 (solo barra horizontal; COACH_COMPACT_W).
  // - drawerOpen=true  → ventana 360×336 (barra + panel desplegado abajo).
  //
  // La barra superior es SIEMPRE constante (no se reemplaza por otro layout
  // al expandir). El drawer se despliega DEBAJO, manteniendo logo + barras +
  // botón Play/Stop arriba. Antes (iter 10) `compact: false` cambiaba el
  // layout completo a 320×540 con dashboard distinto — eso quedó out-of-scope
  // para V12 ("Vista completa").
  //
  // Default false: la app suele arrancar idle, drawer cerrado. Al
  // recording-start-complete se auto-abre (Fix F).
  const [drawerOpen, setDrawerOpen] = useState(false);
  // `levels` se eliminó de aquí en el issue #07: vivía en un useState de
  // esta página y cada tick de audio (10-20 Hz) re-renderizaba el árbol
  // completo. Ahora lo consume directo `AudioLevelBars` desde
  // `@/lib/audioLevelsStore` — esta página ya no sabe ni le importa el
  // valor de los niveles.
  // Feedback persistido por tip. Permite votar tips anteriores sin perder los
  // ratings ya dados. El tipKey es estable por (timestamp_secs, tip_type).
  const [feedbackByTip, setFeedbackByTip] = useState<Record<string, Exclude<TipFeedback, null>>>({});
  // tipIndex 0 = mas reciente. Reverse local del array de useCoachTips
  // (que llega cronologico, mas viejo primero).
  const [tipIndex, setTipIndex] = useState(0);
  const meetingIdRef = useRef<string | null>(null);
  // Timer local que tickea cada 1s para que el contador no salte de 3 en 3.
  // El backend emite meeting-metrics cada 3s; entre eventos extrapolamos via
  // Date.now() - lastMetricAt para evitar drift acumulado.
  const [displaySecs, setDisplaySecs] = useState(0);
  const lastMetricRef = useRef<{ secs: number; at: number } | null>(null);

  // ── Estado de grabación (independiente de los niveles de audio) ────────
  // `recordingActive` viene de invoke('is_recording') + listeners, no de
  // levels. Esto es necesario para los controles porque en silencio durante
  // grabación, `levels.micRms === 0` y no podríamos saber si estamos
  // grabando o no. El pause/resume se eliminó del flujo coach-float: el user
  // siempre puede detener desde el botón rojo de la barra superior.
  const [recordingActive, setRecordingActive] = useState(false);
  const [isPaused, setIsPaused] = useState(false);
  const [pauseSecs, setPauseSecs] = useState(0);
  const [busy, setBusy] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const startTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Iter 9: la lista de devices la maneja la mini-ventana Tauri device-picker.
  // El coach-float solo guarda la selección actual (selectedMic/Sys) para
  // propagar al iniciar grabación.
  const [selectedMic, setSelectedMic] = useState<string | null>(null);
  const [selectedSys, setSelectedSys] = useState<string | null>(null);
  // Refs a los botones de mic/sis — necesarias para calcular posición global
  // al abrir el device-picker.
  const micButtonRef = useRef<HTMLButtonElement>(null);
  const sysButtonRef = useRef<HTMLButtonElement>(null);

  // Iter 11: si el usuario fuerza cerrar el drawer mientras graba, NO
  // re-abrirlo automáticamente al siguiente evento. Solo auto-abre una vez
  // por ciclo de grabación (transición idle → rec). Se resetea al stop.
  const userManuallyClosedDrawerRef = useRef(false);

  // Memoizado (issue #07): sin esto se creaba un array nuevo en CADA render
  // de la página (tips, timer, niveles de audio antes de este refactor,
  // etc.), aunque `tips` no hubiera cambiado.
  const reversedTips = useMemo(() => [...tips].reverse(), [tips]);
  const totalTips = reversedTips.length;
  const tip = reversedTips[tipIndex] ?? null;
  const canPrev = tipIndex < totalTips - 1;
  const canNext = tipIndex > 0;
  const goPrev = () => canPrev && setTipIndex(i => i + 1);
  const goNext = () => canNext && setTipIndex(i => i - 1);
  const tipKey = tip ? `${tip.timestamp_secs}-${tip.tip_type ?? ''}` : null;
  const feedback: TipFeedback = tipKey ? feedbackByTip[tipKey] ?? null : null;

  // Cuando llega tip nuevo (totalTips cambia), saltar al mas reciente.
  // El feedback se persiste por tipKey, asi que NO se resetea aqui ni al
  // navegar — los ratings dados sobreviven.
  useEffect(() => {
    setTipIndex(0);
  }, [totalTips]);

  // Iter 9: ref para que listeners con deps=[] (que corren una sola vez)
  // puedan leer el valor actual de recordingActive sin re-suscribirse — sin
  // ref, capturarían el valor inicial (false) para siempre. Issue #07: ya
  // no lo usa el listener de `recording-audio-levels` (se removió de esta
  // página); hoy lo usa `applyPickedDevice` para decidir el hot-swap.
  const recordingActiveRef = useRef(false);
  useEffect(() => { recordingActiveRef.current = recordingActive; }, [recordingActive]);

  // Ref para que los listeners de stop puedan distinguir "cerrar drawer
  // estaba abierto" vs "ya estaba cerrado" — esto evita emitir el evento
  // `drawer_auto_closed` cuando el cierre es no-op (drawer ya estaba cerrado).
  const drawerOpenRef = useRef(false);
  useEffect(() => { drawerOpenRef.current = drawerOpen; }, [drawerOpen]);

  // Burbuja de reunión (meeting_bubble/): con estado ≠ idle la barra muestra
  // MeetingBubbleBar en lugar de los controles. Con el drawer cerrado la
  // ventana pasa al layout "meeting" (440×76); con el drawer abierto no cambia
  // de tamaño. Al volver a idle se restaura bar/drawer. Todo por comando Rust
  // (no hay ACL para setSize desde JS).
  const bubble = useMeetingBubble();
  const bubbleActive = bubble.state.phase !== 'idle';
  const bubbleWasActiveRef = useRef(false);
  useEffect(() => {
    if (bubbleActive) {
      bubbleWasActiveRef.current = true;
      if (!drawerOpen) {
        invoke('coach_float_set_layout', { layout: 'meeting' }).catch(console.error);
      }
    } else if (bubbleWasActiveRef.current) {
      bubbleWasActiveRef.current = false;
      invoke('coach_float_set_layout', { layout: drawerOpen ? 'drawer' : 'bar' }).catch(console.error);
    }
  }, [bubbleActive, drawerOpen]);

  useEffect(() => {
    const subs = createSubscriptionGroup();
    // Los listeners de RECORDING_AUDIO_LEVELS y AUDIO_LEVELS vivían aquí
    // (issue #07): se movieron a `@/lib/audioLevelsStore`, que los adjunta
    // una sola vez para toda la ventana (no por componente) y throttlea/
    // epsilon-filtra antes de notificar. El gate "ignorar en idle" que
    // tenía RECORDING_AUDIO_LEVELS ya no aplica — AudioLevelBars deriva
    // `hasLiveAudio` internamente y el store no distingue "grabando" de
    // "preview", igual que ya hacía AUDIO_LEVELS.
    // Iter 9: el device-picker (mini-ventana) emite este evento al click
    // en un device. Aplicamos la selección + hot-swap si grabando.
    subs.on<{ deviceName: string; deviceType: 'Microphone' | 'SystemAudio' }>(
      TauriEvent.DEVICE_PICKER_SELECTED,
      (e) => {
        applyPickedDevice(e.payload.deviceName, e.payload.deviceType);
      },
    );
    // Cuando llega start/stop-complete sincronizamos recordingActive de
    // inmediato sin esperar al polling de 2s. Ya NO cerramos la ventana al
    // terminar grabación — ahora el coach-float es la UI permanente y
    // simplemente vuelve a modo compact (idle) cuando se detiene.
    subs.on(TauriEvent.RECORDING_START_COMPLETE, () => {
      setRecordingActive(true);
      setBusy(false);
      setErrorMsg(null);
      if (startTimeoutRef.current) {
        clearTimeout(startTimeoutRef.current);
        startTimeoutRef.current = null;
      }
      // Iter 11: auto-abrir drawer al empezar grabación. Skip si el user
      // lo cerró manualmente durante un cycle previo (ref guard).
      if (!userManuallyClosedDrawerRef.current) {
        setDrawerOpen(true);
        invoke('coach_float_set_size', { drawer: true }).catch(console.error);
        // Telemetría: distinguir apertura automática de la manual permite
        // medir engagement real con el coach sin contaminar con auto-toggles.
        trackAux('coach_float.drawer_auto_opened', {
          reason: 'auto_on_start',
        }).catch(() => {});
      }
    });
    subs.on(TauriEvent.RECORDING_STOP_COMPLETE, () => {
      setRecordingActive(false);
      setBusy(false);
      // Iter 11: cerrar drawer al detener + resetear guard para el próximo cycle.
      const wasDrawerOpen = drawerOpenRef.current;
      setDrawerOpen(false);
      invoke('coach_float_set_size', { drawer: false }).catch(console.error);
      userManuallyClosedDrawerRef.current = false;
      if (wasDrawerOpen) {
        trackAux('coach_float.drawer_auto_closed', {
          reason: 'auto_on_stop',
        }).catch(() => {});
      }
    });
    subs.on(TauriEvent.RECORDING_STOPPED, () => {
      setRecordingActive(false);
      setBusy(false);
      const wasDrawerOpen = drawerOpenRef.current;
      setDrawerOpen(false);
      invoke('coach_float_set_size', { drawer: false }).catch(console.error);
      userManuallyClosedDrawerRef.current = false;
      if (wasDrawerOpen) {
        trackAux('coach_float.drawer_auto_closed', {
          reason: 'auto_on_stop',
        }).catch(() => {});
      }
    });
    // Pausa/reanuda: sincroniza el estado de pausa al instante.
    subs.on(TauriEvent.RECORDING_PAUSED, () => { setIsPaused(true); });
    subs.on(TauriEvent.RECORDING_RESUMED, () => { setIsPaused(false); });
    return () => subs.dispose();
  }, []);

  // Iter 9: la lista de dispositivos la carga la mini-ventana device-picker
  // cada vez que se abre. El coach-float ya no mantiene la lista localmente.

  // Iter 10: el coach-float YA NO arranca el monitor de niveles. Era el
  // origen de la regresión "barras de home no se mueven" — el ciclo
  // start/stop según `selectedMic` interfería con `usePreviewLevels` de la
  // home aunque hubiera refcount.
  //
  // Patrón actual: la home (RecordingControls vía usePreviewLevels) es el
  // ÚNICO consumidor que arranca/detiene el monitor. El coach-float es
  // consumidor PASIVO — solo escucha el evento `audio-levels` broadcast.
  // Si la home no monta el preview (porque está grabando), el coach-float
  // recibe `recording-audio-levels` directamente desde la pipeline real.
  // Issue #07: ambos listeners ahora viven en `@/lib/audioLevelsStore`
  // (adjuntados por `AudioLevelBars`, no por esta página) — el patrón
  // "pasivo" no cambia, solo quién escucha.

  // Polling de defensa: sincroniza recordingActive con el backend cada 2s.
  // Cubre casos donde un evento se pierde (window restored from minimize
  // mid-evento) o el usuario arranca desde el tray sin que llegue el
  // recording-start-complete.
  useEffect(() => {
    let cancelled = false;
    const sync = async () => {
      try {
        const [rec, paused] = await Promise.all([
          invoke<boolean>('is_recording'),
          invoke<boolean>('is_recording_paused'),
        ]);
        if (!cancelled) {
          setRecordingActive(rec);
          setIsPaused(paused);
        }
      } catch {
        /* ignore */
      }
    };
    sync();
    const id = setInterval(sync, 2000);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, []);

  // Ticker local del tiempo en pausa (refuerzo visual). Se reinicia al reanudar.
  useEffect(() => {
    if (!isPaused) {
      setPauseSecs(0);
      return;
    }
    const id = setInterval(() => setPauseSecs((s) => s + 1), 1000);
    return () => clearInterval(id);
  }, [isPaused]);
  // "M:SS" del tiempo en pausa. Iter 14: ya NO se pinta en la barra (ancho
  // fijo, sin texto); vive en el tooltip de Reanudar y en el card Tiempo del
  // drawer.
  const pauseLabel = `${Math.floor(pauseSecs / 60)}:${String(pauseSecs % 60).padStart(2, '0')}`;

  // Sync del timer cuando llega un metric nuevo del backend (cada 3s).
  // Cuando metrics === null (recording stop), reset a 0.
  useEffect(() => {
    if (metrics === null) {
      lastMetricRef.current = null;
      setDisplaySecs(0);
      return;
    }
    lastMetricRef.current = { secs: metrics.sessionSecs, at: Date.now() };
    setDisplaySecs(metrics.sessionSecs);
  }, [metrics]);

  // Tick local cada 1s entre eventos del backend. Recalcula desde el ultimo
  // anchor (no acumula drift). Solo activo cuando hay metrics (grabacion).
  const isActive = metrics !== null;
  useEffect(() => {
    if (!isActive) return;
    const id = setInterval(() => {
      if (!lastMetricRef.current) return;
      const elapsed = Math.floor((Date.now() - lastMetricRef.current.at) / 1000);
      setDisplaySecs(lastMetricRef.current.secs + elapsed);
    }, 1000);
    return () => clearInterval(id);
  }, [isActive]);

  const sessionTime = formatDuration(displaySecs);
  const health = metrics?.health ?? 70;
  const userPct = metrics?.userTalkPct ?? 50;
  const interlocutorPct = metrics?.interlocutorTalkPct ?? 50;

  // Iter 11: toggle del drawer (panel desplegable hacia abajo). Reemplaza el
  // viejo toggleCompact que cambiaba entre dos layouts mutuamente exclusivos.
  // Ahora la barra superior es constante y el drawer aparece debajo cuando
  // está abierto. Si el user lo cierra durante grabación, marcamos el ref
  // para no re-abrirlo automáticamente al siguiente recording-start-complete.
  const toggleDrawer = () => {
    const next = !drawerOpen;
    setDrawerOpen(next);
    if (recordingActive && !next) {
      // User cerró manualmente durante grabación → guard contra auto-reapertura.
      userManuallyClosedDrawerRef.current = true;
    }
    invoke('coach_float_set_size', { drawer: next }).catch(console.error);
    // Telemetría: separar acciones del user (reason: 'user') de los toggles
    // automáticos (auto_on_start / auto_on_stop) permite filtrar engagement real.
    trackAux('coach_float.drawer_toggled', {
      open: next.toString(),
      reason: 'user',
      recording_active: recordingActive.toString(),
    }).catch(() => {});
  };

  const close = () => {
    trackAux('coach_float.window_closed', {
      reason: 'user_x_button',
      recording_active: recordingActive.toString(),
      drawer_was_open: drawerOpen.toString(),
    }).catch(() => {});
    invoke('close_floating_coach').catch(console.error);
  };

  // Iter 11: el ciclo de vida del drawer (auto-abrir on rec-start, cerrar on
  // rec-stop) vive en los listeners de eventos arriba. La barra superior es
  // siempre constante con todas las controls inline (Play/Stop/Mic/Sys/Timer).
  // El drawer es opt-in cuando el user quiere ver coaching (Tips, Health, etc).

  // Handler para "Iniciar grabación" (footer idle). Delega al main window
  // vía evento para reusar useRecordingStart (validación de proveedor,
  // setea contextos React, etc.) — el bypass directo al comando Rust falla
  // si Deepgram no tiene proxy config cacheado, como pasaba en iter 2.
  const handleStart = async () => {
    if (busy || recordingActive) return;
    setErrorMsg(null);
    setBusy(true);
    try {
      // Iter 6: si el usuario eligió dispositivos en el coach-float, los
      // propagamos al main window vía el comando _with_devices. El listener
      // global en RecordingWidgetListener aplica el ConfigContext antes de
      // disparar handleRecordingStart. Si selectedMic/Sys son null, el
      // listener mantiene los devices actuales del context.
      if (selectedMic || selectedSys) {
        await invoke('coach_float_request_start_with_devices', {
          micDevice: selectedMic,
          sysDevice: selectedSys,
        });
      } else {
        await invoke('coach_float_request_start');
      }
      // Si no llega `recording-start-complete` en 5s, asumimos fallo
      // silencioso (típicamente validación de proveedor) y mostramos error.
      if (startTimeoutRef.current) clearTimeout(startTimeoutRef.current);
      startTimeoutRef.current = setTimeout(() => {
        setBusy(false);
        setErrorMsg('No se pudo iniciar. Revisa la configuración en la app.');
        startTimeoutRef.current = null;
      }, 5000);
    } catch (err) {
      console.error('coach-float: start failed', err);
      setBusy(false);
      setErrorMsg(typeof err === 'string' ? err : 'Error al iniciar grabación');
    }
  };

  const handleStop = async () => {
    if (busy) return;
    setBusy(true);
    try {
      // Wrapper Rust que genera save_path internamente (frontend no necesita
      // app_data_dir). Mismo patrón que el handler del tray.
      await invoke('coach_float_stop_recording');
    } catch (err) {
      console.error('coach-float: stop failed', err);
    } finally {
      setBusy(false);
    }
  };

  const handlePause = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await invoke('pause_recording');
      setIsPaused(true);
    } catch (err) {
      console.error('coach-float: pause failed', err);
    } finally {
      setBusy(false);
    }
  };

  const handleResume = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await invoke('resume_recording');
      setIsPaused(false);
    } catch (err) {
      console.error('coach-float: resume failed', err);
    } finally {
      setBusy(false);
    }
  };

  // Wrapper para diferenciar (en telemetria) clicks en el CTA del idle drawer
  // vs el Play icon de la barra superior. Asi podemos medir cual convierte mas.
  const handleStartFromCta = () => {
    trackAux('coach_float.idle_cta_clicked', {
      source: 'idle_drawer_cta',
    }).catch(() => {});
    handleStart();
  };

  // Iter 9: handler para selección de dispositivo desde la mini-ventana
  // device-picker (que emite el evento global `device-picker-selected`).
  // - Idle: solo guarda la elección. Se aplica al próximo start_recording.
  // - Grabando: además invoca `switch_audio_device` para hot-swap.
  //
  // El backend `switch_audio_device` espera 'Microphone' o 'SystemAudio'.
  const applyPickedDevice = async (
    deviceName: string,
    backendType: 'Microphone' | 'SystemAudio',
  ) => {
    if (backendType === 'Microphone') setSelectedMic(deviceName);
    else setSelectedSys(deviceName);
    if (recordingActiveRef.current) {
      try {
        await invoke('switch_audio_device', {
          deviceName,
          deviceType: backendType,
        });
      } catch (err) {
        console.error('coach-float: switch_audio_device failed', err);
      }
    }
  };

  // Handler para abrir la mini-ventana device-picker. Calcula coordenadas
  // globales del icono (suma posición de la ventana coach-float + offset del
  // icono dentro del webview) y las pasa al comando Rust.
  const handleOpenDevicePicker = async (type: 'mic' | 'sys') => {
    const btnRef = type === 'mic' ? micButtonRef : sysButtonRef;
    const btn = btnRef.current;
    if (!btn) return;
    try {
      const { getCurrentWebviewWindow } = await import('@tauri-apps/api/webviewWindow');
      const win = getCurrentWebviewWindow();
      const [outerPos, scaleFactor] = await Promise.all([
        win.outerPosition(),
        win.scaleFactor(),
      ]);
      const rect = btn.getBoundingClientRect();
      // outerPosition retorna pixels físicos; rect retorna pixels lógicos del webview.
      // Convertimos todo a lógicos para el comando Rust que espera lógicos.
      const anchorX = outerPos.x / scaleFactor + rect.left;
      const anchorY = outerPos.y / scaleFactor + rect.top;
      await invoke('open_device_picker', {
        deviceType: type,
        anchorX,
        anchorY,
        width: 240,
      });
    } catch (err) {
      console.error('coach-float: open_device_picker failed', err);
    }
  };

  // Drag fallback programatico para Windows con decorations:false + transparent:true.
  // Ignora botones y elementos interactivos para no atrapar clicks.
  const handleDragMouseDown = async (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement;
    if (target.closest('button, a, input, textarea, select, [role="button"]')) return;
    try {
      const { getCurrentWebviewWindow } = await import('@tauri-apps/api/webviewWindow');
      await getCurrentWebviewWindow().startDragging();
    } catch (err) {
      console.warn('startDragging failed', err);
    }
  };

  const sendFeedback = async (rating: 'like' | 'dislike') => {
    // Permitir feedback en cualquier tip, no solo el mas reciente. El gate
    // ahora es solo "ya votado" — un tip con rating registrado queda fijo.
    if (!tip || !tipKey || feedback !== null) return;
    setFeedbackByTip(prev => ({ ...prev, [tipKey]: rating }));
    try {
      // Persistencia local (autoritativa) + sync a la nube desde RUST
      // (cloud_sync/feedback.rs, best-effort, misma RPC insert_user_feedback
      // con el mismo id como p_id). Antes este webview hacía la RPC con
      // supabase-js, lo que metía ~200 KB de chunk y un segundo cliente
      // GoTrue en la ventana (#23). `message` lleva el texto del tip porque
      // Rust lo manda como p_message (antes iba solo en la RPC).
      await invoke<string>('save_user_feedback', {
        meetingId: meetingIdRef.current ?? undefined,
        feedbackType: 'coach_tip_feedback',
        rating,
        message: tip.tip,
        metadata: JSON.stringify({
          tip_key: tipKey,
          tip_text: tip.tip,
          tip_category: tip.category,
          tip_priority: tip.priority,
          tip_type: tip.tip_type,
          tip_timestamp_secs: tip.timestamp_secs,
        }),
      });
    } catch (e) {
      console.error('[CoachFloat] feedback save failed:', e);
      // Revertir el optimistic update para que el usuario pueda reintentar
      setFeedbackByTip(prev => {
        const next = { ...prev };
        delete next[tipKey];
        return next;
      });
    }
  };

  const prioMeta = tip?.priority ? PRIORITY_META[tip.priority] : null;
  const tipColor = tip ? getPriorityColor(tip.priority) : '#a8b3ff';
  const catMeta = tip?.category ? getCategoryMeta(tip.category) : null;

  // ── Barra transport (siempre visible) + Drawer panel opcional ─────────
  // Layout en una sola fila: logo Maity | mic + 5 barras | sis + 5 barras |
  // (timer si graba) | botón Play/Stop icon-only | drawer toggle + close.
  // Dimensiones 352×76 (COACH_COMPACT_W/H en coach/commands.rs). El drawer
  // suma 344 px adicionales cuando se abre.
  // `hasLiveAudio`/`barsActive` se eliminaron de aquí en el issue #07: ahora
  // los deriva `AudioLevelBars` internamente (lee el store directo). El
  // gate `!isPaused` que se aplicaba a `barsActive` se pasa por separado vía
  // la prop `active` de cada instancia (ver JSX abajo).
  // Iter 11: layout único — barra horizontal SIEMPRE visible (76 px) + drawer
  // panel opcional debajo (260 px). Antes había dos returns separados (compact
  // vs expanded) que producían layouts mutuamente exclusivos. Ahora la barra
  // superior es ancla constante; el drawer se despliega hacia abajo al grabar
  // (auto) o al click en ChevronDown (manual).
  //
  // clipPath dinámico evita "costura" visible en la unión barra↔drawer cuando
  // está abierto: barra redondea solo arriba, drawer redondea solo abajo.
  const barClipPath = drawerOpen
    ? 'inset(0 round 24px 24px 0 0)'
    : 'inset(0 round 24px)';

  return (
    <div className="h-screen w-screen flex flex-col select-none">
      {/* Barra constante 76px — logo · mic · sis · timer · play/stop · controls */}
      <div
        onMouseDown={handleDragMouseDown}
        className={`h-[76px] w-full flex items-center gap-2 px-2.5 relative shrink-0 ${SURFACE_CLASS}`}
        style={{
          clipPath: barClipPath,
          // Iter 11: boxShadow CSS interior — antes 0 8px 32px (alto rango)
          // proyectaba sombra rectangular fuera del rounded del WebView2. Con
          // -4px de spread negativo, la sombra se mantiene dentro de los
          // contornos redondeados del card.
          // Iter 14: el ring ámbar inset de pausa (a18ab08) se eliminó — se
          // veía como un contorno amarillo sucio. El estado de pausa se
          // comunica ahora dentro de los controles (mic/barras ámbar, halo
          // del botón Reanudar, dot del logo), sin tocar el contenedor.
          boxShadow: '0 8px 24px -4px rgba(0,0,0,0.35)',
        }}
        data-tauri-drag-region
      >
        {bubbleActive ? (
          <MeetingBubbleBar
            state={bubble.state}
            onStart={() => void bubble.start()}
            onDismiss={() => void bubble.dismiss()}
            onKeepRecording={() => void bubble.keepRecording()}
            busy={bubble.busy}
            error={bubble.error}
          />
        ) : (
        <>
        {/* 1. Logo Maity + dot rec — iter 12: ahora es <button> que abre el
            drawer. Antes era un <div pointer-events-none> que solo era visual.
            El hover:scale-105 da feedback de clickeable sin agregar bg.
            El <img> mantiene pointer-events-none para que el hit-test caiga
            sobre el button parent (un solo elemento clickeable). */}
        <button
          onClick={toggleDrawer}
          className="relative shrink-0 w-7 h-7 rounded-md transition-transform hover:scale-105 active:scale-95 outline-none focus-visible:ring-2 focus-visible:ring-slate-400 dark:focus-visible:ring-white/40"
          title={drawerOpen ? 'Cerrar panel' : 'Ver panel de coaching'}
          aria-label={drawerOpen ? 'Cerrar panel' : 'Abrir panel'}
        >
          <img
            src="/logo-collapsed.png"
            alt="Maity"
            className="w-7 h-7 rounded-md select-none pointer-events-none"
            draggable={false}
          />
          {recordingActive && (
            <span className="absolute -top-1 -right-1 flex h-2.5 w-2.5 pointer-events-none">
              {/* En pausa: dot ámbar estático — el ping rojo comunicaba "grabando". */}
              {!isPaused && (
                <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-red-500 opacity-75" />
              )}
              <span
                className={`relative inline-flex rounded-full h-2.5 w-2.5 ${
                  isPaused ? 'bg-amber-400' : 'bg-red-500'
                }`}
              />
            </span>
          )}
        </button>

        {/* Sección Mic: icono circular clickeable + barras de audio */}
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            ref={micButtonRef}
            onClick={() => handleOpenDevicePicker('mic')}
            className="w-8 h-8 rounded-full bg-slate-100 hover:bg-slate-200 border border-slate-200 dark:bg-white/5 dark:hover:bg-white/10 dark:border-white/10 flex items-center justify-center relative transition-colors"
            title={selectedMic ?? 'Cambiar micrófono'}
            aria-label="Seleccionar micrófono"
          >
            {/* Iter 14: en pausa el mic pasa a ámbar y las barras se congelan
                atenuadas — señal de "no está capturando" sin texto ni ancho extra. */}
            <Mic
              className={`w-4 h-4 transition-colors ${
                recordingActive ? (isPaused ? 'text-amber-500 dark:text-amber-400' : 'text-red-500 dark:text-red-400') : 'text-slate-600 dark:text-white/70'
              }`}
            />
          </button>
          <AudioLevelBars
            channel="mic"
            active={recordingActive && !isPaused}
            color={recordingActive ? (isPaused ? '#fbbf24' : '#f87171') : 'rgba(72,93,244,0.7)'}
          />
        </div>

        {/* Sección Sistema: icono circular + barras */}
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            ref={sysButtonRef}
            onClick={() => handleOpenDevicePicker('sys')}
            className="w-8 h-8 rounded-full bg-slate-100 hover:bg-slate-200 border border-slate-200 dark:bg-white/5 dark:hover:bg-white/10 dark:border-white/10 flex items-center justify-center transition-colors"
            title={selectedSys ?? 'Cambiar audio del sistema'}
            aria-label="Seleccionar audio del sistema"
          >
            <Volume2 className="w-4 h-4 text-slate-600 dark:text-white/70" />
          </button>
          <AudioLevelBars
            channel="sys"
            active={recordingActive && !isPaused}
            color={
              recordingActive
                ? (isPaused ? 'rgba(16,185,129,0.35)' : 'rgb(16,185,129)')
                : 'rgba(16,185,129,0.7)'
            }
          />
        </div>

        {/* Spacer + timer + Play/Stop + Chevron grande — todos en la fila
            principal (iter 12). Antes el Chevron vivía en `absolute top-1.5
            right-2` y se encimaba con el rojo del Stop. Moverlo aquí elimina
            el conflicto y le da al usuario el "icono grande a la derecha del
            grabar/detener" que pidió. */}
        {/* REGLA (iter 14): la ventana tiene ancho FIJO (COACH_COMPACT_W en
            coach/commands.rs) y TODOS los hijos de la barra son shrink-0. La
            barra NO admite contenido de ancho variable (texto): el chip
            "Pausado · MM:SS" que vivía aquí sumaba ~90 px que solo podían
            salir de aplastar los botones circulares (este era el único hijo
            compresible) y variaba por DPI/text-scaling → en algunos equipos
            los botones se veían deformes y el chevron recortado. El estado se
            comunica con color/animación DENTRO de los controles. */}
        <div className="ml-auto flex items-center gap-1.5 pr-5 shrink-0">
          {/* Reloj inline removido (iter 13): consumía espacio visual al lado
              del logo y duplicaba la info del drawer. El timer sigue visible
              en el drawer expandido cuando el user lo abre. */}

          {/* Pausa / Reanudar — solo mientras graba (h-9 w-9 como el resto).
              En pausa: verde + halo ping (dentro de los 36 px del botón, no
              afecta el flujo) para llevar el ojo a "reanudar". El tiempo en
              pausa va al tooltip y al drawer, no a la barra. */}
          {recordingActive && (
            <button
              onClick={isPaused ? handleResume : handlePause}
              disabled={busy}
              className={
                isPaused
                  ? 'relative shrink-0 h-9 w-9 rounded-full bg-emerald-500 hover:bg-emerald-400 text-white disabled:opacity-50 flex items-center justify-center transition-all shadow-lg shadow-emerald-500/30'
                  : 'shrink-0 h-9 w-9 rounded-full bg-slate-100 hover:bg-slate-200 border border-slate-200 text-slate-600 hover:text-slate-900 dark:bg-white/[0.08] dark:hover:bg-white/15 dark:border-white/10 dark:text-white/75 dark:hover:text-white disabled:opacity-50 flex items-center justify-center transition-all'
              }
              title={isPaused ? `Reanudar grabación · en pausa ${pauseLabel}` : 'Pausar grabación'}
              aria-label={isPaused ? 'Reanudar' : 'Pausar'}
            >
              {isPaused && (
                <span
                  className="absolute inset-0 rounded-full bg-emerald-400/40 animate-ping pointer-events-none"
                  aria-hidden
                />
              )}
              {isPaused ? <Play className="relative w-4 h-4 fill-current ml-0.5" /> : <Pause className="w-4 h-4" />}
            </button>
          )}

          {/* Play/Stop icon-only (h-9 w-9 circular).
              Idle = Play blanco hover indigo. Recording = Square rojo. */}
          <button
            onClick={recordingActive ? handleStop : handleStart}
            disabled={busy}
            className={
              recordingActive
                ? 'shrink-0 h-9 w-9 rounded-full bg-red-500 hover:bg-red-400 text-white disabled:opacity-50 flex items-center justify-center transition-all shadow-lg shadow-red-500/30'
                : 'shrink-0 h-9 w-9 rounded-full bg-indigo-50 hover:bg-indigo-500 text-indigo-600 hover:text-white border border-indigo-200 hover:border-indigo-500 dark:border-transparent dark:bg-white dark:hover:bg-indigo-500 dark:text-black dark:hover:text-white disabled:opacity-50 flex items-center justify-center transition-all'
            }
            title={recordingActive ? 'Detener grabación' : 'Iniciar grabación'}
            aria-label={recordingActive ? 'Detener' : 'Grabar'}
          >
            {busy ? (
              <div className="w-3 h-3 border-2 border-current border-t-transparent rounded-full animate-spin" />
            ) : recordingActive ? (
              <Square className="w-3.5 h-3.5 fill-current" />
            ) : (
              <Play className="w-4 h-4 fill-current ml-0.5" />
            )}
          </button>

          {/* Iter 12: Chevron grande inline — abre/cierra drawer.
              Tamaño h-9 w-9 igual que Play/Stop. Color neutro (bg blanco/8) para
              que no compita visualmente con el botón rojo de grabación. */}
          <button
            onClick={toggleDrawer}
            className="shrink-0 h-9 w-9 rounded-full bg-slate-100 hover:bg-slate-200 border border-slate-200 text-slate-600 hover:text-slate-900 dark:bg-white/[0.08] dark:hover:bg-white/15 dark:border-white/10 dark:text-white/75 dark:hover:text-white flex items-center justify-center transition-all"
            title={drawerOpen ? 'Cerrar panel' : 'Ver panel completo'}
            aria-label={drawerOpen ? 'Cerrar panel' : 'Abrir panel'}
          >
            {drawerOpen ? <ChevronUp className="w-4 h-4" /> : <ChevronDown className="w-4 h-4" />}
          </button>
        </div>

        {/* X de cerrar app — aislada en la esquina superior derecha.
            Iter 12: chiquita (w-3 h-3) y con padding mínimo para que no
            compita con el chevron grande. Antes estaba en un contenedor
            junto al chevron, ambos absolute, y se encimaban con el Play/Stop. */}
        <button
          onClick={close}
          className="absolute top-1.5 right-2 p-1 hover:bg-red-500/15 dark:hover:bg-red-500/30 rounded text-slate-400 hover:text-red-500 dark:text-white/40 dark:hover:text-red-300 transition-colors"
          title="Cerrar"
          aria-label="Cerrar"
        >
          <X className="w-3 h-3" />
        </button>
        </>
        )}

        {/* Error inline (overlay debajo del modal, fuera del flow horizontal) */}
        {errorMsg && (
          <div
            className="absolute -bottom-5 left-3 right-3 text-[9px] text-red-500 dark:text-red-400 truncate"
            title={errorMsg}
          >
            {errorMsg}
          </div>
        )}
      </div>

      {/* Drawer panel — solo cuando drawerOpen=true. Sumando 260 px (76+260=336).
          Contenido: HealthGauge + Tiempo + TalkSplit + tip card (solo si recording).
          Los handlers de Stop viven en la barra superior. Pause/Resume eliminado
          en iter 13. */}
      {drawerOpen && (
        <div
          className={`flex-1 w-full overflow-hidden flex flex-col border-t border-slate-200 dark:border-white/[0.06] ${SURFACE_CLASS}`}
          style={{
            // Issue #07: mismo tratamiento sin blur que GLASS_STYLE_COMPACT
            // (fondo opaco #0F1018 en vez de backdrop-filter). clipPath
            // sigue redondeando solo abajo.
            clipPath: 'inset(0 round 0 0 24px 24px)',
          }}
        >
          {(recordingActive || totalTips > 0) ? (
          <>
          {/* HealthGauge + Tiempo card */}
          <div className="px-3 py-2 shrink-0 flex items-center gap-3">
            <HealthGauge value={health} />
            <div className="flex-1 min-w-0">
              <div className="flex flex-col rounded-lg bg-slate-50 border border-slate-200 dark:bg-white/5 dark:border-white/10 p-2">
                <div className="flex items-center gap-1 text-[9px] uppercase tracking-wider text-slate-500 dark:text-white/55">
                  <Timer className="w-2.5 h-2.5" />
                  <span>Tiempo</span>
                </div>
                <div className="text-base font-bold mt-0.5 tabular-nums text-indigo-600 dark:text-[#a8b3ff]">
                  {sessionTime}
                </div>
                {/* Iter 14: el tiempo en pausa vive aquí (el drawer es
                    flex-1 min-w-0, sin problema de ancho), no en la barra. */}
                {recordingActive && isPaused && (
                  <div className="text-[9px] uppercase tracking-wider tabular-nums text-amber-600 dark:text-amber-400/80">
                    En pausa · {pauseLabel}
                  </div>
                )}
              </div>
            </div>
          </div>

          {/* TalkSplit */}
          <div className="px-3 pb-2 shrink-0">
            <div className="flex items-center justify-between text-[9px] uppercase tracking-wider text-slate-500 dark:text-white/55 mb-1">
              <span>Tiempo de palabra</span>
            </div>
            <TalkSplitBar
              userPct={userPct}
              interlocutorPct={interlocutorPct}
              empty={isWaitingForAudio}
            />
          </div>

          {/* Tip card + nav + feedback. El gate condicional se movio al outer
              ternary del drawer (idle empty state vs full content), asi que
              cuando llegamos aqui ya sabemos que recordingActive || totalTips>0. */}
          <div className="flex-1 flex flex-col px-3 pb-2 gap-2 min-h-0 overflow-hidden">
            <div
              className="flex-1 rounded-lg border p-2.5 flex flex-col min-h-0 overflow-hidden bg-slate-50 border-slate-200 dark:bg-white/[0.04] dark:border-white/[0.08]"
              style={{
                background: tip
                  ? `linear-gradient(135deg, ${tipColor}1a 0%, transparent 100%)`
                  : undefined,
                borderColor: tip ? `${tipColor}55` : undefined,
                transition: 'border-color 0.3s ease, background 0.3s ease',
              }}
            >
              <div className="flex items-center justify-between mb-1.5 shrink-0">
                <div className="flex items-center gap-1.5 min-w-0">
                  {tip ? (
                    <>
                      {tip.priority === 'critical' ? (
                        <AlertTriangle className="w-3.5 h-3.5 shrink-0" style={{ color: tipColor }} />
                      ) : (
                        <Sparkles className="w-3.5 h-3.5 shrink-0" style={{ color: tipColor }} />
                      )}
                      <span
                        className="text-[10px] font-bold uppercase tracking-wider truncate"
                        style={{ color: tipColor }}
                      >
                        {prioMeta?.label ?? 'Sugerencia'}
                      </span>
                      {catMeta && (
                        <span className="text-[9px] px-1.5 py-0.5 rounded bg-slate-200 text-slate-600 dark:bg-white/10 dark:text-white/70 font-semibold truncate">
                          {catMeta.label}
                        </span>
                      )}
                    </>
                  ) : (
                    <>
                      <Sparkles className="w-3.5 h-3.5 text-slate-400 dark:text-white/50" />
                      <span className="text-[10px] font-bold uppercase tracking-wider text-slate-400 dark:text-white/50">
                        Esperando
                      </span>
                    </>
                  )}
                </div>
                {totalTips > 1 && (
                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      onClick={goPrev}
                      disabled={!canPrev}
                      className="w-6 h-6 flex items-center justify-center rounded-md bg-slate-200 hover:bg-slate-300 text-slate-700 dark:bg-white/10 dark:hover:bg-white/20 dark:text-white disabled:opacity-25 disabled:cursor-not-allowed transition"
                      title="Tip anterior"
                      aria-label="Tip anterior"
                    >
                      <ChevronLeft className="w-3.5 h-3.5" />
                    </button>
                    <span className="text-[10px] tabular-nums text-slate-600 dark:text-white/80 px-1 font-semibold">
                      {tipIndex + 1}/{totalTips}
                    </span>
                    <button
                      onClick={goNext}
                      disabled={!canNext}
                      className="w-6 h-6 flex items-center justify-center rounded-md bg-slate-200 hover:bg-slate-300 text-slate-700 dark:bg-white/10 dark:hover:bg-white/20 dark:text-white disabled:opacity-25 disabled:cursor-not-allowed transition"
                      title="Tip siguiente"
                      aria-label="Tip siguiente"
                    >
                      <ChevronRight className="w-3.5 h-3.5" />
                    </button>
                  </div>
                )}
              </div>

              <div className="text-xs text-slate-800 dark:text-white/95 leading-snug overflow-y-auto custom-scrollbar flex-1 font-medium">
                {tip?.tip ?? (
                  <div className="text-slate-500 dark:text-white/55 text-[11px] italic">
                    Escuchando...
                  </div>
                )}
              </div>
            </div>

            {/* Feedback Like/Dislike (solo cuando hay tip). El botón Pause se
                removió en iter 13: el flujo coach-float ya no expone pausa —
                solo Iniciar/Detener desde la barra superior. */}
            {tip && (
              <div className="flex items-center gap-1.5 shrink-0">
                {(['like', 'dislike'] as const).map((r) => (
                  <button
                    key={r}
                    onClick={() => sendFeedback(r)}
                    disabled={feedback !== null}
                    className={[
                      'flex items-center gap-1 px-2 py-1 rounded-md text-[10px] border transition-all',
                      feedback === r
                        ? r === 'like'
                          ? 'border-emerald-500/50 bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                          : 'border-red-500/50 bg-red-500/15 text-red-600 dark:text-red-400'
                        : feedback !== null
                        ? 'border-slate-100 text-slate-300 dark:border-white/5 dark:text-zinc-700 cursor-not-allowed'
                        : r === 'like'
                        ? 'border-slate-200 text-slate-500 dark:border-white/10 dark:text-zinc-400 hover:border-emerald-500/40 hover:text-emerald-400'
                        : 'border-slate-200 text-slate-500 dark:border-white/10 dark:text-zinc-400 hover:border-red-500/40 hover:text-red-400',
                    ].join(' ')}
                  >
                    {r === 'like' ? <ThumbsUp className="w-3 h-3" /> : <ThumbsDown className="w-3 h-3" />}
                    {r === 'like' ? 'Útil' : 'No útil'}
                  </button>
                ))}
              </div>
            )}
          </div>
          </>
          ) : (
            <CoachFloatIdleEmptyState
              onStart={handleStartFromCta}
              busy={busy}
              errorMsg={errorMsg}
            />
          )}
        </div>
      )}
    </div>
  );
}
