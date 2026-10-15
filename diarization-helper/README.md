# Local diarization helper

Windows x64, CPU only. One recording channel per process. The helper has no
network client, downloads, audio decoder, account state, or persistence. Maity
owns these concerns and kills/reaps the helper for cancellation and preemption.

The isolated Cargo workspace uses a minimal C ABI adapter to **sherpa-onnx
1.13.8**, dynamically loading the adjacent, hash-pinned native DLL. Native
ONNX Runtime **1.28.2** stays in this process and private directory, independent
of Maity's `ort`. Cargo.lock pins the Rust dependency graph.

The official Windows x64 MD Release no-TTS archive is pinned in `native-lock.json`.
Version 1.13.8 includes the upstream TopkIndex bounds correction
([PR #3628](https://github.com/k2-fsa/sherpa-onnx/pull/3628)). The adapter uses
the archive's new 80-byte configuration and 16-byte segment ABI, explicitly
keeps the window shift at 0.1, and disables confidence computation. Model
thread counts follow the validated request settings.

## Build and packaging

From the repository root:

```powershell
cargo test --manifest-path diarization-helper/Cargo.toml --locked
node frontend/scripts/stage-diarization-windows.js
node frontend/scripts/smoke-diarization.js <model-directory> <fixture.wav>
```

The staging script verifies both the upstream archive and extracted DLL sizes
and SHA-256 hashes, builds the helper in release mode, stages all native/CRT
dependencies and notices into `frontend/src-tauri/binaries/diarization/` and
`msix_staging/diarization/`, then checks PE imports. It skips other platforms.
Windows packaging maps that entire directory to `diarization/` beside Maity.
Tauri's Windows bundler signs the helper and resource DLLs through the existing `sign-windows.ps1` hook; Store uses package signing.
Model weights are not bundled. `model-pack.json` specifies the two immutable
Hugging Face revisions, hashes, sizes, licenses, and fixed settings.

## IPC version 1

Write one JSON object to stdin, then close stdin. Maximum request size: 16 KiB.

```json
{
  "protocol_version": 1,
  "job_id": "opaque-id",
  "generation": 1,
  "model_pack_id": "sherpa-pyannote3-eres2net-v1",
  "channel": "microphone",
  "input_path": "C:\\private-job\\audio.wav",
  "model_dir": "C:\\private-models\\sherpa-pyannote3-eres2net-v1",
  "settings": {
    "provider": "cpu",
    "num_threads": 2,
    "clustering_threshold": 0.7,
    "min_duration_on": 0.3,
    "min_duration_off": 0.5
  }
}
```

Both paths must be absolute. Maity validates their containment/ownership and
model hashes before invocation. Audio must be mono 16 kHz PCM16 or float32,
nonempty, finite, within [-1, 1], and no longer than 90 minutes. The original
timeline includes silence. `channel` is `microphone` or `system`; generation is
a positive integer. Unknown fields, versions, packs, or settings are rejected.
The helper fixes the window shift to 0.1 of its window size. Clustering count
is automatic.

The current CPU settings use two threads and threshold 0.7, selected against
annotated fixtures and checked on a reserved interval. See
[`tuning-measurement.json`](tuning-measurement.json) and
[`docs/DIARIZACION_LOCAL.md`](../docs/DIARIZACION_LOCAL.md) for errors, provenance
and limitations. The weights are unchanged; Spanish quality remains to be
validated with annotated recordings.

Success exits 0 and writes one JSON object containing `protocol_version`,
`job_id`, `generation`, `model_pack_id`, `channel`, `engine_version`,
`duration_secs`, and `turns: [{start_secs, end_secs, cluster_id}]`. Output is
validated before serialization. Speaker IDs remain channel-local. Errors exit
1 and write a bounded `error_code` to stderr. Native diagnostics and an
`inference` stage marker also use stderr. Drain stdout and stderr concurrently.
Terminate the process to cancel: do not wait for an inference callback.

## Verification recorded 2026-10-14

Historical 1.12.15 Windows x64 smoke on AMD Ryzen 5 5600H, one thread per model
(these measurements do not describe the updated 1.13.8 runtime):

- English upstream 16-second fixture: four turns, two speakers, 2.981 seconds
  total helper wall time (RTF 0.186), fresh model load.
- Three seconds of silence: no turns. Unknown protocol: rejected.
- Forced termination at native inference: process reaped in 6 ms.
- Helper EXE: 334,336 bytes. Three native DLLs: 13,685,312 bytes.
- Model weights: 45,586,674 bytes total. Hashes verified against downloaded bytes.
- Focused Rust tests and native PE dependency checks passed.
- A separate instrumented run is persisted in `smoke-measurement.json`:
  3.528 seconds and 158,011,392 bytes peak helper RSS (about 151 MiB).
  Duration is checked against the WAV's exact 256,000-frame count.

Fixture provenance:
`https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf/1-two-speakers-en.wav`
(512,044 bytes; SHA-256
`f1c877dc01595e28be7147bf2fe38e5268147a868bf3fdb5c37b97f5940e21f3`).
Download locally for the smoke; recordings and downloaded models remain ignored.

This is a functional smoke, **not** a Spanish accuracy benchmark. The required
annotated Spanish corpus, DER/attribution scoring, 60/90-minute stress cases,
8 GiB pressure measurements, total app memory, and clean installed-machine
validation remain release gates. Do not infer production accuracy from this clip.

`benchmark.py` uses only Python's standard library as a development tool. It
runs caller-supplied WAVs sequentially and records wall time, aggregate RTF,
peak helper RSS, speaker count, and turns for external annotation scoring:

```powershell
python diarization-helper/benchmark.py --models <directory> --output <report.json> <clip1.wav> <clip2.wav>
```

The benchmark does not run inside the application and Python is not shipped.
