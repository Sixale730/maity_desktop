/**
 * Heartbeat de salud — telemetría periódica a `maity.platform_logs`.
 *
 * Cada tick invoca `get_health_snapshot` (Rust: memoria por proceso del
 * mem_sampler, fase de grabación y lag de transcripción en UNA llamada IPC)
 * y lo manda como evento `health.heartbeat` vía platformLogger. Con esto una
 * fuga de RAM como la de jul-2026 se ve como serie de tiempo en la DB sin
 * pedirle el export de logs a nadie.
 *
 * Diseño:
 * - Un solo interval base de 5 min; la cadencia real la decide
 *   `shouldEmitHeartbeat` por TIMESTAMPS (5 min activo / 15 min idle). Tras un
 *   sleep del laptop el primer tick ve un elapsed enorme y emite UNA vez —
 *   nunca ráfaga de recuperación.
 * - Ticks extra en recording-start/stop (saltan cadencia, empujan lastEmitAt).
 * - Listener persistente de `transcription-lag-update` cacheando el último
 *   payload: el worker solo emite durante grabación, así el heartbeat de stop
 *   sale con los valores finales de la cola.
 * - Gate de sesión Supabase por tick: sin login, cero RPCs.
 * - Punto ciego cubierto desde Rust: con la ventana en tray WebView2 suspende
 *   este JS y el latido desaparece. `logging/mem_sampler.rs` emite entonces un
 *   `health.heartbeat` nativo (`reason:"native"`, `ctx.emitter:"rust"`) cada
 *   15 min, y usa la llamada a `get_health_snapshot` de este servicio como
 *   prueba de vida para no duplicar la serie.
 * - Fire-and-forget total: la telemetría jamás rompe la app. Sin `logger.*` ni
 *   `console.*` en el path de envío (evita bucles con errorTelemetry).
 */
import { invoke } from '@tauri-apps/api/core'
import { createSubscriptionGroup } from '@/lib/tauriSubscribe'
import { getErrorTelemetryStats } from '@/lib/errorTelemetry'

import { platformLogger } from '@/lib/platformLogger'
import { supabase } from '@/lib/supabase'
import { TauriEvent } from '@/lib/tauri-events'

export const HEARTBEAT_TICK_MS = 5 * 60_000
export const ACTIVE_EMIT_EVERY_MS = 5 * 60_000
export const IDLE_EMIT_EVERY_MS = 15 * 60_000
/** Jitter del interval: un tick a los 4:59.9 no debe saltarse. */
export const HEARTBEAT_TOLERANCE_MS = 5_000

/**
 * Razones que emite ESTE servicio. Rust tiene además `'native'`
 * (`logging/mem_sampler.rs`), que nunca pasa por aquí: se distingue en SQL por
 * `ctx.emitter = 'rust'`.
 */
export type HeartbeatReason = 'initial' | 'interval' | 'recording-start' | 'recording-stop'

/** Espejo de `MemSample` (Rust, logging/mem_sampler.rs). */
interface MemSample {
  app_rss_mb: number
  llama_rss_mb: number
  llama_procs: number
  webview_rss_mb: number
  webview_procs: number
  ffmpeg_procs: number
  sys_avail_mb: number
  sys_total_mb: number
  /** CPU del SISTEMA completo (0-100). */
  cpu_pct: number
  /** CPU del proceso maity-desktop, normalizado ×nb_cpus: 100 % = UN core. */
  proc_cpu_pct: number
}

/** Espejo de `SessionPeaks` (Rust). Ojo: el ciclo del coach los resetea. */
interface SessionPeaks {
  app_rss_peak_mb: number
  llama_rss_peak_mb: number
  webview_rss_peak_mb: number
  sys_avail_min_mb: number
  llama_procs_max: number
}

/** Espejo de `JornadaTelemetry` (Rust, scheduled_recording/status_snapshot.rs). */
export interface JornadaTelemetry {
  enabled: boolean
  configured_by_user: boolean
  loop_running: boolean
  scheduler_phase: string
  in_window: boolean
  skip: string | null
  rearm_cause: string | null
  rearm_until: string | null
  backoff: { code: string; consecutive: number; halted_for_day: boolean } | null
  settings_load: string
}

/** Espejo de `HealthSnapshot` (Rust, logging/commands.rs). */
interface HealthSnapshot {
  mem: MemSample | null
  /** null = fallback fresco pre-primer-tick del sampler (cpu_pct sale 0). */
  mem_sample_age_s: number | null
  peaks: SessionPeaks
  phase: string
  lag_seconds: number
  /** Contadores del puente Rust ERROR→telemetría (BridgeBudget de Rust). */
  err_budget: Record<string, unknown> | null
  /** Opcionales: tolera un Rust viejo en dev (sin estos campos aún). */
  idle_reason?: string | null
  jornada?: JornadaTelemetry | null
  /** Atraso de la cola del lote (snapshot del planner). Opcional: tolera un Rust viejo. Desde 0.2.64. */
  batch_queue?: BatchQueueStats | null
}

/** Espejo de `QueueStats` (Rust, database/repositories/batch_queue.rs). */
export interface BatchQueueStats {
  pending: number
  processing: number
  failed: number
  oldest_pending_age_s: number | null
}

/**
 * Normaliza `idle_reason`/`jornada` del snapshot: `undefined` (Rust viejo,
 * campos aún no agregados) se vuelve `null`, igual que su ausencia real.
 */
export function jornadaHeartbeatFields(snapshot: {
  idle_reason?: string | null
  jornada?: JornadaTelemetry | null
}): { idle_reason: string | null; jornada: JornadaTelemetry | null } {
  return {
    idle_reason: snapshot.idle_reason ?? null,
    jornada: snapshot.jornada ?? null,
  }
}

/** Payload completo de `transcription-lag-update` (worker.rs emite 6 campos). */
interface TranscriptionLagPayload {
  queue_depth: number
  lag_seconds: number
  chunks_per_second: number
  chunks_received: number
  chunks_processed: number
  chunks_dropped: number
}

/**
 * Decide si un tick de interval emite. Pura para tests. `phase` es la fase de
 * Rust (`idle|starting|recording|paused|stopping`): todo lo que no es idle
 * cuenta como activo.
 */
export function shouldEmitHeartbeat(phase: string, msSinceLastEmit: number): boolean {
  const active = phase !== 'idle'
  const emitEvery = active ? ACTIVE_EMIT_EVERY_MS : IDLE_EMIT_EVERY_MS
  return msSinceLastEmit >= emitEvery - HEARTBEAT_TOLERANCE_MS
}

/** Espejo de `JornadaConfig` (Rust, scheduled_recording/status_snapshot.rs). Estático
 * (el horario configurado), a diferencia de `JornadaTelemetry` (dinámico, en el latido). */
export interface JornadaConfig {
  enabled: boolean
  configured_by_user: boolean
  windows: { days_of_week: number[]; start_time: string; end_time: string }[]
  windows_count: number
  auto_close_enabled: boolean
  auto_close_time: string
  hourly_rotation_enabled: boolean
  grace_period_minutes: number
}

/** Espejo de logging/commands.rs::DeviceProfile (Rust). */
interface DeviceProfile {
  cpu_cores: number
  gpu_type: string
  has_gpu_acceleration: boolean
  memory_gb: number
  performance_tier: string
  os: string
  os_version: string | null
  arch: string
  build_channel: string
  started_at_boot: boolean
  autostart_state: string
  /** RFC3339 UTC de cuándo Task Manager apagó el autostart (solo con
   * `autostart_state === 'disabledByUser'` en canal directo); null en cualquier otro caso. */
  autostart_disabled_at: string | null
  /** `startup_task` (MSIX) | `run_key` (directo, Windows) | `plugin` (otros SO). */
  autostart_mechanism: string
  /** Firma del MSIX (`store` | `developer` | …); null fuera de MSIX. */
  signature_kind: string | null
  /** Desde 0.2.62: fecha (rfc3339 UTC) en que se instaló o actualizó por última vez la
   * versión que corre; null en dev/macOS/Linux o si no se pudo leer. */
  package_installed_at: string | null
  /** Desde 0.2.62: `package` (MSIX) | `nsis_uninstall_key` (directo); null si no hay fecha. */
  package_installed_at_source: string | null
  /** `null` = el scheduler todavía no publicó nada en este proceso. */
  jornada?: JornadaConfig | null
  /** Inicio rápido de Windows (`HiberbootEnabled`); null fuera de Windows o si no
   * se pudo leer el registro. Desde 0.2.62 (fixes-pre-0262, F3). */
  hiberboot_enabled: boolean | null
  /** Núcleos físicos (`cpu_cores` son hilos lógicos); null si el SO no lo reporta. Desde 0.2.64. */
  physical_cores: number | null
}

/** Tope de re-emisiones de `device.profile` por proceso mientras `jornada` sea `null`
 * (el scheduler puede tardar en publicar su primera instantánea). */
export const DEVICE_PROFILE_MAX_EMITS = 3

/**
 * ¿Ya se puede fijar el latch de `device.profile` (no volver a emitirlo este proceso)?
 * Pura para tests. `true` cuando el perfil ya trae `jornada` (objeto), o cuando se
 * alcanzó el tope de emisiones sin que el scheduler lo haya publicado.
 */
export function shouldLatchDeviceProfile(
  profile: { jornada?: unknown | null },
  emits: number,
): boolean {
  return profile.jornada != null || emits >= DEVICE_PROFILE_MAX_EMITS
}

class HealthHeartbeatService {
  private active = false
  private intervalId: ReturnType<typeof setInterval> | null = null
  private subs: ReturnType<typeof createSubscriptionGroup> | null = null
  private lastLagPayload: TranscriptionLagPayload | null = null
  /** No se resetean en start(): un remount (StrictMode) no reinicia la sesión. */
  private startedAt = 0
  private lastEmitAt = 0
  private seq = 0
  /** Cache del perfil estático + latch de emisión (1× por sesión de proceso). */
  private deviceProfile: DeviceProfile | null = null
  private deviceProfileEmitted = false
  private deviceProfileEmits = 0

  async start(): Promise<void> {
    if (this.active) return
    this.active = true
    if (this.startedAt === 0) this.startedAt = Date.now()

    this.intervalId = setInterval(() => {
      void this.tick('interval')
    }, HEARTBEAT_TICK_MS)
    void this.tick('initial')

    // El grupo cubre la carrera start/stop: un listen() que resuelve despues de
    // stop() se libera solo, en vez de quedar vivo sin dueño (#65).
    const subs = createSubscriptionGroup()
    this.subs = subs
    subs.on<TranscriptionLagPayload>(TauriEvent.TRANSCRIPTION_LAG_UPDATE, (event) => {
      this.lastLagPayload = event.payload
    })
    subs.on(TauriEvent.RECORDING_STARTED, () => {
      void this.tick('recording-start')
    })
    subs.on(TauriEvent.RECORDING_STOPPED, () => {
      void this.tick('recording-stop')
    })
  }

  stop(): void {
    this.active = false
    if (this.intervalId) {
      clearInterval(this.intervalId)
      this.intervalId = null
    }
    this.subs?.dispose()
    this.subs = null
    this.lastLagPayload = null
  }

  private async tick(reason: HeartbeatReason): Promise<void> {
    try {
      if (!this.active) return

      // Sin sesión no hay a quién atribuir el evento: return mudo, cero RPCs.
      const { data } = await supabase.auth.getSession()
      if (!data.session?.user) return

      const snapshot = await invoke<HealthSnapshot>('get_health_snapshot')
      if (!this.active) return

      // device.profile: los atributos ESTÁTICOS (gpu, RAM, os_version, arch,
      // canal) se emiten UNA vez por sesión, aquí — post-gate de sesión, así
      // el evento no se pierde en un 401 pre-login. Antes esos datos solo
      // viajaban en coach.session_summary: una usuaria que nunca abre el
      // coach era invisible para el análisis de hardware.
      if (!this.deviceProfileEmitted) {
        try {
          this.deviceProfile = await invoke<DeviceProfile>('get_device_profile')
          void platformLogger.log('device.profile', { ...this.deviceProfile })
          this.deviceProfileEmits += 1
          this.deviceProfileEmitted = shouldLatchDeviceProfile(this.deviceProfile, this.deviceProfileEmits)
        } catch {
          // Sin perfil no se bloquea el heartbeat; se reintenta al próximo tick.
        }
      }

      if (reason === 'interval' && !shouldEmitHeartbeat(snapshot.phase, Date.now() - this.lastEmitAt)) {
        return
      }

      this.lastEmitAt = Date.now()
      this.seq += 1
      const queue = this.lastLagPayload ? { ...this.lastLagPayload } : null
      if (reason === 'recording-stop') {
        // Emitimos con los valores finales de la cola y LUEGO limpiamos.
        this.lastLagPayload = null
      }

      void platformLogger.log('health.heartbeat', {
        reason,
        phase: snapshot.phase,
        // Estado DINÁMICO del scheduler de jornada (segunda excepción de
        // cardinalidad, documentada en TELEMETRIA.md) — no atributos
        // estáticos: el horario configurado va en `device.profile` (J7).
        ...jornadaHeartbeatFields(snapshot),
        uptime_s: Math.round((Date.now() - this.startedAt) / 1000),
        seq: this.seq,
        mem: snapshot.mem,
        mem_sample_age_s: snapshot.mem_sample_age_s,
        peaks: snapshot.peaks,
        lag_seconds: snapshot.lag_seconds,
        queue,
        // Atraso de la cola del lote (mismo snapshot que el latido nativo).
        batch_queue: snapshot.batch_queue ?? null,
        // Excepción deliberada de cardinalidad: tier viaja en CADA beat porque
        // es el slice-by más frecuente ("¿la fuga es solo en tier Low?"). Las
        // demás dimensiones estáticas viven SOLO en device.profile — que esta
        // excepción no sea la puerta de las otras ocho.
        performance_tier: this.deviceProfile?.performance_tier ?? null,
        // Lo que los limiters DESCARTAN (monótonos por sesión: en SQL, max()
        // por sesión y sumar). Sin esto un limiter agotado es indistinguible
        // de "no pasó nada".
        err_budget: {
          rust: snapshot.err_budget,
          webview: getErrorTelemetryStats(),
        },
      })
    } catch {
      // Fire-and-forget: un fallo de snapshot/red no debe tocar la app.
    }
  }
}

export const healthHeartbeatService = new HealthHeartbeatService()
