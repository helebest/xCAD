#!/usr/bin/env node
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');
const suppliedDataDir = process.env.XCAD_DATA_DIR?.trim();
const ownsDataDir = !suppliedDataDir;
const dataDir = suppliedDataDir || fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-e2e-data-'));
fs.mkdirSync(dataDir, { recursive: true });

const addr = process.env.XCAD_ADDR ?? '127.0.0.1:18090';
const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';

const env = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
  XCAD_ADDR: addr,
  XCAD_DATA_DIR: dataDir,
  XCAD_AUTH_MODE: 'open',
};

const exeSuffix = process.platform === 'win32' ? '.exe' : '';
const releaseBin = path.join(repoRoot, 'target', 'release', `xcad-server${exeSuffix}`);
const debugBin = path.join(repoRoot, 'target', 'debug', `xcad-server${exeSuffix}`);

const hasRelease = fs.existsSync(releaseBin);
const hasDebug = fs.existsSync(debugBin);

let command = 'cargo';
let args = ['run', '-p', 'xcad-server'];
if (hasRelease && hasDebug) {
  const relMtime = fs.statSync(releaseBin).mtimeMs;
  const dbgMtime = fs.statSync(debugBin).mtimeMs;
  command = relMtime >= dbgMtime ? releaseBin : debugBin;
  args = [];
} else if (hasRelease) {
  command = releaseBin;
  args = [];
} else if (hasDebug) {
  command = debugBin;
  args = [];
}

const child = spawn(command, args, {
  cwd: repoRoot,
  env,
  stdio: 'inherit',
});

function cleanup(code = 0) {
  try {
    if (child.exitCode === null) {
      child.kill();
    }
  } catch {
    // Ignore kill errors during shutdown.
  }
  if (ownsDataDir) {
    try {
      fs.rmSync(dataDir, { recursive: true, force: true });
    } catch {
      // Ignore temp cleanup errors if handles are still releasing.
    }
  }
  process.exit(code);
}

process.on('SIGINT', () => cleanup(0));
process.on('SIGTERM', () => cleanup(0));
child.on('exit', (code) => cleanup(code ?? 0));
