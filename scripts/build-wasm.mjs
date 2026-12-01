#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const MAX_WASM_BYTES = 256 * 1024;
const repoRoot = path.resolve(import.meta.dirname, '..');
const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
};

function run(cmd, args) {
  console.log(`> ${cmd} ${args.join(' ')}`);
  execFileSync(cmd, args, {
    cwd: repoRoot,
    env: enrichedEnv,
    stdio: 'inherit',
  });
}

function hasCommand(cmd) {
  try {
    execFileSync(cmd, ['--version'], {
      cwd: repoRoot,
      env: enrichedEnv,
      stdio: 'ignore',
    });
    return true;
  } catch {
    return false;
  }
}

if (!hasCommand('wasm-opt')) {
  console.error(
    'ERROR: required tool `wasm-opt` (Binaryen) was not found on PATH. Install Binaryen and ensure `wasm-opt` is executable.',
  );
  process.exit(1);
}

run('cargo', [
  'build',
  '-p',
  'xcad-core',
  '--lib',
  '--profile',
  'wasm-release',
  '--target',
  'wasm32-unknown-unknown',
]);

const outDir = path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'pkg');
fs.mkdirSync(outDir, { recursive: true });

const inputWasm = path.join(
  repoRoot,
  'target',
  'wasm32-unknown-unknown',
  'wasm-release',
  'xcad_core.wasm',
);

run('wasm-bindgen', [
  '--target',
  'web',
  '--out-dir',
  outDir,
  inputWasm,
]);

const outputWasm = path.join(outDir, 'xcad_core_bg.wasm');
run('wasm-opt', [
  '-Oz',
  '--enable-bulk-memory',
  '--enable-nontrapping-float-to-int',
  '--enable-sign-ext',
  '--enable-mutable-globals',
  outputWasm,
  '-o',
  outputWasm,
]);

const stat = fs.statSync(outputWasm);
const kib = (stat.size / 1024).toFixed(2);
console.log(`xcad_core_bg.wasm size: ${stat.size} bytes (${kib} KiB, limit ${MAX_WASM_BYTES} bytes)`);

if (stat.size >= MAX_WASM_BYTES) {
  console.error(`ERROR: WASM bundle size ${stat.size} exceeds ${MAX_WASM_BYTES} bytes.`);
  process.exit(1);
}
