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

function extractLockedFromNullSeparated(out) {
  const files = out
    .split('\0')
    .map((entry) => toPosixPath(entry))
    .filter(Boolean);
  return [...new Set(files.filter((f) => matchesAnyGlob(f, LOCKED_PATTERNS)))];
}

function getStagedLockedFiles() {
  const out = runGit(['diff', '--cached', '--name-only', '--no-renames', '-z']);
  return extractLockedFromNullSeparated(out);
}

function getTreeEntryId(rev, posixPath) {
  const out = runGit(['ls-tree', '-z', rev, '--', posixPath]);
  const first = out.split('\0').find(Boolean);
  if (!first) return '<absent>';
  const tabIdx = first.indexOf('\t');
  return tabIdx === -1 ? first : first.slice(0, tabIdx);
}

function getCommitParents(sha) {
  const parentsLine = runGit(['log', '-1', '--pretty=%P', sha]).trim();
  return parentsLine ? parentsLine.split(/\s+/).filter(Boolean) : [];
}

/**
 * Detects locked files modified by commit `sha`.
 * - Root / single-parent commits: compares against parent (or empty tree via `--root`).
 * - Merge commits: uses `-m` across all parents and filters out only clean trivial 3-way merges
 *   (e.g. syncing an upstream `origin/main` locked-file update untouched), so conflict-resolution
 *   edits, evil merges, and `-s ours` / `-s theirs` overrides are all caught.
 */
function getCommitLockedFiles(sha) {
  const parents = getCommitParents(sha);
  if (parents.length <= 1) {
    const out = runGit([
      'diff-tree',
      '--no-commit-id',
      '--name-only',
      '--no-renames',
      '-r',
      '-z',
      '--root',
      sha,
    ]);
    return extractLockedFromNullSeparated(out);
  }

  const out = runGit([
    'diff-tree',
    '-m',
    '--no-commit-id',
    '--name-only',
    '--no-renames',
    '-r',
    '-z',
    sha,
  ]);
  const candidates = extractLockedFromNullSeparated(out);
  if (candidates.length === 0 || parents.length !== 2) {
    return candidates;
  }

  let mergeBase = '';
  try {
    mergeBase = runGit(['merge-base', parents[0], parents[1]]).trim();
  } catch {
    // Unrelated histories: treat all candidate locked files as non-trivial merge changes
    return candidates;
  }
  if (!mergeBase) {
    return candidates;
  }

  const nonTrivial = [];
  for (const lockedFile of candidates) {
    const baseId = getTreeEntryId(mergeBase, lockedFile);
    const p1Id = getTreeEntryId(parents[0], lockedFile);
    const p2Id = getTreeEntryId(parents[1], lockedFile);
    const mergedId = getTreeEntryId(sha, lockedFile);

    let expectedId = null;
    if (p1Id === baseId) {
      expectedId = p2Id;
    } else if (p2Id === baseId) {
      expectedId = p1Id;
    } else if (p1Id === p2Id) {
      expectedId = p1Id;
    }

    if (expectedId === null || mergedId !== expectedId) {
      nonTrivial.push(lockedFile);
    }
  }
  return nonTrivial;
}

function getMaxParentCommitEpochSec(sha) {
  const parents = getCommitParents(sha);
  let maxEpoch = 0;
  for (const parentSha of parents) {
    const epoch = Number(runGit(['log', '-1', '--pretty=%ct', parentSha]).trim()) || 0;
    if (epoch > maxEpoch) {
      maxEpoch = epoch;
    }
  }
  return maxEpoch;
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

function failOrLog(mode, kind, detail) {
  appendGateLog(repoRoot, mode, kind, 'git-hook', detail);
  if (mode === 'enforce') {
    console.error(`[xcad-git-guard] ERROR: ${detail}`);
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
  let stagedLocked = [];
  try {
    stagedLocked = getStagedLockedFiles();
  } catch (err) {
    failOrLog(
      mode,
      'git-hook-staged-error',
      `Unable to inspect staged files for locked-file guard: ${err.message}`,
    );
  }

  const lockedAuth = hasLockedFilesAuthorization(cleanMsg);
  if (stagedLocked.length > 0) {
    if (!lockedAuth) {
      failOrLog(
        mode,
        'git-hook-locked-file',
        `Locked verification file(s) staged (${stagedLocked.join(', ')}) without a 'Locked-files-authorized: <reason>' trailer.`,
      );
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
    return { ok: true, isDeletion: true, shas: [], rangeArg: null };
  }
  let rangeArg = localSha;
  if (remoteSha && !/^0+$/.test(remoteSha)) {
    rangeArg = `${remoteSha}..${localSha}`;
  } else if (baseRef && baseRef !== EMPTY_TREE_SHA) {
    rangeArg = `${baseRef}..${localSha}`;
  }
  try {
    const shas = runGit(['rev-list', rangeArg])
      .trim()
      .split(/\r?\n/)
      .filter(Boolean);
    return { ok: true, isDeletion: false, shas, rangeArg };
  } catch (err) {
    const stderr = err.stderr ? String(err.stderr).trim() : err.message;
    return { ok: false, isDeletion: false, shas: [], rangeArg, error: stderr };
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
  } catch (err) {
    failOrLog(
      mode,
      'git-hook-push-range-error',
      `Push blocked — unable to resolve verify base ref: ${err.message}.`,
    );
  }

  const checkedShas = new Set();
  let hasNonWaivedCommit = false;
  let latestNonWaivedParentEpochSec = 0;

  for (const line of lines) {
    const parts = line.split(/\s+/);
    const localSha = parts[1] ?? '';
    const remoteSha = parts[3] ?? '';
    const listed = listOutgoingShas(localSha, remoteSha, baseRef);

    if (!listed.ok) {
      failOrLog(
        mode,
        'git-hook-push-range-error',
        `Push blocked — unable to enumerate outgoing commits for '${listed.rangeArg}' (${listed.error || 'missing revision'}). Run 'git fetch' to update remote refs and retry.`,
      );
      continue;
    }

    if (listed.isDeletion || listed.shas.length === 0) {
      continue;
    }

    for (const sha of listed.shas) {
      if (checkedShas.has(sha)) continue;
      checkedShas.add(sha);

      let msg = '';
      try {
        msg = runGit(['log', '-1', '--pretty=%B', sha]);
      } catch (err) {
        failOrLog(
          mode,
          'git-hook-push-range-error',
          `Push blocked — unable to inspect commit ${sha.slice(0, 7)}: ${err.message}`,
        );
        continue;
      }

      const waiver = hasValidWaiver(msg);
      const regular = hasValidRegularTrailer(msg);
      if (!regular && waiver === null) {
        failOrLog(
          mode,
          'git-hook-push-would-block',
          `Push blocked — commit ${sha.slice(0, 7)} is missing a valid Verified-by: trailer.`,
        );
      }

      if (waiver === null) {
        hasNonWaivedCommit = true;
        try {
          const parentEpoch = getMaxParentCommitEpochSec(sha);
          if (parentEpoch > latestNonWaivedParentEpochSec) {
            latestNonWaivedParentEpochSec = parentEpoch;
          }
        } catch (err) {
          failOrLog(
            mode,
            'git-hook-push-range-error',
            `Push blocked — unable to inspect parent timestamps for ${sha.slice(0, 7)}: ${err.message}`,
          );
        }
      }

      let touchedLocked = [];
      try {
        touchedLocked = getCommitLockedFiles(sha);
      } catch (err) {
        failOrLog(
          mode,
          'git-hook-push-range-error',
          `Push blocked — unable to inspect diff-tree for ${sha.slice(0, 7)}: ${err.message}`,
        );
      }

      if (touchedLocked.length > 0 && !hasLockedFilesAuthorization(msg)) {
        failOrLog(
          mode,
          'git-hook-push-locked-file',
          `Push blocked — commit ${sha.slice(0, 7)} modifies locked file(s) (${touchedLocked.join(', ')}) without a 'Locked-files-authorized: <reason>' trailer.`,
        );
      }
    }
  }

  if (hasNonWaivedCommit) {
    const reasons = validateEvidenceFile(repoRoot);
    const evidencePath = path.join(repoRoot, '.verify', 'evidence.md');
    if (
      reasons.length === 0 &&
      fs.existsSync(evidencePath) &&
      latestNonWaivedParentEpochSec > 0
    ) {
      const evStat = fs.statSync(evidencePath);
      if (Math.floor(evStat.mtimeMs / 1000) + 1 < latestNonWaivedParentEpochSec) {
        reasons.push('.verify/evidence.md is stale (older than parent commit of outgoing changes)');
      }
    }
    if (reasons.length > 0) {
      appendGateLog(repoRoot, mode, 'git-hook-push-evidence', 'git-hook', reasons.join('; '));
      if (mode === 'enforce') {
        console.error(
          '[xcad-git-guard] ERROR: Push blocked by verify gate:\n' +
            reasons.map((r) => `  - ${r}`).join('\n'),
        );
        process.exit(1);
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
