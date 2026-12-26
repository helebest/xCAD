#!/usr/bin/env node
/**
 * Offline deterministic Third-Party Attribution & CycloneDX 1.5 SBOM generator for xCAD.
 *
 * Reads the repository's single-source-of-truth proprietary copyright line from root `LICENSE`
 * via `scripts/check-licenses.mjs`, traverses the non-dev production Cargo dependency graph
 * (`xcad-server` + `xcad-core`) offline, traverses `@xcad/web` runtime npm dependencies, and
 * includes bundled open-licensed assets from `assets/LICENSES.json`.
 *
 * Outputs:
 *   1. `THIRD_PARTY_NOTICES.txt`  — Full Rust + Web + Open-Assets attribution and license texts
 *   2. `XCadSDK.js.LEGAL.txt`     — Scoped companion legal file for standalone `XCadSDK.js`
 *   3. `SBOM.cdx.json`            — Valid CycloneDX 1.5 JSON Software Bill of Materials
 *
 * Usage:
 *   node scripts/generate-third-party-notices.mjs [--out-dir dist-compliance] [--sdk-legal-only --sdk-legal-out <path>]
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
  PROPRIETARY_WORKSPACE_LICENSE,
  readProprietaryCopyrightLine,
} from './check-licenses.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const defaultRepoRoot = path.resolve(scriptDir, '..');

const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
};

const LICENSE_FILE_NAME_RE = /^(?:licen[cs]e|copying|notice|copyright)(?:[._-].*)?$/i;
const IGNORED_EXT_RE = /\.(?:rs|c|cc|cpp|h|hpp|js|mjs|cjs|ts|py|sh|toml|json|ya?ml|lock|wasm|png|svg|ico)$/i;
const COPYLEFT_FILENAME_RE = /(?:^|[^a-z0-9])(?:a?gpl|lgpl)(?:[^a-z0-9]|$)/i;
const COPYLEFT_FILE_HEADER_RE =
  /^\s*GNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE\b/im;
const COPYLEFT_TERMS_RE =
  /^\s*GNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE\s*\n\s*Version\s+\d/im;

// Dynamically assembled hygiene probes so repository source remains free of disallowed literals.
export const FORBIDDEN_BINARY_PROBES = Object.freeze([
  { id: 'legacy-gpl-cad', pattern: ['Libre', 'DWG'].join(''), ignoreCase: true },
  { id: 'legacy-wasi-runtime', pattern: ['wasm', 'time'].join(''), ignoreCase: true },
  { id: 'legacy-aec-symbol', pattern: ['Standard', 'Oda'].join(''), ignoreCase: true },
  { id: 'legacy-crc-label', pattern: ['ODA', ' ', 'CRC'].join(''), ignoreCase: true },
  { id: 'legacy-aec-module', pattern: ['standard', '_', 'oda'].join(''), ignoreCase: true },
  { id: 'legacy-crc-fn', pattern: ['oda', '_', 'crc16'].join(''), ignoreCase: true },
  { id: 'legacy-adler-fn', pattern: ['oda', '_', 'adler32'].join(''), ignoreCase: true },
]);

/**
 * Scans a binary or text buffer for disallowed legacy/trademark byte sequences.
 * Uses Latin-1 decoding so arbitrary binary ELF/PE/Mach-O files are searched losslessly.
 */
export function scanBufferForForbiddenTokens(buf, label = 'artifact') {
  const raw = Buffer.isBuffer(buf) ? buf : Buffer.from(buf, 'utf8');
  const latin1 = raw.toString('latin1');
  const lower = latin1.toLowerCase();
  const matches = [];

  for (const probe of FORBIDDEN_BINARY_PROBES) {
    const haystack = probe.ignoreCase ? lower : latin1;
    const needle = probe.ignoreCase ? probe.pattern.toLowerCase() : probe.pattern;
    let count = 0;
    let idx = haystack.indexOf(needle);
    while (idx !== -1) {
      count += 1;
      idx = haystack.indexOf(needle, idx + needle.length);
    }
    if (count > 0) {
      matches.push({ id: probe.id, count, label });
    }
  }

  return {
    ok: matches.length === 0,
    label,
    matches,
  };
}

function compareCodepoint(a, b) {
  return a < b ? -1 : a > b ? 1 : 0;
}

function normalizeLf(text) {
  return String(text).replace(/\r\n/g, '\n').replace(/\r/g, '\n');
}

function readWorkspaceVersion(repoRoot) {
  const cargoTomlPath = path.join(repoRoot, 'Cargo.toml');
  if (fs.existsSync(cargoTomlPath)) {
    const content = fs.readFileSync(cargoTomlPath, 'utf8');
    const pkgSection = content.match(/\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/);
    const verMatch = pkgSection?.[1]?.match(/^\s*version\s*=\s*"([^"]+)"/m);
    if (verMatch?.[1]) {
      return verMatch[1].trim();
    }
  }
  const pkgPath = path.join(repoRoot, 'package.json');
  if (fs.existsSync(pkgPath)) {
    const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
    if (typeof pkg.version === 'string' && pkg.version.trim()) {
      return pkg.version.trim();
    }
  }
  return '0.0.0';
}

function isCopyleftBranch(branch) {
  return /\b(?:A?GPL|LGPL)\b/i.test(branch);
}

/**
 * Normalizes legacy Cargo `/` SPDX separators (`MIT/Apache-2.0` -> `MIT OR Apache-2.0`) and
 * elects permissive license branches when an upstream package is multi-licensed under OR
 * with an optional copyleft alternative (e.g. `MIT OR Apache-2.0 OR LGPL-2.1-or-later` -> `Apache-2.0 OR MIT`).
 */
export function normalizeElectedLicense(rawLicense) {
  if (!rawLicense || typeof rawLicense !== 'string') {
    return 'UNKNOWN';
  }
  const normalizedSep = rawLicense
    .trim()
    .replace(/\s*\/\s*/g, ' OR ')
    .replace(/\s+/g, ' ');
  if (!/\b(?:A?GPL|LGPL)\b/i.test(normalizedSep)) {
    return normalizedSep;
  }

  // Handle top-level OR expressions containing an optional copyleft branch.
  if (!/\bAND\b/i.test(normalizedSep)) {
    const branches = normalizedSep
      .replace(/^\((.*)\)$/, '$1')
      .split(/\s+OR\s+/i)
      .map((s) => s.trim().replace(/^\((.*)\)$/, '$1'))
      .filter(Boolean);
    const permissive = branches.filter((b) => !isCopyleftBranch(b));
    if (permissive.length === 0) {
      throw new Error(
        `[generate-third-party-notices] Copyleft-only license cannot be elected permissively: "${normalizedSep}"`,
      );
    }
    return [...new Set(permissive)].sort(compareCodepoint).join(' OR ');
  }

  throw new Error(
    `[generate-third-party-notices] Unsupported compound license containing copyleft branch: "${normalizedSep}"`,
  );
}

function encodeNpmPurl(pkgName, version) {
  if (pkgName.startsWith('@')) {
    const slash = pkgName.indexOf('/');
    const scope = pkgName.slice(0, slash);
    const name = pkgName.slice(slash + 1);
    return `pkg:npm/${encodeURIComponent(scope)}/${encodeURIComponent(name)}@${encodeURIComponent(version)}`;
  }
  return `pkg:npm/${encodeURIComponent(pkgName)}@${encodeURIComponent(version)}`;
}

function encodeCargoPurl(crateName, version) {
  return `pkg:cargo/${encodeURIComponent(crateName)}@${encodeURIComponent(version)}`;
}

function deterministicUuidFromSeed(seed) {
  const hash = crypto.createHash('sha256').update(seed, 'utf8').digest();
  // Format first 16 bytes as RFC 4122 version 5 / variant 1 deterministic UUID.
  const bytes = Buffer.from(hash.subarray(0, 16));
  bytes[6] = (bytes[6] & 0x0f) | 0x50;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = bytes.toString('hex');
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20, 32),
  ].join('-');
}

function isCandidateLicenseFile(fileName) {
  if (!LICENSE_FILE_NAME_RE.test(fileName)) return false;
  if (IGNORED_EXT_RE.test(fileName)) return false;
  if (COPYLEFT_FILENAME_RE.test(fileName)) return false;
  return true;
}

const SKIP_SUBDIR_NAMES = new Set(['target', 'tests', 'test', 'benches', 'bench', 'examples', 'node_modules', '.git']);

function readLicenseTextsFromDir(dirPath, { maxSubdirDepth = 0 } = {}) {
  if (!dirPath || !fs.existsSync(dirPath)) return [];
  const results = [];
  const seenNormalized = new Set();

  const tryReadFile = (absPath, relLabel) => {
    let stat;
    try {
      stat = fs.statSync(absPath);
    } catch {
      return;
    }
    if (!stat.isFile() || stat.size === 0 || stat.size > 512 * 1024) return;
    const text = normalizeLf(fs.readFileSync(absPath, 'utf8')).trim();
    if (!text) return;
    // Never admit standalone copyleft license files (e.g. zstd/COPYING GPLv2 alongside BSD zstd/LICENSE),
    // while preserving permissive notices that discuss electing non-GPL terms (e.g. aws-lc-sys LICENSE).
    if (COPYLEFT_FILE_HEADER_RE.test(text.slice(0, 600)) || COPYLEFT_TERMS_RE.test(text)) return;
    const dedupKey = text.replace(/\s+/g, ' ');
    if (seenNormalized.has(dedupKey)) return;
    seenNormalized.add(dedupKey);
    results.push({ file: relLabel, text });
  };

  const walk = (absDir, relPrefix, depth) => {
    let entries;
    try {
      entries = fs.readdirSync(absDir, { withFileTypes: true }).sort((a, b) =>
        compareCodepoint(a.name, b.name),
      );
    } catch {
      return;
    }

    for (const entry of entries) {
      if (entry.isFile() && isCandidateLicenseFile(entry.name)) {
        const relLabel = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
        tryReadFile(path.join(absDir, entry.name), relLabel);
      }
    }

    if (depth < maxSubdirDepth) {
      for (const entry of entries) {
        if (
          !entry.isDirectory() ||
          entry.name.startsWith('.') ||
          SKIP_SUBDIR_NAMES.has(entry.name.toLowerCase())
        ) {
          continue;
        }
        const nextPrefix = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
        walk(path.join(absDir, entry.name), nextPrefix, depth + 1);
      }
    }
  };

  walk(dirPath, '', 0);
  return results;
}

function runCargoMetadataOffline(repoRoot) {
  const execOpts = {
    cwd: repoRoot,
    env: enrichedEnv,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  };
  try {
    const raw = execFileSync(
      'cargo',
      ['metadata', '--format-version', '1', '--offline', '--locked'],
      execOpts,
    );
    return JSON.parse(raw);
  } catch (offlineErr) {
    // Allow cold dev checkouts (e.g. `pnpm build:wasm && pnpm -r build` before `cargo fetch --locked`)
    // to hydrate locked crates deterministically via Cargo.lock.
    try {
      const raw = execFileSync('cargo', ['metadata', '--format-version', '1', '--locked'], execOpts);
      return JSON.parse(raw);
    } catch (lockedErr) {
      const stderr = String(lockedErr?.stderr ?? offlineErr?.stderr ?? '').trim();
      throw new Error(
        `[generate-third-party-notices] "cargo metadata --format-version 1 --locked" failed. Run "cargo fetch --locked" first to populate the Cargo cache.${stderr ? `\n${stderr}` : ''}`,
      );
    }
  }
}

/**
 * Collects external non-dev Cargo dependencies reachable from `rootCrates`.
 */
export function collectProductionCargoDependencies(
  repoRoot = defaultRepoRoot,
  rootCrates = ['xcad-server', 'xcad-core'],
  preloadedMeta = null,
) {
  const meta = preloadedMeta ?? runCargoMetadataOffline(repoRoot);
  const pkgById = new Map(meta.packages.map((p) => [p.id, p]));
  const nodeById = new Map((meta.resolve?.nodes ?? []).map((n) => [n.id, n]));
  const workspaceIds = new Set(meta.workspace_members ?? []);

  const visited = new Set();
  const queue = [];

  for (const rootName of rootCrates) {
    const pkg = meta.packages.find((p) => workspaceIds.has(p.id) && p.name === rootName);
    if (!pkg) {
      throw new Error(
        `[generate-third-party-notices] Workspace crate "${rootName}" not found in cargo metadata`,
      );
    }
    if (!visited.has(pkg.id)) {
      visited.add(pkg.id);
      queue.push(pkg.id);
    }
  }

  const directExternalIds = new Set();

  while (queue.length > 0) {
    const id = queue.shift();
    const node = nodeById.get(id);
    if (!node) continue;
    for (const dep of node.deps ?? []) {
      const kinds = dep.dep_kinds ?? [];
      const isProd =
        kinds.length === 0 || kinds.some((k) => k.kind === null || k.kind === 'build');
      if (!isProd) continue;
      if (workspaceIds.has(id) && !workspaceIds.has(dep.pkg)) {
        directExternalIds.add(dep.pkg);
      }
      if (!visited.has(dep.pkg)) {
        visited.add(dep.pkg);
        queue.push(dep.pkg);
      }
    }
  }

  const externalIds = [...visited].filter((id) => !workspaceIds.has(id));
  const idToBomRef = new Map();
  for (const id of externalIds) {
    const p = pkgById.get(id);
    idToBomRef.set(id, encodeCargoPurl(p.name, p.version));
  }

  const deps = [];
  for (const id of externalIds) {
    const pkg = pkgById.get(id);
    const manifestDir = path.dirname(pkg.manifest_path);
    const rawLicense = pkg.license ?? (pkg.license_file ? `SEE LICENSE IN ${pkg.license_file}` : '');
    const electedLicense = normalizeElectedLicense(rawLicense);
    const isCompound = /\bAND\b/i.test(rawLicense);
    const isNativeSysCrate = pkg.name.endsWith('-sys');
    const licenseTexts = readLicenseTextsFromDir(manifestDir, {
      maxSubdirDepth: isNativeSysCrate || isCompound ? 4 : 0,
    });

    const node = nodeById.get(id);
    const dependsOnSet = new Set();
    for (const dep of node?.deps ?? []) {
      const kinds = dep.dep_kinds ?? [];
      const isProd =
        kinds.length === 0 || kinds.some((k) => k.kind === null || k.kind === 'build');
      if (isProd && idToBomRef.has(dep.pkg)) {
        dependsOnSet.add(idToBomRef.get(dep.pkg));
      }
    }

    const bomRef = idToBomRef.get(id);
    deps.push({
      ecosystem: 'cargo',
      name: pkg.name,
      version: pkg.version,
      purl: bomRef,
      bomRef,
      rawLicense,
      license: electedLicense,
      authors: Array.isArray(pkg.authors) ? pkg.authors : [],
      repository: typeof pkg.repository === 'string' ? pkg.repository : null,
      homepage: typeof pkg.homepage === 'string' ? pkg.homepage : null,
      manifestDir,
      licenseTexts,
      dependsOn: [...dependsOnSet].sort(compareCodepoint),
      isDirect: directExternalIds.has(id),
    });
  }

  deps.sort((a, b) => compareCodepoint(a.name, b.name) || compareCodepoint(a.version, b.version));
  return deps;
}

function resolveNodeModulesPackageDir(pkgName, fromDir) {
  let cur = path.resolve(fromDir);
  while (true) {
    const candidate = path.join(cur, 'node_modules', ...pkgName.split('/'));
    if (fs.existsSync(path.join(candidate, 'package.json'))) {
      return fs.realpathSync(candidate);
    }
    const parent = path.dirname(cur);
    if (parent === cur) return null;
    cur = parent;
  }
}

function formatNpmAuthor(author) {
  if (!author) return null;
  if (typeof author === 'string') return author.trim() || null;
  if (typeof author === 'object') {
    const parts = [];
    if (author.name) parts.push(String(author.name).trim());
    if (author.email) parts.push(`<${String(author.email).trim()}>`);
    if (author.url) parts.push(`(${String(author.url).trim()})`);
    return parts.join(' ') || null;
  }
  return null;
}

function formatNpmRepo(repo) {
  if (!repo) return null;
  if (typeof repo === 'string') return repo.trim() || null;
  if (typeof repo === 'object' && typeof repo.url === 'string') return repo.url.trim() || null;
  return null;
}

function formatNpmLicense(pkg) {
  if (typeof pkg.license === 'string' && pkg.license.trim()) {
    return pkg.license.trim();
  }
  if (pkg.license && typeof pkg.license === 'object' && typeof pkg.license.type === 'string') {
    return pkg.license.type.trim();
  }
  if (Array.isArray(pkg.licenses) && pkg.licenses.length > 0) {
    return pkg.licenses
      .map((l) => (typeof l === 'string' ? l : l?.type))
      .filter(Boolean)
      .join(' OR ');
  }
  return 'UNKNOWN';
}

// Packages declared in devDependencies whose runtime CSS/assets are inlined into the shipped
// `@xcad/web` bundle (e.g. Tailwind CSS v4 MIT Preflight in `foundation.css`).
const BUNDLED_RUNTIME_DEV_DEPS = ['tailwindcss'];

/**
 * Collects external runtime npm dependencies of a workspace package (default `packages/xcad-web`),
 * excluding build-only `devDependencies` and `workspace:*` references while including explicitly
 * inlined runtime CSS assets such as `tailwindcss`.
 */
export function collectProductionNpmDependencies(
  repoRoot = defaultRepoRoot,
  pkgRelDir = path.join('packages', 'xcad-web'),
) {
  const rootPkgDir = path.resolve(repoRoot, pkgRelDir);
  const rootPkgJsonPath = path.join(rootPkgDir, 'package.json');
  if (!fs.existsSync(rootPkgJsonPath)) {
    throw new Error(`[generate-third-party-notices] Missing ${rootPkgJsonPath}`);
  }

  const visitedByKey = new Map();
  const dirToKey = new Map();
  const queue = [{ dir: rootPkgDir, isRoot: true }];
  const queuedDirs = new Set([rootPkgDir]);
  const directKeys = new Set();

  while (queue.length > 0) {
    const { dir, isRoot } = queue.shift();
    const pkg = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
    const parentKey = isRoot ? null : dirToKey.get(dir);
    const bundledDevSeeds = {};
    if (isRoot && pkg.devDependencies) {
      for (const seedName of BUNDLED_RUNTIME_DEV_DEPS) {
        if (seedName in pkg.devDependencies) {
          bundledDevSeeds[seedName] = pkg.devDependencies[seedName];
        }
      }
    }
    const depSpecs = {
      ...(pkg.dependencies ?? {}),
      ...(pkg.optionalDependencies ?? {}),
      ...bundledDevSeeds,
    };

    for (const [depName, range] of Object.entries(depSpecs)) {
      if (String(range).startsWith('workspace:')) continue;
      const depDir = resolveNodeModulesPackageDir(depName, dir);
      if (!depDir) {
        if (pkg.optionalDependencies && depName in pkg.optionalDependencies) {
          continue;
        }
        throw new Error(
          `[generate-third-party-notices] Unable to resolve runtime npm dependency "${depName}" from ${dir}. Run "pnpm install --frozen-lockfile" first.`,
        );
      }

      const depPkg = JSON.parse(fs.readFileSync(path.join(depDir, 'package.json'), 'utf8'));
      const key = `${depPkg.name}@${depPkg.version}`;
      dirToKey.set(depDir, key);

      if (isRoot) {
        directKeys.add(key);
      } else if (parentKey && visitedByKey.has(parentKey)) {
        visitedByKey.get(parentKey).dependsOnKeys.add(key);
      }

      if (!visitedByKey.has(key)) {
        const rawLicense = formatNpmLicense(depPkg);
        const electedLicense = normalizeElectedLicense(rawLicense);
        const licenseTexts = readLicenseTextsFromDir(depDir, { maxSubdirDepth: 0 });
        const bomRef = encodeNpmPurl(depPkg.name, depPkg.version);
        const authorStr = formatNpmAuthor(depPkg.author);
        visitedByKey.set(key, {
          ecosystem: 'npm',
          name: depPkg.name,
          version: depPkg.version,
          purl: bomRef,
          bomRef,
          rawLicense,
          license: electedLicense,
          authors: authorStr ? [authorStr] : [],
          repository: formatNpmRepo(depPkg.repository),
          homepage: typeof depPkg.homepage === 'string' ? depPkg.homepage : null,
          manifestDir: depDir,
          licenseTexts,
          dependsOnKeys: new Set(),
          isDirect: false,
        });
      }

      if (!queuedDirs.has(depDir)) {
        queuedDirs.add(depDir);
        queue.push({ dir: depDir, isRoot: false });
      }
    }
  }

  const results = [];
  for (const [key, item] of visitedByKey.entries()) {
    item.isDirect = directKeys.has(key);
    item.dependsOn = [...item.dependsOnKeys]
      .map((depKey) => visitedByKey.get(depKey)?.bomRef)
      .filter(Boolean)
      .sort(compareCodepoint);
    delete item.dependsOnKeys;
    results.push(item);
  }

  results.sort((a, b) => compareCodepoint(a.name, b.name) || compareCodepoint(a.version, b.version));
  return results;
}

/**
 * Extracts canonical verbatim Apache-2.0 and MIT license texts from already-present
 * workspace/Cargo dependencies so packages that omit a `LICENSE` file in their registry
 * tarball (such as `@remixicon/vue@4.8.0` or `r-efi`) still carry full verbatim terms.
 */
function resolveCanonicalStandardLicenseTexts(cargoDeps, npmDeps) {
  const standards = new Map();

  for (const dep of [...cargoDeps, ...npmDeps]) {
    for (const entry of dep.licenseTexts) {
      if (
        !standards.has('Apache-2.0') &&
        /Apache License[\s\S]{0,80}Version 2\.0,\s*January 2004/i.test(entry.text) &&
        entry.text.includes('TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION')
      ) {
        standards.set('Apache-2.0', entry.text);
      }
      if (
        !standards.has('MIT') &&
        /Permission is hereby granted, free of charge/i.test(entry.text) &&
        entry.text.length < 3000 &&
        !/Apache License/i.test(entry.text)
      ) {
        // Strip crate-specific copyright header to keep a clean generic MIT reference block.
        const idx = entry.text.search(/Permission is hereby granted, free of charge/i);
        if (idx >= 0) {
          standards.set('MIT', `MIT License\n\n${entry.text.slice(idx).trim()}`);
        }
      }
    }
    if (standards.has('Apache-2.0') && standards.has('MIT')) break;
  }

  return standards;
}

export function collectOpenAssets(repoRoot = defaultRepoRoot) {
  const manifestPath = path.join(repoRoot, 'assets', 'LICENSES.json');
  const manifest = fs.existsSync(manifestPath)
    ? JSON.parse(fs.readFileSync(manifestPath, 'utf8'))
    : { version: 1, assets: [] };
  const oflPath = path.join(repoRoot, 'assets', 'fonts-open', 'OFL.txt');
  const oflText = fs.existsSync(oflPath)
    ? normalizeLf(fs.readFileSync(oflPath, 'utf8')).trim()
    : '';
  return {
    assets: Array.isArray(manifest.assets) ? manifest.assets : [],
    oflText,
  };
}

function formatDependencyEntry(dep, standardTexts, referencedStandards, { inlineMissing = false } = {}) {
  const lines = [
    '--------------------------------------------------------------------------------',
    `Component: ${dep.name} ${dep.version} (${dep.ecosystem})`,
    `License:   ${dep.license}`,
    `PURL:      ${dep.purl}`,
  ];
  if (dep.rawLicense && dep.rawLicense !== dep.license) {
    lines.push(`Upstream:  ${dep.rawLicense} (elected permissive license: ${dep.license})`);
  }
  if (dep.authors.length > 0) {
    lines.push(`Authors:   ${dep.authors.join(', ')}`);
  }
  if (dep.homepage) {
    lines.push(`Homepage:  ${dep.homepage}`);
  }
  if (dep.repository) {
    lines.push(`Source:    ${dep.repository}`);
  }
  lines.push('');

  if (dep.licenseTexts.length > 0) {
    for (const item of dep.licenseTexts) {
      lines.push(`[${item.file}]`);
      lines.push(item.text);
      lines.push('');
    }
  } else {
    const neededIds = [];
    if (/\bApache-2\.0\b/i.test(dep.license)) neededIds.push('Apache-2.0');
    if (/\bMIT\b/i.test(dep.license)) neededIds.push('MIT');
    if (inlineMissing && neededIds.length > 0) {
      for (const id of neededIds) {
        const text = standardTexts.get(id);
        if (text) {
          lines.push(`[Standard SPDX License Text: ${id}]`);
          lines.push(text);
          lines.push('');
        }
      }
    } else {
      for (const id of neededIds) {
        if (standardTexts.has(id)) referencedStandards.add(id);
      }
      lines.push(
        `No standalone LICENSE file was distributed inside the upstream package archive.`,
      );
      lines.push(
        `This component is licensed under SPDX "${dep.license}". See Section 4 (Standard SPDX License Texts) below for the full license text.`,
      );
      lines.push('');
    }
  }

  return lines.join('\n');
}

function assertZeroCopyleftOutput(text, label) {
  if (COPYLEFT_TERMS_RE.test(text)) {
    throw new Error(
      `[generate-third-party-notices] FAIL: Copyleft license text leaked into ${label}`,
    );
  }
}

function renderThirdPartyNotices({
  copyrightLine,
  version,
  cargoDeps,
  npmDeps,
  openAssets,
  standardTexts,
}) {
  const referencedStandards = new Set();
  const sections = [];

  sections.push(
    [
      '================================================================================',
      'xCAD THIRD-PARTY SOFTWARE NOTICES AND LICENSES',
      '================================================================================',
      copyrightLine,
      `Product: xCAD (${PROPRIETARY_WORKSPACE_LICENSE})`,
      `Version: ${version}`,
      '',
      'This file enumerates all third-party open-source components included in xCAD',
      'production server binaries, embedded WebAssembly core, web frontend runtime',
      'bundles, and bundled open-licensed font/hatch assets, along with their',
      'applicable copyright notices and license texts.',
      '',
      `Summary: ${cargoDeps.length} Rust runtime crates, ${npmDeps.length} Web runtime npm packages, ${openAssets.assets.length} asset manifest entries.`,
      '',
    ].join('\n'),
  );

  sections.push(
    [
      '================================================================================',
      'SECTION 1: RUST SERVER & WEBASSEMBLY CORE PRODUCTION DEPENDENCIES',
      '================================================================================',
      '',
    ].join('\n'),
  );
  for (const dep of cargoDeps) {
    sections.push(formatDependencyEntry(dep, standardTexts, referencedStandards));
  }

  sections.push(
    [
      '================================================================================',
      'SECTION 2: WEB FRONTEND RUNTIME DEPENDENCIES (@xcad/web)',
      '================================================================================',
      '',
    ].join('\n'),
  );
  for (const dep of npmDeps) {
    // Always inline full Apache-2.0 text for @remixicon/vue so it is self-contained.
    const inlineMissing = dep.name === '@remixicon/vue';
    sections.push(
      formatDependencyEntry(dep, standardTexts, referencedStandards, { inlineMissing }),
    );
  }

  sections.push(
    [
      '================================================================================',
      'SECTION 3: BUNDLED OPEN-LICENSED ASSETS (assets/LICENSES.json)',
      '================================================================================',
      '',
    ].join('\n'),
  );
  for (const asset of openAssets.assets) {
    sections.push(`- ${asset.pattern} | License: ${asset.license} | Source: ${asset.source}`);
  }
  sections.push('');
  if (openAssets.oflText) {
    sections.push('[assets/fonts-open/OFL.txt — SIL Open Font License 1.1]');
    sections.push(openAssets.oflText);
    sections.push('');
  }

  if (referencedStandards.size > 0) {
    sections.push(
      [
        '================================================================================',
        'SECTION 4: STANDARD SPDX LICENSE TEXTS REFERENCED ABOVE',
        '================================================================================',
        '',
      ].join('\n'),
    );
    for (const id of [...referencedStandards].sort(compareCodepoint)) {
      const text = standardTexts.get(id);
      if (!text) continue;
      sections.push(`--- ${id} ---`);
      sections.push(text);
      sections.push('');
    }
  }

  const output = `${sections.join('\n').replace(/\n{3,}/g, '\n\n').trimEnd()}\n`;
  assertZeroCopyleftOutput(output, 'THIRD_PARTY_NOTICES.txt');
  return output;
}

function renderSdkLegalNotice({
  copyrightLine,
  version,
  remixIconDep,
  wasmCargoDeps,
  standardTexts,
}) {
  const referencedStandards = new Set();
  const sections = [];

  sections.push(
    [
      '================================================================================',
      'xCAD STANDALONE SDK (XCadSDK.js) — LEGAL & THIRD-PARTY NOTICES',
      '================================================================================',
      copyrightLine,
      `Product: xCAD Standalone UMD SDK (XCadSDK.js) (${PROPRIETARY_WORKSPACE_LICENSE})`,
      `Version: ${version}`,
      '',
      'XCadSDK.js is proprietary commercial software. It embeds inline icon geometry',
      'from Remix Icon (@remixicon/vue, Apache-2.0) and the compiled xcad-core',
      'WebAssembly module built from the permissive open-source Rust crates listed below.',
      '',
    ].join('\n'),
  );

  sections.push(
    [
      '================================================================================',
      'SECTION 1: EMBEDDED ICON GEOMETRY (@remixicon/vue)',
      '================================================================================',
      '',
    ].join('\n'),
  );
  sections.push(
    formatDependencyEntry(remixIconDep, standardTexts, referencedStandards, {
      inlineMissing: true,
    }),
  );

  sections.push(
    [
      '================================================================================',
      'SECTION 2: EMBEDDED WEBASSEMBLY CORE (xcad-core) RUST RUNTIME DEPENDENCIES',
      '================================================================================',
      '',
    ].join('\n'),
  );
  for (const dep of wasmCargoDeps) {
    sections.push(
      formatDependencyEntry(dep, standardTexts, referencedStandards, { inlineMissing: true }),
    );
  }

  const output = `${sections.join('\n').replace(/\n{3,}/g, '\n\n').trimEnd()}\n`;
  assertZeroCopyleftOutput(output, 'XCadSDK.js.LEGAL.txt');
  return output;
}

function renderCycloneDxSbom({ copyrightLine, version, cargoDeps, npmDeps, openAssets }) {
  const rootBomRef = `pkg:generic/xcad@${encodeURIComponent(version)}`;

  const toCdxComponent = (dep) => {
    if (/\b(?:A?GPL|LGPL)\b/i.test(dep.license)) {
      throw new Error(
        `[generate-third-party-notices] FAIL: Forbidden copyleft license "${dep.license}" on ${dep.name}@${dep.version}`,
      );
    }
    const comp = {
      'bom-ref': dep.bomRef,
      type: 'library',
      name: dep.name,
      version: dep.version,
      purl: dep.purl,
      licenses: [{ expression: dep.license }],
    };
    const extRefs = [];
    if (dep.homepage && /^https?:\/\//i.test(dep.homepage)) {
      extRefs.push({ type: 'website', url: dep.homepage });
    }
    if (dep.repository && /^(?:https?|git\+https?):\/\//i.test(dep.repository)) {
      extRefs.push({
        type: 'vcs',
        url: dep.repository.replace(/^git\+/, ''),
      });
    }
    if (extRefs.length > 0) {
      comp.externalReferences = extRefs;
    }
    return comp;
  };

  const components = [...cargoDeps, ...npmDeps].map(toCdxComponent);

  // Include third-party bundled Noto Sans SC font slices from assets/LICENSES.json.
  const notoAsset = openAssets.assets.find((a) => /noto-sans-sc/i.test(String(a.source)));
  const fontRefs = [];
  if (notoAsset) {
    const verMatch = String(notoAsset.source).match(/@([0-9]+\.[0-9]+\.[0-9]+)/);
    const fontVersion = verMatch?.[1] ?? '5.2.8';
    const fontBomRef = `pkg:npm/%40fontsource/noto-sans-sc@${fontVersion}`;
    fontRefs.push(fontBomRef);
    components.push({
      'bom-ref': fontBomRef,
      type: 'data',
      name: '@fontsource/noto-sans-sc',
      version: fontVersion,
      purl: fontBomRef,
      licenses: [{ expression: 'OFL-1.1' }],
      description: 'Bundled SIL OFL-1.1 Google Noto Sans SC Regular web font WOFF2 slices',
    });
  }

  components.sort((a, b) => compareCodepoint(a['bom-ref'], b['bom-ref']));

  const rootDirectRefs = [
    ...cargoDeps.filter((d) => d.isDirect).map((d) => d.bomRef),
    ...npmDeps.filter((d) => d.isDirect).map((d) => d.bomRef),
    ...fontRefs,
  ].sort(compareCodepoint);

  const dependencies = [
    {
      ref: rootBomRef,
      dependsOn: [...new Set(rootDirectRefs)],
    },
    ...[...cargoDeps, ...npmDeps]
      .map((d) => ({
        ref: d.bomRef,
        dependsOn: d.dependsOn,
      }))
      .sort((a, b) => compareCodepoint(a.ref, b.ref)),
    ...fontRefs.map((ref) => ({ ref, dependsOn: [] })),
  ];

  const seed = JSON.stringify({
    version,
    copyrightLine,
    refs: components.map((c) => `${c['bom-ref']}|${c.licenses[0].expression}`),
  });

  return {
    $schema: 'http://cyclonedx.org/schema/bom-1.5.schema.json',
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    serialNumber: `urn:uuid:${deterministicUuidFromSeed(seed)}`,
    version: 1,
    metadata: {
      tools: {
        components: [
          {
            type: 'application',
            name: 'xcad-generate-third-party-notices',
            version,
          },
        ],
      },
      component: {
        'bom-ref': rootBomRef,
        type: 'application',
        name: 'xCAD',
        version,
        copyright: copyrightLine,
        licenses: [
          {
            license: {
              name: PROPRIETARY_WORKSPACE_LICENSE,
            },
          },
        ],
      },
    },
    components,
    dependencies,
  };
}

function findRemixIconDependency(repoRoot, npmDeps = null) {
  if (Array.isArray(npmDeps)) {
    const found = npmDeps.find((d) => d.name === '@remixicon/vue');
    if (found) return found;
  }
  const webDir = path.join(repoRoot, 'packages', 'xcad-web');
  const remixDir = resolveNodeModulesPackageDir('@remixicon/vue', webDir);
  if (remixDir) {
    const pkg = JSON.parse(fs.readFileSync(path.join(remixDir, 'package.json'), 'utf8'));
    const bomRef = encodeNpmPurl(pkg.name, pkg.version);
    const authorStr = formatNpmAuthor(pkg.author);
    return {
      ecosystem: 'npm',
      name: pkg.name,
      version: pkg.version,
      purl: bomRef,
      bomRef,
      rawLicense: formatNpmLicense(pkg),
      license: normalizeElectedLicense(formatNpmLicense(pkg)),
      authors: authorStr ? [authorStr] : ['Remix Design'],
      repository: formatNpmRepo(pkg.repository) ?? 'https://github.com/Remix-Design/remixicon.git',
      homepage: typeof pkg.homepage === 'string' ? pkg.homepage : 'https://remixicon.com',
      manifestDir: remixDir,
      licenseTexts: readLicenseTextsFromDir(remixDir, { maxSubdirDepth: 0 }),
      dependsOn: [],
      isDirect: true,
    };
  }

  // Fallback to packages/xcad-web/package.json pinned version when node_modules is unavailable.
  const webPkg = JSON.parse(fs.readFileSync(path.join(webDir, 'package.json'), 'utf8'));
  const pinnedVer = String(webPkg.dependencies?.['@remixicon/vue'] ?? '4.8.0').replace(/^[^0-9]*/, '');
  const bomRef = encodeNpmPurl('@remixicon/vue', pinnedVer);
  return {
    ecosystem: 'npm',
    name: '@remixicon/vue',
    version: pinnedVer,
    purl: bomRef,
    bomRef,
    rawLicense: 'Apache-2.0',
    license: 'Apache-2.0',
    authors: ['Remix Design'],
    repository: 'https://github.com/Remix-Design/remixicon.git',
    homepage: 'https://remixicon.com',
    manifestDir: null,
    licenseTexts: [],
    dependsOn: [],
    isDirect: true,
  };
}

/**
 * Generates companion `XCadSDK.js.LEGAL.txt` scoped to standalone `XCadSDK.js`.
 */
export function generateSdkLegalNotice({
  repoRoot = defaultRepoRoot,
  outPath = path.join(defaultRepoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js.LEGAL.txt'),
  preloadedMeta = null,
  preloadedNpmDeps = null,
} = {}) {
  const copyrightLine = readProprietaryCopyrightLine(repoRoot);
  const version = readWorkspaceVersion(repoRoot);
  const meta = preloadedMeta ?? runCargoMetadataOffline(repoRoot);
  const wasmCargoDeps = collectProductionCargoDependencies(repoRoot, ['xcad-core'], meta);
  const remixIconDep = findRemixIconDependency(repoRoot, preloadedNpmDeps);
  const standardTexts = resolveCanonicalStandardLicenseTexts(wasmCargoDeps, preloadedNpmDeps ?? []);

  if (!standardTexts.has('Apache-2.0')) {
    throw new Error(
      '[generate-third-party-notices] Unable to extract verbatim Apache-2.0 text for XCadSDK.js.LEGAL.txt',
    );
  }

  const sdkLegalText = renderSdkLegalNotice({
    copyrightLine,
    version,
    remixIconDep,
    wasmCargoDeps,
    standardTexts,
  });

  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, sdkLegalText, 'utf8');

  return {
    outPath,
    copyrightLine,
    version,
    wasmCrateCount: wasmCargoDeps.length,
    remixIconVersion: remixIconDep.version,
    bytes: Buffer.byteLength(sdkLegalText, 'utf8'),
  };
}

/**
 * Generates all three commercial compliance deliverables deterministically offline:
 *   - `THIRD_PARTY_NOTICES.txt`
 *   - `SBOM.cdx.json`
 *   - `XCadSDK.js.LEGAL.txt`
 */
export function generateThirdPartyComplianceArtifacts({
  repoRoot = defaultRepoRoot,
  outDir = path.join(defaultRepoRoot, 'dist-compliance'),
  noticesOutPath = null,
  sbomOutPath = null,
  sdkLegalOutPath = null,
} = {}) {
  const copyrightLine = readProprietaryCopyrightLine(repoRoot);
  const version = readWorkspaceVersion(repoRoot);
  const meta = runCargoMetadataOffline(repoRoot);

  const cargoDeps = collectProductionCargoDependencies(
    repoRoot,
    ['xcad-server', 'xcad-core'],
    meta,
  );
  const wasmCargoDeps = collectProductionCargoDependencies(repoRoot, ['xcad-core'], meta);
  const npmDeps = collectProductionNpmDependencies(repoRoot, path.join('packages', 'xcad-web'));
  const openAssets = collectOpenAssets(repoRoot);
  const standardTexts = resolveCanonicalStandardLicenseTexts(cargoDeps, npmDeps);
  const remixIconDep = findRemixIconDependency(repoRoot, npmDeps);

  if (!standardTexts.has('Apache-2.0')) {
    throw new Error(
      '[generate-third-party-notices] Unable to locate canonical verbatim Apache-2.0 license text',
    );
  }

  const resolvedNoticesPath = noticesOutPath ?? path.join(outDir, 'THIRD_PARTY_NOTICES.txt');
  const resolvedSbomPath = sbomOutPath ?? path.join(outDir, 'SBOM.cdx.json');
  const resolvedSdkLegalPath = sdkLegalOutPath ?? path.join(outDir, 'XCadSDK.js.LEGAL.txt');

  const noticesText = renderThirdPartyNotices({
    copyrightLine,
    version,
    cargoDeps,
    npmDeps,
    openAssets,
    standardTexts,
  });
  const sdkLegalText = renderSdkLegalNotice({
    copyrightLine,
    version,
    remixIconDep,
    wasmCargoDeps,
    standardTexts,
  });
  const sbomObj = renderCycloneDxSbom({
    copyrightLine,
    version,
    cargoDeps,
    npmDeps,
    openAssets,
  });
  const sbomJson = `${JSON.stringify(sbomObj, null, 2)}\n`;

  for (const targetPath of [resolvedNoticesPath, resolvedSbomPath, resolvedSdkLegalPath]) {
    fs.mkdirSync(path.dirname(targetPath), { recursive: true });
  }
  fs.writeFileSync(resolvedNoticesPath, noticesText, 'utf8');
  fs.writeFileSync(resolvedSbomPath, sbomJson, 'utf8');
  fs.writeFileSync(resolvedSdkLegalPath, sdkLegalText, 'utf8');

  return {
    copyrightLine,
    version,
    noticesPath: resolvedNoticesPath,
    sbomPath: resolvedSbomPath,
    sdkLegalPath: resolvedSdkLegalPath,
    counts: {
      cargo: cargoDeps.length,
      wasmCargo: wasmCargoDeps.length,
      npm: npmDeps.length,
      assets: openAssets.assets.length,
      sbomComponents: sbomObj.components.length,
    },
  };
}

function parseCliArgs(argv) {
  let outDir = 'dist-compliance';
  let sdkLegalOnly = false;
  let sdkLegalOut = null;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--out-dir' && argv[i + 1]) {
      outDir = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--out-dir=')) {
      outDir = arg.slice('--out-dir='.length);
    } else if (arg === '--sdk-legal-only') {
      sdkLegalOnly = true;
    } else if (arg === '--sdk-legal-out' && argv[i + 1]) {
      sdkLegalOut = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--sdk-legal-out=')) {
      sdkLegalOut = arg.slice('--sdk-legal-out='.length);
    } else if (arg === '--help' || arg === '-h') {
      console.log(
        'Usage: node scripts/generate-third-party-notices.mjs [--out-dir dist-compliance] [--sdk-legal-only --sdk-legal-out <path>]',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return { outDir, sdkLegalOnly, sdkLegalOut };
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  if (opts.sdkLegalOnly) {
    const outPath = opts.sdkLegalOut
      ? path.resolve(defaultRepoRoot, opts.sdkLegalOut)
      : path.join(defaultRepoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js.LEGAL.txt');
    const res = generateSdkLegalNotice({ repoRoot: defaultRepoRoot, outPath });
    console.log(
      `[generate-third-party-notices] PASS: ${path.relative(defaultRepoRoot, res.outPath).replace(/\\/g, '/')} (${res.wasmCrateCount} wasm crates + @remixicon/vue@${res.remixIconVersion}, ${res.bytes} B)`,
    );
    return;
  }

  const outDirAbs = path.resolve(defaultRepoRoot, opts.outDir);
  const res = generateThirdPartyComplianceArtifacts({
    repoRoot: defaultRepoRoot,
    outDir: outDirAbs,
    sdkLegalOutPath: opts.sdkLegalOut ? path.resolve(defaultRepoRoot, opts.sdkLegalOut) : null,
  });
  console.log(
    `[generate-third-party-notices] PASS: wrote THIRD_PARTY_NOTICES.txt, SBOM.cdx.json (${res.counts.sbomComponents} components), and XCadSDK.js.LEGAL.txt to ${path.relative(defaultRepoRoot, outDirAbs).replace(/\\/g, '/') || '.'} (${res.counts.cargo} cargo, ${res.counts.npm} npm, ${res.counts.assets} assets)`,
  );
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  try {
    main();
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
