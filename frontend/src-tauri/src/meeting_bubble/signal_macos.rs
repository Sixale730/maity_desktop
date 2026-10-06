//! Señal de macOS: app con el micrófono EN USO según los process objects de
//! CoreAudio (macOS >= 14).
//!
//! `ca::System::processes()` lista los clientes de audio conectados al HAL;
//! de cada uno se mira `is_running_input()` (hay un stream de ENTRADA activo,
//! no "proceso abierto") y su `bundle_id()`, que se clasifica con la
//! allow-list de `classify::classify_macos_bundle` (Maity excluida ahí mismo).
//!
//! En macOS 12-13 la propiedad no existe y `processes()` devuelve `Err`: eso es
//! "sin detección" (lista vacía) y se registra UNA vez por proceso, nunca en
//! cada lectura del loop de 2 s. No hay fallback heurístico: sería volver a
//! los falsos positivos del detector viejo.
//!
//! Navegadores (enmienda 2026-10-06, como Wispr Flow): cuentan por TÍTULO de
//! ventana, usen o no el mic — así se detecta la sala de espera de Meet con el
//! mic silenciado. Basta una ventana cuyo DUEÑO (bundle id vía
//! `NSRunningApplication`) sea un navegador de la allow-list y cuyo título sea
//! de reunión. Los títulos salen de `CGWindowListCopyWindowInfo`
//! (`kCGWindowName`); sin permiso de Grabación de pantalla llegan vacíos y eso
//! cuenta como "no es reunión". Las ventanas se leen en cada lectura; las apps
//! de escritorio siguen por mic (`is_running_input`).
//!
//! La parte pura (todo menos `imp`) compila en cualquier plataforma bajo
//! `test`; la lectura real es `#[cfg(target_os = "macos")]`.

use crate::meeting_bubble::classify::{
    classify_browser_title, classify_macos_bundle, MeetingApp, MicUser,
};
use crate::meeting_bubble::tracker::{Source, SourceKind};

/// Ventana normal (capa 0) con título no vacío y el bundle id de su dueño.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub owner_bundle: String,
    pub title: String,
}

/// Usuarios del mic de la allow-list, sin duplicados, en orden de aparición.
/// `bundle_ids` son los de los process objects con entrada activa.
pub fn mic_users(bundle_ids: &[String]) -> Vec<MicUser> {
    let mut out: Vec<MicUser> = Vec::new();
    for id in bundle_ids {
        if let Some(u) = classify_macos_bundle(id) {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

fn push_unique(out: &mut Vec<Source>, app: MeetingApp, kind: SourceKind) {
    if !out.iter().any(|s| s.app == app) {
        out.push(Source { app, kind });
    }
}

/// Fuentes finales: apps de escritorio con el mic tal cual; un navegador si
/// una ventana CUYO DUEÑO es un navegador de la allow-list tiene título de
/// reunión, aunque ese navegador no use el mic (enmienda 2026-10-06).
pub fn resolve_sources(users: &[MicUser], windows: &[WindowInfo]) -> Vec<Source> {
    let mut out = Vec::new();
    for u in users {
        if let MicUser::App(app) = u {
            push_unique(&mut out, *app, SourceKind::Desktop);
        }
    }
    for w in windows {
        if w.title.trim().is_empty() {
            // Sin permiso de Grabación de pantalla: no es reunión.
            continue;
        }
        if !matches!(classify_macos_bundle(&w.owner_bundle), Some(MicUser::Browser(_))) {
            continue;
        }
        if let Some(app) = classify_browser_title(&w.title) {
            push_unique(&mut out, app, SourceKind::Browser);
        }
    }
    out
}

/// Composición pura: las ventanas (señal de los navegadores) se leen siempre;
/// los navegadores con el mic ya no deciden nada.
pub fn sources_from<W>(bundle_ids: &[String], read_windows: W) -> Vec<Source>
where
    W: FnOnce() -> Vec<WindowInfo>,
{
    let users = mic_users(bundle_ids);
    let windows = read_windows();
    resolve_sources(&users, &windows)
}

/// Lectura real: CoreAudio + (si aplica) lista de ventanas. Bloqueante.
/// Corre dentro de un autorelease pool: el loop la llama cada 2 s desde un
/// hilo de `spawn_blocking`, que no tiene pool propio.
#[cfg(target_os = "macos")]
pub fn read_active_sources() -> Vec<Source> {
    cidre::objc::ar_pool(|| {
        let ids = imp::mic_bundle_ids();
        sources_from(&ids, imp::browser_windows)
    })
}

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    use cidre::{cf, core_audio as ca, ns};
    use core_graphics::window::{
        copy_window_info, kCGNullWindowID, kCGWindowLayer, kCGWindowListExcludeDesktopElements,
        kCGWindowName, kCGWindowOwnerPID,
    };
    use log::info;

    use super::WindowInfo;

    /// `processes()` falla en macOS < 14: se registra UNA vez por proceso.
    static PROCS_WARNED: AtomicBool = AtomicBool::new(false);

    /// Bundle ids de los process objects con un stream de entrada activo.
    pub(super) fn mic_bundle_ids() -> Vec<String> {
        let procs = match ca::System::processes() {
            Ok(p) => p,
            Err(e) => {
                if !PROCS_WARNED.swap(true, Ordering::Relaxed) {
                    info!(
                        "[meeting_bubble] CoreAudio sin process objects (¿macOS < 14?): {e:?}; burbuja sin detección"
                    );
                }
                return Vec::new();
            }
        };
        procs
            .iter()
            .filter(|p| p.is_running_input().unwrap_or(false))
            .filter_map(|p| p.bundle_id().ok().map(|s| s.to_string()))
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// `&cf::Type` de un puntero CF prestado (nulo -> `None`). En cidre la
    /// dirección de la referencia ES el `CFTypeRef`.
    fn as_type<'a>(ptr: *const c_void) -> Option<&'a cf::Type> {
        if ptr.is_null() {
            None
        } else {
            Some(unsafe { &*(ptr as *const cf::Type) })
        }
    }

    fn as_i64(t: &cf::Type) -> Option<i64> {
        if t.get_type_id() != cf::Number::type_id() {
            return None;
        }
        let n: &cf::Number = unsafe { &*(t as *const cf::Type as *const cf::Number) };
        n.to_i64()
    }

    fn as_string(t: &cf::Type) -> Option<String> {
        if t.get_type_id() != cf::String::type_id() {
            return None;
        }
        let s: &cf::String = unsafe { &*(t as *const cf::Type as *const cf::String) };
        Some(s.to_string())
    }

    /// Valor de `dict[key]` (ambos punteros CF prestados de la lista).
    fn dict_value<'a>(dict: &'a cf::Dictionary, key: *const c_void) -> Option<&'a cf::Type> {
        let v = unsafe { dict.raw_value(key) }?;
        as_type(v.as_ptr() as *const c_void)
    }

    fn bundle_of_pid(pid: i32, cache: &mut HashMap<i32, Option<String>>) -> Option<String> {
        cache
            .entry(pid)
            .or_insert_with(|| {
                ns::RunningApp::with_pid(pid)
                    .and_then(|app| app.bundle_id())
                    .map(|s| s.to_string())
            })
            .clone()
    }

    /// Ventanas normales (capa 0) con título, incluidas las minimizadas o en
    /// otro Space (sin `OnScreenOnly`, igual que `IsWindowVisible` en Windows).
    pub(super) fn browser_windows() -> Vec<WindowInfo> {
        let Some(list) = copy_window_info(kCGWindowListExcludeDesktopElements, kCGNullWindowID)
        else {
            return Vec::new();
        };
        let (key_pid, key_name, key_layer) = unsafe {
            (
                kCGWindowOwnerPID as *const c_void,
                kCGWindowName as *const c_void,
                kCGWindowLayer as *const c_void,
            )
        };
        let mut cache: HashMap<i32, Option<String>> = HashMap::new();
        let mut out = Vec::new();
        for ptr in list.get_all_values() {
            let Some(t) = as_type(ptr) else { continue };
            if t.get_type_id() != cf::Dictionary::type_id() {
                continue;
            }
            let dict: &cf::Dictionary = unsafe { &*(t as *const cf::Type as *const cf::Dictionary) };
            if dict_value(dict, key_layer).and_then(as_i64) != Some(0) {
                continue;
            }
            // Sin permiso de Grabación de pantalla, kCGWindowName no viene.
            let Some(title) = dict_value(dict, key_name).and_then(as_string) else {
                continue;
            };
            if title.trim().is_empty() {
                continue;
            }
            let Some(pid) = dict_value(dict, key_pid)
                .and_then(as_i64)
                .and_then(|v| i32::try_from(v).ok())
            else {
                continue;
            };
            let Some(owner_bundle) = bundle_of_pid(pid, &mut cache) else {
                continue;
            };
            out.push(WindowInfo {
                owner_bundle,
                title,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting_bubble::classify::Browser;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn win(owner: &str, title: &str) -> WindowInfo {
        WindowInfo {
            owner_bundle: owner.to_string(),
            title: title.to_string(),
        }
    }

    fn src(app: MeetingApp, kind: SourceKind) -> Source {
        Source { app, kind }
    }

    #[test]
    fn desktop_app_with_mic_is_source() {
        let out = sources_from(&ids(&["us.zoom.xos"]), Vec::new);
        assert_eq!(out, vec![src(MeetingApp::Zoom, SourceKind::Desktop)]);
    }

    #[test]
    fn non_allowlisted_and_self_are_ignored() {
        let out = sources_from(
            &ids(&["net.whatsapp.WhatsApp", "com.obsproject.obs-studio", "com.maity.ai", "com.apple.Safari"]),
            Vec::new,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn duplicate_bundles_collapse() {
        let out = sources_from(
            &ids(&["com.microsoft.teams2", "com.microsoft.teams2", "com.microsoft.teams"]),
            Vec::new,
        );
        assert_eq!(out, vec![src(MeetingApp::Teams, SourceKind::Desktop)]);
    }

    #[test]
    fn browser_helper_with_meet_window_of_owner_counts() {
        // El mic lo abre el helper; la ventana es del proceso principal.
        let out = sources_from(&ids(&["com.google.Chrome.helper"]), || {
            vec![
                win("com.google.Chrome", "Gmail - Google Chrome"),
                win("com.google.Chrome", "Meet - abc-defg-hij"),
            ]
        });
        assert_eq!(out, vec![src(MeetingApp::GoogleMeet, SourceKind::Browser)]);
    }

    #[test]
    fn meet_lobby_without_mic_counts() {
        // Sala de espera de Meet con el mic silenciado: ningún proceso con input.
        let out = sources_from(&[], || vec![win("com.operasoftware.OperaGX", "Meet: fre-nnqe-mkr")]);
        assert_eq!(out, vec![src(MeetingApp::GoogleMeet, SourceKind::Browser)]);
    }

    #[test]
    fn meet_home_page_is_not_meeting() {
        let out = sources_from(&[], || vec![win("com.google.Chrome", "Google Meet")]);
        assert!(out.is_empty());
    }

    #[test]
    fn browser_without_meeting_title_is_not_source() {
        let out = sources_from(&ids(&["com.google.Chrome"]), || {
            vec![win("com.google.Chrome", "YouTube"), win("com.google.Chrome", "meet the team - Docs")]
        });
        assert!(out.is_empty());
    }

    #[test]
    fn empty_title_without_permission_is_not_meeting() {
        let out = sources_from(&ids(&["com.microsoft.edgemac"]), || {
            vec![win("com.microsoft.edgemac", ""), win("com.microsoft.edgemac", "   ")]
        });
        assert!(out.is_empty());
    }

    #[test]
    fn meeting_window_of_any_allowed_browser_counts() {
        // Chrome con el mic, pero la reunión está en Edge: cuenta igual.
        let out = sources_from(&ids(&["com.google.Chrome"]), || {
            vec![win("com.microsoft.edgemac", "Standup | Microsoft Teams")]
        });
        assert_eq!(out, vec![src(MeetingApp::TeamsWeb, SourceKind::Browser)]);
    }

    #[test]
    fn meeting_window_of_non_allowlisted_owner_does_not_count() {
        let out = sources_from(&ids(&["com.google.Chrome"]), || {
            vec![
                win("com.apple.Safari", "Meet - abc-defg-hij"),
                win("com.apple.TextEdit", "Meet: abc-defg-hij"),
            ]
        });
        assert!(out.is_empty());
    }

    #[test]
    fn desktop_first_then_browser_without_duplicates() {
        let out = sources_from(&ids(&["com.google.Chrome", "us.zoom.xos"]), || {
            vec![
                win("com.google.Chrome", "Zoom Meeting"),
                win("com.google.Chrome", "Meet: abc-defg-hij"),
                win("com.google.Chrome", "Meet: xyz-wxyz-xyz"),
            ]
        });
        assert_eq!(
            out,
            vec![
                src(MeetingApp::Zoom, SourceKind::Desktop),
                src(MeetingApp::ZoomWeb, SourceKind::Browser),
                src(MeetingApp::GoogleMeet, SourceKind::Browser),
            ]
        );
    }

    #[test]
    fn mic_users_dedups_in_order() {
        assert_eq!(
            mic_users(&ids(&["com.google.Chrome.helper", "us.zoom.xos", "com.google.Chrome"])),
            vec![MicUser::Browser(Browser::Chrome), MicUser::App(MeetingApp::Zoom)]
        );
    }
}
