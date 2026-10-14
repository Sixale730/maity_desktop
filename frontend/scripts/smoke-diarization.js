#!/usr/bin/env node
// Real inference smoke, not an accuracy benchmark. No network requests.
// node scripts/smoke-diarization.js [absolute-model-dir] [absolute-fixture.wav]
'use strict';
const fs = require('fs');
const path = require('path');
const os = require('os');
const assert = require('assert/strict');
const { spawn } = require('child_process');
const root = path.resolve(__dirname, '../..');
const pack = require(path.join(root, 'diarization-helper/model-pack.json'));
const helper = path.join(root, 'frontend/src-tauri/binaries/diarization/diarization-helper.exe');
const modelDir = path.resolve(process.argv[2] || path.join(root, 'diarization-helper/downloads'));
const fixture = path.resolve(process.argv[3] || path.join(root, 'diarization-helper/downloads/two-speakers.wav'));
function request(file) {
  return { protocol_version: 1, job_id: 'smoke-test', generation: 1,
    model_pack_id: pack.id, channel: 'system', input_path: file, model_dir: modelDir, settings: pack.settings };
}
function invoke(input, cancel = false) {
  return new Promise((resolve, reject) => {
    const child = spawn(helper, [], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] });
    const started = performance.now();
    let stdout = '', stderr = '', killedAt = null;
    const timeout = setTimeout(() => { child.kill(); reject(new Error('Helper watchdog expired')); }, 120_000);
    child.on('error', error => { clearTimeout(timeout); reject(error); });
    child.stdin.on('error', () => {}); // Invalid requests may close stdin early.
    child.stdout.on('data', b => { stdout += b; if (stdout.length > 8 * 1024 * 1024) child.kill(); });
    child.stderr.on('data', b => {
      stderr += b;
      if (cancel && stderr.includes('"stage":"inference"') && killedAt === null) {
        killedAt = performance.now(); child.kill();
      }
      if (stderr.length > 64 * 1024) stderr = stderr.slice(-64 * 1024);
    });
    child.on('close', code => {
      clearTimeout(timeout);
      resolve({ code, stdout, stderr, elapsed_ms: performance.now() - started,
        cancel_ms: killedAt === null ? null : performance.now() - killedAt });
    });
    child.stdin.end(JSON.stringify(input));
  });
}
function silence(file, seconds) {
  const count = seconds * 16000;
  const wav = Buffer.alloc(44 + count * 2);
  wav.write('RIFF'); wav.writeUInt32LE(wav.length - 8, 4); wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(16000, 24); wav.writeUInt32LE(32000, 28);
  wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write('data', 36);
  wav.writeUInt32LE(count * 2, 40); fs.writeFileSync(file, wav);
}
function durationFromFrames(file) {
  const bytes = fs.readFileSync(file);
  assert.equal(bytes.toString('ascii', 0, 4), 'RIFF');
  assert.equal(bytes.toString('ascii', 8, 12), 'WAVE');
  let format, dataBytes;
  for (let offset = 12; offset + 8 <= bytes.length;) {
    const id = bytes.toString('ascii', offset, offset + 4);
    const size = bytes.readUInt32LE(offset + 4);
    if (id === 'fmt ') format = {
      channels: bytes.readUInt16LE(offset + 10), sampleRate: bytes.readUInt32LE(offset + 12),
      frameBytes: bytes.readUInt16LE(offset + 20),
    };
    if (id === 'data') dataBytes = size;
    offset += 8 + size + (size % 2);
  }
  assert.ok(format && dataBytes !== undefined);
  assert.equal(format.channels, 1); assert.equal(format.sampleRate, 16000);
  assert.equal(dataBytes % format.frameBytes, 0);
  return (dataBytes / format.frameBytes) / format.sampleRate;
}
async function main() {
  if (process.platform !== 'win32') throw new Error('This smoke requires Windows x64');
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'maity-diarization-smoke-'));
  try {
    const normal = await invoke(request(fixture));
    assert.equal(normal.code, 0, normal.stderr);
    const result = JSON.parse(normal.stdout);
    assert.equal(result.job_id, 'smoke-test'); assert.equal(result.generation, 1);
    assert.equal(result.model_pack_id, pack.id); assert.equal(result.engine_version, pack.engine_version);
    assert.equal(result.duration_secs, durationFromFrames(fixture), 'Duration must equal exact WAV frame count');
    assert.ok(result.turns.length > 0, 'Speech fixture must produce real turns');
    for (const turn of result.turns) {
      assert.ok(turn.start_secs >= 0 && turn.end_secs > turn.start_secs);
      assert.ok(turn.end_secs <= result.duration_secs + 1 / 16000);
      assert.ok(Number.isInteger(turn.cluster_id) && turn.cluster_id >= 0);
    }
    const empty = path.join(folder, 'silence.wav'); silence(empty, 3);
    const quiet = await invoke(request(empty)); assert.equal(quiet.code, 0, quiet.stderr);
    assert.deepEqual(JSON.parse(quiet.stdout).turns, []);
    const invalid = request(fixture); invalid.protocol_version = 99;
    assert.notEqual((await invoke(invalid)).code, 0);
    // Kill at the native inference boundary, after successful model loading.
    const long = path.join(folder, 'long.wav'); silence(long, 300);
    const cancelled = await invoke(request(long), true);
    assert.ok(cancelled.cancel_ms !== null, 'Must reach real native inference');
    assert.ok(cancelled.cancel_ms < 5000, 'Cancellation/reaping exceeds five seconds');
    assert.notEqual(cancelled.code, 0); assert.equal(cancelled.stdout, '');
    console.log(JSON.stringify({ duration_secs: result.duration_secs, turns: result.turns.length,
      speakers: new Set(result.turns.map(t => t.cluster_id)).size,
      inference_wall_ms: Math.round(normal.elapsed_ms), cancel_and_reap_ms: Math.round(cancelled.cancel_ms),
      silence: 'passed', invalid_protocol: 'passed', offline: true }, null, 2));
  } finally {
    // Only the fresh, app-owned temp directory created above is removed.
    assert.ok(path.resolve(folder).startsWith(path.resolve(os.tmpdir()) + path.sep));
    fs.rmSync(folder, { recursive: true, force: true });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
