// audio/transcription/batch/mod.rs
//
// Transcripción por LOTE (F1 de la migración, sep-2026): en vez de transcribir
// en vivo durante la grabación, el audio.mp4 ya grabado se decodifica por
// canal, se filtra voz (Silero o compuerta de energía, ver abajo), se trocea en
// chunks de 10-30 s y se transcribe con Parakeet — escribiendo el MISMO
// `transcripts.json` que consume `finalize_segment_native`, así el conteo de
// palabras, Saved/Discarded/Failed, SQLite y sync_queue se reusan sin tocar.
//
// Vive en `transcription/` (no en `scheduled_recording/`) porque lo disparan
// tanto la jornada como el stop manual, y su dependencia dura es el ciclo de
// vida del motor STT (`engine.rs`: ensure_stt_warm_parakeet + BatchSttLease).
//
// En F1 el único entrypoint es el comando dev `batch_transcribe_folder`
// (instrumento de WER/RTF); `remote_config` (0.2.64) trae el tuning con
// defaults compilados y caché local; la cola persistente y el planificador híbrido con
// `pressure_level()` llegan en F2.
//
// Hotfix 0.2.64 (D3): el detector de voz del lote va detrás del trait
// `energy_gate::VoiceGate`; por defecto Silero (`silero_gate`, su propio
// procesador, sin modelo residente), con la compuerta de energía como
// alternativa (`vad: energy`) y como respaldo si Silero no carga.
//
// Hotfix 0.2.64 (D4): con la persona presente el hilo que infiere cada chunk
// baja a `THREAD_PRIORITY_LOWEST` (`thread_priority`, guard RAII por hilo) y el
// ffmpeg del decode corre en `BELOW_NORMAL_PRIORITY_CLASS`. Nunca
// `PROCESS_MODE_BACKGROUND_BEGIN` / `THREAD_MODE_BACKGROUND_BEGIN`.

pub mod chunker;
pub mod decoder;
pub mod energy_gate;
pub mod planner;
pub mod presence;
pub mod remote_config;
pub mod silero_gate;
pub mod thread_priority;
pub mod transcriber;
pub mod writer;

pub use transcriber::BatchMetrics;
