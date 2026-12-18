#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

export const EMPTY_TREE_SHA = '4b825dc642cb6eb9a060e54bf8d69288fbee4904';

export const LOCKED_PATTERNS = [
  '.verify/*.mjs',
  '.verify/checks.json',
  '.verify/gate.json',
  '.githooks/**',
  '.agents/hooks.json',
  '.agents/skills/verify/**',
  '.pi/extensions/**',
  'scripts/check-*.mjs',
];

const SECRET_RULES = [
  { id: 'private-key', regex: /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/ },
  { id: 'github-pat', regex: /\bghp_[A-Za-z0-9]{20,}\b/ },
  { id: 'github-fine-pat', regex: /\bgithub_pat_[A-Za-z0-9_]{20,}\b/ },
  { id: 'sk-token', regex: /\bsk-[A-Za-z0-9_-]{20,}\b/ },
  { id: 'aws-access-key', regex: /\bAKIA[0-9A-Z]{16}\b/ },
];

export function toPosixPath(p) {
  return p.replace(/\\/g, '/').replace(/^\.\//, '');
}

export function isVerifyRuntimeArtifact(posixPath) {
  const norm = toPosixPath(posixPath);
  if (
    norm === '.verify/evidence.md' ||
    norm === '.verify/gate.log' ||
    norm === '.verify/NEEDS-HUMAN.md' ||
    norm.startsWith('.verify/proof/') ||
    norm === '.verify/proof'
  ) {
    return true;
  }
  const base = path.posix.basename(norm);
  return norm.startsWith('.verify/') && base.startsWith('.tries');
}

export function globToRegExp(pattern) {
  const norm = toPosixPath(pattern);
  if (norm === '*') {
    return /^.+$/;
  }
  let regexStr = '^';
  let i = 0;
  while (i < norm.length) {
    if (norm[i] === '*' && norm[i + 1] === '*') {
      if (norm[i + 2] === '/') {
        regexStr += '(?:.+/)?';
        i += 3;
      } else {
        regexStr += '.*';
        i += 2;
      }
    } else if (norm[i] === '*') {
      regexStr += '[^/]*';
      i += 1;
    } else if (norm[i] === '?') {
      regexStr += '[^/]';
      i += 1;
    } else {
      regexStr += norm[i].replace(/[.+^${}()|[\]\\]/g, '\\$&');
      i += 1;
    }
  }
  regexStr += '$';
  return new RegExp(regexStr);
}

export function matchesAnyGlob(filePath, patterns) {
  const norm = toPosixPath(filePath);
  return patterns.some((pat) => globToRegExp(pat).test(norm));
}

function runGit(repoRoot, args, { allowFail = false } = {}) {
  try {
    return execFileSync('git', args, {
      cwd: repoRoot,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      maxBuffer: 32 * 1024 * 1024,
    }).trimEnd();
  } catch (err) {
    if (allowFail) return null;
    throw err;
  }
}

function refExists(repoRoot, ref) {
  return runGit(repoRoot, ['rev-parse', '--verify', '--quiet', ref], { allowFail: true }) !== null;
}

function isAncestor(repoRoot, ancestorRef, descendantRef) {
  try {
    execFileSync('git', ['merge-base', '--is-ancestor', ancestorRef, descendantRef], {
      cwd: repoRoot,
      stdio: ['ignore', 'ignore', 'ignore'],
    });
    return true;
  } catch {
    return false;
  }
}

export function resolveBaseRef(repoRoot) {
  const envBase = process.env.XCAD_VERIFY_BASE?.trim();
  if (envBase) {
    if (envBase === EMPTY_TREE_SHA || refExists(repoRoot, envBase)) {
      return envBase;
    }
    throw new Error(`XCAD_VERIFY_BASE ref does not exist: ${envBase}`);
  }

  const hasOriginMain = refExists(repoRoot, 'origin/main');
  const hasLocalMain = refExists(repoRoot, 'main');

  if (hasOriginMain && hasLocalMain) {
    if (isAncestor(repoRoot, 'main', 'origin/main')) {
      return 'origin/main';
    }
    if (isAncestor(repoRoot, 'origin/main', 'main')) {
      return 'main';
    }
    return 'origin/main';
  }
  if (hasOriginMain) return 'origin/main';
  if (hasLocalMain) return 'main';
  return null;
}

function loadChecks(repoRoot, baseRef) {
  if (baseRef && baseRef !== EMPTY_TREE_SHA) {
    const rawFromBase = runGit(repoRoot, ['show', `${baseRef}:.verify/checks.json`], {
      allowFail: true,
    });
    if (rawFromBase !== null) {
      return { checks: JSON.parse(rawFromBase).checks ?? [], bootstrap: false };
    }
  }

  if (baseRef === EMPTY_TREE_SHA && refExists(repoRoot, 'HEAD')) {
    const rawFromHead = runGit(repoRoot, ['show', 'HEAD:.verify/checks.json'], {
      allowFail: true,
    });
    if (rawFromHead !== null) {
      return { checks: JSON.parse(rawFromHead).checks ?? [], bootstrap: true };
    }
  }

  const diskPath = path.join(repoRoot, '.verify', 'checks.json');
  if (!fs.existsSync(diskPath)) {
    return { checks: [], bootstrap: true };
  }
  return {
    checks: JSON.parse(fs.readFileSync(diskPath, 'utf8')).checks ?? [],
    bootstrap: true,
  };
}

function collectChangedFiles(repoRoot, mergeBase) {
  const files = new Set();

  if (mergeBase) {
    const diffOut = runGit(repoRoot, ['diff', '--name-only', '-z', mergeBase], {
      allowFail: true,
    });
    if (diffOut) {
      for (const entry of diffOut.split('\0')) {
        if (entry) files.add(toPosixPath(entry));
      }
    }
  } else {
    const hasHead = refExists(repoRoot, 'HEAD');
    if (hasHead) {
      const diffOut = runGit(repoRoot, ['diff', '--name-only', '-z', 'HEAD'], {
        allowFail: true,
      });
      if (diffOut) {
        for (const entry of diffOut.split('\0')) {
          if (entry) files.add(toPosixPath(entry));
        }
      }
    } else {
      const cachedOut = runGit(repoRoot, ['diff', '--cached', '--name-only', '-z'], {
        allowFail: true,
      });
      if (cachedOut) {
        for (const entry of cachedOut.split('\0')) {
          if (entry) files.add(toPosixPath(entry));
        }
      }
    }
  }

  const untrackedOut = runGit(
    repoRoot,
    ['ls-files', '--others', '--exclude-standard', '-z'],
    { allowFail: true },
  );
  if (untrackedOut) {
    for (const entry of untrackedOut.split('\0')) {
      if (entry) files.add(toPosixPath(entry));
    }
  }

  return [...files].filter((f) => !isVerifyRuntimeArtifact(f)).sort();
}

function scanSecrets(repoRoot, mergeBase, changedFiles) {
  const findings = [];

  for (const file of changedFiles) {
    const base = path.posix.basename(file);
    if ((base === '.env' || base.startsWith('.env.')) && base !== '.env.example') {
      findings.push({ file, rule: 'dotenv-file', detail: 'Sensitive .env file in diff' });
    }
  }

  let diffText = null;
  if (mergeBase) {
    diffText = runGit(repoRoot, ['diff', '-U0', '--no-color', mergeBase], { allowFail: true });
  } else if (refExists(repoRoot, 'HEAD')) {
    diffText = runGit(repoRoot, ['diff', '-U0', '--no-color', 'HEAD'], { allowFail: true });
  } else {
    diffText = runGit(repoRoot, ['diff', '--cached', '-U0', '--no-color'], { allowFail: true });
  }

  if (diffText) {
    let currentFile = '<unknown>';
    for (const line of diffText.split(/\r?\n/)) {
      if (line.startsWith('+++ b/')) {
        currentFile = toPosixPath(line.slice(6));
        continue;
      }
      if (line.startsWith('+++ ') || !line.startsWith('+')) {
        continue;
      }
      if (isVerifyRuntimeArtifact(currentFile)) continue;
      const added = line.slice(1);
      for (const rule of SECRET_RULES) {
        if (rule.regex.test(added)) {
          findings.push({
            file: currentFile,
            rule: rule.id,
            detail: `Matched ${rule.id} in added diff line`,
          });
        }
      }
    }
  }

  const untrackedOut = runGit(
    repoRoot,
    ['ls-files', '--others', '--exclude-standard', '-z'],
    { allowFail: true },
  );
  if (untrackedOut) {
    for (const entry of untrackedOut.split('\0')) {
      if (!entry) continue;
      const norm = toPosixPath(entry);
      if (isVerifyRuntimeArtifact(norm)) continue;
      const abs = path.join(repoRoot, norm);
      try {
        const stat = fs.statSync(abs);
        if (!stat.isFile() || stat.size > 1024 * 1024) continue;
        const buf = fs.readFileSync(abs);
        if (buf.includes(0)) continue;
        const text = buf.toString('utf8');
        for (const rule of SECRET_RULES) {
          if (rule.regex.test(text)) {
            findings.push({
              file: norm,
              rule: rule.id,
              detail: `Matched ${rule.id} in untracked file`,
            });
          }
        }
      } catch {
        // Ignore unreadable files
      }
    }
  }

  return findings;
}

export function evaluateTriggers(repoRoot, { allowLocked = false } = {}) {
  const baseRef = resolveBaseRef(repoRoot);
  const hasHead = refExists(repoRoot, 'HEAD');
  const mergeBase =
    baseRef === EMPTY_TREE_SHA
      ? EMPTY_TREE_SHA
      : baseRef && hasHead
        ? runGit(repoRoot, ['merge-base', 'HEAD', baseRef], { allowFail: true })
        : null;

  const { checks, bootstrap } = loadChecks(repoRoot, baseRef);
  const changedFiles = collectChangedFiles(repoRoot, mergeBase);
  const lockedChanged = changedFiles.filter((f) => matchesAnyGlob(f, LOCKED_PATTERNS));
  const secretFindings = scanSecrets(repoRoot, mergeBase, changedFiles);

  const triggeredChecks = [];
  for (const check of checks) {
    const matchedFiles = changedFiles.filter((f) => matchesAnyGlob(f, check.when ?? []));
    if (matchedFiles.length > 0) {
      triggeredChecks.push({
        id: check.id,
        check: check.check,
        why: check.why,
        matchedFiles,
      });
    }
  }

  const lockedBlocked = lockedChanged.length > 0 && !allowLocked;
  const ok = !lockedBlocked && secretFindings.length === 0;

  return {
    baseRef,
    mergeBase,
    bootstrap,
    allowLocked,
    changedFiles,
    lockedChanged,
    secretFindings,
    triggeredChecks,
    ok,
  };
}

function main() {
  const args = process.argv.slice(2);
  const allowLocked = args.includes('--allow-locked');
  const asJson = args.includes('--json');
  const repoRoot = path.resolve(import.meta.dirname, '..');

  const result = evaluateTriggers(repoRoot, { allowLocked });

  if (asJson) {
    process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  } else {
    const tag = result.bootstrap ? ' [bootstrap]' : '';
    console.log(
      `[xcad-verify]${tag} base=${result.baseRef ?? 'none'} merge-base=${result.mergeBase ?? 'none'} changed=${result.changedFiles.length}`,
    );

    if (result.lockedChanged.length > 0) {
      for (const file of result.lockedChanged) {
        if (allowLocked) {
          console.log(`WARN locked file changed (--allow-locked): ${file}`);
        } else {
          console.log(`FAIL locked file changed: ${file}`);
        }
      }
    }

    for (const finding of result.secretFindings) {
      console.log(`FAIL secret detected (${finding.rule}) in ${finding.file}: ${finding.detail}`);
    }

    if (result.triggeredChecks.length === 0) {
      console.log('No diff-triggered checks matched.');
    } else {
      for (const item of result.triggeredChecks) {
        console.log(
          `[${item.id}] (${item.matchedFiles.length} file(s)): ${item.check}`,
        );
      }
    }
  }

  process.exit(result.ok ? 0 : 1);
}

const isEntrypoint =
  process.argv[1] &&
  path.resolve(process.argv[1]) === path.resolve(import.meta.filename);
if (isEntrypoint) {
  main();
}
