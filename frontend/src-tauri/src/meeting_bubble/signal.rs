//! Señal de la burbuja: qué apps de reunión usan el micrófono AHORA.
//!
//! Punto de entrada único `read_active_sources()`, que despacha por plataforma.
//! Es BLOQUEANTE (registro, tabla de procesos, `EnumWindows`, CoreAudio,
//! `CGWindowList`): el servicio lo llama dentro de `spawn_blocking`, nunca en
//! el runtime async.
//!
//! Los módulos de plataforma se declaran AQUÍ (con `#[path]`, porque este es
//! un archivo no-`mod.rs`) y no en `mod.rs`, para que cada señal viva junto a
//! su despacho. La parte pura de cada plataforma compila también en `test` en
//! todas las plataformas para que sus tests corran en cualquier máquina.

use super::tracker::Source;

#[cfg(any(windows, test))]
#[path = "signal_windows.rs"]
pub(crate) mod signal_windows;

#[cfg(any(target_os = "macos", test))]
#[path = "signal_macos.rs"]
pub(crate) mod signal_macos;

/// Fuentes activas (app de reunión con el mic en uso y proceso vivo).
/// Desktop primero, después navegadores; sin duplicados por app.
#[cfg(windows)]
pub fn read_active_sources() -> Vec<Source> {
    signal_windows::read_active_sources()
}

/// macOS >= 14: process objects de CoreAudio. En 12-13 devuelve vacío (sin
/// detección; se registra una vez).
#[cfg(target_os = "macos")]
pub fn read_active_sources() -> Vec<Source> {
    signal_macos::read_active_sources()
}

/// Plataformas sin señal implementada: sin detección (nunca heurísticas).
#[cfg(not(any(windows, target_os = "macos")))]
pub fn read_active_sources() -> Vec<Source> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smoke de la ruta real: en Windows/macOS lee la señal (y, si aplica, la
    /// tabla de procesos y las ventanas) sin panic; en otras plataformas, vacío.
    #[test]
    fn read_active_sources_does_not_panic() {
        let sources = read_active_sources();
        #[cfg(not(any(windows, target_os = "macos")))]
        assert!(sources.is_empty());
        // Sin duplicados por app, sea cual sea el estado real de la máquina.
        for (i, a) in sources.iter().enumerate() {
            assert!(sources[i + 1..].iter().all(|b| b.app != a.app));
        }
    }
}
