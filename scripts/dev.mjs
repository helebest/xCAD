#!/usr/bin/env node
import { spawn, execFileSync } from 'node:child_process';
import os from 'node:os';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');
const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
  // Local dev ergonomics only: bare `xcad-server` defaults to XCAD_AUTH_MODE=bearer,
  // empty CORS allowlist, and private/loopback webhook SSRF blocked.
  XCAD_AUTH_MODE: process.env.XCAD_AUTH_MODE ?? 'open',
  XCAD_CORS_ALLOWED_ORIGINS:
    process.env.XCAD_CORS_ALLOWED_ORIGINS ??
    'http://127.0.0.1:5173,http://localhost:5173,http://127.0.0.1:8095,http://localhost:8095',
  XCAD_OPENAPI_ALLOWED_HOSTS: process.env.XCAD_OPENAPI_ALLOWED_HOSTS ?? '127.0.0.1,localhost',
};

const children = [];
let shuttingDown = false;

function terminateAll(exitCode = 0) {
  if (shuttingDown) return;
  shuttingDown = true;
  for (const child of children) {
    if (child.exitCode !== null) continue;
    if (process.platform === 'win32' && child.pid) {
      try {
        execFileSync('taskkill', ['/pid', String(child.pid), '/t', '/f'], {
          stdio: 'ignore',
        });
      } catch {
        child.kill();
      }
    } else {
      child.kill('SIGTERM');
    }
  }
  process.exit(exitCode);
}

function startChild(label, command, args, useShell = false) {
  const child = spawn(command, args, {
    cwd: repoRoot,
    env: enrichedEnv,
    stdio: 'inherit',
    shell: useShell,
  });
  child.on('exit', (code) => {
    if (!shuttingDown) {
      console.error(`[${label}] exited with code ${code ?? 1}`);
      terminateAll(code ?? 1);
    }
  });
  children.push(child);
  return child;
}

process.on('SIGINT', () => terminateAll(0));
process.on('SIGTERM', () => terminateAll(0));

startChild('xcad-server', 'cargo', ['run', '-p', 'xcad-server']);
startChild('xcad-web', 'pnpm', ['--filter', '@xcad/web', 'dev'], process.platform === 'win32');
