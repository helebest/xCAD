#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import os from 'node:os';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');
const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
};

function run(cmd, args, needsCmdOnWin = false) {
  console.log(`\n==> ${cmd} ${args.join(' ')}`);
  if (needsCmdOnWin && process.platform === 'win32') {
    execFileSync('cmd.exe', ['/d', '/s', '/c', cmd, ...args], {
      cwd: repoRoot,
      env: enrichedEnv,
      stdio: 'inherit',
    });
  } else {
    execFileSync(cmd, args, {
      cwd: repoRoot,
      env: enrichedEnv,
      stdio: 'inherit',
    });
  }
}

run('cargo', ['fmt', '--check']);
run('cargo', ['clippy', '--workspace', '--all-targets', '--', '-D', 'warnings']);
run('cargo', ['nextest', 'run', '--workspace']);
run('pnpm', ['-r', 'test'], true);
run('pnpm', ['-r', 'typecheck'], true);
