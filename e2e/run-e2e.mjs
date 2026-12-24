#!/usr/bin/env node
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');
const suppliedDir = process.env.XCAD_E2E_TEMP_DIR?.trim();
const tempDir = suppliedDir || fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-e2e-data-'));
const extraArgs = process.argv.slice(2);

const env = {
  ...process.env,
  XCAD_E2E_TEMP_DIR: tempDir,
};

async function removeTempDir(dir) {
  if (!dir || !fs.existsSync(dir)) return;
  for (let attempt = 0; attempt < 20; attempt += 1) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 150));
    }
  }
}

if (extraArgs.length === 0) {
  const helperExitCode = await new Promise((resolve) => {
    const helperChild = spawn(
      process.execPath,
      ['--test', 'e2e/external-corpus-helpers.test.ts'],
      {
        cwd: repoRoot,
        env,
        stdio: 'inherit',
      },
    );
    helperChild.on('exit', (code) => resolve(code ?? 1));
    helperChild.on('error', () => resolve(1));
  });
  if (helperExitCode !== 0) {
    if (!suppliedDir) {
      await removeTempDir(tempDir);
    }
    process.exit(helperExitCode);
  }
}

const exitCode = await new Promise((resolve) => {
  const child =
    process.platform === 'win32'
      ? spawn('cmd.exe', ['/d', '/s', '/c', 'pnpm', 'exec', 'playwright', 'test', ...extraArgs], {
          cwd: repoRoot,
          env,
          stdio: 'inherit',
        })
      : spawn('pnpm', ['exec', 'playwright', 'test', ...extraArgs], {
          cwd: repoRoot,
          env,
          stdio: 'inherit',
        });

  child.on('exit', (code) => resolve(code ?? 1));
  child.on('error', () => resolve(1));
});

// Runs strictly AFTER Playwright shuts down webServer & child processes (safe on Windows locks).
if (!suppliedDir) {
  await removeTempDir(tempDir);
}

process.exit(exitCode);
