//! Panics → outbox de telemetría (cierra el gap "panics a la nube" de
//! `docs/TELEMETRIA.md`).
//!
//! Un panic no puede escribir a SQLite async ni tocar la red — el proceso se
//! está muriendo. El hook escribe UNA línea JSON a un archivo con I/O síncrona
//! de std, y el SIGUIENTE arranque la importa al outbox (`app.error` con
//! `source: "rust-panic"`), donde la drenadora la sube.
//!
//! Reglas: el hook se ENCADENA con `panic::take_hook()` (el de main.rs sigue
//! mandando a tracing + Sentry — no pisarlo); y dentro del hook está PROHIBIDO
//! `tracing`/`log` (anti-reentrada, misma regla que el rust_error_bridge).

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager, Runtime};

static PANIC_FILE: OnceLock<PathBuf> = OnceLock::new();
/// Vive en `app_data_dir` (no en el local). `lifecycle::rotate_at_boot` lo LEE
/// (sin borrarlo) antes de `import_pending` para decidir `crash_panic` (#83).
pub(crate) const PANIC_FILE_NAME: &str = "telemetry-panics.jsonl";

/// Instante e hilo de un panic anotado por el hook (una línea del `.jsonl`).
/// Lo usa `lifecycle::summarize_prev`: solo un panic del hilo `main` tumba el
/// proceso (`panic = "unwind"`: los de tasks tokio se anotan pero no lo matan).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PanicTs {
    pub ts_ms: u64,
    pub thread: Option<String>,
}

/// Pura: una entrada por línea JSON válida con `ts_ms` numérico. Líneas
/// vacías, JSON roto o sin `ts_ms` se saltan. No toca el archivo.
pub(crate) fn parse_panic_ts(contents: &str) -> Vec<PanicTs> {
    contents
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|entry| {
            let ts_ms = entry.get("ts_ms").and_then(|v| v.as_u64())?;
            let thread = entry
                .get("thread")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Some(PanicTs { ts_ms, thread })
        })
        .collect()
}

/// Mensajes del runner de tao cuando `WM_ENDSESSION` llega con el handler del
/// event loop ocupado (o el loop ya destruido). Se comparan por prefijo.
const TAO_CLOSE_PANICS: [&str; 2] = [
    "either event handler is re-entrant",
    "cannot move state from Destroyed",
];

/// Pura. ¿Este pánico es el del runner de tao al cerrarse por un fin de sesión?
/// tao 0.35, al recibir `WM_ENDSESSION(TRUE)`, llama `loop_destroyed()` sin la
/// guarda de re-entrada de `send_event`: si Windows entrega el mensaje con el
/// hilo principal dentro del handler, hace panic mientras el proceso ya se está
/// cerrando (update de la Store 0.2.63 → 0.2.64, 2026-10-12). Exige las DOS
/// cosas —ubicación en el runner de tao y uno de sus mensajes— y `import_pending`
/// añade la tercera: que la salida anterior la pidiera Windows.
pub(crate) fn is_os_close_noise(location: &str, message: &str) -> bool {
    let location = location.replace('\\', "/");
    let in_tao_runner = location.contains("/tao-") && location.contains("/event_loop/runner.rs");
    in_tao_runner && TAO_CLOSE_PANICS.iter().any(|m| message.starts_with(m))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Instala el hook (idempotente). Llamar desde el setup, cuando el app data
/// dir ya resuelve.
pub fn install<R: Runtime>(app: &AppHandle<R>) {
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    if PANIC_FILE.set(dir.join(PANIC_FILE_NAME)).is_err() {
        return; // ya instalado
    }

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Solo I/O síncrona de std: nada de tracing/log/async aquí.
        if let Some(path) = PANIC_FILE.get() {
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "Unknown panic payload".to_string()
            };
            // `thread`: nombre del hilo (null si no tiene). El ciclo de vida
            // (#83) distingue un panic del hilo `main` (mata el proceso →
            // `crash_panic`) de uno de un worker tokio (se anota y sigue).
            let line = serde_json::json!({
                "ts_ms": now_ms(),
                "message": message,
                "location": location,
                "thread": std::thread::current().name(),
            });
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(file, "{}", line);
            }
        }
        previous(info);
    }));
}

/// Importa los panics del proceso anterior al outbox y borra el archivo.
/// La columna `session_id` es la del proceso IMPORTADOR; el instante real del
/// panic viaja en `panic_ts_ms` (el proceso que murió no dejó más identidad).
pub async fn import_pending<R: Runtime>(app: &AppHandle<R>) {
    let Some(path) = PANIC_FILE.get() else {
        return;
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return; // no existe (arranque limpio) o ilegible
    };

    // El proceso anterior terminó porque Windows lo cerró (update, fin de sesión):
    // el pánico de tao dentro de ese cierre no es un crash (`is_os_close_noise`).
    let os_driven = super::lifecycle::prev_exit_os_driven();

    let mut last_panic: Option<(String, serde_json::Value)> = None;
    for line in contents.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let message = entry
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("panic")
            .to_string();
        let location = entry.get("location").and_then(|l| l.as_str()).unwrap_or("");
        let noise = os_driven && is_os_close_noise(location, &message);
        if noise {
            log::info!("[panics] pánico de tao durante un cierre pedido por Windows: no se arma incidente");
        } else {
            last_panic = Some((message.clone(), entry.clone()));
        }
        let mut payload = serde_json::json!({
            "source": "rust-panic",
            "name": "RustPanic",
            "message": message,
            "location": entry.get("location").cloned().unwrap_or(serde_json::Value::Null),
            "panic_ts_ms": entry.get("ts_ms").cloned().unwrap_or(serde_json::Value::Null),
        });
        if noise {
            payload["os_close_noise"] = serde_json::Value::Bool(true);
        }
        // El ruido se sigue subiendo (la señal no se pierde), pero como aviso.
        let status = if noise {
            super::status::TelemetryStatus::Warning
        } else {
            super::status::TelemetryStatus::Error
        };
        super::emit::emit_event(
            app,
            super::context::process_session_id(),
            super::catalog::APP_ERROR,
            payload,
            Some(status),
            Some(&message),
            None,
        )
        .await;
    }

    let _ = std::fs::remove_file(path);

    // Bundle de incidente con consentimiento (#61): el proceso anterior murió
    // por un panic → ofrecer enviar el tail del log (que sigue en disco, con
    // el PANIC de main.rs al final). Se arma UNA vez por arranque con el último
    // panic; `incident::arm` aplica el cooldown/never_ask. No se toca la
    // cadena de hooks.
    if let Some((message, entry)) = last_panic {
        let payload = crate::logging::incident::IncidentPayload {
            kind: crate::logging::incident::IncidentKind::RustPanic,
            ts_ms: now_ms(),
            message: format!("Maity se cerró inesperadamente: {}", message),
            detail: serde_json::json!({
                "location": entry.get("location").cloned().unwrap_or(serde_json::Value::Null),
                "panic_ts_ms": entry.get("ts_ms").cloned().unwrap_or(serde_json::Value::Null),
            }),
        };
        crate::logging::incident::arm(app, payload).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_panic_ts_lee_varias_lineas_con_y_sin_hilo() {
        let contents = concat!(
            r#"{"ts_ms":1000,"message":"a","location":"x.rs:1:1","thread":"main"}"#,
            "\n",
            r#"{"ts_ms":2000,"message":"b","location":"y.rs:2:2","thread":null}"#,
            "\n",
            // Formato previo a #83 (sin `thread`): sigue contando, hilo None.
            r#"{"ts_ms":3000,"message":"c","location":"z.rs:3:3"}"#,
            "\n",
            r#"{"ts_ms":4000,"thread":"tokio-runtime-worker"}"#,
            "\n",
        );
        let got = parse_panic_ts(contents);
        assert_eq!(
            got,
            vec![
                PanicTs { ts_ms: 1000, thread: Some("main".into()) },
                PanicTs { ts_ms: 2000, thread: None },
                PanicTs { ts_ms: 3000, thread: None },
                PanicTs { ts_ms: 4000, thread: Some("tokio-runtime-worker".into()) },
            ]
        );
    }

    #[test]
    fn parse_panic_ts_salta_vacias_rotas_y_sin_ts() {
        let contents = concat!(
            "\n",
            "   \n",
            "{esto no es json\n",
            r#"{"message":"sin ts","thread":"main"}"#,
            "\n",
            r#"{"ts_ms":"no-numero","thread":"main"}"#,
            "\n",
            r#"{"ts_ms":5000,"thread":"main"}"#,
            "\n",
            r#"{"ts_ms":6000,"thread":"main""#, // línea truncada (crash a media escritura)
        );
        let got = parse_panic_ts(contents);
        assert_eq!(got, vec![PanicTs { ts_ms: 5000, thread: Some("main".into()) }]);
    }

    #[test]
    fn is_os_close_noise_tabla() {
        const WIN: &str = r"C:\Users\x\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\tao-0.35.2\src\platform_impl\windows\event_loop\runner.rs:246:18";
        const POSIX: &str = "/home/x/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tao-0.36.0/src/platform_impl/windows/event_loop/runner.rs:250:9";
        const REENTRANT: &str =
            "either event handler is re-entrant (likely), or no event handler is registered (very unlikely)";
        let casos: &[(&str, &str, &str, bool)] = &[
            ("re-entrada en el runner de tao (ruta Windows)", WIN, REENTRANT, true),
            ("loop ya destruido en el runner de tao", WIN, "cannot move state from Destroyed", true),
            ("otra versión de tao, ruta POSIX", POSIX, REENTRANT, true),
            ("otro pánico dentro del runner de tao", WIN, "cannot move state to Uninitialized", false),
            ("mismo mensaje fuera de tao", r"frontend\src-tauri\src\lib.rs:10:5", REENTRANT, false),
            ("tao, pero otro archivo", r"C:\x\tao-0.35.2\src\platform_impl\windows\window.rs:1:1", REENTRANT, false),
            ("pánico propio", r"frontend\src-tauri\src\audio\pipeline.rs:42:9", "Duration 2100120ms is outside of session audio range", false),
            ("sin ubicación", "unknown", REENTRANT, false),
        ];
        for &(nombre, location, message, esperado) in casos {
            assert_eq!(is_os_close_noise(location, message), esperado, "caso: {nombre}");
        }
    }

    #[test]
    fn parse_panic_ts_vacio_no_da_entradas() {
        assert!(parse_panic_ts("").is_empty());
    }
}
