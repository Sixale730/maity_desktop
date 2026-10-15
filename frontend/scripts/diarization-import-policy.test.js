'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { forbiddenLoadTime } = require('./diarization-import-policy');

test('DXGI exception requires the private path, exact size and locked hash', () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'maity-import-policy-')));
  try {
    const file = path.join(root, 'frontend/src-tauri/binaries/diarization/onnxruntime.dll');
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.mkdirSync(path.join(root, 'diarization-helper'));
    const bytes = Buffer.from('fixture-native-content');
    fs.writeFileSync(file, bytes);
    const manifest = path.join(root, 'diarization-helper/native-lock.json');
    const entry = { filename: 'onnxruntime.dll', size_bytes: bytes.length,
      sha256: crypto.createHash('sha256').update(bytes).digest('hex') };
    const write = item => fs.writeFileSync(manifest, JSON.stringify({ files: [item] }));
    write(entry);
    assert.deepEqual(forbiddenLoadTime(file, bytes, root), ['directml.dll', 'd3d12.dll', 'dxcore.dll']);
    for (const other of ['target/debug/maity-desktop.exe', 'onnxruntime.dll', 'frontend/src-tauri/binaries/diarization/diarization-helper.exe']) {
      assert.ok(forbiddenLoadTime(path.join(root, other), bytes, root).includes('dxgi.dll'));
    }
    const tampered = Buffer.from(bytes);
    tampered[0] ^= 1;
    assert.ok(forbiddenLoadTime(file, tampered, root).includes('dxgi.dll'));
    write({ ...entry, size_bytes: bytes.length + 1 });
    assert.ok(forbiddenLoadTime(file, bytes, root).includes('dxgi.dll'));
    fs.writeFileSync(manifest, '{invalid');
    assert.ok(forbiddenLoadTime(file, bytes, root).includes('dxgi.dll'));
    fs.unlinkSync(manifest);
    assert.ok(forbiddenLoadTime(file, bytes, root).includes('dxgi.dll'));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
