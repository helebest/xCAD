#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const repoRoot = path.resolve(import.meta.dirname, '..');
const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
};

const ALLOWED_LICENSES = new Set([
  'MIT',
  'APACHE-2.0',
  'BSD-2-CLAUSE',
  'BSD-3-CLAUSE',
  'ISC',
  'ZLIB',
  'UNICODE-3.0',
  'UNICODE-DFS-2016',
  'BSL-1.0',
  'MPL-2.0',
  'CC0-1.0',
  'UNLICENSE',
  '0BSD',
  'BLUEOAK-1.0.0',
  'PYTHON-2.0',
]);

const FORBIDDEN_PREFIXES = ['GPL', 'AGPL', 'LGPL'];

function normalizeSingleId(raw) {
  const cleaned = raw.trim().replace(/\s+WITH\s+.+$/i, '').trim();
  const upper = cleaned.toUpperCase();
  if (upper === 'APACHE 2.0' || upper === 'APACHE2') return 'APACHE-2.0';
  if (upper === 'BSD') return 'BSD-3-CLAUSE';
  return upper;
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
    if (tok.toUpperCase() === 'WITH' && tokens.length > 0 && i + 1 < rawTokens.length) {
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

function evaluateSpdxNode(node) {
  if (!node) return false;
  if (node.type === 'or') {
    return evaluateSpdxNode(node.left) || evaluateSpdxNode(node.right);
  }
  if (node.type === 'and') {
    return evaluateSpdxNode(node.left) && evaluateSpdxNode(node.right);
  }
  const id = normalizeSingleId(node.value);
  if (!id) return false;
  if (FORBIDDEN_PREFIXES.some((prefix) => id === prefix || id.startsWith(`${prefix}-`))) {
    return false;
  }
  return ALLOWED_LICENSES.has(id);
}

function isLicenseExpressionAllowed(expr) {
  if (typeof expr !== 'string' || !expr.trim()) return false;
  const tokens = tokenizeSpdx(expr);
  if (tokens.length === 0) return false;
  const ast = parseSpdx(tokens);
  if (!ast) return false;
  return evaluateSpdxNode(ast);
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
  const violations = [];
  let checked = 0;

  for (const pkg of metadata.packages ?? []) {
    checked += 1;
    const expr = pkg.license;
    if (!expr) {
      violations.push(
        `[cargo] ${pkg.name}@${pkg.version}: missing SPDX license field (license_file=${pkg.license_file ?? 'none'})`,
      );
      continue;
    }
    if (!isLicenseExpressionAllowed(expr)) {
      violations.push(`[cargo] ${pkg.name}@${pkg.version}: disallowed license "${expr}"`);
    }
  }

  return { checked, violations };
}

function collectNodePackageJsonPaths(rootDir) {
  const found = [];

  const rootPkg = path.join(rootDir, 'package.json');
  if (fs.existsSync(rootPkg)) found.push(rootPkg);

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

    // Workspace private root or internal @xcad packages without explicit license default to Apache-2.0
    const rel = path.relative(repoRoot, manifestPath).replace(/\\/g, '/');
    if ((rel === 'package.json' || rel.startsWith('packages/')) && parsed.private) {
      checked += 1;
      const expr = extractNpmLicense(parsed);
      if (expr && !isLicenseExpressionAllowed(expr)) {
        violations.push(`[npm] ${key}: disallowed workspace license "${expr}"`);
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
    if (!isLicenseExpressionAllowed(expr)) {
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

const cargoResult = auditCargoLicenses();
const nodeResult = auditNodeLicenses();
const allViolations = [...cargoResult.violations, ...nodeResult.violations];

console.log(
  `[check-licenses] audited ${cargoResult.checked} Cargo crate(s) and ${nodeResult.checked} npm package(s) offline.`,
);

if (allViolations.length > 0) {
  console.error('[check-licenses] FAIL: license policy violations found:');
  for (const v of allViolations) {
    console.error(`  - ${v}`);
  }
  process.exit(1);
}

console.log('[check-licenses] PASS: all Rust and npm dependencies satisfy permissive license policy.');
