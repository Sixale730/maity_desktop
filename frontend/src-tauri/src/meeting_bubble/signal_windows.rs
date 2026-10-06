//! Señal de Windows: app con el micrófono EN USO según el ConsentStore.
//!
//! `HKCU\...\CapabilityAccessManager\ConsentStore\microphone` es lo que enciende
//! el ícono del mic en la barra de tareas:
//! - subclaves directas = apps empaquetadas por Package Family Name
//!   (p. ej. `MSTeams_8wekyb3d8bbwe`);
//! - subclave `NonPackaged` = una subclave por ruta de exe con `\` -> `#`.
//!
//! En uso <=> `LastUsedTimeStop == 0 && LastUsedTimeStart != 0`. Una app que
//! murió con el mic abierto deja `Stop == 0` rancio, por eso cada candidato se
//! confirma contra la tabla de procesos (liveness). Esa regla aplica SOLO a las
//! apps de escritorio.
//!
//! Navegadores (enmienda 2026-10-06, como Wispr Flow): basta una ventana
//! top-level visible de un proceso navegador con título de reunión, USE O NO el
//! mic — así se detecta la sala de espera de Meet con el mic silenciado. Las
//! ventanas se enumeran en cada lectura (EnumWindows, unos pocos ms); la tabla
//! de procesos solo se lee si hay un candidato de mic o un título de reunión.
//!
//! La parte pura (todo menos `imp`) compila en cualquier plataforma bajo
//! `test`; la lectura real es `#[cfg(windows)]`.

use std::collections::HashMap;

use crate::meeting_bubble::classify::{
    classify_browser_exe, classify_browser_title, classify_windows_nonpackaged,
    classify_windows_packaged, is_self, Browser, MeetingApp, MicUser,
};
use crate::meeting_bubble::tracker::{Source, SourceKind};

/// Clave del ConsentStore del micrófono (bajo HKCU).
pub const CONSENT_STORE_MIC: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
/// Subclave que agrupa las apps no empaquetadas (Win32).
pub const NON_PACKAGED: &str = "NonPackaged";

/// Una subclave del ConsentStore con sus FILETIME (0 si el valor no existe).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentEntry {
    /// PFN (empaquetada) o ruta con `#` (NonPackaged).
    pub key: String,
    pub packaged: bool,
    pub start: u64,
    pub stop: u64,
}

/// App de la allow-list con el mic en uso, antes de confirmar que vive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub user: MicUser,
    pub key: String,
    pub packaged: bool,
}

/// Proceso vivo, con nombre y ruta de exe ya normalizados (minúsculas).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveProc {
    pub pid: u32,
    pub name: String,
    pub exe: Option<String>,
}

/// Ventana top-level visible con título.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub pid: u32,
    pub title: String,
}

/// En uso ahora: empezó y no ha terminado.
pub fn in_use(e: &ConsentEntry) -> bool {
    e.stop == 0 && e.start != 0
}

/// Entradas en uso que el clasificador acepta (Maity excluida).
pub fn candidates(entries: &[ConsentEntry]) -> Vec<Candidate> {
    entries
        .iter()
        .filter(|e| in_use(e) && !is_self(&e.key))
        .filter_map(|e| {
            let user = if e.packaged {
                classify_windows_packaged(&e.key)
            } else {
                classify_windows_nonpackaged(&e.key)
            }?;
            Some(Candidate {
                user,
                key: e.key.clone(),
                packaged: e.packaged,
            })
        })
        .collect()
}

/// Ruta de exe normalizada para comparar: sin prefijo `\\?\`, con `\` y en
/// minúsculas.
pub fn normalize_exe_path(path: &str) -> String {
    let p = path.trim();
    let p = p.strip_prefix(r"\\?\").unwrap_or(p);
    p.replace('/', "\\").to_lowercase()
}

/// Subclave de `NonPackaged` (`C:#Program Files#...#chrome.exe`) -> ruta
/// normalizada (`c:\program files\...\chrome.exe`).
pub fn nonpackaged_key_to_path(key: &str) -> String {
    normalize_exe_path(&key.replace('#', "\\"))
}

/// Nombres de proceso que prueban que una app EMPAQUETADA vive (su clave es
/// un PFN, no una ruta).
fn packaged_process_names(user: MicUser) -> &'static [&'static str] {
    match user {
        MicUser::App(MeetingApp::Teams) => &["ms-teams.exe"],
        MicUser::Browser(Browser::Arc) => &["arc.exe"],
        _ => &[],
    }
}

/// El candidato tiene un proceso vivo: ruta exacta (case-insensitive) para
/// `NonPackaged`, nombre de proceso conocido para empaquetadas.
pub fn is_alive(c: &Candidate, procs: &[LiveProc]) -> bool {
    if c.packaged {
        let names = packaged_process_names(c.user);
        procs.iter().any(|p| names.contains(&p.name.as_str()))
    } else {
        let path = nonpackaged_key_to_path(&c.key);
        procs.iter().any(|p| p.exe.as_deref() == Some(path.as_str()))
    }
}

/// Usuarios del mic vivos, sin duplicados, en el orden de los candidatos.
pub fn live_users(cands: &[Candidate], procs: &[LiveProc]) -> Vec<MicUser> {
    let mut out: Vec<MicUser> = Vec::new();
    for c in cands {
        if !out.contains(&c.user) && is_alive(c, procs) {
            out.push(c.user);
        }
    }
    out
}

fn push_unique(out: &mut Vec<Source>, app: MeetingApp, kind: SourceKind) {
    if !out.iter().any(|s| s.app == app) {
        out.push(Source { app, kind });
    }
}

/// Fuentes finales:
/// - escritorio: las apps vivas con el mic (`live`), tal cual;
/// - navegadores: una ventana visible cuyo proceso es un navegador de la
///   allow-list (`classify_browser_exe`) y cuyo título es de reunión. NO mira
///   `live`: un navegador cuenta aunque no use el mic (enmienda 2026-10-06).
///   El dueño se exige para que un Notepad titulado "Meet: abc-defg-hij" no
///   cuente.
pub fn resolve_sources(live: &[MicUser], procs: &[LiveProc], windows: &[WindowInfo]) -> Vec<Source> {
    let mut out = Vec::new();
    for u in live {
        if let MicUser::App(app) = u {
            push_unique(&mut out, *app, SourceKind::Desktop);
        }
    }
    let by_pid: HashMap<u32, &LiveProc> = procs.iter().map(|p| (p.pid, p)).collect();
    for w in windows {
        let Some(app) = classify_browser_title(&w.title) else { continue };
        let Some(p) = by_pid.get(&w.pid) else { continue };
        if classify_browser_exe(&p.name).is_some() {
            push_unique(&mut out, app, SourceKind::Browser);
        }
    }
    out
}

/// Composición pura. Las ventanas se leen siempre (son la señal de los
/// navegadores); la tabla de procesos solo si hay un candidato de escritorio
/// con el mic o una ventana con título de reunión. Las entradas de NAVEGADOR
/// del ConsentStore se ignoran: ya no deciden nada.
pub fn sources_from<P, W>(entries: &[ConsentEntry], read_procs: P, read_windows: W) -> Vec<Source>
where
    P: FnOnce() -> Vec<LiveProc>,
    W: FnOnce() -> Vec<WindowInfo>,
{
    let windows = read_windows();
    let has_meeting_title = windows.iter().any(|w| classify_browser_title(&w.title).is_some());
    let cands: Vec<Candidate> = candidates(entries)
        .into_iter()
        .filter(|c| matches!(c.user, MicUser::App(_)))
        .collect();
    if cands.is_empty() && !has_meeting_title {
        return Vec::new();
    }
    let procs = read_procs();
    let live = live_users(&cands, &procs);
    resolve_sources(&live, &procs, &windows)
}

/// Lectura real: registro + procesos + ventanas. Bloqueante.
#[cfg(windows)]
pub fn read_active_sources() -> Vec<Source> {
    let entries = imp::read_consent_entries();
    sources_from(&entries, imp::snapshot_processes, imp::enum_visible_windows)
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};

    use log::warn;
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::RegKey;

    use super::{normalize_exe_path, ConsentEntry, LiveProc, WindowInfo, CONSENT_STORE_MIC, NON_PACKAGED};

    /// El loop corre cada 2 s: un error de registro se registra UNA vez por
    /// proceso, no en cada lectura.
    static REG_WARNED: AtomicBool = AtomicBool::new(false);

    fn entry(key: &RegKey, name: String, packaged: bool) -> ConsentEntry {
        // Valor ausente (app que nunca usó el mic) o de otro tipo -> 0.
        let start = key.get_value::<u64, _>("LastUsedTimeStart").unwrap_or(0);
        let stop = key.get_value::<u64, _>("LastUsedTimeStop").unwrap_or(0);
        ConsentEntry {
            key: name,
            packaged,
            start,
            stop,
        }
    }

    pub(super) fn read_consent_entries() -> Vec<ConsentEntry> {
        let root = match RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(CONSENT_STORE_MIC, KEY_READ)
        {
            Ok(k) => k,
            Err(e) => {
                if !REG_WARNED.swap(true, Ordering::Relaxed) {
                    warn!("[meeting_bubble] no se pudo abrir el ConsentStore del micrófono: {e}");
                }
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        for name in root.enum_keys().filter_map(Result::ok) {
            if name.eq_ignore_ascii_case(NON_PACKAGED) {
                let Ok(np) = root.open_subkey_with_flags(&name, KEY_READ) else {
                    continue;
                };
                for sub in np.enum_keys().filter_map(Result::ok) {
                    if let Ok(k) = np.open_subkey_with_flags(&sub, KEY_READ) {
                        out.push(entry(&k, sub, false));
                    }
                }
            } else if let Ok(k) = root.open_subkey_with_flags(&name, KEY_READ) {
                out.push(entry(&k, name, true));
            }
        }
        out
    }

    /// Un solo `System` por proceso: con `with_exe(OnlyIfNotSet)` la ruta de
    /// cada proceso se pide una vez (GetModuleFileNameExW), no en cada tick.
    fn system() -> &'static Mutex<System> {
        static SYS: OnceLock<Mutex<System>> = OnceLock::new();
        SYS.get_or_init(|| Mutex::new(System::new()))
    }

    pub(super) fn snapshot_processes() -> Vec<LiveProc> {
        let mut sys = system().lock().unwrap_or_else(PoisonError::into_inner);
        // sysinfo 0.32.1: el constructor vacío es `new()` (`nothing()` es 0.33+).
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::new().with_exe(UpdateKind::OnlyIfNotSet),
        );
        sys.processes()
            .values()
            .map(|p| LiveProc {
                pid: p.pid().as_u32(),
                name: p.name().to_string_lossy().to_lowercase(),
                exe: p.exe().map(|e| normalize_exe_path(&e.to_string_lossy())),
            })
            .collect()
    }

    unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // Un panic no puede cruzar la frontera FFI: se atrapa y se sigue.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `lparam` es el `&mut Vec<WindowInfo>` que pasa
            // `enum_visible_windows`, vivo durante toda la llamada síncrona a
            // `EnumWindows`, y solo este callback lo toca mientras tanto.
            let out = unsafe { &mut *(lparam.0 as *mut Vec<WindowInfo>) };
            // SAFETY: `hwnd` lo entrega EnumWindows y es válido en el callback.
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return;
            }
            let mut buf = [0u16; 512];
            // SAFETY: `buf` es un búfer propio; GetWindowTextW escribe como
            // máximo `buf.len()` u16. Para ventanas de OTRO proceso no manda
            // WM_GETTEXT (lee el título interno), así que no se cuelga con una
            // app colgada.
            let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
            if n <= 0 {
                return;
            }
            let mut pid: u32 = 0;
            // SAFETY: `pid` es una variable local viva durante la llamada.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32)) };
            if pid == 0 {
                return;
            }
            let len = (n as usize).min(buf.len());
            out.push(WindowInfo {
                pid,
                title: String::from_utf16_lossy(&buf[..len]),
            });
        }));
        // Siempre continuar la enumeración.
        BOOL::from(true)
    }

    pub(super) fn enum_visible_windows() -> Vec<WindowInfo> {
        let mut found: Vec<WindowInfo> = Vec::new();
        // SAFETY: el callback solo escribe en `found`, que sobrevive a la
        // llamada síncrona; el puntero no se guarda en ningún otro lado.
        let res = unsafe {
            EnumWindows(
                Some(collect_window),
                LPARAM(&mut found as *mut Vec<WindowInfo> as isize),
            )
        };
        if let Err(e) = res {
            // Lo ya juntado sigue siendo válido; error raro, sin spam.
            log::debug!("[meeting_bubble] EnumWindows terminó con error: {e}");
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // Nombres REALES del ConsentStore (spec § Hechos, PC de Julio 2026-10-06).
    const CHROME_KEY: &str = "C:#Program Files#Google#Chrome#Application#chrome.exe";
    const CHROME_EXE: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    const EDGE_KEY: &str = "C:#Program Files (x86)#Microsoft#Edge#Application#msedge.exe";
    const EDGE_EXE: &str = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
    const WISPR_KEY: &str = "C:#Users#jagv1#AppData#Local#WisprFlow#app-1.5.1095#Wispr Flow.exe";
    const MAITY_DEV_KEY: &str = "C:#maity_desktop#target#debug#maity-desktop.exe";
    const MAITY_NSIS_KEY: &str = "C:#Users#jagv1#AppData#Local#Maity#maity-desktop.exe";
    const MAITY_PFN: &str = "Sixale.Maity_q5b9hqhck1xz0";
    const WHATSAPP_PFN: &str = "5319275A.WhatsAppDesktop_cv1g1gvanyjgm";
    const OUTLOOK_PFN: &str = "Microsoft.OutlookForWindows_8wekyb3d8bbwe";
    const TEAMS_PFN: &str = "MSTeams_8wekyb3d8bbwe";
    const ZOOM_KEY: &str = "C:#Users#jagv1#AppData#Roaming#Zoom#bin#Zoom.exe";
    const ZOOM_EXE: &str = r"C:\Users\jagv1\AppData\Roaming\Zoom\bin\Zoom.exe";

    const T: u64 = 134_000_000_000_000_000; // FILETIME plausible (2025)

    fn np(key: &str, start: u64, stop: u64) -> ConsentEntry {
        ConsentEntry { key: key.into(), packaged: false, start, stop }
    }
    fn pk(key: &str, start: u64, stop: u64) -> ConsentEntry {
        ConsentEntry { key: key.into(), packaged: true, start, stop }
    }
    fn proc_(pid: u32, exe: &str) -> LiveProc {
        let exe_n = normalize_exe_path(exe);
        let name = exe_n.rsplit('\\').next().unwrap_or("").to_string();
        LiveProc { pid, name, exe: Some(exe_n) }
    }
    fn win(pid: u32, title: &str) -> WindowInfo {
        WindowInfo { pid, title: title.into() }
    }
    fn users(c: &[Candidate]) -> Vec<MicUser> {
        c.iter().map(|c| c.user).collect()
    }

    // ── in_use / candidates ──────────────────────────────────────────────

    #[test]
    fn in_use_rule() {
        assert!(in_use(&np(CHROME_KEY, T, 0)));
        assert!(!in_use(&np(CHROME_KEY, T, T + 1)));
        assert!(!in_use(&np(CHROME_KEY, 0, 0))); // nunca usó el mic
        assert!(!in_use(&np(CHROME_KEY, 0, T)));
    }

    #[test]
    fn chrome_with_stop_set_is_not_candidate() {
        assert!(candidates(&[np(CHROME_KEY, T, T + 10)]).is_empty());
    }

    #[test]
    fn chrome_with_stop_zero_is_candidate() {
        let c = candidates(&[np(CHROME_KEY, T, 0)]);
        assert_eq!(users(&c), vec![MicUser::Browser(Browser::Chrome)]);
        assert_eq!(c[0].key, CHROME_KEY);
        assert!(!c[0].packaged);
    }

    #[test]
    fn start_zero_is_not_candidate() {
        assert!(candidates(&[np(CHROME_KEY, 0, 0), np(ZOOM_KEY, 0, 0)]).is_empty());
    }

    #[test]
    fn maity_in_use_is_never_candidate() {
        let entries = [
            np(MAITY_DEV_KEY, T, 0),
            np(MAITY_NSIS_KEY, T, 0),
            np("C:#maity_burbuja#target#debug#maity-desktop.exe", T, 0),
            pk(MAITY_PFN, T, 0),
        ];
        assert!(candidates(&entries).is_empty());
    }

    #[test]
    fn whatsapp_outlook_and_wispr_are_not_candidates() {
        let entries = [pk(WHATSAPP_PFN, T, 0), pk(OUTLOOK_PFN, T, 0), np(WISPR_KEY, T, 0)];
        assert!(candidates(&entries).is_empty());
    }

    #[test]
    fn packaged_teams_in_use_is_candidate() {
        let c = candidates(&[pk(TEAMS_PFN, T, 0)]);
        assert_eq!(users(&c), vec![MicUser::App(MeetingApp::Teams)]);
        assert!(c[0].packaged);
    }

    #[test]
    fn packaged_flag_routes_classifier() {
        // Un PFN de Teams marcado como NonPackaged no es una ruta de exe válida.
        assert!(candidates(&[np(TEAMS_PFN, T, 0)]).is_empty());
        // Una ruta de chrome marcada como empaquetada no es un PFN conocido.
        assert!(candidates(&[pk(CHROME_KEY, T, 0)]).is_empty());
    }

    // ── rutas ────────────────────────────────────────────────────────────

    #[test]
    fn key_to_path_and_normalization() {
        assert_eq!(nonpackaged_key_to_path(CHROME_KEY), normalize_exe_path(CHROME_EXE));
        assert_eq!(
            nonpackaged_key_to_path(CHROME_KEY),
            r"c:\program files\google\chrome\application\chrome.exe"
        );
        assert_eq!(normalize_exe_path(r"\\?\C:\Program Files\X\a.exe"), r"c:\program files\x\a.exe");
        assert_eq!(normalize_exe_path("C:/X/A.EXE"), r"c:\x\a.exe");
    }

    // ── liveness ─────────────────────────────────────────────────────────

    #[test]
    fn nonpackaged_alive_by_exact_path_case_insensitive() {
        let c = &candidates(&[np(ZOOM_KEY, T, 0)])[0];
        assert!(is_alive(c, &[proc_(10, &ZOOM_EXE.to_uppercase())]));
        // Mismo nombre, otra ruta: no es el que tiene el mic.
        assert!(!is_alive(c, &[proc_(10, r"D:\Other\Zoom.exe")]));
    }

    #[test]
    fn stale_stop_zero_with_dead_process_is_dropped() {
        let c = candidates(&[np(ZOOM_KEY, T, 0)]);
        assert!(live_users(&c, &[proc_(1, r"C:\Windows\explorer.exe")]).is_empty());
        assert!(live_users(&c, &[]).is_empty());
    }

    #[test]
    fn process_without_exe_does_not_prove_liveness() {
        let c = &candidates(&[np(ZOOM_KEY, T, 0)])[0];
        let p = LiveProc { pid: 3, name: "zoom.exe".into(), exe: None };
        assert!(!is_alive(c, &[p]));
    }

    #[test]
    fn packaged_teams_alive_by_process_name() {
        let c = &candidates(&[pk(TEAMS_PFN, T, 0)])[0];
        assert!(is_alive(c, &[proc_(7, r"C:\Program Files\WindowsApps\MSTeams_x\ms-teams.exe")]));
        assert!(!is_alive(c, &[proc_(7, r"C:\Program Files\Other\teams-helper.exe")]));
    }

    #[test]
    fn live_users_dedup_by_user() {
        let c = candidates(&[pk(TEAMS_PFN, T, 0), np("C:#Teams#ms-teams.exe", T, 0)]);
        let procs = [proc_(1, r"C:\Teams\ms-teams.exe")];
        assert_eq!(live_users(&c, &procs), vec![MicUser::App(MeetingApp::Teams)]);
    }

    // ── navegadores y títulos ────────────────────────────────────────────

    const OPERA_GX_EXE: &str = r"C:\Users\jagv1\AppData\Local\Programs\Opera GX\opera.exe";
    const BRAVE_EXE: &str = r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe";

    #[test]
    fn browser_counts_only_with_meeting_title() {
        let procs = [proc_(20, CHROME_EXE)];
        let src = resolve_sources(&[], &procs, &[win(20, "Gmail - Google Chrome"), win(20, "Meet - abc-defg-hij - Google Chrome")]);
        assert_eq!(src, vec![Source { app: MeetingApp::GoogleMeet, kind: SourceKind::Browser }]);
        assert!(resolve_sources(&[], &procs, &[win(20, "Gmail - Google Chrome")]).is_empty());
        assert!(resolve_sources(&[], &procs, &[]).is_empty());
    }

    #[test]
    fn meet_lobby_in_opera_without_mic_counts() {
        // Caso real 2026-10-06: sala de espera de Meet en Opera GX, mic
        // silenciado, NINGUNA entrada del ConsentStore en uso.
        let src = sources_from(
            &[np("C:#Users#jagv1#AppData#Local#Programs#Opera GX#opera.exe", T, T + 5)],
            || vec![proc_(15988, OPERA_GX_EXE)],
            || vec![win(15988, "Meet: fre-nnqe-mkr - Opera")],
        );
        assert_eq!(src, vec![Source { app: MeetingApp::GoogleMeet, kind: SourceKind::Browser }]);
    }

    #[test]
    fn meet_home_page_does_not_count() {
        let src = sources_from(&[], || vec![proc_(1, OPERA_GX_EXE)], || vec![win(1, "Google Meet - Opera")]);
        assert!(src.is_empty());
    }

    #[test]
    fn meeting_title_in_non_browser_process_does_not_count() {
        let procs = [proc_(30, r"C:\Windows\notepad.exe"), proc_(31, r"C:\Program Files\Zoom\bin\Zoom.exe")];
        let windows = [
            win(30, "Meet: abc-defg-hij - Notepad"),
            win(31, "Zoom Meeting"),
        ];
        assert!(resolve_sources(&[], &procs, &windows).is_empty());
        // Ventana de un PID desconocido.
        assert!(resolve_sources(&[], &procs, &[win(99, "Meet: abc-defg-hij")]).is_empty());
    }

    #[test]
    fn web_meetings_count_in_any_allowed_browser() {
        let procs = [proc_(40, EDGE_EXE), proc_(41, BRAVE_EXE)];
        let src = resolve_sources(
            &[],
            &procs,
            &[
                win(40, "Zoom Meeting - Microsoft Edge"),
                win(41, "Standup | Microsoft Teams - Brave"),
            ],
        );
        assert_eq!(
            src,
            vec![
                Source { app: MeetingApp::ZoomWeb, kind: SourceKind::Browser },
                Source { app: MeetingApp::TeamsWeb, kind: SourceKind::Browser },
            ]
        );
    }

    #[test]
    fn browser_mic_entry_alone_does_not_count() {
        // Chrome con el mic abierto pero sin título de reunión (p. ej. un
        // dictado web): ya no es fuente, y ni siquiera se lee la tabla.
        let procs_called = Cell::new(false);
        let src = sources_from(
            &[np(CHROME_KEY, T, 0), np(EDGE_KEY, T, 0)],
            || {
                procs_called.set(true);
                vec![proc_(20, CHROME_EXE)]
            },
            || vec![win(20, "Gmail - Google Chrome")],
        );
        assert!(src.is_empty());
        assert!(!procs_called.get());
    }

    #[test]
    fn desktop_first_and_dedup_by_app() {
        let live = [MicUser::App(MeetingApp::Zoom)];
        let procs = [proc_(20, CHROME_EXE)];
        let windows = [win(20, "Meet: abc-defg-hij - Google Chrome"), win(20, "Meet: xyz-wxyz-xyz - Google Chrome")];
        assert_eq!(
            resolve_sources(&live, &procs, &windows),
            vec![
                Source { app: MeetingApp::Zoom, kind: SourceKind::Desktop },
                Source { app: MeetingApp::GoogleMeet, kind: SourceKind::Browser },
            ]
        );
    }

    // ── composición perezosa ─────────────────────────────────────────────

    #[test]
    fn nothing_relevant_skips_process_table() {
        let procs_called = Cell::new(false);
        let wins_called = Cell::new(false);
        let entries = [np(CHROME_KEY, T, T + 1), pk(WHATSAPP_PFN, T, 0), np(MAITY_DEV_KEY, T, 0)];
        let src = sources_from(
            &entries,
            || {
                procs_called.set(true);
                Vec::new()
            },
            || {
                wins_called.set(true);
                vec![win(1, "Gmail - Google Chrome")]
            },
        );
        assert!(src.is_empty());
        // Las ventanas son la señal de los navegadores: se leen siempre.
        assert!(wins_called.get());
        assert!(!procs_called.get());
    }

    #[test]
    fn desktop_only() {
        let src = sources_from(&[np(ZOOM_KEY, T, 0)], || vec![proc_(5, ZOOM_EXE)], Vec::new);
        assert_eq!(src, vec![Source { app: MeetingApp::Zoom, kind: SourceKind::Desktop }]);
    }

    #[test]
    fn dead_desktop_app_is_dropped() {
        let src = sources_from(&[np(ZOOM_KEY, T, 0)], || vec![proc_(5, r"C:\Windows\explorer.exe")], Vec::new);
        assert!(src.is_empty());
    }

    #[test]
    fn desktop_with_mic_and_browser_title_both_count() {
        let src = sources_from(
            &[pk(TEAMS_PFN, T, 0)],
            || vec![proc_(20, CHROME_EXE), proc_(21, r"C:\WindowsApps\MSTeams\ms-teams.exe")],
            || vec![win(20, "Reuni\u{00f3}n de Zoom - Google Chrome")],
        );
        assert_eq!(
            src,
            vec![
                Source { app: MeetingApp::Teams, kind: SourceKind::Desktop },
                Source { app: MeetingApp::ZoomWeb, kind: SourceKind::Browser },
            ]
        );
    }
}
