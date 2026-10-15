'use strict';
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const FORBIDDEN_LOAD_TIME = ['directml.dll', 'd3d12.dll', 'dxcore.dll', 'dxgi.dll'];

function forbiddenLoadTime(file, bytes, root) {
  // ORT's CPU build discovers hardware using system DXGI. Permit it only for
  // the exact private, hash-pinned DLL before packaging/signing. Never broaden
  // the main application's DirectML delay-load policy or skip CRT validation.
  const expected = path.join(root, 'frontend/src-tauri/binaries/diarization/onnxruntime.dll');
  if (path.resolve(file).toLowerCase() !== path.resolve(expected).toLowerCase()) {
    return FORBIDDEN_LOAD_TIME;
  }
  try {
    if (fs.realpathSync(file).toLowerCase() !== path.resolve(expected).toLowerCase()) {
      return FORBIDDEN_LOAD_TIME;
    }
    const lock = JSON.parse(fs.readFileSync(path.join(root, 'diarization-helper/native-lock.json'), 'utf8'));
    const entry = lock.files.find(item => item.filename === 'onnxruntime.dll');
    if (entry && bytes.length === entry.size_bytes
        && crypto.createHash('sha256').update(bytes).digest('hex') === entry.sha256) {
      return FORBIDDEN_LOAD_TIME.filter(name => name !== 'dxgi.dll');
    }
  } catch (_) {
    // Missing or malformed manifest fails closed under the default policy.
  }
  return FORBIDDEN_LOAD_TIME;
}

module.exports = { forbiddenLoadTime };
