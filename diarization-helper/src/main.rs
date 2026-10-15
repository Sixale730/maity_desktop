//! One job per process. The host owns cancellation by terminating/reaping this
//! process, including while a native call is executing. No network or child jobs.
mod native;

use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    path::PathBuf,
};

const PACK_ID: &str = "sherpa-pyannote3-eres2net-v1";
const ENGINE_VERSION: &str = "1.13.8";
const MAX_REQUEST_BYTES: u64 = 16 * 1024;
const MAX_SAMPLES: u32 = 5400 * 16000;

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settings {
    provider: String,
    num_threads: i32,
    clustering_threshold: f32,
    min_duration_on: f32,
    min_duration_off: f32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    protocol_version: u32,
    job_id: String,
    generation: i64,
    model_pack_id: String,
    channel: String,
    input_path: PathBuf,
    model_dir: PathBuf,
    settings: Settings,
}

#[derive(Debug, Serialize)]
struct Turn {
    start_secs: f64,
    end_secs: f64,
    cluster_id: i32,
}

#[derive(Serialize)]
struct Response<'a> {
    protocol_version: u32,
    job_id: &'a str,
    generation: i64,
    model_pack_id: &'a str,
    channel: &'a str,
    engine_version: &'a str,
    duration_secs: f64,
    turns: Vec<Turn>,
}

fn parse_request(bytes: &[u8]) -> Result<Request, &'static str> {
    if bytes.len() as u64 > MAX_REQUEST_BYTES {
        return Err("request_too_large");
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| "invalid_request")?;
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../model-pack.json")).unwrap();
    let settings: Settings = serde_json::from_value(expected["settings"].clone()).unwrap();
    if request.protocol_version != 1
        || request.model_pack_id != PACK_ID
        || request.job_id.is_empty()
        || request.job_id.len() > 128
        || request.generation < 1
        || !matches!(request.channel.as_str(), "microphone" | "system")
        || request.settings != settings
        || !request.input_path.is_absolute()
        || !request.model_dir.is_absolute()
    {
        return Err("invalid_request");
    }
    Ok(request)
}

fn read_audio(path: &std::path::Path) -> Result<Vec<f32>, &'static str> {
    let mut wav = hound::WavReader::open(path).map_err(|_| "invalid_audio")?;
    let spec = wav.spec();
    if spec.channels != 1 || spec.sample_rate != 16000 || wav.duration() == 0 {
        return Err("invalid_audio");
    }
    if wav.duration() > MAX_SAMPLES {
        return Err("unsupported_duration");
    }
    let expected_len = wav.duration() as usize;
    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => wav
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.0))
            .collect::<Result<_, _>>()
            .map_err(|_| "invalid_audio")?,
        (hound::SampleFormat::Float, 32) => wav
            .samples::<f32>()
            .collect::<Result<_, _>>()
            .map_err(|_| "invalid_audio")?,
        _ => return Err("invalid_audio"),
    };
    if samples.len() != expected_len || samples.iter().any(|v| !v.is_finite() || v.abs() > 1.0) {
        return Err("invalid_audio");
    }
    Ok(samples)
}

fn run() -> Result<(), &'static str> {
    let mut bytes = Vec::new();
    io::stdin()
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "request_read_failed")?;
    let request = parse_request(&bytes)?;
    let samples = read_audio(&request.input_path)?;
    let duration_secs = samples.len() as f64 / 16000.0;
    let turns = native::diarize(&request, &samples)?;
    let response = Response {
        protocol_version: 1,
        job_id: &request.job_id,
        generation: request.generation,
        model_pack_id: PACK_ID,
        channel: &request.channel,
        engine_version: ENGINE_VERSION,
        duration_secs,
        turns,
    };
    serde_json::to_writer(io::stdout().lock(), &response).map_err(|_| "response_write_failed")?;
    Ok(())
}

fn main() {
    if let Err(code) = run() {
        // Bounded codes only: paths, audio, embeddings, or transcript content
        // must not appear in Maity's logs. Native stderr is separately bounded.
        eprintln!("{{\"error_code\":\"{code}\"}}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn engine_version_matches_pack_and_pinned_runtime() {
        let pack: serde_json::Value =
            serde_json::from_str(include_str!("../model-pack.json")).unwrap();
        let native: serde_json::Value =
            serde_json::from_str(include_str!("../native-lock.json")).unwrap();
        assert_eq!(pack["id"], PACK_ID);
        assert_eq!(pack["engine_version"], ENGINE_VERSION);
        assert_eq!(native["version"], ENGINE_VERSION);
    }
    fn valid() -> serde_json::Value {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../model-pack.json")).unwrap();
        serde_json::json!({"protocol_version":1,"job_id":"test","generation":1,
            "model_pack_id":PACK_ID,"channel":"system","input_path":std::env::temp_dir().join("audio.wav"),
            "model_dir":std::env::temp_dir().join("models"),"settings":manifest["settings"]})
    }
    #[test]
    fn validates_protocol_and_fixed_config() {
        let mut v = valid();
        assert!(parse_request(&serde_json::to_vec(&v).unwrap()).is_ok());
        v["protocol_version"] = 2.into();
        assert!(parse_request(&serde_json::to_vec(&v).unwrap()).is_err());
        v["protocol_version"] = 1.into();
        v["settings"]["num_threads"] = 8.into();
        assert!(parse_request(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    #[test]
    fn rejects_unbounded_or_ambiguous_requests() {
        assert!(parse_request(&vec![b' '; MAX_REQUEST_BYTES as usize + 1]).is_err());
        for (key, value) in [
            ("channel", "mixed"),
            ("input_path", "relative.wav"),
            ("model_pack_id", "other"),
        ] {
            let mut v = valid();
            v[key] = value.into();
            assert!(parse_request(&serde_json::to_vec(&v).unwrap()).is_err());
        }
        let mut v = valid();
        v["unexpected"] = true.into();
        assert!(parse_request(&serde_json::to_vec(&v).unwrap()).is_err());
    }

    #[test]
    fn rejects_long_audio_before_allocating_and_checks_samples() {
        // Construct only a header, not a 90-minute buffer. The declared sample
        // count must be rejected before model loading or PCM allocation.
        fn wav(
            format: u16,
            channels: u16,
            bits: u16,
            declared_bytes: u32,
            payload: &[u8],
        ) -> Vec<u8> {
            let mut bytes = Vec::new();
            bytes.extend(b"RIFF");
            bytes.extend((36 + declared_bytes).to_le_bytes());
            bytes.extend(b"WAVEfmt ");
            bytes.extend(16u32.to_le_bytes());
            bytes.extend(format.to_le_bytes());
            bytes.extend(channels.to_le_bytes());
            bytes.extend(16000u32.to_le_bytes());
            let block = channels * bits / 8;
            bytes.extend((16000 * block as u32).to_le_bytes());
            bytes.extend(block.to_le_bytes());
            bytes.extend(bits.to_le_bytes());
            bytes.extend(b"data");
            bytes.extend(declared_bytes.to_le_bytes());
            bytes.extend(payload);
            bytes
        }
        let path =
            std::env::temp_dir().join(format!("maity-helper-wav-test-{}.wav", std::process::id()));
        std::fs::write(&path, wav(1, 1, 16, (MAX_SAMPLES + 1) * 2, &[])).unwrap();
        assert_eq!(read_audio(&path).unwrap_err(), "unsupported_duration");
        std::fs::write(&path, wav(3, 1, 32, 4, &f32::NAN.to_le_bytes())).unwrap();
        assert_eq!(read_audio(&path).unwrap_err(), "invalid_audio");
        std::fs::write(&path, wav(1, 2, 16, 4, &[0; 4])).unwrap();
        assert_eq!(read_audio(&path).unwrap_err(), "invalid_audio");
        std::fs::write(&path, wav(1, 1, 16, 6, &[0, 0, 0, 64, 0, 0])).unwrap();
        assert_eq!(read_audio(&path).unwrap(), vec![0.0, 0.5, 0.0]);
        std::fs::remove_file(path).unwrap();
    }
}
