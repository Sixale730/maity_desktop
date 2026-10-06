// audio/transcription/onnx_providers.rs
//
// Helper centralizado para construir sesiones ONNX Runtime (`ort`) con el mejor
// execution provider (EP) disponible por plataforma, cayendo a CPU automaticamente.
//
// Por que existe: los 3 engines ONNX (Parakeet, Moonshine, Canary) construian sus
// sesiones a mano, siempre con CPUExecutionProvider. Este helper unifica esa logica
// y puede habilitar GPU sin tocar modelos, descargas ni precision (WER identico):
//   - Windows -> DirectML (cualquier GPU DX12: NVIDIA/AMD/Intel, sin deps del usuario),
//                SOLO si el build lleva `--features onnx-directml` (apagado por defecto
//                desde sep-2026, #33 de la auditoria de recursos)
//   - macOS   -> CoreML (Apple Silicon / ANE), siempre compilado
//   - resto   -> CPU
// Estado real por motor y checklist para darle GPU a un modelo nuevo:
// docs/ONNX_EXECUTION_PROVIDERS.md. Parakeet, el motor por defecto, pide CPU a
// proposito (docs/AB_PARAKEET_EP_2026-07-20.md).
//
// ort registra los EP en el orden dado y cae al siguiente (o a CPU) si uno falla
// al registrar o no soporta un operador del grafo; por eso el CPU va SIEMPRE al
// final, garantizando una sesion funcional.
// Docs: https://ort.pyke.io/perf/execution-providers
//
// Nota DirectML: requiere modo de ejecucion secuencial (with_parallel_execution(false))
// y memory pattern desactivado. Docs:
// https://onnxruntime.ai/docs/execution-providers/DirectML-ExecutionProvider.html
//
// Override de soporte/debug: MAITY_ONNX_FORCE_CPU=1 fuerza CPU en todas las sesiones.

use std::path::Path;

use ort::execution_providers::CPUExecutionProvider;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;

// DirectML: gateado por target_os Y por el feature `onnx-directml` de ESTA app (que
// enciende `ort/directml`). Ojo con lo que NO controla ese feature: el prebuilt
// estatico de pyke ya trae el provider DML compilado y sus DLLs enlazados pase lo que
// pase; el feature solo decide si `DirectMLExecutionProvider::register()` tiene cuerpo
// (sin el devuelve `RegisterError::MissingFeature`). Por eso aqui, sin feature, ni se
// pide: `resolve_plan` devuelve CPU y el log lo dice.
// CoreML: gateado solo por target_os, `ort/coreml` va siempre en el target macOS.
#[cfg(all(target_os = "windows", feature = "onnx-directml"))]
use ort::execution_providers::DirectMLExecutionProvider;
#[cfg(target_os = "macos")]
use ort::execution_providers::CoreMLExecutionProvider;

/// `true` cuando este build puede registrar DirectML de verdad (Windows +
/// `--features onnx-directml`). Es lo que `resolve_plan` recibe como
/// `directml_compiled`; se mantiene como constante para que el log y los tests
/// hablen del mismo hecho.
const DIRECTML_COMPILED: bool = cfg!(all(target_os = "windows", feature = "onnx-directml"));

use crate::audio::hardware_detector::HardwareProfile;

/// Plataforma de compilacion, abstraida para poder testear `resolve_plan` sin
/// depender del target real.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // segun el target, alguna variante no se construye en codigo no-test
pub enum Platform {
    Windows,
    Macos,
    Other,
}

/// Execution provider elegido para una sesion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpKind {
    DirectML,
    CoreML,
    Cpu,
}

impl EpKind {
    fn name(self) -> &'static str {
        match self {
            EpKind::DirectML => "DirectML",
            EpKind::CoreML => "CoreML",
            EpKind::Cpu => "CPU",
        }
    }
}

/// Decision resuelta para construir la sesion: que EP usar y los flags de ejecucion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPlan {
    pub ep: EpKind,
    pub parallel: bool,
    pub disable_memory_pattern: bool,
    /// Cota del intra-op thread pool. Sin ella ORT crea un pool del tamano de
    /// TODOS los cores POR SESION (Parakeet abre 3 sesiones -> ~24-48 hilos
    /// con spin-wait en un 8-cores, auditoria RAM jul-2026).
    pub intra_threads: usize,
}

/// Opciones para construir una sesion ONNX.
pub struct OnnxSessionOpts<'a> {
    /// Desactiva la arena del CPUExecutionProvider. `true` para Parakeet/Moonshine
    /// (shapes dinamicos -> la arena acumula buffers y nunca encoge, ver Microsoft
    /// issue #11627); `false` para Canary (mantiene la arena por default, como hoy).
    pub disable_arena: bool,
    /// Permite usar GPU para esta sesion. `false` para sesiones chicas (p.ej. el
    /// preprocessor mel) donde el ida/vuelta CPU<->GPU no compensa.
    pub prefer_gpu: bool,
    /// Etiqueta para logs (p.ej. "parakeet-encoder").
    pub label: &'a str,
}

/// Logica PURA de seleccion de EP y flags de sesion. Sin efectos secundarios ni
/// dependencias de `ort`/hardware/env, para poder testearla en aislamiento.
///
/// Reglas:
/// - Solo se usa GPU si `prefer_gpu` y NO se forzo CPU.
/// - Windows -> DirectML solo si `directml_compiled` (feature `onnx-directml`);
///   si no, CPU. macOS -> CoreML. Resto -> CPU.
/// - Ejecucion SIEMPRE secuencial: los grafos STT son cadenas encoder->decoder
///   sin ramas paralelas; ORT_PARALLEL solo agregaba un inter-op pool extra por
///   sesion. DirectML ademas lo exige.
/// - Con arena desactivada tambien hay que desactivar memory pattern.
/// - `intra_threads` = (cores/2) acotado a [2,4]: deja aire al pipeline de
///   audio, al coach (llama-helper) y a la UI en maquinas de 4-8 cores.
fn resolve_plan(
    platform: Platform,
    prefer_gpu: bool,
    forced_cpu: bool,
    directml_compiled: bool,
    disable_arena: bool,
    cpu_cores: usize,
) -> SessionPlan {
    let use_gpu = prefer_gpu && !forced_cpu;

    let ep = if use_gpu {
        match platform {
            Platform::Windows if directml_compiled => EpKind::DirectML,
            Platform::Windows => EpKind::Cpu,
            Platform::Macos => EpKind::CoreML,
            Platform::Other => EpKind::Cpu,
        }
    } else {
        EpKind::Cpu
    };

    let directml = ep == EpKind::DirectML;

    SessionPlan {
        ep,
        parallel: false,
        disable_memory_pattern: disable_arena || directml,
        intra_threads: (cpu_cores / 2).clamp(2, 4),
    }
}

/// Parsea el valor de `MAITY_ONNX_FORCE_CPU`. Pura para testear sin tocar el env.
fn parse_force_cpu(val: Option<&str>) -> bool {
    match val {
        Some(v) => v == "1" || v.eq_ignore_ascii_case("true"),
        None => false,
    }
}

/// Indica si el usuario forzo CPU via env var (`MAITY_ONNX_FORCE_CPU=1`).
fn force_cpu() -> bool {
    parse_force_cpu(std::env::var("MAITY_ONNX_FORCE_CPU").ok().as_deref())
}

/// Plataforma de compilacion actual.
fn current_platform() -> Platform {
    #[cfg(target_os = "windows")]
    {
        Platform::Windows
    }
    #[cfg(target_os = "macos")]
    {
        Platform::Macos
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Platform::Other
    }
}

/// Ajuste por sesion de hilos y espera activa (spinning) del intra-op pool.
///
/// `intra_threads: None` usa el del plan (`resolve_plan`); `allow_spinning`
/// controla `session.intra_op.allow_spinning` de ORT (default de ORT: activo).
/// No altera EP, optimizacion ni memory pattern: solo CPU/hilos, no el texto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionTuning {
    pub intra_threads: Option<usize>,
    pub allow_spinning: bool,
}

impl SessionTuning {
    /// Comportamiento historico (Moonshine, Canary): hilos del plan y spinning activo.
    pub const fn legacy() -> Self {
        SessionTuning {
            intra_threads: None,
            allow_spinning: true,
        }
    }
}

/// Hilos intra-op efectivos: el del tuning o, si no hay, el del plan (minimo 1). Pura.
pub fn effective_intra_threads(plan: &SessionPlan, tuning: &SessionTuning) -> usize {
    tuning.intra_threads.unwrap_or(plan.intra_threads).max(1)
}

/// Construye una sesion ONNX para `model_path` con el mejor EP disponible.
///
/// El CPUExecutionProvider siempre va al final de la lista, asi que si el EP de
/// GPU no registra o no soporta un operador, `ort` cae a CPU sin romper la sesion.
/// Equivale a `build_session_with(.., SessionTuning::legacy())`.
pub fn build_session(model_path: &Path, opts: OnnxSessionOpts) -> Result<Session, ort::Error> {
    build_session_with(model_path, opts, SessionTuning::legacy())
}

/// Como `build_session`, con hilos y spinning por sesion (`SessionTuning`).
pub fn build_session_with(
    model_path: &Path,
    opts: OnnxSessionOpts,
    tuning: SessionTuning,
) -> Result<Session, ort::Error> {
    let hw = HardwareProfile::detect();
    let forced_cpu = force_cpu();
    let platform = current_platform();
    let plan = resolve_plan(
        platform,
        opts.prefer_gpu,
        forced_cpu,
        DIRECTML_COMPILED,
        opts.disable_arena,
        hw.cpu_cores as usize,
    );

    if platform == Platform::Windows && opts.prefer_gpu && !forced_cpu && !DIRECTML_COMPILED {
        // Un motor pidio GPU (hoy solo Moonshine/Canary) en un build sin el feature:
        // se dice explicitamente para que un log de soporte no parezca un fallback.
        log::info!(
            "ONNX[{}] GPU solicitada pero DirectML no esta compilado (feature onnx-directml); usando CPU",
            opts.label
        );
    }

    let mut providers = Vec::new();

    // --- Execution provider de GPU por plataforma (segun el plan) ---
    #[cfg(all(target_os = "windows", feature = "onnx-directml"))]
    {
        if plan.ep == EpKind::DirectML {
            providers.push(DirectMLExecutionProvider::default().build());
        }
    }
    #[cfg(target_os = "macos")]
    {
        if plan.ep == EpKind::CoreML {
            providers.push(CoreMLExecutionProvider::default().build());
        }
    }

    // --- CPU como fallback (siempre presente, siempre al final) ---
    let cpu = CPUExecutionProvider::default();
    let cpu = if opts.disable_arena {
        cpu.with_arena_allocator(false)
    } else {
        cpu
    };
    providers.push(cpu.build());

    let intra_threads = effective_intra_threads(&plan, &tuning);

    log::info!(
        "ONNX[{}] EP solicitado: {} (gpu_detectada={:?}, force_cpu={}, directml_compilado={}, parallel={}, intra_threads={}, spinning={})",
        opts.label,
        plan.ep.name(),
        hw.gpu_type,
        forced_cpu,
        DIRECTML_COMPILED,
        plan.parallel,
        intra_threads,
        tuning.allow_spinning,
    );

    let mut builder = Session::builder()?
        .with_optimization_level(GraphOptimizationLevel::Level3)?
        .with_execution_providers(providers)?
        .with_intra_threads(intra_threads)?
        .with_intra_op_spinning(tuning.allow_spinning)?;

    if plan.disable_memory_pattern {
        // Requerido cuando la arena esta desactivada (shapes dinamicos) y/o con
        // DirectML: memory pattern depende de la arena para optimizar allocations.
        builder = builder.with_memory_pattern(false)?;
    }

    builder = builder.with_parallel_execution(plan.parallel)?;

    builder.commit_from_file(model_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- resolve_plan: rutas con GPU (build con `--features onnx-directml`) ----

    #[test]
    fn windows_con_gpu_usa_directml_secuencial() {
        // Moonshine en Windows con el feature: DirectML, secuencial, memory pattern off.
        let plan = resolve_plan(Platform::Windows, true, false, true, true, 8);
        assert_eq!(plan.ep, EpKind::DirectML);
        assert!(!plan.parallel, "DirectML exige ejecucion secuencial");
        assert!(plan.disable_memory_pattern);
    }

    #[test]
    fn windows_canary_directml_desactiva_memory_pattern_aunque_arena_activa() {
        // Canary mantiene arena (disable_arena=false) pero DirectML obliga a
        // desactivar memory pattern de todas formas.
        let plan = resolve_plan(Platform::Windows, true, false, true, false, 8);
        assert_eq!(plan.ep, EpKind::DirectML);
        assert!(!plan.parallel);
        assert!(plan.disable_memory_pattern, "DirectML fuerza memory pattern off");
    }

    #[test]
    fn macos_con_gpu_usa_coreml_secuencial() {
        // Los grafos STT son secuenciales: tambien con CoreML se apaga
        // ORT_PARALLEL (el inter-op pool extra no aporta y suma hilos).
        let plan = resolve_plan(Platform::Macos, true, false, false, true, 8);
        assert_eq!(plan.ep, EpKind::CoreML);
        assert!(!plan.parallel, "ejecucion secuencial incondicional");
        assert!(plan.disable_memory_pattern, "por disable_arena=true");
    }

    #[test]
    fn macos_canary_coreml_respeta_arena_activa() {
        // Canary en mac: CoreML, arena activa -> memory pattern se mantiene (no off).
        let plan = resolve_plan(Platform::Macos, true, false, false, false, 8);
        assert_eq!(plan.ep, EpKind::CoreML);
        assert!(!plan.parallel);
        assert!(!plan.disable_memory_pattern);
    }

    #[test]
    fn macos_no_depende_del_feature_directml() {
        // `directml_compiled` es un hecho de Windows; en mac CoreML sale igual con
        // el flag en cualquier valor (el target macOS lleva `ort/coreml` siempre).
        for compiled in [true, false] {
            let plan = resolve_plan(Platform::Macos, true, false, compiled, true, 8);
            assert_eq!(plan.ep, EpKind::CoreML, "directml_compiled={compiled}");
        }
    }

    // ---- resolve_plan: build por defecto (sin `onnx-directml`), #33 de la auditoria ----

    #[test]
    fn windows_sin_feature_onnx_directml_cae_a_cpu() {
        // Moonshine/Canary piden GPU, pero el build por defecto no puede registrar
        // DirectML: el plan es CPU, no un DirectML que ort rechazaria en runtime con
        // `RegisterError::MissingFeature`.
        let plan = resolve_plan(Platform::Windows, true, false, false, true, 8);
        assert_eq!(plan.ep, EpKind::Cpu);
        assert!(!plan.parallel, "ejecucion secuencial incondicional");
    }

    #[test]
    fn windows_sin_feature_respeta_disable_arena_en_memory_pattern() {
        // Sin DirectML, `disable_memory_pattern` vuelve a depender SOLO de la arena:
        // Canary (arena activa) conserva memory pattern; Parakeet/Moonshine no.
        let canary = resolve_plan(Platform::Windows, true, false, false, false, 8);
        assert_eq!(canary.ep, EpKind::Cpu);
        assert!(!canary.disable_memory_pattern, "arena activa y sin DML: memory pattern se queda");

        let moonshine = resolve_plan(Platform::Windows, true, false, false, true, 8);
        assert_eq!(moonshine.ep, EpKind::Cpu);
        assert!(moonshine.disable_memory_pattern, "por disable_arena=true");
    }

    #[test]
    fn directml_compilado_no_activa_gpu_sin_prefer_gpu() {
        // El feature solo habilita; quien decide sigue siendo `prefer_gpu` del motor
        // (Parakeet pasa false a proposito, docs/AB_PARAKEET_EP_2026-07-20.md).
        let plan = resolve_plan(Platform::Windows, false, false, true, true, 8);
        assert_eq!(plan.ep, EpKind::Cpu);
    }

    // ---- resolve_plan: rutas CPU ----

    #[test]
    fn force_cpu_anula_gpu_en_cualquier_plataforma() {
        for platform in [Platform::Windows, Platform::Macos, Platform::Other] {
            let plan = resolve_plan(platform, true, true, true, true, 8);
            assert_eq!(plan.ep, EpKind::Cpu, "forced_cpu debe ganar en {platform:?}");
            assert!(!plan.parallel, "ejecucion secuencial incondicional");
            assert!(plan.disable_memory_pattern, "por disable_arena=true");
        }
    }

    #[test]
    fn prefer_gpu_false_usa_cpu_preprocessor() {
        // El preprocessor mel pasa prefer_gpu=false aun en Windows.
        let plan = resolve_plan(Platform::Windows, false, false, true, true, 8);
        assert_eq!(plan.ep, EpKind::Cpu);
        assert!(!plan.parallel);
        assert!(plan.disable_memory_pattern);
    }

    #[test]
    fn linux_siempre_cpu() {
        let plan = resolve_plan(Platform::Other, true, false, true, true, 8);
        assert_eq!(plan.ep, EpKind::Cpu);
        assert!(!plan.parallel);
        assert!(plan.disable_memory_pattern);
    }

    #[test]
    fn cpu_respeta_disable_arena_false() {
        // Sin GPU y con arena activa: memory pattern NO se desactiva.
        let plan = resolve_plan(Platform::Other, false, false, false, false, 8);
        assert_eq!(plan.ep, EpKind::Cpu);
        assert!(!plan.parallel);
        assert!(!plan.disable_memory_pattern);
    }

    // ---- resolve_plan: cota de intra-op threads ----

    #[test]
    fn intra_threads_acotado_entre_2_y_4() {
        // (cores/2).clamp(2,4): piso 2 en maquinas chicas, techo 4 en grandes.
        for (cores, expected) in [(2usize, 2usize), (4, 2), (6, 3), (8, 4), (16, 4), (20, 4)] {
            let plan = resolve_plan(Platform::Windows, false, false, false, true, cores);
            assert_eq!(
                plan.intra_threads, expected,
                "cores={cores} debe dar intra_threads={expected}"
            );
        }
    }

    // ---- SessionTuning ----

    #[test]
    fn legacy_reproduce_el_plan_actual() {
        let plan = resolve_plan(Platform::Windows, false, false, false, true, 8);
        let legacy = SessionTuning::legacy();
        assert_eq!(legacy.intra_threads, None);
        assert!(legacy.allow_spinning, "legacy conserva el spinning default de ORT");
        assert_eq!(effective_intra_threads(&plan, &legacy), plan.intra_threads);
    }

    #[test]
    fn effective_intra_threads_tabla() {
        let plan = resolve_plan(Platform::Windows, false, false, false, true, 8); // 4
        for (tuning, expected) in [
            (None, 4usize),
            (Some(1), 1),
            (Some(2), 2),
            (Some(6), 6),
            (Some(0), 1), // nunca 0
        ] {
            let t = SessionTuning { intra_threads: tuning, allow_spinning: false };
            assert_eq!(effective_intra_threads(&plan, &t), expected, "tuning={tuning:?}");
        }
    }

    #[test]
    fn tuning_no_altera_ep_ni_optimizacion() {
        // resolve_plan no recibe el tuning: EP, parallel y memory pattern son
        // independientes de hilos/spinning.
        for platform in [Platform::Windows, Platform::Macos, Platform::Other] {
            let a = resolve_plan(platform, true, false, false, true, 8);
            let b = resolve_plan(platform, true, false, false, true, 8);
            assert_eq!(a, b);
            assert!(!a.parallel);
        }
    }

    // ---- parse_force_cpu ----

    #[test]
    fn parse_force_cpu_reconoce_valores_truthy() {
        assert!(parse_force_cpu(Some("1")));
        assert!(parse_force_cpu(Some("true")));
        assert!(parse_force_cpu(Some("TRUE")));
        assert!(parse_force_cpu(Some("True")));
    }

    #[test]
    fn parse_force_cpu_rechaza_otros_valores() {
        assert!(!parse_force_cpu(None));
        assert!(!parse_force_cpu(Some("")));
        assert!(!parse_force_cpu(Some("0")));
        assert!(!parse_force_cpu(Some("false")));
        assert!(!parse_force_cpu(Some("yes")));
    }

    // ---- EpKind::name ----

    #[test]
    fn ep_kind_name_es_estable() {
        assert_eq!(EpKind::DirectML.name(), "DirectML");
        assert_eq!(EpKind::CoreML.name(), "CoreML");
        assert_eq!(EpKind::Cpu.name(), "CPU");
    }
}
