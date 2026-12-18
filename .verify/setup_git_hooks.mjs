#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');

if (fs.existsSync(path.join(repoRoot, '.git'))) {
  try {
    execFileSync('git', ['config', 'core.hooksPath', '.githooks'], {
      cwd: repoRoot,
      stdio: 'ignore',
    });
  } catch {
    // Non-fatal if git config cannot be written in restricted environments
  }
}

for (const hook of ['pre-commit', 'commit-msg', 'pre-push']) {
  const hookPath = path.join(repoRoot, '.githooks', hook);
  if (fs.existsSync(hookPath)) {
    try {
      fs.chmodSync(hookPath, 0o755);
    } catch {
      // Non-fatal on platforms without POSIX mode bits
    }
  }
}
