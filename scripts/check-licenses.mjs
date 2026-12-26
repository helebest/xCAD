import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');
const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
};

export const PROPRIETARY_WORKSPACE_LICENSE = 'LicenseRef-Proprietary';

const ALLOWED_LICENSES = new Set([
  'MIT',
  'MIT-0',
  'APACHE-2.0',
  'BSD-2-CLAUSE',
  'BSD-3-CLAUSE',
  'ISC',
  'ZLIB',
  'UNICODE-3.0',
  'UNICODE-DFS-2016',
  'BSL-1.0',
  'CC0-1.0',
  'CDLA-PERMISSIVE-2.0',
  'UNLICENSE',
  '0BSD',
  'BLUEOAK-1.0.0',
  'PYTHON-2.0',
]);

const ALLOWED_SPDX_EXCEPTIONS = new Set([
  'LLVM-EXCEPTION',
  'UNICODE-EXCEPTION-3.0',
]);

// Temporary PR-1 carve-out for legacy Cargo webpki-roots@0.26.6 only (removed in PR-2 upgrade to 1.0.x).
const LEGACY_CARGO_MPL_ALLOWLIST = new Set(['MPL-2.0']);
// Build-time frontend CSS bundler tooling (e.g. lightningcss under Tailwind CSS v4).
const NPM_DEV_TOOLING_EXTRA_LICENSES = new Set(['MPL-2.0']);
const FONT_ASSET_EXTRA_LICENSES = new Set(['OFL-1.1']);
const FORBIDDEN_PREFIXES = ['GPL', 'AGPL', 'LGPL'];

const COPYRIGHT_LINE_RE = /^Copyright \(c\) \d{4}(?:-\d{4})? .+ All Rights Reserved\.$/;
const COPYRIGHT_PLACEHOLDER_RE =
  /[\[\]<>]|\b(?:TODO|TBD|REPLACE|YYYY|EXAMPLE|YOUR\s+COMPANY|NAME\s+OF\s+COPYRIGHT\s+OWNER)\b/i;
const OSS_BOILERPLATE_RE =
  /\b(?:Apache License\s+Version 2\.0|Permission is hereby granted,\s*free of charge|GNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE)\b/i;

export function readProprietaryCopyrightLine(root = repoRoot) {
  const licensePath = path.join(root, 'LICENSE');
  if (!fs.existsSync(licensePath)) {
    throw new Error('Root LICENSE file not found');
  }
  const text = fs.readFileSync(licensePath, 'utf8');
  if (!text.trim()) {
    throw new Error('Root LICENSE file is empty');
  }
  if (OSS_BOILERPLATE_RE.test(text)) {
    throw new Error(
      'Root LICENSE file contains open-source license boilerplate instead of a proprietary All Rights Reserved notice',
    );
  }
  const matches = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => COPYRIGHT_LINE_RE.test(line));
  if (matches.length !== 1) {
    throw new Error(
      `Root LICENSE must contain exactly one machine-readable copyright line matching "Copyright (c) <YYYY> <Owner>. All Rights Reserved." (found ${matches.length})`,
    );
  }
  const copyrightLine = matches[0];
  if (COPYRIGHT_PLACEHOLDER_RE.test(copyrightLine)) {
    throw new Error(
      `Root LICENSE copyright line contains a template placeholder: "${copyrightLine}"`,
    );
  }
  return copyrightLine;
}

export function auditRootLicense(root = repoRoot) {
  try {
    const copyrightLine = readProprietaryCopyrightLine(root);
    return { checked: 1, copyrightLine, violations: [] };
  } catch (err) {
    return {
      checked: 1,
      copyrightLine: null,
      violations: [`[license] ${err instanceof Error ? err.message : String(err)}`],
    };
  }
}

function normalizeLicenseId(raw) {
  const upper = raw.trim().toUpperCase();
  if (upper === 'APACHE 2.0' || upper === 'APACHE2') return 'APACHE-2.0';
  if (upper === 'BSD') return 'BSD-3-CLAUSE';
  return upper;
}

function parseSingleIdWithException(raw) {
  const parts = raw.trim().split(/\s+WITH\s+/i);
  if (parts.length === 1) {
    const id = normalizeLicenseId(parts[0]);
    return id ? { id, exception: null } : null;
  }
  if (parts.length === 2) {
    const id = normalizeLicenseId(parts[0]);
    const exception = parts[1].trim().toUpperCase();
    if (!id || !exception) return null;
    return { id, exception };
  }
  return null;
}

function isSpdxOperatorOrParen(tok) {
  const upper = tok.toUpperCase();
  return tok === '(' || tok === ')' || upper === 'OR' || upper === 'AND' || upper === 'WITH';
}

function tokenizeSpdx(expr) {
  const normalized = expr
    .replace(/\(/g, ' ( ')
    .replace(/\)/g, ' ) ')
    .replace(/\s*\/\s*/g, ' OR ')
    .trim();
  const rawTokens = normalized.split(/\s+/).filter(Boolean);
  const tokens = [];
  for (let i = 0; i < rawTokens.length; i += 1) {
    const tok = rawTokens[i];
    if (tok.toUpperCase() === 'WITH') {
      if (
        tokens.length === 0 ||
        i + 1 >= rawTokens.length ||
        isSpdxOperatorOrParen(tokens[tokens.length - 1]) ||
        /\s+WITH\s+/i.test(tokens[tokens.length - 1]) ||
        isSpdxOperatorOrParen(rawTokens[i + 1])
      ) {
        return [];
      }
      tokens[tokens.length - 1] = `${tokens[tokens.length - 1]} WITH ${rawTokens[i + 1]}`;
      i += 1;
    } else {
      tokens.push(tok);
    }
  }
  return tokens;
}

function parseSpdx(tokens) {
  let pos = 0;

  function parseOr() {
    let left = parseAnd();
    if (!left) return null;
    while (pos < tokens.length && tokens[pos].toUpperCase() === 'OR') {
      pos += 1;
      const right = parseAnd();
      if (!right) return null;
      left = { type: 'or', left, right };
    }
    return left;
  }

  function parseAnd() {
    let left = parsePrimary();
    if (!left) return null;
    while (pos < tokens.length && tokens[pos].toUpperCase() === 'AND') {
      pos += 1;
      const right = parsePrimary();
      if (!right) return null;
      left = { type: 'and', left, right };
    }
    return left;
  }

  function parsePrimary() {
    if (pos >= tokens.length) {
      return null;
    }
    const tok = tokens[pos];
    if (tok === '(') {
      pos += 1;
      const inner = parseOr();
      if (!inner || pos >= tokens.length || tokens[pos] !== ')') {
        return null;
      }
      pos += 1;
      return inner;
    }
    const upper = tok.toUpperCase();
    if (tok === ')' || upper === 'OR' || upper === 'AND' || upper === 'WITH') {
      return null;
    }
    pos += 1;
    return { type: 'id', value: tok };
  }

  const ast = parseOr();
  if (!ast || pos !== tokens.length) {
    return null;
  }
  return ast;
}

function evaluateSpdxNode(node, extraAllowed = null) {
  if (!node) return false;
  if (node.type === 'or') {
    return evaluateSpdxNode(node.left, extraAllowed) || evaluateSpdxNode(node.right, extraAllowed);
  }
  if (node.type === 'and') {
    return evaluateSpdxNode(node.left, extraAllowed) && evaluateSpdxNode(node.right, extraAllowed);
  }
  const parsed = parseSingleIdWithException(node.value);
  if (!parsed) return false;
  const { id, exception } = parsed;
  if (exception && !ALLOWED_SPDX_EXCEPTIONS.has(exception)) {
    return false;
  }
  if (FORBIDDEN_PREFIXES.some((prefix) => id === prefix || id.startsWith(`${prefix}-`))) {
    return false;
  }
  if (ALLOWED_LICENSES.has(id)) return true;
  return Boolean(extraAllowed && extraAllowed.has(id));
}

function collectSpdxIds(node, out) {
  if (!node) return;
  if (node.type === 'id') {
    const parsed = parseSingleIdWithException(node.value);
    if (parsed) out.add(parsed.id);
    return;
  }
  collectSpdxIds(node.left, out);
  collectSpdxIds(node.right, out);
}

export function isLicenseExpressionAllowed(expr, extraAllowed = null) {
  if (typeof expr !== 'string' || !expr.trim()) return false;
  const tokens = tokenizeSpdx(expr);
  if (tokens.length === 0) return false;
  const ast = parseSpdx(tokens);
  if (!ast) return false;
  return evaluateSpdxNode(ast, extraAllowed);
}

export function matchAssetPattern(pattern, relPath) {
  const normPattern = pattern.replace(/\\/g, '/').replace(/^\/+/, '');
  const normPath = relPath.replace(/\\/g, '/').replace(/^\/+/, '');
  const escaped = normPattern
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replace(/\*\*/g, '::DOUBLE_STAR::')
    .replace(/\*/g, '[^/]*')
    .replace(/::DOUBLE_STAR::/g, '.*');
  return new RegExp(`^${escaped}$`).test(normPath);
}

function walkAllFiles(dir, out) {
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkAllFiles(full, out);
    } else if (entry.isFile()) {
      out.push(full);
    }
  }
}

export function auditAssetLicenses(root = repoRoot) {
  const assetsDir = path.join(root, 'assets');
  const manifestPath = path.join(assetsDir, 'LICENSES.json');
  const violations = [];

  if (!fs.existsSync(assetsDir)) {
    return { checked: 0, violations: ['[assets] assets/ directory not found'] };
  }
  if (!fs.existsSync(manifestPath)) {
    return { checked: 0, violations: ['[assets] assets/LICENSES.json manifest not found'] };
  }

  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  } catch (err) {
    return {
      checked: 0,
      violations: [`[assets] failed to parse assets/LICENSES.json: ${err.message}`],
    };
  }

  if (!manifest || !Array.isArray(manifest.assets) || manifest.assets.length === 0) {
    return {
      checked: 0,
      violations: ['[assets] assets/LICENSES.json must declare a non-empty "assets" array'],
    };
  }

  const allFiles = [];
  walkAllFiles(assetsDir, allFiles);
  let checked = 0;

  for (const fullPath of allFiles) {
    checked += 1;
    const rel = path.relative(assetsDir, fullPath).replace(/\\/g, '/');
    const entry = manifest.assets.find(
      (item) => item && typeof item.pattern === 'string' && matchAssetPattern(item.pattern, rel),
    );
    if (!entry) {
      violations.push(`[assets] ${rel}: undeclared in assets/LICENSES.json`);
      continue;
    }
    const expr = entry.license;
    if (typeof expr !== 'string' || !expr.trim()) {
      violations.push(`[assets] ${rel}: missing SPDX license expression in assets/LICENSES.json`);
      continue;
    }

    const tokens = tokenizeSpdx(expr);
    const ast = parseSpdx(tokens);
    if (!ast) {
      violations.push(`[assets] ${rel}: malformed SPDX license expression "${expr}"`);
      continue;
    }
    const ids = new Set();
    collectSpdxIds(ast, ids);
    const usesOfl = ids.has('OFL-1.1');

    if (usesOfl) {
      if (!rel.startsWith('fonts-open/')) {
        violations.push(
          `[assets] ${rel}: OFL-1.1 is allowed ONLY for font assets under assets/fonts-open/`,
        );
        continue;
      }
      const dirOfl = path.join(path.dirname(fullPath), 'OFL.txt');
      if (!fs.existsSync(dirOfl)) {
        violations.push(
          `[assets] ${rel}: OFL-1.1 font asset requires accompanying OFL.txt in ${path.relative(root, path.dirname(fullPath)).replace(/\\/g, '/')}`,
        );
        continue;
      }
      if (!evaluateSpdxNode(ast, FONT_ASSET_EXTRA_LICENSES)) {
        violations.push(`[assets] ${rel}: disallowed license "${expr}"`);
      }
    } else if (!evaluateSpdxNode(ast)) {
      violations.push(`[assets] ${rel}: disallowed license "${expr}"`);
    }
  }

  return { checked, violations };
}

function auditCargoLicenses() {
  const stdout = execFileSync(
    'cargo',
    ['metadata', '--format-version', '1', '--offline'],
    {
      cwd: repoRoot,
      env: enrichedEnv,
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
    },
  );
  const metadata = JSON.parse(stdout);
  const workspaceMembers = new Set(metadata.workspace_members ?? []);
  const violations = [];
  let checked = 0;

  for (const pkg of metadata.packages ?? []) {
    checked += 1;
    const expr = pkg.license;
    if (workspaceMembers.has(pkg.id)) {
      if (expr !== PROPRIETARY_WORKSPACE_LICENSE) {
        violations.push(
          `[cargo] ${pkg.name}@${pkg.version}: workspace crate must declare license = "${PROPRIETARY_WORKSPACE_LICENSE}" (got "${expr ?? 'none'}")`,
        );
      }
      continue;
    }
    if (!expr) {
      violations.push(
        `[cargo] ${pkg.name}@${pkg.version}: missing SPDX license field (license_file=${pkg.license_file ?? 'none'})`,
      );
      continue;
    }
    const extraAllowed =
      pkg.name === 'webpki-roots' && pkg.version === '0.26.6'
        ? LEGACY_CARGO_MPL_ALLOWLIST
        : null;
    if (!isLicenseExpressionAllowed(expr, extraAllowed)) {
      violations.push(`[cargo] ${pkg.name}@${pkg.version}: disallowed license "${expr}"`);
    }
  }

  return { checked, violations };
}

function collectNodePackageJsonPaths(rootDir) {
  const found = [];

  const rootPkg = path.join(rootDir, 'package.json');
  if (fs.existsSync(rootPkg)) found.push(rootPkg);

  const e2ePkg = path.join(rootDir, 'e2e', 'package.json');
  if (fs.existsSync(e2ePkg)) found.push(e2ePkg);

  const packagesDir = path.join(rootDir, 'packages');
  if (fs.existsSync(packagesDir)) {
    for (const entry of fs.readdirSync(packagesDir, { withFileTypes: true })) {
      if (entry.isDirectory()) {
        const candidate = path.join(packagesDir, entry.name, 'package.json');
        if (fs.existsSync(candidate)) found.push(candidate);
      }
    }
  }

  const pnpmStore = path.join(rootDir, 'node_modules', '.pnpm');
  if (fs.existsSync(pnpmStore)) {
    for (const storeEntry of fs.readdirSync(pnpmStore, { withFileTypes: true })) {
      if (!storeEntry.isDirectory() || storeEntry.name === 'node_modules') continue;
      const nmDir = path.join(pnpmStore, storeEntry.name, 'node_modules');
      if (!fs.existsSync(nmDir)) continue;
      for (const pkgEntry of fs.readdirSync(nmDir, { withFileTypes: true })) {
        if (pkgEntry.name.startsWith('.')) continue;
        const pkgPath = path.join(nmDir, pkgEntry.name);
        if (pkgEntry.name.startsWith('@') && pkgEntry.isDirectory()) {
          for (const scoped of fs.readdirSync(pkgPath, { withFileTypes: true })) {
            const manifest = path.join(pkgPath, scoped.name, 'package.json');
            if (fs.existsSync(manifest)) found.push(manifest);
          }
        } else {
          const manifest = path.join(pkgPath, 'package.json');
          if (fs.existsSync(manifest)) found.push(manifest);
        }
      }
    }
  }

  return found;
}

function extractNpmLicense(pkgJson) {
  if (typeof pkgJson.license === 'string') return pkgJson.license;
  if (pkgJson.license && typeof pkgJson.license.type === 'string') return pkgJson.license.type;
  if (Array.isArray(pkgJson.licenses) && pkgJson.licenses.length > 0) {
    const types = pkgJson.licenses
      .map((entry) => (typeof entry === 'string' ? entry : entry?.type))
      .filter(Boolean);
    if (types.length > 0) return types.join(' OR ');
  }
  return null;
}

function lockfileDeclaresExternalPackages(lockText) {
  return /(?:^|\r?\n)packages:\r?\n[ \t]+['"]?[^\s:]+@/m.test(lockText);
}

function auditNodeLicenses() {
  const lockPath = path.join(repoRoot, 'pnpm-lock.yaml');
  if (!fs.existsSync(lockPath)) {
    return {
      checked: 0,
      violations: ['[npm] pnpm-lock.yaml not found at workspace root'],
    };
  }
  const lockText = fs.readFileSync(lockPath, 'utf8');
  if (!lockText.includes('lockfileVersion:')) {
    return {
      checked: 0,
      violations: ['[npm] pnpm-lock.yaml is malformed (missing lockfileVersion)'],
    };
  }

  const expectsExternal = lockfileDeclaresExternalPackages(lockText);
  const pnpmStore = path.join(repoRoot, 'node_modules', '.pnpm');
  if (expectsExternal && !fs.existsSync(pnpmStore)) {
    return {
      checked: 0,
      violations: [
        '[npm] pnpm-lock.yaml declares external packages, but node_modules/.pnpm is missing; run `pnpm install --frozen-lockfile` first',
      ],
    };
  }

  const manifests = collectNodePackageJsonPaths(repoRoot);
  const seen = new Set();
  const violations = [];
  let checked = 0;
  let externalChecked = 0;

  for (const manifestPath of manifests) {
    let parsed;
    try {
      parsed = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
    } catch (err) {
      violations.push(`[npm] failed to parse ${path.relative(repoRoot, manifestPath)}: ${err.message}`);
      continue;
    }

    const name = parsed.name ?? path.relative(repoRoot, manifestPath);
    const version = parsed.version ?? '0.0.0';
    const key = `${name}@${version}`;
    if (seen.has(key)) continue;
    seen.add(key);

    const rel = path.relative(repoRoot, manifestPath).replace(/\\/g, '/');
    const isWorkspaceManifest =
      rel === 'package.json' ||
      rel === 'e2e/package.json' ||
      /^packages\/[^/]+\/package\.json$/.test(rel);
    if (isWorkspaceManifest) {
      checked += 1;
      const expr = extractNpmLicense(parsed);
      if (expr !== PROPRIETARY_WORKSPACE_LICENSE) {
        violations.push(
          `[npm] ${key} (${rel}): workspace package must declare "license": "${PROPRIETARY_WORKSPACE_LICENSE}" (got "${expr ?? 'none'}")`,
        );
      }
      const runtimeDeps = parsed.dependencies && typeof parsed.dependencies === 'object'
        ? Object.keys(parsed.dependencies)
        : [];
      for (const depName of runtimeDeps) {
        if (depName === 'lightningcss' || depName.startsWith('lightningcss-')) {
          violations.push(
            `[npm] ${key} (${rel}): build-time MPL-2.0 package "${depName}" is forbidden in runtime dependencies`,
          );
        }
      }
      continue;
    }

    checked += 1;
    externalChecked += 1;
    const expr = extractNpmLicense(parsed);
    if (!expr) {
      violations.push(`[npm] ${key} (${rel}): missing license field`);
      continue;
    }
    const isLightningCssDevTool =
      parsed.name === 'lightningcss' ||
      (typeof parsed.name === 'string' && parsed.name.startsWith('lightningcss-'));
    const extraAllowed = isLightningCssDevTool ? NPM_DEV_TOOLING_EXTRA_LICENSES : null;
    if (!isLicenseExpressionAllowed(expr, extraAllowed)) {
      violations.push(`[npm] ${key}: disallowed license "${expr}"`);
    }
  }

  if (expectsExternal && externalChecked === 0) {
    violations.push(
      '[npm] pnpm-lock.yaml declares external packages, but 0 external package manifests were audited in node_modules/.pnpm',
    );
  }

  return { checked, violations };
}

function walkThirdPartyEntries(dir, filesOut, symlinksOut) {
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isSymbolicLink()) {
      symlinksOut.push(full);
    } else if (entry.isDirectory()) {
      walkThirdPartyEntries(full, filesOut, symlinksOut);
    } else if (entry.isFile()) {
      filesOut.push(full);
    }
  }
}

export function auditThirdPartyLicenses(root = repoRoot) {
  const tpDir = path.join(root, 'third_party');
  const violations = [];
  let tpStat;
  try {
    tpStat = fs.lstatSync(tpDir);
  } catch (err) {
    if (err && err.code === 'ENOENT') {
      return { checked: 0, violations };
    }
    return {
      checked: 1,
      violations: [`[third_party] failed to stat third_party/: ${err?.message ?? String(err)}`],
    };
  }
  if (tpStat.isSymbolicLink()) {
    return {
      checked: 1,
      violations: ['[third_party] third_party/ symlink is forbidden'],
    };
  }
  if (!tpStat.isDirectory()) {
    return {
      checked: 1,
      violations: ['[third_party] third_party must be a directory'],
    };
  }

  const allFiles = [];
  const symlinks = [];
  walkThirdPartyEntries(tpDir, allFiles, symlinks);
  let checked = 0;
  for (const linkPath of symlinks) {
    checked += 1;
    const rel = path.relative(root, linkPath).replace(/\\/g, '/');
    violations.push(`[third_party] ${rel}: symbolic links are forbidden in third_party/`);
  }
  if (allFiles.length === 0) {
    return { checked, violations };
  }

  const manifestPath = path.join(tpDir, 'LICENSES.json');
  let manifestEntries = null;
  if (!fs.existsSync(manifestPath)) {
    violations.push(
      '[third_party] third_party/ contains files without a third_party/LICENSES.json SPDX manifest',
    );
  } else {
    try {
      const parsed = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
      const entries = Array.isArray(parsed?.assets)
        ? parsed.assets
        : Array.isArray(parsed?.entries)
          ? parsed.entries
          : null;
      if (!entries || entries.length === 0) {
        violations.push(
          '[third_party] third_party/LICENSES.json must declare a non-empty "assets" (or "entries") array',
        );
      } else {
        manifestEntries = entries;
      }
    } catch (err) {
      violations.push(
        `[third_party] failed to parse third_party/LICENSES.json: ${err.message}`,
      );
    }
  }

  const copyleftPathPattern =
    /\b(?:GNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE|(?:AGPL|LGPL|GPL)(?:-[0-9.]+|v[0-9.]+)?)\b/i;
  const gplNoticePattern =
    /\bGNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE\b/i;
  const binaryExts = new Set([
    '.wasm',
    '.cwasm',
    '.so',
    '.dylib',
    '.dll',
    '.exe',
    '.a',
    '.lib',
    '.xz',
    '.gz',
    '.bz2',
    '.zip',
    '.tar',
  ]);

  for (const fullPath of allFiles) {
    checked += 1;
    const rel = path.relative(root, fullPath).replace(/\\/g, '/');
    const relInTp = path.relative(tpDir, fullPath).replace(/\\/g, '/');
    const ext = path.extname(fullPath).toLowerCase();
    if (copyleftPathPattern.test(rel)) {
      violations.push(
        `[third_party] ${rel}: disallowed copyleft (GPL/AGPL/LGPL) filename or path`,
      );
      continue;
    }
    if (binaryExts.has(ext)) {
      violations.push(
        `[third_party] ${rel}: binary or archive artifact is forbidden in third_party/`,
      );
      continue;
    }
    let raw;
    try {
      raw = fs.readFileSync(fullPath);
    } catch {
      violations.push(`[third_party] ${rel}: unreadable file in third_party/`);
      continue;
    }
    if (raw.includes(0)) {
      violations.push(
        `[third_party] ${rel}: binary (NUL-containing) artifact is forbidden in third_party/`,
      );
      continue;
    }
    const text = raw.toString('utf8');

    let declaredAllowed = false;
    let declaredMpl2 = false;
    if (relInTp === 'LICENSES.json') {
      // Manifest entries themselves are audited via SPDX expression validation below.
      if (manifestEntries) {
        for (const item of manifestEntries) {
          const expr = item?.license;
          if (typeof expr !== 'string' || !expr.trim() || !isLicenseExpressionAllowed(expr)) {
            violations.push(
              `[third_party] ${rel}: disallowed or missing SPDX license expression "${expr ?? ''}"`,
            );
          }
        }
        declaredAllowed = true;
      }
    } else if (manifestEntries) {
      const entry = manifestEntries.find(
        (item) =>
          item && typeof item.pattern === 'string' && matchAssetPattern(item.pattern, relInTp),
      );
      if (!entry) {
        violations.push(`[third_party] ${rel}: undeclared in third_party/LICENSES.json`);
        continue;
      }
      const expr = entry.license;
      if (typeof expr !== 'string' || !expr.trim()) {
        violations.push(
          `[third_party] ${rel}: missing SPDX license expression in third_party/LICENSES.json`,
        );
        continue;
      }
      if (!isLicenseExpressionAllowed(expr)) {
        violations.push(`[third_party] ${rel}: disallowed license "${expr}"`);
        continue;
      }
      declaredAllowed = true;
      const entryIds = new Set();
      const entryAst = parseSpdx(tokenizeSpdx(expr));
      if (entryAst) {
        collectSpdxIds(entryAst, entryIds);
      }
      declaredMpl2 = entryIds.has('MPL-2.0');
    }

    // Validate every inline `SPDX-License-Identifier:` header even under a permissive manifest.
    if (relInTp !== 'LICENSES.json') {
      const spdxHeaderRe = /SPDX-License-Identifier\s*:\s*([^\r\n]+)/gi;
      let match;
      let spdxHeaderRejected = false;
      while ((match = spdxHeaderRe.exec(text)) !== null) {
        const inlineExpr = match[1]
          .replace(/(?:\*\/|-->).*$/, '')
          .trim();
        if (!inlineExpr || !isLicenseExpressionAllowed(inlineExpr)) {
          violations.push(
            `[third_party] ${rel}: disallowed inline SPDX-License-Identifier "${inlineExpr}"`,
          );
          spdxHeaderRejected = true;
        }
      }
      if (spdxHeaderRejected) {
        continue;
      }
    }

    // For undeclared files (or when no valid manifest exists), scan strictly for any copyleft token.
    // For files covered by an allowed SPDX declaration, reject standalone GPL/AGPL/LGPL license
    // notices; for `MPL-2.0` declarations strip ONLY the standard MPL-2.0 Section 1.12 / Exhibit B
    // secondary-license compatibility clause so a combined NOTICES file containing a full GPL
    // license text is still rejected.
    if (!declaredAllowed) {
      if (copyleftPathPattern.test(text)) {
        violations.push(
          `[third_party] ${rel}: disallowed copyleft (GPL/AGPL/LGPL) reference or license`,
        );
      }
    } else {
      let noticeScanText = text;
      if (declaredMpl2) {
        // Strip ONLY the single-paragraph MPL-2.0 Section 1.12 definition sentence and Exhibit B
        // secondary-license sentence without ever crossing a blank line (`\r?\n\s*\r?\n`) or EOF.
        noticeScanText = noticeScanText
          .replace(
            /1\.12\.\s*["“]?Secondary\s+License["”]?(?:(?!\r?\n\s*\r?\n)[\s\S]){0,450}?of\s+those\s+licenses\./gi,
            '',
          )
          .replace(
            /Exhibit\s+B\s*[-–—]\s*["“]?Incompatible\s+With\s+Secondary\s+Licenses["”]?(?:(?!\r?\n\s*\r?\n)[\s\S]){0,450}?v\.\s*2\.0\./gi,
            '',
          );
      }
      if (gplNoticePattern.test(noticeScanText)) {
        violations.push(
          `[third_party] ${rel}: standalone GPL/AGPL/LGPL license notice is disallowed in third_party/`,
        );
      }
    }
  }

  return { checked, violations };
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  const rootLicenseResult = auditRootLicense(repoRoot);
  const cargoResult = auditCargoLicenses();
  const nodeResult = auditNodeLicenses();
  const assetResult = auditAssetLicenses(repoRoot);
  const thirdPartyResult = auditThirdPartyLicenses(repoRoot);
  const allViolations = [
    ...rootLicenseResult.violations,
    ...cargoResult.violations,
    ...nodeResult.violations,
    ...assetResult.violations,
    ...thirdPartyResult.violations,
  ];

  console.log(
    `[check-licenses] audited root LICENSE (${rootLicenseResult.copyrightLine ? 'SSOT OK' : 'INVALID'}), ${cargoResult.checked} Cargo crate(s), ${nodeResult.checked} npm package(s), ${assetResult.checked} asset file(s), and ${thirdPartyResult.checked} third_party file(s) offline.`,
  );

  if (allViolations.length > 0) {
    console.error('[check-licenses] FAIL: license policy violations found:');
    for (const v of allViolations) {
      console.error(`  - ${v}`);
    }
    process.exit(1);
  }

  console.log(
    `[check-licenses] PASS: proprietary workspace (${PROPRIETARY_WORKSPACE_LICENSE}; "${rootLicenseResult.copyrightLine}") and all external Rust, npm, assets/**, and third_party/** dependencies satisfy license policy.`,
  );
}
