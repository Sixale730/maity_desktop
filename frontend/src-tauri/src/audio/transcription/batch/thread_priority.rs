// audio/transcription/batch/thread_priority.rs
//
// Prioridad del hilo que infiere un chunk del lote (hotfix 0.2.64, D4 / AC-18).
//
// Con la persona usando la PC (entrada de teclado/ratón hace < `AWAY_AFTER`, o
// sin dato de entrada), el hilo del blocking pool que corre la inferencia ONNX
// baja a `THREAD_PRIORITY_LOWEST` mientras dura el chunk: el planificador de
// Windows le da el CPU a lo que la persona tiene en primer plano y el lote
// avanza con lo que sobra. Con la persona ausente corre a prioridad normal
// (nadie compite y conviene terminar antes de que vuelva).
//
// Reglas (NO revertir):
// - La prioridad baja va POR HILO con guard RAII que restaura la previa en
//   `Drop`: el hilo es del blocking pool de tokio y se reusa para otras tareas.
// - Nunca `PROCESS_MODE_BACKGROUND_BEGIN` / `THREAD_MODE_BACKGROUND_BEGIN`:
//   además de bajar la prioridad de CPU recortan el working set y la prioridad
//   de E/S y de memoria (en una PC de 8 GB eso es paginar el modelo a disco).
// - Nunca bajar la clase de prioridad del PROCESO principal: arrastra la
//   captura de audio y la UI.

use std::time::Duration;

use super::presence::AWAY_AFTER;

/// Prioridad con la que corre la inferencia de UN chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkPriority {
    /// Persona presente (o sin dato): `THREAD_PRIORITY_LOWEST`.
    Lowest,
    /// Persona ausente (`input_idle ≥ AWAY_AFTER`): prioridad normal del hilo.
    Normal,
}

/// Pura. `Normal` solo si consta que la persona lleva al menos `AWAY_AFTER` sin
/// teclado/ratón (misma frontera que `presence::is_away`); `None` (no se pudo
/// leer, o fuera de Windows) cuenta como presente ⇒ `Lowest`.
pub(crate) fn chunk_priority(input_idle: Option<Duration>) -> ChunkPriority {
    match input_idle {
        Some(d) if d >= AWAY_AFTER => ChunkPriority::Normal,
        _ => ChunkPriority::Lowest,
    }
}

/// Guard RAII: baja el hilo ACTUAL a `THREAD_PRIORITY_LOWEST` y restaura la
/// prioridad previa al soltarse. Se crea dentro del closure de `spawn_blocking`
/// (el hilo que de verdad ejecuta el cómputo ONNX) y vive lo que dura el chunk.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) struct LowestPriorityGuard {
    prev: i32,
    /// `!Send`: el `Drop` restaura sobre `GetCurrentThread()`, así que el guard
    /// tiene que soltarse en el MISMO hilo que lo creó.
    _not_send: std::marker::PhantomData<*const ()>,
}

/// `THREAD_PRIORITY_ERROR_RETURN` (= `MAXLONG`): lo que devuelve
/// `GetThreadPriority` al fallar. El crate `windows` 0.58 no lo exporta.
#[cfg(target_os = "windows")]
const THREAD_PRIORITY_ERROR_RETURN: i32 = 0x7FFF_FFFF;

impl LowestPriorityGuard {
    /// Baja el hilo actual a Lowest. `None` si no se pudo leer la prioridad
    /// previa o fijar la nueva (el chunk sigue a la prioridad que tenga), y
    /// siempre `None` fuera de Windows.
    #[cfg(target_os = "windows")]
    pub(crate) fn enter() -> Option<Self> {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_LOWEST,
        };
        // SAFETY: `GetCurrentThread` devuelve un pseudo-handle constante del
        // hilo que llama: no se abre ni se cierra nada y no hay punteros.
        let current = unsafe { GetCurrentThread() };
        // SAFETY: lectura sobre el pseudo-handle del hilo actual; sin punteros
        // retenidos. Falla ⇒ THREAD_PRIORITY_ERROR_RETURN.
        let prev = unsafe { GetThreadPriority(current) };
        if prev == THREAD_PRIORITY_ERROR_RETURN {
            log::warn!("[batch] GetThreadPriority falló; el chunk corre a la prioridad actual");
            return None;
        }
        // SAFETY: sólo cambia la prioridad del hilo actual (pseudo-handle con
        // THREAD_SET_INFORMATION implícito); sin punteros retenidos.
        if let Err(e) = unsafe { SetThreadPriority(current, THREAD_PRIORITY_LOWEST) } {
            log::warn!("[batch] SetThreadPriority(LOWEST) falló: {}", e);
            return None;
        }
        Some(Self { prev, _not_send: std::marker::PhantomData })
    }

    #[cfg(not(target_os = "windows"))]
    pub(crate) fn enter() -> Option<Self> {
        None
    }
}

#[cfg(target_os = "windows")]
impl Drop for LowestPriorityGuard {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY,
        };
        // SAFETY: mismo pseudo-handle del hilo actual (el guard es `!Send`:
        // se suelta en el hilo que lo creó, dentro del closure); sin punteros.
        if let Err(e) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.prev)) } {
            log::warn!("[batch] no se pudo restaurar la prioridad del hilo ({}): {}", self.prev, e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabla de AC-18: sin dato ⇒ Lowest; presente ⇒ Lowest; justo en la
    /// frontera de ausencia y más allá ⇒ Normal.
    #[test]
    fn chunk_priority_tabla() {
        let casos: &[(Option<Duration>, ChunkPriority)] = &[
            (None, ChunkPriority::Lowest),
            (Some(Duration::ZERO), ChunkPriority::Lowest),
            (Some(Duration::from_secs(9 * 60)), ChunkPriority::Lowest),
            (Some(AWAY_AFTER - Duration::from_millis(1)), ChunkPriority::Lowest),
            (Some(Duration::from_secs(10 * 60)), ChunkPriority::Normal),
            (Some(Duration::from_secs(60 * 60)), ChunkPriority::Normal),
        ];
        for (idle, esperado) in casos {
            assert_eq!(chunk_priority(*idle), *esperado, "input_idle = {:?}", idle);
        }
    }

    /// El guard restaura la prioridad previa del hilo al soltarse (el hilo del
    /// blocking pool se reusa). Corre en un hilo propio para no tocar el del
    /// harness de tests.
    #[cfg(target_os = "windows")]
    #[test]
    fn guard_baja_y_restaura_en_drop() {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST,
        };
        std::thread::spawn(|| {
            // SAFETY: lecturas sobre el pseudo-handle del hilo actual.
            let antes = unsafe { GetThreadPriority(GetCurrentThread()) };
            {
                let g = LowestPriorityGuard::enter();
                assert!(g.is_some());
                let dentro = unsafe { GetThreadPriority(GetCurrentThread()) };
                assert_eq!(dentro, THREAD_PRIORITY_LOWEST.0);
            }
            let despues = unsafe { GetThreadPriority(GetCurrentThread()) };
            assert_eq!(despues, antes);
        })
        .join()
        .unwrap();
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn guard_es_none_fuera_de_windows() {
        assert!(LowestPriorityGuard::enter().is_none());
    }
}
