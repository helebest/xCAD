#!/usr/bin/env node
/**
 * Unified Commercial Compliance, IP Hygiene, Release Archive & Zero-GPL Docker Verifier for xCAD.
 *
 * Plane 1 (Automated PR & Release CI Gate):
 *   1. Clean Remote-Equivalent Snapshot Audit (`git archive --format=tar HEAD`):
 *      - Verifies root `LICENSE` SSOT proprietary copyright line (0 placeholders, 0 OSS boilerplate)
 *      - Verifies all workspace manifests declare `LicenseRef-Proprietary`
 *      - Verifies `ARCHITECTURE.md` exists and is <= 120 lines
 *      - Verifies 0 Office container files (.docx/.xlsx/.pptx/.doc/.xls/.ppt) in HEAD
 *      - Verifies 0 references to local-only archived internal paths outside `.gitignore`
 *      - Runs `check-licenses.mjs`, `check-clean-room.mjs` (+ `--self-test`), and `cargo deny` (when installed)
 *   2. Binary & Standalone SDK Probe (`--binary <path>`, `--sdk <path>`):
 *      - Verifies `XCadSDK.js` SSOT banner + companion `XCadSDK.js.LEGAL.txt`
 *      - Verifies 0 forbidden legacy/trademark byte matches in binary & SDK
 *      - Verifies Linux ELF64 server binary is 100% statically linked (0 DT_NEEDED, 0 PT_INTERP, 0 GLIBC_*)
 *   3. Release Archive Probe (`--release-archive <path>`):
 *      - Unpacks `.tar.gz` or `.zip` and verifies `LICENSE`, `THIRD_PARTY_NOTICES.txt`,
 *        `SBOM.cdx.json` (valid CycloneDX 1.5, 0 copyleft/MPL-2.0, 0 `/` SPDX separators),
 *        `web-dist/THIRD_PARTY_NOTICES.txt`, `web-dist/statics/XCadSDK.js` (+ `.LEGAL.txt`),
 *        and binary hygiene + pure-static Linux ELF check
 *   4. Zero-GPL Docker Image Layer Probe (`--docker-image <tag>` or `--docker-tar <path>`):
 *      - Unpacks `docker save` layers (classic Docker `layer.tar` & OCI gzipped `blobs/sha256/*`),
 *        asserts 0 OS package DBs (`var/lib/dpkg`, `lib/apk`, `var/lib/rpm`), 0 shells/package managers
 *        (`bin/sh`, `bin/bash`, `usr/bin/apt*`, `usr/bin/dpkg*`, `sbin/apk`), 0 shared C/GCC/linker
 *        libraries (`libc.so*`, `libgcc_s.so*`, `libstdc++.so*`, `ld-linux*`, `ld-musl*`),
 *        `Config.User === '10001:10001'`, presence of `/app/{xcad-server,LICENSE,THIRD_PARTY_NOTICES.txt,SBOM.cdx.json}`,
 *        and 0 `DT_NEEDED` on `/app/xcad-server`
 *
 * Usage:
 *   node scripts/verify-commercial-compliance.mjs [--skip-snapshot] [--binary <path>] [--sdk <path>] [--release-archive <path>] [--docker-image <tag>] [--docker-tar <path>]
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import zlib from 'node:zlib';
import {
  PROPRIETARY_WORKSPACE_LICENSE,
  isLicenseExpressionAllowed,
  readProprietaryCopyrightLine,
} from './check-licenses.mjs';
import { scanWorkspace } from './check-clean-room.mjs';
import { scanBufferForForbiddenTokens } from './generate-third-party-notices.mjs';
import { inspectLinuxElfBinary } from './package-release.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const defaultRepoRoot = path.resolve(scriptDir, '..');

const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
const envPath = process.env.PATH ?? process.env.Path ?? '';
const enrichedEnv = {
  ...process.env,
  PATH: `${cargoBin}${path.delimiter}${envPath}`,
};

const OFFICE_EXT_RE = /\.(?:docx|xlsx|pptx|doc|xls|ppt)$/i;
const COPYLEFT_TERMS_RE =
  /^\s*GNU\s+(?:AFFERO\s+|LESSER\s+)?GENERAL\s+PUBLIC\s+LICENSE\s*\n\s*Version\s+\d/im;
const DISALLOWED_SBOM_LIC_RE = /\b(?:A?GPL|LGPL|MPL-2\.0)\b/i;

// Dynamically assembled local-only archive token so source files stay 100% free of the literal string.
const LOCAL_ARCHIVE_DIR_TOKEN = ['.', 'inter', 'nals'].join('');

const FORBIDDEN_DOCKER_PATH_PATTERNS = [
  { id: 'dpkg-db', re: /^var\/lib\/dpkg(?:\/|$)/i },
  { id: 'apk-db', re: /^(?:lib|etc)\/apk(?:\/|$)/i },
  { id: 'rpm-db', re: /^(?:var\/lib|usr\/lib\/sysimage)\/rpm(?:\/|$)/i },
  {
    id: 'shell-or-pkgmgr',
    re: /^(?:usr\/)?(?:s?bin)\/(?:sh|bash|dash|ash|busybox|apt|apt-get|dpkg|dpkg-deb|apk|rpm|dnf|yum)$/i,
  },
  {
    id: 'shared-libc-or-gcc',
    re: /(?:^|\/)(?:libc\.so(?:\.|$)|libgcc_s\.so(?:\.|$)|libstdc\+\+\.so(?:\.|$)|ld-linux[^/]*\.so(?:\.|$)|ld-musl[^/]*\.so(?:\.|$))/i,
  },
];

// ---------------------------------------------------------------------------
// Pure-Node POSIX USTAR / PAX Tar & PKZIP Readers (zero external binary deps)
// ---------------------------------------------------------------------------

function normalizeTarPath(raw) {
  return String(raw || '')
    .replace(/\\/g, '/')
    .replace(/^\.\/+/, '')
    .replace(/^\/+/, '')
    .replace(/\/+$/, '');
}

function parsePaxHeader(buf) {
  const attrs = {};
  const text = buf.toString('utf8');
  let offset = 0;
  while (offset < text.length) {
    const spaceIdx = text.indexOf(' ', offset);
    if (spaceIdx === -1) break;
    const len = Number.parseInt(text.slice(offset, spaceIdx), 10);
    if (!Number.isFinite(len) || len <= 0) break;
    const record = text.slice(spaceIdx + 1, offset + len).replace(/\n$/, '');
    const eq = record.indexOf('=');
    if (eq > 0) {
      attrs[record.slice(0, eq)] = record.slice(eq + 1);
    }
    offset += len;
  }
  return attrs;
}

function parseTarOctal(buf, start, end) {
  const raw = buf.subarray(start, end).toString('ascii').replace(/\0.*$/, '').trim();
  if (!raw) return 0;
  return Number.parseInt(raw, 8) || 0;
}

export function readTarEntries(rawBuf) {
  const tarBuf =
    rawBuf.length >= 2 && rawBuf[0] === 0x1f && rawBuf[1] === 0x8b
      ? zlib.gunzipSync(rawBuf)
      : rawBuf;

  const entries = [];
  let offset = 0;
  let pendingPaxPath = null;
  let pendingLongName = null;

  while (offset + 512 <= tarBuf.length) {
    const header = tarBuf.subarray(offset, offset + 512);
    let allZero = true;
    for (let i = 0; i < 512; i += 1) {
      if (header[i] !== 0) {
        allZero = false;
        break;
      }
    }
    if (allZero) break;

    const rawName = header.subarray(0, 100).toString('utf8').replace(/\0.*$/, '');
    const mode = parseTarOctal(header, 100, 108);
    const size = parseTarOctal(header, 124, 136);
    const typeflag = String.fromCharCode(header[156] || 0x30);
    const prefix = header.subarray(345, 500).toString('utf8').replace(/\0.*$/, '');

    const dataStart = offset + 512;
    const dataEnd = Math.min(dataStart + size, tarBuf.length);
    const content = Buffer.from(tarBuf.subarray(dataStart, dataEnd));
    const paddedSize = Math.ceil(size / 512) * 512;
    offset = dataStart + paddedSize;

    if (typeflag === 'x') {
      const attrs = parsePaxHeader(content);
      if (attrs.path) pendingPaxPath = attrs.path;
      continue;
    }
    if (typeflag === 'g') {
      continue;
    }
    if (typeflag === 'L') {
      pendingLongName = content.toString('utf8').replace(/\0.*$/, '');
      continue;
    }

    const combined =
      pendingPaxPath ?? pendingLongName ?? (prefix ? `${prefix}/${rawName}` : rawName);
    pendingPaxPath = null;
    pendingLongName = null;

    const normalized = normalizeTarPath(combined);
    if (!normalized) continue;

    entries.push({
      name: normalized,
      mode,
      typeflag,
      isDir: typeflag === '5',
      content,
    });
  }

  return entries;
}

export function readZipEntries(zipBuf) {
  // Locate End of Central Directory (EOCD) signature 0x06054b50 from tail.
  let eocdOff = -1;
  const minOff = Math.max(0, zipBuf.length - 65_557);
  for (let pos = zipBuf.length - 22; pos >= minOff; pos -= 1) {
    if (zipBuf.readUInt32LE(pos) === 0x06054b50) {
      eocdOff = pos;
      break;
    }
  }
  if (eocdOff < 0) {
    throw new Error('Invalid ZIP archive: End of Central Directory signature not found');
  }

  const totalEntries = zipBuf.readUInt16LE(eocdOff + 10);
  const cdOffset = zipBuf.readUInt32LE(eocdOff + 16);
  const entries = [];
  let pos = cdOffset;

  for (let i = 0; i < totalEntries; i += 1) {
    if (pos + 46 > zipBuf.length || zipBuf.readUInt32LE(pos) !== 0x02014b50) {
      throw new Error('Invalid ZIP archive: corrupt Central Directory entry');
    }
    const method = zipBuf.readUInt16LE(pos + 10);
    const compSize = zipBuf.readUInt32LE(pos + 20);
    const nameLen = zipBuf.readUInt16LE(pos + 28);
    const extraLen = zipBuf.readUInt16LE(pos + 30);
    const commentLen = zipBuf.readUInt16LE(pos + 32);
    const localHeaderOff = zipBuf.readUInt32LE(pos + 42);
    const rawName = zipBuf.subarray(pos + 46, pos + 46 + nameLen).toString('utf8');
    pos += 46 + nameLen + extraLen + commentLen;

    const isDir = rawName.endsWith('/');
    const name = normalizeTarPath(rawName);
    if (!name) continue;

    let content = Buffer.alloc(0);
    if (!isDir) {
      if (localHeaderOff + 30 > zipBuf.length || zipBuf.readUInt32LE(localHeaderOff) !== 0x04034b50) {
        throw new Error(`Invalid ZIP archive: corrupt local file header for "${rawName}"`);
      }
      const lNameLen = zipBuf.readUInt16LE(localHeaderOff + 26);
      const lExtraLen = zipBuf.readUInt16LE(localHeaderOff + 28);
      const dataStart = localHeaderOff + 30 + lNameLen + lExtraLen;
      const compressed = zipBuf.subarray(dataStart, dataStart + compSize);
      if (method === 0) {
        content = Buffer.from(compressed);
      } else if (method === 8) {
        content = zlib.inflateRawSync(compressed);
      } else {
        throw new Error(`Unsupported ZIP compression method ${method} for "${rawName}"`);
      }
    }

    entries.push({ name, isDir, content });
  }

  return entries;
}

// ---------------------------------------------------------------------------
// Shared Compliance Content Assertions
// ---------------------------------------------------------------------------

const FONT_SBOM_EXTRA_LICENSES = new Set(['OFL-1.1']);

function validateSbomJson(rawText, expectedCopyright, label) {
  const errors = [];
  let sbom;
  try {
    sbom = JSON.parse(rawText);
  } catch (err) {
    return [`${label}: invalid JSON (${err instanceof Error ? err.message : String(err)})`];
  }
  if (sbom.bomFormat !== 'CycloneDX' || sbom.specVersion !== '1.5') {
    errors.push(`${label}: expected CycloneDX 1.5, got ${sbom.bomFormat} ${sbom.specVersion}`);
  }
  if (sbom.metadata?.component?.copyright !== expectedCopyright) {
    errors.push(`${label}: metadata.component.copyright does not match root LICENSE SSOT`);
  }
  const rootLicName = sbom.metadata?.component?.licenses?.[0]?.license?.name;
  if (rootLicName !== PROPRIETARY_WORKSPACE_LICENSE) {
    errors.push(`${label}: root license must be ${PROPRIETARY_WORKSPACE_LICENSE}, got "${rootLicName}"`);
  }
  if (!Array.isArray(sbom.components) || sbom.components.length < 100) {
    errors.push(`${label}: expected >= 100 production components, got ${sbom.components?.length ?? 0}`);
  } else {
    const names = new Set();
    for (const comp of sbom.components) {
      names.add(comp.name);
      const expr = comp.licenses?.[0]?.expression ?? '';
      if (!expr) {
        errors.push(`${label}: component ${comp.name}@${comp.version} missing SPDX expression`);
      } else {
        if (expr.includes('/')) {
          errors.push(`${label}: invalid '/' SPDX separator on ${comp.name}@${comp.version}: "${expr}"`);
        }
        if (DISALLOWED_SBOM_LIC_RE.test(expr)) {
          errors.push(`${label}: disallowed license "${expr}" on ${comp.name}@${comp.version}`);
        }
        const extraAllowed = comp.type === 'data' ? FONT_SBOM_EXTRA_LICENSES : null;
        if (!isLicenseExpressionAllowed(expr, extraAllowed)) {
          errors.push(`${label}: non-allowlisted SPDX license "${expr}" on ${comp.name}@${comp.version}`);
        }
      }
    }
    for (const required of ['aws-lc-sys', '@remixicon/vue', 'tailwindcss']) {
      if (!names.has(required)) {
        errors.push(`${label}: missing expected production component "${required}"`);
      }
    }
  }
  return errors;
}

function validateNoticesText(text, expectedCopyright, label) {
  const errors = [];
  if (!text || text.trim().length < 1024) {
    errors.push(`${label}: file is empty or unexpectedly short`);
    return errors;
  }
  if (!text.includes(expectedCopyright)) {
    errors.push(`${label}: missing SSOT copyright line "${expectedCopyright}"`);
  }
  for (const needle of ['aws-lc-sys', 'BoringSSL', '@remixicon/vue', 'tailwindcss', 'SIL OPEN FONT LICENSE Version 1.1']) {
    if (!text.includes(needle)) {
      errors.push(`${label}: missing expected attribution "${needle}"`);
    }
  }
  if (COPYLEFT_TERMS_RE.test(text)) {
    errors.push(`${label}: contains forbidden standalone GPL/LGPL/AGPL license terms`);
  }
  return errors;
}

function validateSdkBundleAndLegal(sdkBuf, sdkLegalText, expectedCopyright, label) {
  const errors = [];
  const expectedBanner = `/*! xCAD SDK | ${expectedCopyright} | Third-party notices: XCadSDK.js.LEGAL.txt */`;
  const sdkText = sdkBuf.toString('utf8');
  if (!sdkText.startsWith(expectedBanner)) {
    errors.push(`${label}: XCadSDK.js does not start with expected SSOT legal banner`);
  }
  const sdkScan = scanBufferForForbiddenTokens(sdkBuf, `${label}/XCadSDK.js`);
  if (!sdkScan.ok) {
    errors.push(
      `${label}: XCadSDK.js failed hygiene scan (${sdkScan.matches.map((m) => `${m.id}:${m.count}`).join(', ')})`,
    );
  }
  if (!sdkLegalText || sdkLegalText.trim().length < 256) {
    errors.push(`${label}: XCadSDK.js.LEGAL.txt is missing or empty`);
  } else {
    if (!sdkLegalText.includes(expectedCopyright)) {
      errors.push(`${label}: XCadSDK.js.LEGAL.txt missing SSOT copyright line`);
    }
    if (!sdkLegalText.includes('@remixicon/vue') || !sdkLegalText.includes('Version 2.0, January 2004')) {
      errors.push(`${label}: XCadSDK.js.LEGAL.txt missing @remixicon/vue Apache-2.0 attribution`);
    }
    if (COPYLEFT_TERMS_RE.test(sdkLegalText)) {
      errors.push(`${label}: XCadSDK.js.LEGAL.txt contains forbidden copyleft license text`);
    }
  }
  return errors;
}

function isElf64Buffer(buf) {
  return (
    Buffer.isBuffer(buf) &&
    buf.length >= 64 &&
    buf[0] === 0x7f &&
    buf[1] === 0x45 &&
    buf[2] === 0x4c &&
    buf[3] === 0x46 &&
    buf[4] === 2
  );
}

function isPeExecutableBuffer(buf) {
  return Buffer.isBuffer(buf) && buf.length >= 64 && buf[0] === 0x4d && buf[1] === 0x5a;
}

function isMachOBuffer(buf) {
  if (!Buffer.isBuffer(buf) || buf.length < 4) return false;
  const magic = buf.readUInt32BE(0);
  return (
    magic === 0xfeedfacf ||
    magic === 0xcffaedfe ||
    magic === 0xcafebabe ||
    magic === 0xbebafeca
  );
}

// ---------------------------------------------------------------------------
// 1. Clean Remote-Equivalent Snapshot Audit (`git archive HEAD`)
// ---------------------------------------------------------------------------

function commandExists(cmd, env = enrichedEnv) {
  try {
    execFileSync(cmd, ['--version'], { env, stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

export function auditCleanGitArchiveSnapshot(repoRoot = defaultRepoRoot, { requireCargoDeny = false } = {}) {
  const errors = [];
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-compliance-snapshot-'));
  let fileCount = 0;
  let copyrightLine = null;

  try {
    const archiveBuf = execFileSync('git', ['archive', '--format=tar', 'HEAD'], {
      cwd: repoRoot,
      maxBuffer: 256 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    const entries = readTarEntries(archiveBuf);

    for (const entry of entries) {
      if (entry.isDir) continue;
      fileCount += 1;
      const dstPath = path.join(tempDir, ...entry.name.split('/'));
      fs.mkdirSync(path.dirname(dstPath), { recursive: true });
      fs.writeFileSync(dstPath, entry.content);

      if (OFFICE_EXT_RE.test(entry.name)) {
        errors.push(`[snapshot] forbidden Office document present in HEAD: ${entry.name}`);
      }
      if (
        entry.name === LOCAL_ARCHIVE_DIR_TOKEN ||
        entry.name.startsWith(`${LOCAL_ARCHIVE_DIR_TOKEN}/`)
      ) {
        errors.push(`[snapshot] local-only archive path leaked into HEAD: ${entry.name}`);
      }
      if (entry.name !== '.gitignore') {
        const isBinary = entry.content.subarray(0, 8192).includes(0);
        if (!isBinary && entry.content.toString('utf8').includes(LOCAL_ARCHIVE_DIR_TOKEN)) {
          errors.push(`[snapshot] tracked file references local-only archive token: ${entry.name}`);
        }
      }
    }

    // 1. Root LICENSE SSOT
    try {
      copyrightLine = readProprietaryCopyrightLine(tempDir);
    } catch (err) {
      errors.push(`[snapshot] root LICENSE check failed: ${err instanceof Error ? err.message : String(err)}`);
    }

    // 2. Workspace manifests must all declare LicenseRef-Proprietary
    const cargoTomlPath = path.join(tempDir, 'Cargo.toml');
    if (!fs.existsSync(cargoTomlPath)) {
      errors.push('[snapshot] missing Cargo.toml');
    } else {
      const cargoToml = fs.readFileSync(cargoTomlPath, 'utf8');
      if (!cargoToml.includes(`license = "${PROPRIETARY_WORKSPACE_LICENSE}"`)) {
        errors.push(`[snapshot] Cargo.toml missing license = "${PROPRIETARY_WORKSPACE_LICENSE}"`);
      }
    }
    for (const relPkg of [
      'package.json',
      'packages/xcad-wasm-worker/package.json',
      'packages/xcad-sdk/package.json',
      'packages/xcad-web/package.json',
      'e2e/package.json',
    ]) {
      const p = path.join(tempDir, ...relPkg.split('/'));
      if (!fs.existsSync(p)) {
        errors.push(`[snapshot] missing ${relPkg}`);
        continue;
      }
      const pkg = JSON.parse(fs.readFileSync(p, 'utf8'));
      if (pkg.license !== PROPRIETARY_WORKSPACE_LICENSE) {
        errors.push(`[snapshot] ${relPkg} has license "${pkg.license}" (expected "${PROPRIETARY_WORKSPACE_LICENSE}")`);
      }
    }

    // 3. Concise root ARCHITECTURE.md <= 120 lines
    const archPath = path.join(tempDir, 'ARCHITECTURE.md');
    if (!fs.existsSync(archPath)) {
      errors.push('[snapshot] missing root ARCHITECTURE.md');
    } else {
      const lineCount = fs.readFileSync(archPath, 'utf8').trimEnd().split(/\r?\n/).length;
      if (lineCount > 120) {
        errors.push(`[snapshot] ARCHITECTURE.md has ${lineCount} lines (limit <= 120)`);
      }
    }

    // 3b. Run SHA-256 IP hygiene & Markdown link check directly on the isolated git archive HEAD tree
    const snapshotScan = scanWorkspace(tempDir);
    if (snapshotScan.violations.length > 0) {
      for (const v of snapshotScan.violations) {
        errors.push(`[snapshot:ip-hygiene] ${v.message}`);
      }
    }

    // 4. Run repository license + IP hygiene + self-test + cargo-deny checks
    const runGate = (label, cmd, args) => {
      try {
        execFileSync(cmd, args, {
          cwd: repoRoot,
          env: enrichedEnv,
          stdio: ['ignore', 'pipe', 'pipe'],
        });
      } catch (err) {
        const out = `${err?.stdout ?? ''}${err?.stderr ?? ''}`.trim();
        errors.push(`[gate:${label}] failed: ${out || (err instanceof Error ? err.message : String(err))}`);
      }
    };

    runGate('check-licenses', process.execPath, [path.join(repoRoot, 'scripts', 'check-licenses.mjs')]);
    runGate('check-clean-room', process.execPath, [path.join(repoRoot, 'scripts', 'check-clean-room.mjs')]);
    runGate('check-clean-room-self-test', process.execPath, [
      path.join(repoRoot, 'scripts', 'check-clean-room.mjs'),
      '--self-test',
    ]);

    if (commandExists('cargo-deny')) {
      try {
        execFileSync(
          'cargo',
          ['deny', '--offline', 'check', 'licenses', 'advisories', 'bans', 'sources'],
          { cwd: repoRoot, env: enrichedEnv, stdio: ['ignore', 'pipe', 'pipe'] },
        );
      } catch {
        runGate('cargo-deny', 'cargo', [
          'deny',
          'check',
          'licenses',
          'advisories',
          'bans',
          'sources',
        ]);
      }
    } else if (requireCargoDeny) {
      errors.push('[gate:cargo-deny] cargo-deny binary not found on PATH');
    }
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }

  return {
    ok: errors.length === 0,
    fileCount,
    copyrightLine,
    errors,
  };
}

// ---------------------------------------------------------------------------
// 2. Binary & Standalone SDK Audit
// ---------------------------------------------------------------------------

export function auditBinaryAndSdk({
  repoRoot = defaultRepoRoot,
  binaryPath = null,
  sdkPath = null,
  sdkLegalPath = null,
  requireStaticElf = true,
} = {}) {
  const errors = [];
  const copyrightLine = readProprietaryCopyrightLine(repoRoot);

  if (binaryPath) {
    if (!fs.existsSync(binaryPath)) {
      errors.push(`[binary] file not found: ${binaryPath}`);
    } else {
      const binBuf = fs.readFileSync(binaryPath);
      const isElf = isElf64Buffer(binBuf);
      const isPe = isPeExecutableBuffer(binBuf);
      const isMachO = isMachOBuffer(binBuf);
      if (!isElf && !isPe && !isMachO) {
        errors.push(
          `[binary] ${binaryPath} does not have valid ELF64, PE (MZ), or Mach-O executable magic`,
        );
      }
      const scan = scanBufferForForbiddenTokens(binBuf, path.basename(binaryPath));
      if (!scan.ok) {
        errors.push(
          `[binary] forbidden legacy/trademark tokens in ${binaryPath}: ${scan.matches.map((m) => `${m.id}:${m.count}`).join(', ')}`,
        );
      }
      if (isElf && requireStaticElf) {
        const elf = inspectLinuxElfBinary(binBuf, { requireStatic: true });
        if (!elf.ok) {
          errors.push(`[binary] Linux ELF static check failed: ${elf.errors.join('; ')}`);
        }
      }
    }
  }

  const resolvedSdk =
    sdkPath ??
    (fs.existsSync(path.join(repoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js'))
      ? path.join(repoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js')
      : null);
  if (resolvedSdk) {
    if (!fs.existsSync(resolvedSdk)) {
      errors.push(`[sdk] file not found: ${resolvedSdk}`);
    } else {
      const resolvedLegal = sdkLegalPath ?? `${resolvedSdk}.LEGAL.txt`;
      const legalText = fs.existsSync(resolvedLegal) ? fs.readFileSync(resolvedLegal, 'utf8') : '';
      errors.push(
        ...validateSdkBundleAndLegal(
          fs.readFileSync(resolvedSdk),
          legalText,
          copyrightLine,
          '[sdk]',
        ),
      );
    }
  }

  return { ok: errors.length === 0, errors };
}

// ---------------------------------------------------------------------------
// 3. Release Archive Audit (.tar.gz / .zip)
// ---------------------------------------------------------------------------

export function auditReleaseArchive({ repoRoot = defaultRepoRoot, archivePath }) {
  const errors = [];
  const copyrightLine = readProprietaryCopyrightLine(repoRoot);
  if (!archivePath || !fs.existsSync(archivePath)) {
    return { ok: false, errors: [`[release-archive] file not found: ${archivePath}`] };
  }

  const rawBuf = fs.readFileSync(archivePath);
  const lower = archivePath.toLowerCase();
  const entries = lower.endsWith('.zip') ? readZipEntries(rawBuf) : readTarEntries(rawBuf);

  // Strip top-level bundle root prefix (e.g. `xcad-v0.1.1-linux-x86_64/`).
  const files = new Map();
  for (const e of entries) {
    if (e.isDir) continue;
    const slash = e.name.indexOf('/');
    const rel = slash >= 0 ? e.name.slice(slash + 1) : e.name;
    files.set(rel, e.content);
  }

  const requiredFiles = [
    'LICENSE',
    'THIRD_PARTY_NOTICES.txt',
    'SBOM.cdx.json',
    'web-dist/THIRD_PARTY_NOTICES.txt',
    'web-dist/statics/XCadSDK.js',
    'web-dist/statics/XCadSDK.js.LEGAL.txt',
  ];
  for (const req of requiredFiles) {
    if (!files.has(req) || files.get(req).length === 0) {
      errors.push(`[release-archive] missing or empty required file: ${req}`);
    }
  }

  if (files.has('LICENSE') && !files.get('LICENSE').toString('utf8').includes(copyrightLine)) {
    errors.push('[release-archive] LICENSE missing SSOT copyright line');
  }
  if (files.has('THIRD_PARTY_NOTICES.txt')) {
    errors.push(
      ...validateNoticesText(
        files.get('THIRD_PARTY_NOTICES.txt').toString('utf8'),
        copyrightLine,
        '[release-archive:THIRD_PARTY_NOTICES.txt]',
      ),
    );
  }
  if (files.has('SBOM.cdx.json')) {
    errors.push(
      ...validateSbomJson(
        files.get('SBOM.cdx.json').toString('utf8'),
        copyrightLine,
        '[release-archive:SBOM.cdx.json]',
      ),
    );
  }
  if (files.has('web-dist/statics/XCadSDK.js')) {
    errors.push(
      ...validateSdkBundleAndLegal(
        files.get('web-dist/statics/XCadSDK.js'),
        files.get('web-dist/statics/XCadSDK.js.LEGAL.txt')?.toString('utf8') ?? '',
        copyrightLine,
        '[release-archive]',
      ),
    );
  }

  const serverBinName = files.has('xcad-server')
    ? 'xcad-server'
    : files.has('xcad-server.exe')
      ? 'xcad-server.exe'
      : null;
  if (!serverBinName) {
    errors.push('[release-archive] missing xcad-server / xcad-server.exe binary');
  } else {
    const binBuf = files.get(serverBinName);
    const binScan = scanBufferForForbiddenTokens(binBuf, `release-archive/${serverBinName}`);
    if (!binScan.ok) {
      errors.push(
        `[release-archive] binary hygiene failed: ${binScan.matches.map((m) => `${m.id}:${m.count}`).join(', ')}`,
      );
    }
    if (serverBinName === 'xcad-server') {
      if (!isElf64Buffer(binBuf)) {
        errors.push('[release-archive] xcad-server is not a valid Linux ELF64 executable');
      } else {
        const elf = inspectLinuxElfBinary(binBuf, { requireStatic: true });
        if (!elf.ok) {
          errors.push(`[release-archive] Linux binary is not pure static musl ELF: ${elf.errors.join('; ')}`);
        }
      }
    } else if (serverBinName === 'xcad-server.exe' && !isPeExecutableBuffer(binBuf)) {
      errors.push('[release-archive] xcad-server.exe is not a valid Windows PE (MZ) executable');
    }
  }

  return { ok: errors.length === 0, fileCount: files.size, errors };
}

// ---------------------------------------------------------------------------
// 4. Zero-GPL Docker Image Layer Probe (`docker save` tar / OCI tar)
// ---------------------------------------------------------------------------

export function auditZeroGplDockerImageTar({ repoRoot = defaultRepoRoot, imageTarPath }) {
  const errors = [];
  const copyrightLine = readProprietaryCopyrightLine(repoRoot);
  if (!imageTarPath || !fs.existsSync(imageTarPath)) {
    return { ok: false, errors: [`[docker-image] tar file not found: ${imageTarPath}`] };
  }

  const outerEntries = readTarEntries(fs.readFileSync(imageTarPath));
  const outerByName = new Map(outerEntries.map((e) => [e.name, e]));

  const manifestEntry = outerByName.get('manifest.json');
  if (!manifestEntry) {
    return {
      ok: false,
      errors: ['[docker-image] invalid docker save archive: missing manifest.json'],
    };
  }

  let manifests;
  try {
    manifests = JSON.parse(manifestEntry.content.toString('utf8'));
  } catch (err) {
    return {
      ok: false,
      errors: [`[docker-image] corrupt manifest.json: ${err instanceof Error ? err.message : String(err)}`],
    };
  }
  const primary = Array.isArray(manifests) ? manifests[0] : null;
  if (!primary || !Array.isArray(primary.Layers) || primary.Layers.length === 0) {
    return { ok: false, errors: ['[docker-image] manifest.json contains no image layers'] };
  }

  // Check image config User === 10001:10001 (config blob MUST exist in docker save archive)
  const configKey = primary.Config ? normalizeTarPath(primary.Config) : '';
  const configEntry = configKey ? outerByName.get(configKey) : null;
  if (!configEntry) {
    errors.push(
      `[docker-image] missing image config blob referenced by manifest.json: "${primary.Config ?? ''}"`,
    );
  } else {
    try {
      const cfg = JSON.parse(configEntry.content.toString('utf8'));
      const user = cfg?.config?.User ?? '';
      if (user !== '10001:10001') {
        errors.push(`[docker-image] expected config.User "10001:10001", got "${user}"`);
      }
    } catch {
      errors.push('[docker-image] failed to parse image config JSON');
    }
  }

  // Inspect EVERY raw layer BEFORE whiteouts (offline image tars still physically distribute lower layers)
  // AND replay layers in order to reconstruct final rootfs for required-file verification.
  const rootfs = new Map();
  const flaggedRawLayerIssues = new Set();
  for (const rawLayerPath of primary.Layers) {
    const layerKey = normalizeTarPath(rawLayerPath);
    const layerOuter = outerByName.get(layerKey);
    if (!layerOuter) {
      errors.push(`[docker-image] missing layer blob referenced by manifest.json: ${layerKey}`);
      continue;
    }
    const layerEntries = readTarEntries(layerOuter.content);
    for (const item of layerEntries) {
      const base = path.posix.basename(item.name);
      const dir = path.posix.dirname(item.name);
      if (base === '.wh..wh..opq') {
        const prefix = dir === '.' ? '' : `${dir}/`;
        for (const existing of [...rootfs.keys()]) {
          if (prefix === '' || existing.startsWith(prefix)) {
            rootfs.delete(existing);
          }
        }
        continue;
      }
      if (base.startsWith('.wh.')) {
        const target = dir === '.' ? base.slice(4) : `${dir}/${base.slice(4)}`;
        rootfs.delete(target);
        for (const existing of [...rootfs.keys()]) {
          if (existing.startsWith(`${target}/`)) {
            rootfs.delete(existing);
          }
        }
        continue;
      }

      for (const rule of FORBIDDEN_DOCKER_PATH_PATTERNS) {
        if (rule.re.test(item.name)) {
          const msg = `[docker-image] forbidden ${rule.id} entry found in image layer (${layerKey}): /${item.name}`;
          if (!flaggedRawLayerIssues.has(msg)) {
            flaggedRawLayerIssues.add(msg);
            errors.push(msg);
          }
        }
      }

      rootfs.set(item.name, item);
    }
  }

  // Assert required compliance and runtime files exist
  for (const req of [
    'app/xcad-server',
    'app/LICENSE',
    'app/THIRD_PARTY_NOTICES.txt',
    'app/SBOM.cdx.json',
    'app/web-dist/statics/XCadSDK.js',
    'app/web-dist/statics/XCadSDK.js.LEGAL.txt',
    'etc/passwd',
    'etc/group',
    'etc/ssl/certs/ca-certificates.crt',
  ]) {
    const item = rootfs.get(req);
    if (!item || item.isDir || item.content.length === 0) {
      errors.push(`[docker-image] missing or empty required file in image: /${req}`);
    }
  }

  const binItem = rootfs.get('app/xcad-server');
  if (binItem && !binItem.isDir) {
    const binScan = scanBufferForForbiddenTokens(binItem.content, 'docker:/app/xcad-server');
    if (!binScan.ok) {
      errors.push(
        `[docker-image] /app/xcad-server hygiene failed: ${binScan.matches.map((m) => `${m.id}:${m.count}`).join(', ')}`,
      );
    }
    const elf = inspectLinuxElfBinary(binItem.content, { requireStatic: true });
    if (!elf.ok) {
      errors.push(
        `[docker-image] /app/xcad-server is not a pure-static ELF64 binary (0 DT_NEEDED): ${elf.errors.join('; ')}`,
      );
    }
  }

  const licItem = rootfs.get('app/LICENSE');
  if (licItem && !licItem.content.toString('utf8').includes(copyrightLine)) {
    errors.push('[docker-image] /app/LICENSE missing SSOT copyright line');
  }
  const noticesItem = rootfs.get('app/THIRD_PARTY_NOTICES.txt');
  if (noticesItem) {
    errors.push(
      ...validateNoticesText(
        noticesItem.content.toString('utf8'),
        copyrightLine,
        '[docker-image:/app/THIRD_PARTY_NOTICES.txt]',
      ),
    );
  }
  const sbomItem = rootfs.get('app/SBOM.cdx.json');
  if (sbomItem) {
    errors.push(
      ...validateSbomJson(
        sbomItem.content.toString('utf8'),
        copyrightLine,
        '[docker-image:/app/SBOM.cdx.json]',
      ),
    );
  }
  const sdkItem = rootfs.get('app/web-dist/statics/XCadSDK.js');
  const sdkLegalItem = rootfs.get('app/web-dist/statics/XCadSDK.js.LEGAL.txt');
  if (sdkItem) {
    errors.push(
      ...validateSdkBundleAndLegal(
        sdkItem.content,
        sdkLegalItem?.content.toString('utf8') ?? '',
        copyrightLine,
        '[docker-image]',
      ),
    );
  }

  return {
    ok: errors.length === 0,
    layerCount: primary.Layers.length,
    rootfsEntryCount: rootfs.size,
    errors,
  };
}

// ---------------------------------------------------------------------------
// CLI Entrypoint
// ---------------------------------------------------------------------------

function parseCliArgs(argv) {
  const opts = {
    skipSnapshot: false,
    requireCargoDeny: false,
    binary: null,
    sdk: null,
    releaseArchive: null,
    dockerImage: null,
    dockerTar: null,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--') {
      continue;
    } else if (arg === '--skip-snapshot') {
      opts.skipSnapshot = true;
    } else if (arg === '--require-cargo-deny') {
      opts.requireCargoDeny = true;
    } else if (arg === '--binary' && argv[i + 1]) {
      opts.binary = path.resolve(argv[i + 1]);
      i += 1;
    } else if (arg.startsWith('--binary=')) {
      opts.binary = path.resolve(arg.slice('--binary='.length));
    } else if (arg === '--sdk' && argv[i + 1]) {
      opts.sdk = path.resolve(argv[i + 1]);
      i += 1;
    } else if (arg.startsWith('--sdk=')) {
      opts.sdk = path.resolve(arg.slice('--sdk='.length));
    } else if (arg === '--release-archive' && argv[i + 1]) {
      opts.releaseArchive = path.resolve(argv[i + 1]);
      i += 1;
    } else if (arg.startsWith('--release-archive=')) {
      opts.releaseArchive = path.resolve(arg.slice('--release-archive='.length));
    } else if (arg === '--docker-image' && argv[i + 1]) {
      opts.dockerImage = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--docker-image=')) {
      opts.dockerImage = arg.slice('--docker-image='.length);
    } else if (arg === '--docker-tar' && argv[i + 1]) {
      opts.dockerTar = path.resolve(argv[i + 1]);
      i += 1;
    } else if (arg.startsWith('--docker-tar=')) {
      opts.dockerTar = path.resolve(arg.slice('--docker-tar='.length));
    } else if (arg === '--help' || arg === '-h') {
      console.log(
        'Usage: node scripts/verify-commercial-compliance.mjs [--skip-snapshot] [--require-cargo-deny] [--binary <path>] [--sdk <path>] [--release-archive <path>] [--docker-image <tag>] [--docker-tar <path>]',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return opts;
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  const allErrors = [];

  if (!opts.skipSnapshot) {
    const snap = auditCleanGitArchiveSnapshot(defaultRepoRoot, {
      requireCargoDeny: opts.requireCargoDeny,
    });
    if (!snap.ok) {
      allErrors.push(...snap.errors);
    } else {
      console.log(
        `[verify-compliance] PASS snapshot: ${snap.fileCount} files in git archive HEAD, SSOT="${snap.copyrightLine}", licenses/IP-hygiene/self-test passed.`,
      );
    }
  }

  if (opts.binary || opts.sdk) {
    const binSdk = auditBinaryAndSdk({
      repoRoot: defaultRepoRoot,
      binaryPath: opts.binary,
      sdkPath: opts.sdk,
    });
    if (!binSdk.ok) {
      allErrors.push(...binSdk.errors);
    } else {
      console.log('[verify-compliance] PASS binary/SDK hygiene & static ELF check.');
    }
  }

  if (opts.releaseArchive) {
    const rel = auditReleaseArchive({
      repoRoot: defaultRepoRoot,
      archivePath: opts.releaseArchive,
    });
    if (!rel.ok) {
      allErrors.push(...rel.errors);
    } else {
      console.log(
        `[verify-compliance] PASS release archive: ${path.basename(opts.releaseArchive)} (${rel.fileCount} files, notices/SBOM/SDK/static-ELF verified).`,
      );
    }
  }

  if (opts.dockerImage || opts.dockerTar) {
    const tempDir = opts.dockerImage
      ? fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-docker-audit-'))
      : null;
    try {
      let tarPath = opts.dockerTar;
      if (opts.dockerImage) {
        tarPath = path.join(tempDir, 'image.tar');
        execFileSync('docker', ['save', opts.dockerImage, '-o', tarPath], {
          stdio: ['ignore', 'pipe', 'pipe'],
        });
      }
      const dockerRes = auditZeroGplDockerImageTar({
        repoRoot: defaultRepoRoot,
        imageTarPath: tarPath,
      });
      if (!dockerRes.ok) {
        allErrors.push(...dockerRes.errors);
      } else {
        console.log(
          `[verify-compliance] PASS zero-GPL Docker image: ${opts.dockerImage ?? path.basename(tarPath)} (${dockerRes.layerCount} layers, ${dockerRes.rootfsEntryCount} rootfs entries, 0 shells/dpkg/apk/libc/libgcc, static /app/xcad-server).`,
        );
      }
    } finally {
      if (tempDir) fs.rmSync(tempDir, { recursive: true, force: true });
    }
  }

  if (allErrors.length > 0) {
    console.error(`[verify-compliance] FAIL (${allErrors.length} issue(s)):`);
    for (const err of allErrors) {
      console.error(`  - ${err}`);
    }
    process.exit(1);
  }
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  try {
    main();
  } catch (err) {
    console.error(
      `[verify-compliance] ERROR: ${err instanceof Error ? err.message : String(err)}`,
    );
    process.exit(1);
  }
}
