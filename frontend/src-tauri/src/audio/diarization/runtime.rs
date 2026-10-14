//! Native processes are disposable: cancellation never waits for an inference callback.
use super::types::{Channel, ChannelTurns, Job, RawTurn};
use serde::Deserialize;
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::{AppHandle, Manager, Runtime};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

pub const MAX_DURATION: f64 = 90.0 * 60.0;
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

pub fn helper_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let root = app
        .path()
        .resource_dir()
        .map_err(|_| "helper_unavailable")?;
    let mut candidates = vec![
        root.join("diarization/diarization-helper.exe"),
        root.join("binaries/diarization/diarization-helper.exe"),
    ];
    #[cfg(debug_assertions)]
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries/diarization/diarization-helper.exe"),
    );
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "helper_unavailable".into())
}

pub fn command(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000 | 0x00004000); // hidden, below normal; never lower the main process
    cmd
}

async fn drain(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
    reject_overflow: bool,
) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = reader
            .read(&mut buffer)
            .await
            .map_err(|_| "process_output_failed")?;
        if count == 0 {
            break;
        }
        let remaining = limit.saturating_sub(result.len());
        if reject_overflow && count > remaining {
            return Err("process_output_limit".into());
        }
        result.extend_from_slice(&buffer[..count.min(remaining)]);
        // Continue draining stderr even when diagnostics exceed the retained limit.
    }
    Ok(result)
}

pub async fn run<R: Runtime>(
    app: &AppHandle<R>,
    cmd: Command,
    input: Option<Vec<u8>>,
    job: &Job,
    cancel: &CancellationToken,
    budget: Duration,
    allow_failure: bool,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    run_process(cmd, input, cancel, budget, allow_failure, || {
        super::worker::interrupt_reason(app, job)
    })
    .await
}

async fn run_process<F, Fut>(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    cancel: &CancellationToken,
    budget: Duration,
    allow_failure: bool,
    mut interrupt: F,
) -> Result<(Vec<u8>, Vec<u8>), String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    if input.as_ref().is_some_and(|bytes| bytes.len() > 16 * 1024) {
        return Err("process_input_limit".into());
    }
    let mut child = cmd.spawn().map_err(|_| "process_start_failed")?;
    // On assignment failure, explicitly terminate and reap before returning.
    let mut lifetime = match child
        .id()
        .ok_or_else(|| "process_start_failed".to_string())
        .and_then(ProcessLifetime::attach)
    {
        Ok(guard) => Some(guard),
        Err(error) => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
            return Err(error);
        }
    };
    let stdout = child.stdout.take().ok_or("process_output_failed")?;
    let stderr = child.stderr.take().ok_or("process_output_failed")?;
    // These futures belong to this call. Dropping/cancelling it closes every pipe;
    // detached reader tasks cannot outlive a job and retain temporary files.
    let out = drain(stdout, MAX_OUTPUT, true);
    let err = drain(stderr, 64 * 1024, false);
    let stdin = child.stdin.take();
    let write = async move {
        if let Some(mut stdin) = stdin {
            if let Some(input) = input {
                tokio::time::timeout(Duration::from_secs(5), stdin.write_all(&input))
                    .await
                    .map_err(|_| "process_input_timeout")?
                    .map_err(|_| "process_input_failed")?;
            }
        }
        Ok::<_, String>(())
    };
    tokio::pin!(out, err, write);
    let deadline = tokio::time::sleep(budget);
    tokio::pin!(deadline);
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut status = None;
    let mut output = None;
    let mut errors = None;
    let mut wrote = false;
    let outcome = loop {
        if let Some(status) = status.as_ref() {
            if output.is_some() && errors.is_some() {
                break if allow_failure || std::process::ExitStatus::success(status) {
                    Ok(())
                } else {
                    Err("process_failed".into())
                };
            }
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break Err("cancelled".into()),
            _ = &mut deadline => break Err("process_timeout".into()),
            result = &mut out, if output.is_none() => match result {Ok(bytes)=>output=Some(bytes),Err(error)=>break Err(error)},
            result = &mut err, if errors.is_none() => match result {Ok(bytes)=>errors=Some(bytes),Err(error)=>break Err(error)},
            result = &mut write, if !wrote => match result {Ok(())=>wrote=true,Err(error)=>break Err(error)},
            result = child.wait(), if status.is_none() => match result {
                Ok(value) => { status=Some(value); drop(lifetime.take()); },
                Err(_) => break Err("process_wait_failed".into()),
            },
            _ = ticker.tick() => {
                // DB/account checks may block: cancellation and the watchdog must
                // still remain responsive while checking whether to preempt.
                let reason = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Some("cancelled".into()),
                    _ = &mut deadline => Some("process_timeout".into()),
                    reason = interrupt() => reason,
                };
                if let Some(reason) = reason { break Err(reason); }
            }
        }
    };
    // Kill descendants first, so inherited pipes cannot hold the wait open.
    drop(lifetime.take());
    if outcome.is_err() {
        let _ = child.start_kill();
        tokio::time::timeout(Duration::from_secs(3), child.wait())
            .await
            .map_err(|_| "process_reap_timeout")?
            .map_err(|_| "process_wait_failed")?;
    }
    outcome?;
    Ok((output.unwrap_or_default(), errors.unwrap_or_default()))
}

pub async fn probe<R: Runtime>(
    app: &AppHandle<R>,
    path: &Path,
    job: &Job,
    cancel: &CancellationToken,
) -> Result<f64, String> {
    let mut cmd = command(crate::audio::ffmpeg::find_ffmpeg_path().ok_or("decoder_unavailable")?);
    cmd.args(["-nostdin", "-hide_banner", "-i"]).arg(path);
    let (_, stderr) = run(app, cmd, None, job, cancel, Duration::from_secs(30), true).await?;
    probe_duration(&String::from_utf8_lossy(&stderr))
}

fn probe_duration(metadata: &str) -> Result<f64, String> {
    if !metadata
        .lines()
        .any(|line| line.contains("Audio:") && line.contains("stereo"))
    {
        return Err("channel_mapping_unavailable".into());
    }
    let value = metadata
        .split("Duration: ")
        .nth(1)
        .and_then(|s| s.split(',').next())
        .ok_or("invalid_audio")?;
    let values: Vec<f64> = value
        .trim()
        .split(':')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid_audio")?;
    if values.len() != 3
        || values.iter().any(|v| !v.is_finite() || *v < 0.0)
        || values[1] >= 60.0
        || values[2] >= 60.0
    {
        return Err("invalid_audio".into());
    }
    let duration = values[0] * 3600.0 + values[1] * 60.0 + values[2];
    if !duration.is_finite() || duration <= 0.0 {
        return Err("invalid_audio".into());
    }
    if duration > MAX_DURATION {
        return Err("unsupported_duration".into());
    }
    Ok(duration)
}

pub async fn decode<R: Runtime>(
    app: &AppHandle<R>,
    input: &Path,
    output: &Path,
    channel: Channel,
    job: &Job,
    cancel: &CancellationToken,
    budget: Duration,
) -> Result<(), String> {
    let mut cmd = command(crate::audio::ffmpeg::find_ffmpeg_path().ok_or("decoder_unavailable")?);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(input)
        .args([
            "-vn",
            "-af",
            if channel == Channel::Microphone {
                "pan=mono|c0=c0"
            } else {
                "pan=mono|c0=c1"
            },
            "-ar",
            "16000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            "-t",
            // Decode a tiny sentinel beyond the limit: ffmpeg prints container
            // duration rounded to centiseconds. Never silently truncate an
            // actually longer recording to an apparently supported duration.
            "5400.001",
            "-f",
            "wav",
        ])
        .arg(output);
    run(app, cmd, None, job, cancel, budget, false).await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HelperTurn {
    start_secs: f64,
    end_secs: f64,
    cluster_id: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HelperResult {
    protocol_version: u32,
    job_id: String,
    generation: i64,
    model_pack_id: String,
    channel: Channel,
    engine_version: String,
    duration_secs: f64,
    turns: Vec<HelperTurn>,
}

/// Inspect only bounded RIFF headers, seeking over PCM rather than loading it.
/// This accepts the exact PCM16/mono/16k WAV contract produced by `decode`.
fn wav_duration(reader: &mut (impl Read + Seek), file_len: u64) -> Result<f64, String> {
    let mut header = [0u8; 12];
    reader
        .read_exact(&mut header)
        .map_err(|_| "invalid_audio")?;
    if &header[..4] != b"RIFF"
        || &header[8..] != b"WAVE"
        || u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64 + 8 != file_len
    {
        return Err("invalid_audio".into());
    }
    let mut offset = 12u64;
    let mut format_seen = false;
    let mut frames = None;
    for _ in 0..128 {
        if offset == file_len {
            break;
        }
        if file_len.saturating_sub(offset) < 8 {
            return Err("invalid_audio".into());
        }
        reader
            .seek(SeekFrom::Start(offset))
            .map_err(|_| "invalid_audio")?;
        let mut chunk = [0u8; 8];
        reader.read_exact(&mut chunk).map_err(|_| "invalid_audio")?;
        let size = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as u64;
        let end = offset + 8 + size + size % 2;
        if end > file_len {
            return Err("invalid_audio".into());
        }
        match &chunk[..4] {
            b"fmt " => {
                if format_seen || !(16..=64).contains(&size) {
                    return Err("invalid_audio".into());
                }
                let mut fmt = [0u8; 16];
                reader.read_exact(&mut fmt).map_err(|_| "invalid_audio")?;
                let u16_at = |n| u16::from_le_bytes([fmt[n], fmt[n + 1]]);
                let u32_at = |n| u32::from_le_bytes(fmt[n..n + 4].try_into().unwrap());
                if u16_at(0) != 1
                    || u16_at(2) != 1
                    || u32_at(4) != 16000
                    || u32_at(8) != 32000
                    || u16_at(12) != 2
                    || u16_at(14) != 16
                {
                    return Err("invalid_audio".into());
                }
                format_seen = true;
            }
            b"data" => {
                if frames.is_some() || size == 0 || size % 2 != 0 {
                    return Err("invalid_audio".into());
                }
                if size / 2 > 5400 * 16000 {
                    return Err("unsupported_duration".into());
                }
                frames = Some(size / 2);
            }
            _ => {}
        }
        offset = end;
    }
    if offset != file_len || !format_seen {
        return Err("invalid_audio".into());
    }
    Ok(frames.ok_or("invalid_audio")? as f64 / 16000.0)
}

async fn decoded_duration(wav: &Path) -> Result<f64, String> {
    let wav = wav.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut file = std::fs::File::open(wav).map_err(|_| "invalid_audio")?;
        let length = file.metadata().map_err(|_| "invalid_audio")?.len();
        wav_duration(&mut file, length)
    })
    .await
    .map_err(|_| "invalid_audio".to_string())?
}

fn validate_helper_duration(actual: f64, expected: f64) -> Result<(), String> {
    if !actual.is_finite() || actual <= 0.0 || (actual - expected).abs() > 1.0 / 16000.0 {
        return Err("invalid_helper_duration".into());
    }
    Ok(())
}

pub async fn infer<R: Runtime>(
    app: &AppHandle<R>,
    wav: &Path,
    model_dir: &Path,
    channel: Channel,
    job: &Job,
    cancel: &CancellationToken,
    budget: Duration,
) -> Result<ChannelTurns, String> {
    let expected_duration = decoded_duration(wav).await?;
    let pack = super::models::manifest()?;
    let request = serde_json::json!({"protocol_version":1,"job_id":job.id,"generation":job.generation,
        "model_pack_id":pack.id,"channel":channel,"input_path":wav,"model_dir":model_dir,
        "settings":{"provider":"cpu","num_threads":1,"clustering_threshold":0.5,"min_duration_on":0.3,"min_duration_off":0.5}});
    let (output, _) = run(
        app,
        command(helper_path(app)?),
        Some(serde_json::to_vec(&request).map_err(|_| "protocol_error")?),
        job,
        cancel,
        budget,
        false,
    )
    .await?;
    let result: HelperResult =
        serde_json::from_slice(&output).map_err(|_| "invalid_helper_output")?;
    if result.protocol_version != 1
        || result.job_id != job.id
        || result.generation != job.generation
        || result.model_pack_id != pack.id
        || result.channel != channel
        || result.engine_version != pack.engine_version
    {
        return Err("invalid_helper_identity".into());
    }
    validate_helper_duration(result.duration_secs, expected_duration)?;
    Ok(ChannelTurns {
        channel,
        duration: expected_duration,
        turns: result
            .turns
            .into_iter()
            .map(|t| RawTurn {
                start: t.start_secs,
                end: t.end_secs,
                speaker: t.cluster_id,
            })
            .collect(),
    })
}

#[cfg(target_os = "windows")]
struct ProcessLifetime(isize);
#[cfg(target_os = "windows")]
impl ProcessLifetime {
    fn attach(pid: u32) -> Result<Self, String> {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::{JobObjects::*, Threading::*},
        };
        unsafe {
            let job = CreateJobObjectW(None, None).map_err(|_| "process_guard_failed")?;
            let guard = Self(job.0 as isize);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
            .map_err(|_| "process_guard_failed")?;
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)
                .map_err(|_| "process_guard_failed")?;
            let attached = AssignProcessToJobObject(job, process);
            let _ = CloseHandle(process);
            attached.map_err(|_| "process_guard_failed")?;
            Ok(guard)
        }
    }
}
#[cfg(target_os = "windows")]
impl Drop for ProcessLifetime {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(
                self.0 as *mut _,
            ));
        }
    }
}
#[cfg(not(target_os = "windows"))]
struct ProcessLifetime;
#[cfg(not(target_os = "windows"))]
impl ProcessLifetime {
    fn attach(_: u32) -> Result<Self, String> {
        Ok(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm_header(frames: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + frames * 2).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(16000u32.to_le_bytes());
        bytes.extend(32000u32.to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend((frames * 2).to_le_bytes());
        bytes
    }

    #[test]
    fn wav_duration_counts_frames_and_skips_metadata_without_reading_pcm() {
        let mut bytes = pcm_header(16001);
        // Padded odd-size RIFF metadata before the data chunk, as real WAV
        // encoders can emit. The PCM itself is deliberately absent from Cursor;
        // its byte extent is checked against the file metadata supplied by host.
        let mut metadata = b"JUNK".to_vec();
        metadata.extend(3u32.to_le_bytes());
        metadata.extend([1, 2, 3, 0]);
        bytes.splice(36..36, metadata);
        let length = 44 + 12 + 16001 * 2;
        bytes[4..8].copy_from_slice(&(length as u32 - 8).to_le_bytes());
        assert_eq!(
            wav_duration(&mut std::io::Cursor::new(bytes), length).unwrap(),
            16001.0 / 16000.0
        );
    }

    #[test]
    fn wav_duration_rejects_long_truncated_or_wrong_format_audio() {
        let too_long = 5400 * 16000 + 1;
        assert_eq!(
            wav_duration(
                &mut std::io::Cursor::new(pcm_header(too_long)),
                44 + too_long as u64 * 2
            )
            .unwrap_err(),
            "unsupported_duration"
        );
        assert_eq!(
            wav_duration(&mut std::io::Cursor::new(pcm_header(16000)), 44).unwrap_err(),
            "invalid_audio"
        );
        for (offset, value) in [(20, 3), (22, 2), (24, 1), (32, 4), (34, 32)] {
            let mut bytes = pcm_header(16000);
            bytes[offset] = value;
            assert_eq!(
                wav_duration(&mut std::io::Cursor::new(bytes), 32044).unwrap_err(),
                "invalid_audio"
            );
        }
        assert_eq!(
            wav_duration(&mut std::io::Cursor::new(pcm_header(0)), 44).unwrap_err(),
            "invalid_audio"
        );
    }

    #[test]
    fn helper_duration_must_match_decoded_frames() {
        assert!(validate_helper_duration(2.0, 2.0).is_ok());
        assert!(validate_helper_duration(2.0 + 0.5 / 16000.0, 2.0).is_ok());
        for value in [1.0, 2.0 + 2.0 / 16000.0, 0.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                validate_helper_duration(value, 2.0).unwrap_err(),
                "invalid_helper_duration"
            );
        }
    }

    #[test]
    fn rejects_legacy_channels_and_excess_duration() {
        assert_eq!(
            probe_duration("Duration: 00:12:34.50, start: 0\nAudio: aac, 48000 Hz, stereo")
                .unwrap(),
            754.5
        );
        assert_eq!(
            probe_duration("Duration: 00:12:34.50,\nAudio: aac, 48000 Hz, mono").unwrap_err(),
            "channel_mapping_unavailable"
        );
        assert_eq!(
            probe_duration("Duration: 01:30:01.00,\nAudio: aac, stereo").unwrap_err(),
            "unsupported_duration"
        );
        assert!(probe_duration("Duration: N/A,\nAudio: aac, stereo").is_err());
        assert!(probe_duration("Duration: 00:70:00.00,\nAudio: aac, stereo").is_err());
        assert!(probe_duration("Duration: 00:-1:30.00,\nAudio: aac, stereo").is_err());
    }

    #[tokio::test]
    async fn stdout_is_rejected_but_diagnostics_are_truncated() {
        let bytes = &b"12345"[..];
        assert_eq!(
            drain(bytes, 4, true).await.unwrap_err(),
            "process_output_limit"
        );
        assert_eq!(drain(bytes, 4, false).await.unwrap(), b"1234");
        assert_eq!(drain(&b"1234"[..], 4, true).await.unwrap(), b"1234");
    }

    #[cfg(target_os = "windows")]
    fn sleeping_process() -> Command {
        let mut cmd = command("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 30",
        ]);
        cmd
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn cancellation_reaps_process_even_while_account_check_is_stalled() {
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let trigger = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            signal.cancel();
        });
        let began = std::time::Instant::now();
        let outcome = run_process(
            sleeping_process(),
            None,
            &cancel,
            Duration::from_secs(30),
            false,
            || std::future::pending(),
        )
        .await;
        trigger.await.unwrap();
        assert_eq!(outcome.unwrap_err(), "cancelled");
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn watchdog_reaps_an_unresponsive_native_process() {
        let began = std::time::Instant::now();
        let outcome = run_process(
            sleeping_process(),
            None,
            &CancellationToken::new(),
            Duration::from_millis(100),
            false,
            || async { None },
        )
        .await;
        assert_eq!(outcome.unwrap_err(), "process_timeout");
        assert!(began.elapsed() < Duration::from_secs(5));
    }
}
