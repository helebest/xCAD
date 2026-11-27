#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');

function readGateConfig() {
  const gatePath = path.join(repoRoot, '.verify', 'gate.json');
  if (!fs.existsSync(gatePath)) {
    return { mode: 'observe', protectMain: true };
  }
  try {
    const parsed = JSON.parse(fs.readFileSync(gatePath, 'utf8'));
    return {
      mode: parsed.mode ?? 'observe',
      protectMain: parsed.protectMain !== false,
    };
  } catch {
    return { mode: 'observe', protectMain: true };
  }
}

function getActiveBranch() {
  try {
    return execFileSync('git', ['symbolic-ref', '--short', '-q', 'HEAD'], {
      cwd: repoRoot,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    }).trim();
  } catch {
    return null;
  }
}

function main() {
  const subcommand = process.argv[2];
  const { mode, protectMain } = readGateConfig();

  if (mode === 'off' || !protectMain || process.env.XCAD_ALLOW_MAIN_PUSH === '1') {
    process.exit(0);
  }

  if (subcommand === 'pre-commit') {
    const branch = getActiveBranch();
    if (branch === 'main' || branch === 'master') {
      console.error(
        `[xcad-git-guard] ERROR: Direct commits on '${branch}' are forbidden.\n` +
          `Create or switch to a topic branch first (e.g. git switch -c feat/<name>), commit there, and open a Pull Request.`,
      );
      process.exit(1);
    }
    process.exit(0);
  }

  if (subcommand === 'pre-push') {
    let stdin = '';
    try {
      stdin = fs.readFileSync(0, 'utf8');
    } catch {
      stdin = '';
    }

    const lines = stdin
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);

    if (lines.length === 0) {
      const branch = getActiveBranch();
      if (branch === 'main' || branch === 'master') {
        console.error(
          `[xcad-git-guard] ERROR: Direct git push from '${branch}' is forbidden.\n` +
            `Push a topic branch and merge via GitHub Pull Request.`,
        );
        process.exit(1);
      }
      process.exit(0);
    }

    for (const line of lines) {
      const parts = line.split(/\s+/);
      const remoteRef = parts[2] ?? '';
      if (remoteRef === 'refs/heads/main' || remoteRef === 'refs/heads/master') {
        console.error(
          `[xcad-git-guard] ERROR: Direct git push to '${remoteRef}' is forbidden.\n` +
            `Push a topic branch (e.g. git push -u origin feat/<name>) and merge via GitHub Pull Request.`,
        );
        process.exit(1);
      }
    }
    process.exit(0);
  }

  console.error(`Usage: node scripts/git-main-guard.mjs <pre-commit|pre-push>`);
  process.exit(1);
}

main();
