#!/usr/bin/env node
/**
 * xCAD workspace version single-source-of-truth & Git release tag parity checker.
 *
 * Usage:
 *   node scripts/bump-version.mjs <X.Y.Z>
 *   node scripts/bump-version.mjs --check [--require-tag]
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const WORKSPACE_RUST_CRATES = [
  'xcad-core',
  'xcad-storage',
  'xcad-dwg-sandbox',
  'xcad-vectorizer',
  'xcad-server',
];

export const SDK_TS_VERSION_CONSTANTS = [
  {
    relPath: 'packages/xcad-sdk/src/index.ts',
    constName: 'SDK_VERSION',
  },
  {
    relPath: 'packages/xcad-sdk/src/standalone/xcad-sdk.ts',
    constName: 'STANDALONE_SDK_VERSION',
  },
];

function parseTsExportedVersionConstant(tsText, constName) {
  const re = new RegExp(`export\\s+const\\s+${constName}\\s*=\\s*['"]([^'"]+)['"]`);
  const m = re.exec(tsText);
  return m ? m[1] : null;
}

function replaceTsExportedVersionConstant(tsText, constName, nextSemVer) {
  const re = new RegExp(`(export\\s+const\\s+${constName}\\s*=\\s*['"])([^'"]+)(['"])`);
  if (!re.test(tsText)) {
    throw new Error(`Could not locate export const ${constName} in TypeScript source`);
  }
  return tsText.replace(re, `$1${nextSemVer}$3`);
}

const SEMVER_RE =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

export function isValidSemVer(value) {
  return typeof value === 'string' && SEMVER_RE.test(value.trim());
}

function detectEol(text) {
  return text.includes('\r\n') ? '\r\n' : '\n';
}

function parseCargoWorkspaceVersion(cargoTomlText) {
  const lines = cargoTomlText.split(/\r?\n/);
  let inWorkspacePackage = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith('[')) {
      inWorkspacePackage = trimmed === '[workspace.package]';
      continue;
    }
    if (inWorkspacePackage) {
      const m = trimmed.match(/^version\s*=\s*"([^"]+)"/);
      if (m) return m[1];
    }
  }
  return null;
}

function replaceCargoWorkspaceVersion(cargoTomlText, nextSemVer) {
  const eol = detectEol(cargoTomlText);
  const lines = cargoTomlText.split(/\r?\n/);
  let inWorkspacePackage = false;
  let replaced = false;

  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (trimmed.startsWith('[')) {
      inWorkspacePackage = trimmed === '[workspace.package]';
      continue;
    }
    if (inWorkspacePackage && /^version\s*=\s*"[^"]+"/.test(trimmed)) {
      lines[i] = lines[i].replace(/version\s*=\s*"[^"]+"/, `version = "${nextSemVer}"`);
      replaced = true;
      break;
    }
  }

  if (!replaced) {
    throw new Error('Could not locate [workspace.package] version in Cargo.toml');
  }
  return lines.join(eol);
}

function parseCargoLockMemberVersions(cargoLockText, crateNames = WORKSPACE_RUST_CRATES) {
  const wanted = new Set(crateNames);
  const result = {};
  const blockRe = /\[\[package\]\]\r?\nname = "([^"]+)"\r?\nversion = "([^"]+)"/g;
  let match;
  while ((match = blockRe.exec(cargoLockText)) !== null) {
    const [, name, version] = match;
    if (wanted.has(name)) {
      result[name] = version;
    }
  }
  return result;
}

function replaceCargoLockMemberVersions(cargoLockText, nextSemVer, crateNames = WORKSPACE_RUST_CRATES) {
  const wanted = new Set(crateNames);
  const updatedCrates = new Set();
  const updated = cargoLockText.replace(
    /(\[\[package\]\]\r?\nname = "([^"]+)"\r?\nversion = ")([^"]+)(")/g,
    (full, prefix, name, _oldVer, suffix) => {
      if (!wanted.has(name)) return full;
      updatedCrates.add(name);
      return `${prefix}${nextSemVer}${suffix}`;
    },
  );
  return { text: updated, updatedCrates: [...updatedCrates].sort() };
}

function listWorkspacePackageJsonFiles(rootDir) {
  const packagesDir = path.join(rootDir, 'packages');
  if (!fs.existsSync(packagesDir)) return [];
  const results = [];
  for (const entry of fs.readdirSync(packagesDir, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const pkgJson = path.join(packagesDir, entry.name, 'package.json');
    if (fs.existsSync(pkgJson)) {
      results.push(`packages/${entry.name}/package.json`);
    }
  }
  return results.sort();
}

export function readWorkspaceVersions(rootDir) {
  const cargoTomlPath = path.join(rootDir, 'Cargo.toml');
  const cargoLockPath = path.join(rootDir, 'Cargo.lock');
  const rootPkgPath = path.join(rootDir, 'package.json');

  const cargoTomlText = fs.readFileSync(cargoTomlPath, 'utf8');
  const cargoToml = parseCargoWorkspaceVersion(cargoTomlText);

  const cargoLockMembers = fs.existsSync(cargoLockPath)
    ? parseCargoLockMemberVersions(fs.readFileSync(cargoLockPath, 'utf8'))
    : {};

  const rootPkg = JSON.parse(fs.readFileSync(rootPkgPath, 'utf8'));
  const rootPackageJson = typeof rootPkg.version === 'string' ? rootPkg.version : null;

  const workspacePackages = {};
  for (const rel of listWorkspacePackageJsonFiles(rootDir)) {
    const parsed = JSON.parse(fs.readFileSync(path.join(rootDir, rel), 'utf8'));
    workspacePackages[rel] = typeof parsed.version === 'string' ? parsed.version : null;
  }

  const tsVersionConstants = {};
  for (const spec of SDK_TS_VERSION_CONSTANTS) {
    const absPath = path.join(rootDir, spec.relPath);
    if (fs.existsSync(absPath)) {
      tsVersionConstants[`${spec.relPath} (${spec.constName})`] = parseTsExportedVersionConstant(
        fs.readFileSync(absPath, 'utf8'),
        spec.constName,
      );
    }
  }

  return {
    cargoToml,
    cargoLockMembers,
    rootPackageJson,
    workspacePackages,
    tsVersionConstants,
  };
}

export function detectGitContext(rootDir) {
  let gitTag = null;
  if (process.env.XCAD_RELEASE_TAG && process.env.XCAD_RELEASE_TAG.trim()) {
    const explicitTag = process.env.XCAD_RELEASE_TAG.trim();
    if (explicitTag.startsWith('v')) {
      gitTag = explicitTag;
    }
  } else if (process.env.GITHUB_REF_TYPE === 'tag' && process.env.GITHUB_REF_NAME) {
    const refName = process.env.GITHUB_REF_NAME.trim();
    if (refName.startsWith('v')) {
      gitTag = refName;
    }
  } else {
    try {
      const out = execFileSync('git', ['tag', '--points-at', 'HEAD'], {
        cwd: rootDir,
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'ignore'],
      });
      const tags = out
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter((s) => /^v\d/.test(s));
      if (tags.length > 0) {
        gitTag = tags[0];
      }
    } catch {
      gitTag = null;
    }
  }

  let isDirty = false;
  try {
    const status = execFileSync('git', ['status', '--porcelain'], {
      cwd: rootDir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    isDirty = status.length > 0;
  } catch {
    isDirty = false;
  }

  let gitSha = 'unknown';
  try {
    gitSha = execFileSync('git', ['rev-parse', '--short=12', 'HEAD'], {
      cwd: rootDir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
  } catch {
    gitSha = 'unknown';
  }

  return { gitTag, isDirty, gitSha };
}

export function verifyVersionParity(
  rootDir,
  { gitTag = null, isDirty = false, requireTag = false } = {},
) {
  const snapshot = readWorkspaceVersions(rootDir);
  const errors = [];

  const canonical = snapshot.cargoToml;
  if (!canonical || !isValidSemVer(canonical)) {
    errors.push(`Cargo.toml [workspace.package] version is missing or invalid SemVer: ${String(canonical)}`);
  }

  const checkEntry = (label, value) => {
    if (!value || !isValidSemVer(value)) {
      errors.push(`${label} has missing or invalid SemVer: ${String(value)}`);
      return;
    }
    if (canonical && value !== canonical) {
      errors.push(`${label} version "${value}" does not match Cargo.toml "${canonical}"`);
    }
  };

  checkEntry('package.json', snapshot.rootPackageJson);

  for (const crateName of WORKSPACE_RUST_CRATES) {
    const lockVer = snapshot.cargoLockMembers[crateName];
    if (Object.keys(snapshot.cargoLockMembers).length > 0) {
      checkEntry(`Cargo.lock (${crateName})`, lockVer);
    }
  }

  for (const [rel, ver] of Object.entries(snapshot.workspacePackages)) {
    checkEntry(rel, ver);
  }

  for (const [label, ver] of Object.entries(snapshot.tsVersionConstants ?? {})) {
    checkEntry(label, ver);
  }

  const expectedTag = canonical ? `v${canonical}` : null;
  if (gitTag) {
    if (expectedTag && gitTag !== expectedTag) {
      errors.push(`Git release tag "${gitTag}" does not match workspace version tag "${expectedTag}"`);
    }
  } else if (requireTag) {
    errors.push(`--require-tag specified, but HEAD does not point to a release tag (${expectedTag ?? 'v<X.Y.Z>'})`);
  }

  if (requireTag && isDirty) {
    errors.push('--require-tag specified, but working tree has uncommitted (dirty) changes');
  }

  return {
    ok: errors.length === 0,
    version: canonical,
    expectedTag,
    gitTag,
    isDirty,
    snapshot,
    errors,
  };
}

function prepareJsonVersionUpdate(filePath, nextSemVer) {
  const raw = fs.readFileSync(filePath, 'utf8');
  const eol = detectEol(raw);
  const parsed = JSON.parse(raw);
  parsed.version = nextSemVer;
  const serialized = `${JSON.stringify(parsed, null, 2).replace(/\n/g, eol)}${eol}`;
  return { filePath, content: serialized };
}

export function bumpWorkspaceVersions(rootDir, nextSemVer) {
  if (!isValidSemVer(nextSemVer)) {
    throw new Error(`Invalid SemVer version: "${String(nextSemVer)}" (expected X.Y.Z)`);
  }

  const cargoTomlPath = path.join(rootDir, 'Cargo.toml');
  const cargoLockPath = path.join(rootDir, 'Cargo.lock');
  const rootPkgPath = path.join(rootDir, 'package.json');
  const pkgFiles = listWorkspacePackageJsonFiles(rootDir);

  // Stage and validate all modifications in memory first so failures never leave partial writes.
  const pendingWrites = [
    {
      filePath: cargoTomlPath,
      content: replaceCargoWorkspaceVersion(fs.readFileSync(cargoTomlPath, 'utf8'), nextSemVer),
    },
  ];

  let updatedCrates = [];
  let hasCargoLock = false;
  if (fs.existsSync(cargoLockPath)) {
    hasCargoLock = true;
    const res = replaceCargoLockMemberVersions(fs.readFileSync(cargoLockPath, 'utf8'), nextSemVer);
    pendingWrites.push({ filePath: cargoLockPath, content: res.text });
    updatedCrates = res.updatedCrates;
  }

  pendingWrites.push(prepareJsonVersionUpdate(rootPkgPath, nextSemVer));
  for (const rel of pkgFiles) {
    pendingWrites.push(prepareJsonVersionUpdate(path.join(rootDir, rel), nextSemVer));
  }

  const updatedTsFiles = [];
  for (const spec of SDK_TS_VERSION_CONSTANTS) {
    const absPath = path.join(rootDir, spec.relPath);
    if (fs.existsSync(absPath)) {
      pendingWrites.push({
        filePath: absPath,
        content: replaceTsExportedVersionConstant(
          fs.readFileSync(absPath, 'utf8'),
          spec.constName,
          nextSemVer,
        ),
      });
      updatedTsFiles.push(spec.relPath);
    }
  }

  for (const item of pendingWrites) {
    fs.writeFileSync(item.filePath, item.content, 'utf8');
  }

  return {
    version: nextSemVer,
    updatedFiles: [
      'Cargo.toml',
      ...(hasCargoLock ? ['Cargo.lock'] : []),
      'package.json',
      ...pkgFiles,
      ...updatedTsFiles,
    ],
    updatedCrates,
  };
}

function printUsage() {
  console.error('Usage:');
  console.error('  node scripts/bump-version.mjs <X.Y.Z>');
  console.error('  node scripts/bump-version.mjs --check [--require-tag]');
}

function main() {
  const args = process.argv.slice(2);
  const repoRoot = path.resolve(import.meta.dirname, '..');

  if (args.length === 0 || args.includes('--help') || args.includes('-h')) {
    printUsage();
    process.exit(args.length === 0 ? 1 : 0);
  }

  if (args.includes('--check')) {
    const requireTag = args.includes('--require-tag');
    const gitCtx = detectGitContext(repoRoot);
    const result = verifyVersionParity(repoRoot, {
      gitTag: gitCtx.gitTag,
      isDirty: gitCtx.isDirty,
      requireTag,
    });
    if (!result.ok) {
      console.error('[bump-version] FAILED:');
      for (const err of result.errors) {
        console.error(`  - ${err}`);
      }
      process.exit(1);
    }
    const tagSummary = gitCtx.gitTag ? ` tag=${gitCtx.gitTag}` : ' tag=none';
    console.log(
      `[bump-version] OK: version=${result.version}${tagSummary} sha=${gitCtx.gitSha} dirty=${gitCtx.isDirty}`,
    );
    process.exit(0);
  }

  const positional = args.filter((a) => !a.startsWith('-'));
  if (positional.length !== 1) {
    printUsage();
    process.exit(1);
  }

  const nextVer = positional[0];
  try {
    const res = bumpWorkspaceVersions(repoRoot, nextVer);
    console.log(`[bump-version] Updated workspace version to ${res.version}:`);
    for (const f of res.updatedFiles) {
      console.log(`  - ${f}`);
    }
  } catch (err) {
    console.error(`[bump-version] ERROR: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  main();
}
