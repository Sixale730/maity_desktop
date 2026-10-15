#!/usr/bin/env node
// Windows-only private runtime. Do not put sherpa's onnxruntime.dll alongside
// Maity: the Tauri process has its own independently versioned ONNX Runtime.
'use strict';
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { execFileSync } = require('child_process');

if (process.platform !== 'win32') process.exit(0);
const root = path.resolve(__dirname, '../..');
const helper = path.join(root, 'diarization-helper');
const lock = require(path.join(helper, 'native-lock.json'));
const cache = path.join(helper, 'downloads');
const destination = path.join(root, 'frontend/src-tauri/binaries/diarization');
const msix = path.join(root, 'msix_staging/diarization');
function run(exe, args, options = {}) {
  execFileSync(exe, args, { cwd: root, stdio: 'inherit', windowsHide: true, ...options });
}
function valid(file, expected) {
  return fs.existsSync(file) && fs.statSync(file).size === expected.size_bytes
    && crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex') === expected.sha256;
}
function main() {
  run(process.execPath, ['--test', path.join(__dirname, 'diarization-import-policy.test.js')]);
  fs.mkdirSync(cache, { recursive: true });
  const archive = path.join(cache, 'native.tar.bz2');
  if (!valid(archive, lock)) {
    const partial = archive + '.partial';
    run('curl.exe', ['--fail', '--location', '--retry', '3', '--proto', '=https',
      '--output', partial, lock.url]);
    if (!valid(partial, lock)) throw new Error('Native archive size/hash mismatch');
    fs.renameSync(partial, archive);
  }
  // Extract only known DLL members from a hash-verified archive.
  const nativeDir = path.join(cache, lock.archive_root, 'lib');
  if (lock.files.some(file => !valid(path.join(nativeDir, file.filename), file))) {
    run(path.join(process.env.SystemRoot || 'C:\\Windows', 'System32/tar.exe'),
      ['-xjf', archive, '-C', cache, ...lock.files.map(f => `${lock.archive_root}/lib/${f.filename}`)]);
  }
  run('cargo', ['build', '--release', '--locked', '--manifest-path', path.join(helper, 'Cargo.toml')], {
    env: { ...process.env, CARGO_TARGET_DIR: path.join(helper, 'target') },
  });
  // Put CRT dependencies next to the helper as well as Maity. The loader does
  // not search the parent directory when launching an executable in a subdir.
  run(process.execPath, [path.join(__dirname, 'stage-vcredist.js')]);
  fs.mkdirSync(destination, { recursive: true });
  fs.mkdirSync(msix, { recursive: true });
  const stage = (source, name) => {
    fs.copyFileSync(source, path.join(destination, name));
    fs.copyFileSync(source, path.join(msix, name));
  };
  stage(path.join(helper, 'target/release/diarization-helper.exe'), 'diarization-helper.exe');
  for (const file of lock.files) {
    const source = path.join(nativeDir, file.filename);
    if (!valid(source, file)) throw new Error(`Native DLL verification failed: ${file.filename}`);
    stage(source, file.filename);
  }
  const crtDir = path.join(root, 'frontend/src-tauri/vcredist');
  for (const name of fs.readdirSync(crtDir).filter(n => n.endsWith('.dll'))) stage(path.join(crtDir, name), name);
  for (const name of fs.readdirSync(path.join(helper, 'licenses'))) stage(path.join(helper, 'licenses', name), name);
  for (const name of ['model-pack.json', 'native-lock.json']) stage(path.join(helper, name), name);
  stage(path.join(helper, 'THIRD-PARTY-NOTICES.txt'), 'THIRD-PARTY-NOTICES.txt');
  for (const name of ['diarization-helper.exe', ...lock.files.map(f => f.filename)]) {
    run(process.execPath, [path.join(__dirname, 'lint-exe-imports.js'), '--exe', path.join(destination, name)]);
  }
  console.log('[diarization] Staged pinned helper/runtime and notices for NSIS + MSIX.');
}
try { main(); } catch (error) {
  console.error(`[diarization] ${error.message}`);
  process.exit(1);
}
