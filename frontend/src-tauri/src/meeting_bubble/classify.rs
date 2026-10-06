//! Clasificador puro (sin E/S) de apps de reunión.
//!
//! Allow-list: solo lo que está aquí cuenta; cualquier otra app con el mic se
//! ignora. Exes por nombre de archivo EXACTO y bundle ids por prefijo con punto
//! (nunca `contains`).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum MeetingApp {
    Zoom,
    Teams,
    Webex,
    Slack,
    GoogleMeet,
    ZoomWeb,
    TeamsWeb,
}

impl MeetingApp {
    pub fn label(&self) -> &'static str {
        match self {
            MeetingApp::Zoom => "Zoom",
            MeetingApp::Teams => "Microsoft Teams",
            MeetingApp::Webex => "Webex",
            MeetingApp::Slack => "Slack",
            MeetingApp::GoogleMeet => "Google Meet",
            MeetingApp::ZoomWeb => "Zoom (web)",
            MeetingApp::TeamsWeb => "Teams (web)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Browser {
    Chrome,
    Edge,
}

/// Lo que devuelve el clasificador antes de mirar títulos de ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MicUser {
    App(MeetingApp),
    Browser(Browser),
}

const SELF_EXE: &str = "maity-desktop.exe";
const SELF_PFN: &str = "sixale.maity_q5b9hqhck1xz0";
const SELF_BUNDLE_PREFIX: &str = "com.maity.ai";
const TEAMS_PFN: &str = "msteams_8wekyb3d8bbwe";

/// Nombre de archivo tras el último `#`, `\` o `/`.
fn file_name(id: &str) -> &str {
    id.rsplit(['#', '\\', '/']).next().unwrap_or(id)
}

/// Maity misma (cualquier ruta del exe, su PFN o su bundle id).
pub fn is_self(id: &str) -> bool {
    let lower = id.trim().to_lowercase();
    file_name(&lower) == SELF_EXE || lower == SELF_PFN || lower.starts_with(SELF_BUNDLE_PREFIX)
}

/// `key_name` es la subclave de `NonPackaged` (ruta con `\` -> `#`).
pub fn classify_windows_nonpackaged(key_name: &str) -> Option<MicUser> {
    if is_self(key_name) {
        return None;
    }
    let name = file_name(key_name).to_lowercase();
    match name.as_str() {
        "zoom.exe" => Some(MicUser::App(MeetingApp::Zoom)),
        "teams.exe" | "ms-teams.exe" | "msteams.exe" => Some(MicUser::App(MeetingApp::Teams)),
        "webex.exe" | "webexmta.exe" | "ciscowebexstart.exe" | "atmgr.exe"
        | "ciscocollabhost.exe" => Some(MicUser::App(MeetingApp::Webex)),
        "slack.exe" => Some(MicUser::App(MeetingApp::Slack)),
        "chrome.exe" => Some(MicUser::Browser(Browser::Chrome)),
        "msedge.exe" => Some(MicUser::Browser(Browser::Edge)),
        _ => None,
    }
}

/// PFN de una app empaquetada (subclave directa del ConsentStore).
pub fn classify_windows_packaged(pfn: &str) -> Option<MicUser> {
    if is_self(pfn) {
        return None;
    }
    if pfn.trim().to_lowercase() == TEAMS_PFN {
        Some(MicUser::App(MeetingApp::Teams))
    } else {
        None
    }
}

/// `id` igual al prefijo o `prefix` + `.` + algo (nunca `contains`).
fn bundle_matches(id: &str, prefix: &str) -> bool {
    id == prefix
        || (id.len() > prefix.len()
            && id.starts_with(prefix)
            && id.as_bytes()[prefix.len()] == b'.')
}

pub fn classify_macos_bundle(bundle_id: &str) -> Option<MicUser> {
    if is_self(bundle_id) {
        return None;
    }
    let id = bundle_id.trim();
    let m = |p: &str| bundle_matches(id, p);
    if m("us.zoom.xos") {
        Some(MicUser::App(MeetingApp::Zoom))
    } else if m("com.microsoft.teams") || m("com.microsoft.teams2") {
        Some(MicUser::App(MeetingApp::Teams))
    } else if m("com.cisco.webex") || m("com.webex") {
        Some(MicUser::App(MeetingApp::Webex))
    } else if m("com.tinyspeck.slackmacgap") {
        Some(MicUser::App(MeetingApp::Slack))
    } else if m("com.google.Chrome") {
        Some(MicUser::Browser(Browser::Chrome))
    } else if m("com.microsoft.edgemac") {
        Some(MicUser::Browser(Browser::Edge))
    } else {
        None
    }
}

/// Título completo de ventana de un navegador -> reunión web, si aplica.
pub fn classify_browser_title(title: &str) -> Option<MeetingApp> {
    let t = title.trim().to_lowercase();
    if t.starts_with("meet - ") || t.starts_with("meet \u{2013} ") || t.contains("google meet") {
        Some(MeetingApp::GoogleMeet)
    } else if t.contains("| microsoft teams") {
        Some(MeetingApp::TeamsWeb)
    } else if t.contains("zoom meeting")
        || t.contains("reuni\u{00f3}n de zoom")
        || t.contains("zoom workplace")
    {
        Some(MeetingApp::ZoomWeb)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(a: MeetingApp) -> Option<MicUser> {
        Some(MicUser::App(a))
    }
    fn br(b: Browser) -> Option<MicUser> {
        Some(MicUser::Browser(b))
    }

    #[test]
    fn labels() {
        assert_eq!(MeetingApp::Zoom.label(), "Zoom");
        assert_eq!(MeetingApp::Teams.label(), "Microsoft Teams");
        assert_eq!(MeetingApp::Webex.label(), "Webex");
        assert_eq!(MeetingApp::Slack.label(), "Slack");
        assert_eq!(MeetingApp::GoogleMeet.label(), "Google Meet");
        assert_eq!(MeetingApp::ZoomWeb.label(), "Zoom (web)");
        assert_eq!(MeetingApp::TeamsWeb.label(), "Teams (web)");
    }

    #[test]
    fn nonpackaged_desktop_apps() {
        assert_eq!(classify_windows_nonpackaged("C:#Program Files#Zoom#bin#Zoom.exe"), app(MeetingApp::Zoom));
        for exe in ["Teams.exe", "ms-teams.exe", "msteams.exe"] {
            assert_eq!(
                classify_windows_nonpackaged(&format!("C:#Users#x#AppData#Local#Microsoft#Teams#{exe}")),
                app(MeetingApp::Teams),
                "{exe}"
            );
        }
        for exe in ["webex.exe", "webexmta.exe", "ciscowebexstart.exe", "atmgr.exe", "ciscocollabhost.exe"] {
            assert_eq!(classify_windows_nonpackaged(&format!("C:#Webex#{exe}")), app(MeetingApp::Webex), "{exe}");
        }
        assert_eq!(classify_windows_nonpackaged("C:#Users#x#AppData#Local#slack#slack.exe"), app(MeetingApp::Slack));
    }

    #[test]
    fn nonpackaged_browsers() {
        assert_eq!(
            classify_windows_nonpackaged("C:#Program Files#Google#Chrome#Application#chrome.exe"),
            br(Browser::Chrome)
        );
        assert_eq!(
            classify_windows_nonpackaged("C:#Program Files (x86)#Microsoft#Edge#Application#msedge.exe"),
            br(Browser::Edge)
        );
    }

    #[test]
    fn nonpackaged_rejects_other_apps() {
        for k in [
            "C:#Users#jagv1#AppData#Local#WisprFlow#app-1.5.1095#Wispr Flow.exe",
            "C:#Program Files#obs-studio#bin#64bit#obs64.exe",
            "C:#Program Files#BraveSoftware#Brave-Browser#Application#brave.exe",
            "C:#Program Files#Opera#opera.exe",
            "C:#Users#x#AppData#Local#Programs#Microsoft VS Code#Code.exe",
        ] {
            assert_eq!(classify_windows_nonpackaged(k), None, "{k}");
        }
    }

    #[test]
    fn nonpackaged_exact_name_not_substring() {
        assert_eq!(classify_windows_nonpackaged("C:#x#zoomer.exe"), None);
        assert_eq!(classify_windows_nonpackaged("C:#zoom#notzoom.exe"), None);
        assert_eq!(classify_windows_nonpackaged("C:#zoom#helper.exe"), None);
    }

    #[test]
    fn nonpackaged_case_insensitive() {
        assert_eq!(classify_windows_nonpackaged("C:#Zoom#ZOOM.EXE"), app(MeetingApp::Zoom));
    }

    #[test]
    fn self_exclusion_any_path() {
        for k in [
            "C:#maity_desktop#target#debug#maity-desktop.exe",
            "C:#maity_burbuja#target#debug#maity-desktop.exe",
            "C:#Users#jagv1#AppData#Local#Maity#maity-desktop.exe",
            "C:#Program Files#WindowsApps#Sixale.Maity_1.0.0.0_x64__q5b9hqhck1xz0#maity-desktop.exe",
            "C:#X#MAITY-DESKTOP.EXE",
        ] {
            assert!(is_self(k), "{k}");
            assert_eq!(classify_windows_nonpackaged(k), None, "{k}");
        }
        assert!(is_self("Sixale.Maity_q5b9hqhck1xz0"));
        assert!(is_self("com.maity.ai"));
        assert!(!is_self("C:#Zoom#Zoom.exe"));
    }

    #[test]
    fn packaged_teams_only() {
        assert_eq!(classify_windows_packaged("MSTeams_8wekyb3d8bbwe"), app(MeetingApp::Teams));
        assert_eq!(classify_windows_packaged("msteams_8wekyb3d8bbwe"), app(MeetingApp::Teams));
    }

    #[test]
    fn packaged_rejects_others_and_self() {
        assert_eq!(classify_windows_packaged("5319275A.WhatsAppDesktop_cv1g1gvanyjgm"), None);
        assert_eq!(classify_windows_packaged("Microsoft.OutlookForWindows_8wekyb3d8bbwe"), None);
        assert_eq!(classify_windows_packaged("Sixale.Maity_q5b9hqhck1xz0"), None);
        assert_eq!(classify_windows_packaged("NotMSTeams_8wekyb3d8bbwe"), None);
    }

    #[test]
    fn macos_bundles_accepted() {
        assert_eq!(classify_macos_bundle("us.zoom.xos"), app(MeetingApp::Zoom));
        assert_eq!(classify_macos_bundle("com.microsoft.teams"), app(MeetingApp::Teams));
        assert_eq!(classify_macos_bundle("com.microsoft.teams2"), app(MeetingApp::Teams));
        assert_eq!(classify_macos_bundle("com.cisco.webex.meetings"), app(MeetingApp::Webex));
        assert_eq!(classify_macos_bundle("com.webex.meetingmanager"), app(MeetingApp::Webex));
        assert_eq!(classify_macos_bundle("com.tinyspeck.slackmacgap"), app(MeetingApp::Slack));
        assert_eq!(classify_macos_bundle("com.google.Chrome"), br(Browser::Chrome));
        assert_eq!(classify_macos_bundle("com.google.Chrome.helper.Renderer"), br(Browser::Chrome));
        assert_eq!(classify_macos_bundle("com.microsoft.edgemac"), br(Browser::Edge));
    }

    #[test]
    fn macos_bundles_rejected() {
        assert_eq!(classify_macos_bundle("com.zoomer.app"), None);
        assert_eq!(classify_macos_bundle("com.microsoft.teamsfoo"), None);
        assert_eq!(classify_macos_bundle("com.apple.Safari"), None);
        assert_eq!(classify_macos_bundle("net.whatsapp.WhatsApp"), None);
        assert_eq!(classify_macos_bundle("com.maity.ai"), None);
        assert_eq!(classify_macos_bundle("com.maity.ai.helper"), None);
        assert_eq!(classify_macos_bundle(""), None);
    }

    #[test]
    fn browser_titles_meet() {
        assert_eq!(classify_browser_title("Meet - abc-defg-hij - Google Chrome"), Some(MeetingApp::GoogleMeet));
        assert_eq!(classify_browser_title("Meet \u{2013} abc-defg-hij - Google Chrome"), Some(MeetingApp::GoogleMeet));
        assert_eq!(classify_browser_title("Google Meet - Microsoft Edge"), Some(MeetingApp::GoogleMeet));
        assert_eq!(classify_browser_title("MEET - abc"), Some(MeetingApp::GoogleMeet));
    }

    #[test]
    fn browser_titles_teams_and_zoom() {
        assert_eq!(classify_browser_title("Standup | Microsoft Teams - Google Chrome"), Some(MeetingApp::TeamsWeb));
        assert_eq!(classify_browser_title("Zoom Meeting - Google Chrome"), Some(MeetingApp::ZoomWeb));
        assert_eq!(classify_browser_title("Reuni\u{00f3}n de Zoom - Microsoft Edge"), Some(MeetingApp::ZoomWeb));
        assert_eq!(classify_browser_title("Zoom Workplace - Google Chrome"), Some(MeetingApp::ZoomWeb));
        assert_eq!(classify_browser_title("REUNI\u{00d3}N DE ZOOM"), Some(MeetingApp::ZoomWeb));
    }

    #[test]
    fn browser_titles_rejected() {
        assert_eq!(classify_browser_title("Gmail - Google Chrome"), None);
        assert_eq!(classify_browser_title("meet the team - Google Docs - Google Chrome"), None);
        assert_eq!(classify_browser_title(""), None);
        assert_eq!(classify_browser_title("YouTube - Google Chrome"), None);
    }
}
