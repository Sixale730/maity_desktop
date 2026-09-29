//! Presupuesto de memoria del WebView2 de la main window mientras no se ve.
//!
//! La main pasa la jornada entera en la bandeja (X → `hide`) o minimizada
//! (autostart = `show()+minimize()`), y aun así su WebView2 retenía 270-410 MB
//! (`webview_rss_mb` de `health.heartbeat`, Dingler 09-2026: laptops de 8 GB con
//! ~700 MB libres, `system-memory-pressure` recurrente). WebView2 expone
//! `ICoreWebView2_19::MemoryUsageTargetLevel`: en `LOW` el runtime suelta caches
//! y compacta el renderer; el JS SIGUE corriendo (listeners de jornada, latido,
//! puente del Sidebar), sólo el siguiente pintado es algo más lento.
//!
//! Se decide en UN punto (`sync`): oculta o minimizada → `LOW`; visible →
//! `NORMAL`. Lo llaman el handler de eventos de la main (`Resized`/`Focused`,
//! que cubren minimizar, restaurar y los `show()+set_focus()` de tray, toast y
//! single-instance) y el cierre a bandeja justo después del `hide()` (ocultar
//! no emite evento propio). La transición se deduplica con un atómico: los
//! eventos llegan en ráfaga y cada llamada es un roundtrip COM.
//!
//! Runtime de WebView2 anterior a la interfaz `_19` (<1.0.2210): el `cast`
//! falla, se loguea una vez y queda en no-op. Fuera de Windows no hace nada.

use std::sync::atomic::{AtomicU8, Ordering};
use tauri::{Runtime, WebviewWindow};

const UNKNOWN: u8 = 0;
const NORMAL: u8 = 1;
const LOW: u8 = 2;

/// Último nivel aplicado a la main. `UNKNOWN` fuerza la primera aplicación.
static APPLIED: AtomicU8 = AtomicU8::new(UNKNOWN);

/// El runtime no tiene `ICoreWebView2_19`: se descubrió una vez, no se reintenta.
#[cfg(windows)]
static UNSUPPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Nivel que corresponde a la visibilidad actual. Pura para poder testearla.
fn target_level(visible: bool, minimized: bool) -> u8 {
    if !visible || minimized {
        LOW
    } else {
        NORMAL
    }
}

/// Reevalúa la visibilidad de `window` y aplica el nivel si cambió.
/// Debe llamarse desde el hilo principal (handlers de ventana, setup).
pub fn sync<R: Runtime>(window: &WebviewWindow<R>) {
    let visible = window.is_visible().unwrap_or(true);
    let minimized = window.is_minimized().unwrap_or(false);
    let level = target_level(visible, minimized);
    if APPLIED.swap(level, Ordering::SeqCst) == level {
        return;
    }
    log::info!(
        "[webview-mem] main {} → nivel de memoria {}",
        if level == LOW { "oculta/minimizada" } else { "visible" },
        if level == LOW { "low" } else { "normal" }
    );
    apply(window, level);
}

#[cfg(windows)]
fn apply<R: Runtime>(window: &WebviewWindow<R>, level: u8) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows_core::Interface;

    if UNSUPPORTED.load(Ordering::SeqCst) {
        return;
    }
    let result = window.with_webview(move |wv| {
        let target = if level == LOW {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // SAFETY: llamadas COM sobre el controller vivo de la ventana, en el
        // hilo de UI (with_webview despacha al event loop).
        let outcome = unsafe {
            wv.controller()
                .CoreWebView2()
                .and_then(|core| core.cast::<ICoreWebView2_19>())
                .and_then(|core19| core19.SetMemoryUsageTargetLevel(target))
        };
        if let Err(e) = outcome {
            // warn y no error: el runtime viejo es esperable y no debe comerse
            // plazas de app.error (rust_error_bridge solo puentea ERROR).
            UNSUPPORTED.store(true, Ordering::SeqCst);
            log::warn!("[webview-mem] no se pudo fijar MemoryUsageTargetLevel (queda en no-op): {}", e);
        }
    });
    if let Err(e) = result {
        log::warn!("[webview-mem] with_webview falló: {}", e);
    }
}

#[cfg(not(windows))]
fn apply<R: Runtime>(_window: &WebviewWindow<R>, _level: u8) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oculta_o_minimizada_es_low_y_visible_es_normal() {
        assert_eq!(target_level(true, false), NORMAL);
        assert_eq!(target_level(false, false), LOW);
        assert_eq!(target_level(true, true), LOW);
        assert_eq!(target_level(false, true), LOW);
    }
}
