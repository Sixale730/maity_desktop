//! Despertar por evento de la burbuja en Windows (oct-2026).
//!
//! El servicio sondea cada 2 s; Wispr reacciona al instante porque escucha los
//! cambios de título. Este hilo registra un `SetWinEventHook` fuera de proceso
//! (`EVENT_OBJECT_NAMECHANGE` + `EVENT_OBJECT_SHOW`) y, si el título nuevo de una
//! ventana es de reunión (`classify_browser_title`), despierta el loop del
//! servicio con `service::wake()`.
//!
//! Es SOLO un acelerador: no decide nada. El tick que despierta vuelve a leer
//! la señal completa (ventanas + exe dueño + gates), así que un hook caído o un
//! evento perdido solo cuestan volver a la latencia del sondeo.

use log::{info, warn};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowTextW, TranslateMessage, CHILDID_SELF,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, MSG, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

use super::classify::classify_browser_title;

/// Arranca el hilo del hook. Lo llama `service::spawn` (idempotente allí).
pub fn spawn() {
    let res = std::thread::Builder::new()
        .name("meeting-bubble-title-hook".into())
        .spawn(run);
    if let Err(e) = res {
        warn!("meeting_bubble: no se pudo crear el hilo del hook de títulos: {}", e);
    }
}

fn run() {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let mut hooked = 0;
    for event in [EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW] {
        // SAFETY: callback `extern "system"` con la firma de WINEVENTPROC; fuera
        // de proceso no hace falta HMODULE. Los hooks viven lo que vive el hilo
        // (la app entera) y Windows los suelta al terminar el proceso.
        let h: HWINEVENTHOOK = unsafe {
            SetWinEventHook(event, event, HMODULE::default(), Some(on_event), 0, 0, flags)
        };
        if h.is_invalid() {
            warn!("meeting_bubble: SetWinEventHook({:#x}) falló; queda el sondeo", event);
        } else {
            hooked += 1;
        }
    }
    if hooked == 0 {
        return;
    }
    info!("meeting_bubble: hook de títulos activo ({} eventos)", hooked);

    // Los eventos fuera de proceso llegan mientras este hilo bombea mensajes.
    let mut msg = MSG::default();
    // SAFETY: `msg` es local y vive durante cada llamada.
    while unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Filtro barato antes de leer nada: solo la ventana en sí, no sus hijos.
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.0.is_null() {
        return;
    }
    // Un panic no puede cruzar la frontera FFI.
    let _ = std::panic::catch_unwind(|| {
        let mut buf = [0u16; 512];
        // SAFETY: búfer propio; para ventanas de otro proceso GetWindowTextW
        // lee el título interno sin mandar WM_GETTEXT (no se cuelga).
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if n <= 0 {
            return;
        }
        let title = String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]);
        if classify_browser_title(&title).is_some() {
            super::service::wake().notify_one();
        }
    });
}
