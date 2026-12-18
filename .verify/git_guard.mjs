#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {
  appendGateLog,
  getActiveBranch,
  hasLockedFilesAuthorization,
  hasValidRegularTrailer,
  hasValidWaiver,
  normalizeForCompare,
  readGateConfig,
  validateEvidenceFile,
} from './commit_gate.mjs';
import {
  EMPTY_TREE_SHA,
  LOCKED_PATTERNS,
  matchesAnyGlob,
  resolveBaseRef,
  toPosixPath,
} from './triggers.mjs';

const repoRoot = path.resolve(import.meta.dirname, '..');

function runGit(args) {
  return execFileSync('git', args, {
    cwd: repoRoot,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    maxBuffer: 32 * 1024 * 1024,
  });
}

function stripGitComments(rawText) {
  return rawText
    .split(/\r?\n/)
    .filter((line) => !line.startsWith('#'))
    .join('\n');
}

function getStagedLockedFiles() {
  let out = '';
  try {
    out = runGit(['diff', '--cached', '--name-only', '--no-renames', '-z']);
  } catch {
    return [];
  }
  const files = out
    .split('\0')
    .map((entry) => toPosixPath(entry))
    .filter(Boolean);
  return [...new Set(files.filter((f) => matchesAnyGlob(f, LOCKED_PATTERNS)))];
}

function getCommitLockedFiles(sha) {
  let out = '';
  try {
    out = runGit(['diff-tree', '--no-commit-id', '--name-only', '--no-renames', '-r', '-z', '--root', sha]);
  } catch {
    return [];
  }
  const files = out
    .split('\0')
    .map((entry) => toPosixPath(entry))
    .filter(Boolean);
  return [...new Set(files.filter((f) => matchesAnyGlob(f, LOCKED_PATTERNS)))];
}

function enforceNotMainBranch(protectMain, allowMainOverride) {
  if (!protectMain || allowMainOverride) return;
  const branch = getActiveBranch(repoRoot);
  if (branch === 'main' || branch === 'master') {
    console.error(
      `[xcad-git-guard] ERROR: Direct commits on '${branch}' are forbidden.\n` +
        `Create or switch to a topic branch first (e.g. git switch -c feat/<name>), commit there, and open a Pull Request.`,
    );
    process.exit(1);
  }
}

function handlePreCommit(protectMain, allowMainOverride) {
  enforceNotMainBranch(protectMain, allowMainOverride);
  process.exit(0);
}

function handleCommitMsg(mode, protectMain, allowMainOverride, msgFileArg) {
  enforceNotMainBranch(protectMain, allowMainOverride);

  if (!msgFileArg) {
    console.error('Usage: node .verify/git_guard.mjs commit-msg <commit-msg-file>');
    process.exit(1);
  }

  const resolvedMsgPath = path.resolve(repoRoot, msgFileArg);
  let rawMsg = '';
  try {
    rawMsg = fs.readFileSync(resolvedMsgPath, 'utf8');
  } catch (err) {
    console.error(`[xcad-git-guard] ERROR: Unable to read commit message file: ${err.message}`);
    process.exit(1);
  }

  const cleanMsg = stripGitComments(rawMsg);
  const stagedLocked = getStagedLockedFiles();
  const lockedAuth = hasLockedFilesAuthorization(cleanMsg);

  if (stagedLocked.length > 0) {
    if (!lockedAuth) {
      const detail = `Locked verification file(s) staged (${stagedLocked.join(', ')}) without a 'Locked-files-authorized: <reason>' trailer`;
      appendGateLog(repoRoot, mode, 'git-hook-locked-file', 'git-hook', detail);
      if (mode === 'enforce') {
        console.error(`[xcad-git-guard] ERROR: ${detail}.`);
        process.exit(1);
      }
    } else {
      appendGateLog(
        repoRoot,
        mode,
        'git-hook-locked-authorized',
        'git-hook',
        `${stagedLocked.join(', ')} (${lockedAuth})`,
      );
    }
  }

  const waiver = hasValidWaiver(cleanMsg);
  if (waiver !== null) {
    appendGateLog(repoRoot, mode, 'git-hook-waiver-allow', 'git-hook', waiver);
    process.exit(0);
  }

  const excludedAbsPaths = new Set([normalizeForCompare(resolvedMsgPath)]);
  const reasons = validateEvidenceFile(repoRoot, excludedAbsPaths);

  if (!hasValidRegularTrailer(cleanMsg)) {
    reasons.push(
      'git commit message must include a non-empty Verified-by: trailer (or Verified-by: none - <reason>)',
    );
  }

  if (reasons.length > 0) {
    appendGateLog(repoRoot, mode, 'git-hook-would-block', 'git-hook', reasons.join('; '));
    if (mode === 'enforce') {
      console.error(
        '[xcad-git-guard] ERROR: Commit blocked by verify gate:\n' +
          reasons.map((r) => `  - ${r}`).join('\n'),
      );
      process.exit(1);
    }
  }

  process.exit(0);
}

function listOutgoingShas(localSha, remoteSha, baseRef) {
  if (!localSha || /^0+$/.test(localSha)) {
    return [];
  }
  let rangeArg = localSha;
  if (remoteSha && !/^0+$/.test(remoteSha)) {
    rangeArg = `${remoteSha}..${localSha}`;
  } else if (baseRef && baseRef !== EMPTY_TREE_SHA) {
    rangeArg = `${baseRef}..${localSha}`;
  }
  try {
    return runGit(['rev-list', rangeArg])
      .trim()
      .split(/\r?\n/)
      .filter(Boolean);
  } catch {
    return [];
  }
}

function handlePrePush(mode, protectMain, allowMainOverride) {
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

  if (protectMain && !allowMainOverride) {
    if (lines.length === 0) {
      const branch = getActiveBranch(repoRoot);
      if (branch === 'main' || branch === 'master') {
        console.error(
          `[xcad-git-guard] ERROR: Direct git push from '${branch}' is forbidden.\n` +
            `Push a topic branch and merge via GitHub Pull Request.`,
        );
        process.exit(1);
      }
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
  }

  if (lines.length === 0) {
    process.exit(0);
  }

  let baseRef = null;
  try {
    baseRef = resolveBaseRef(repoRoot);
  } catch {
    baseRef = null;
  }

  const checkedShas = new Set();
  for (const line of lines) {
    const parts = line.split(/\s+/);
    const localSha = parts[1] ?? '';
    const remoteSha = parts[3] ?? '';
    const shas = listOutgoingShas(localSha, remoteSha, baseRef);

    for (const sha of shas) {
      if (checkedShas.has(sha)) continue;
      checkedShas.add(sha);

      let msg = '';
      try {
        msg = runGit(['log', '-1', '--pretty=%B', sha]);
      } catch {
        continue;
      }

      if (!hasValidRegularTrailer(msg) && hasValidWaiver(msg) === null) {
        const detail = `commit ${sha.slice(0, 7)} is missing a valid Verified-by: trailer`;
        appendGateLog(repoRoot, mode, 'git-hook-push-would-block', 'git-hook', detail);
        if (mode === 'enforce') {
          console.error(`[xcad-git-guard] ERROR: Push blocked — ${detail}.`);
          process.exit(1);
        }
      }

      const touchedLocked = getCommitLockedFiles(sha);
      if (touchedLocked.length > 0 && !hasLockedFilesAuthorization(msg)) {
        const detail = `commit ${sha.slice(0, 7)} modifies locked file(s) (${touchedLocked.join(', ')}) without a 'Locked-files-authorized: <reason>' trailer`;
        appendGateLog(repoRoot, mode, 'git-hook-push-locked-file', 'git-hook', detail);
        if (mode === 'enforce') {
          console.error(`[xcad-git-guard] ERROR: Push blocked — ${detail}.`);
          process.exit(1);
        }
      }
    }
  }

  process.exit(0);
}

function main() {
  const subcommand = process.argv[2];
  const { mode, protectMain } = readGateConfig(repoRoot);
  if (mode === 'off') {
    process.exit(0);
  }

  const allowMainOverride = process.env.XCAD_ALLOW_MAIN_PUSH === '1';

  if (subcommand === 'pre-commit') {
    handlePreCommit(protectMain, allowMainOverride);
  }

  if (subcommand === 'commit-msg') {
    handleCommitMsg(mode, protectMain, allowMainOverride, process.argv[3]);
  }

  if (subcommand === 'pre-push') {
    handlePrePush(mode, protectMain, allowMainOverride);
  }

  console.error('Usage: node .verify/git_guard.mjs <pre-commit|commit-msg|pre-push>');
  process.exit(1);
}

main();
