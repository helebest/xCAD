#!/usr/bin/env node
/**
 * Cross-platform self-contained release packager for xCAD.
 *
 * Usage:
 *   node scripts/package-release.mjs [--target host|windows-x64|linux-x64|linux-arm64|all] [--linux-builder auto|docker|host] [--require-tag] [--skip-frontend] [--out-dir dist-release]
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import zlib from 'node:zlib';
import { detectGitContext, verifyVersionParity } from './bump-version.mjs';
import {
  generateThirdPartyComplianceArtifacts,
  scanBufferForForbiddenTokens,
} from './generate-third-party-notices.mjs';

export const PRECOMPRESS_EXTS = new Set(['.js', '.mjs', '.css', '.wasm', '.svg', '.json']);
const LF_NORMALIZE_EXTS = new Set(['.sh', '.service']);

const TARGET_SPECS = {
  'windows-x64': {
    os: 'windows',
    arch: 'x86_64',
    archiveExt: 'zip',
    binaryName: 'xcad-server.exe',
    dockerPlatform: null,
    elfMachine: null,
  },
  'linux-x64': {
    os: 'linux',
    arch: 'x86_64',
    archiveExt: 'tar.gz',
    binaryName: 'xcad-server',
    dockerPlatform: 'linux/amd64',
    elfMachine: 62, // EM_X86_64
  },
  'linux-arm64': {
    os: 'linux',
    arch: 'arm64',
    archiveExt: 'tar.gz',
    binaryName: 'xcad-server',
    dockerPlatform: 'linux/arm64',
    elfMachine: 183, // EM_AARCH64
  },
};

export const LINUX_GLIBC_CEILING = { major: 2, minor: 28 };

export const ALLOWED_LINUX_BASE_LIBRARIES = new Set([
  'libc.so.6',
  'libm.so.6',
  'libpthread.so.0',
  'libdl.so.2',
  'librt.so.1',
  'libgcc_s.so.1',
  'ld-linux-x86-64.so.2',
  'ld-linux-aarch64.so.1',
]);

export function normalizeLfText(text) {
  return text.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
}

export function bundleNameForTarget(version, target) {
  const spec = TARGET_SPECS[target];
  if (!spec) {
    throw new Error(`Unsupported release target: "${target}"`);
  }
  return `xcad-v${version}-${spec.os}-${spec.arch}`;
}

export function resolveHostTarget(platform = process.platform, arch = process.arch) {
  if (platform === 'win32' && arch === 'x64') return 'windows-x64';
  if (platform === 'linux' && arch === 'x64') return 'linux-x64';
  if (platform === 'linux' && arch === 'arm64') return 'linux-arm64';
  throw new Error(`Unsupported host platform/arch for native release packaging: ${platform}/${arch}`);
}

export function resolveTargetsForCli(
  targetArg,
  platform = process.platform,
  arch = process.arch,
) {
  if (targetArg === 'host') {
    return { targets: [resolveHostTarget(platform, arch)], notice: null };
  }
  if (targetArg === 'all') {
    if (platform === 'win32') {
      return { targets: ['linux-x64', 'linux-arm64', 'windows-x64'], notice: null };
    }
    return {
      targets: ['linux-x64', 'linux-arm64'],
      notice:
        'Non-Windows host detected; packaging Linux targets (linux-x64, linux-arm64). Run on Windows x64 to build windows-x64.',
    };
  }
  if (TARGET_SPECS[targetArg]) {
    return { targets: [targetArg], notice: null };
  }
  throw new Error(`Invalid --target value: "${targetArg}"`);
}

function copyFileNormalized(srcPath, dstPath, forceLf = false) {
  fs.mkdirSync(path.dirname(dstPath), { recursive: true });
  const ext = path.extname(dstPath).toLowerCase();
  if (forceLf || LF_NORMALIZE_EXTS.has(ext)) {
    const raw = fs.readFileSync(srcPath, 'utf8');
    fs.writeFileSync(dstPath, normalizeLfText(raw), 'utf8');
  } else {
    fs.copyFileSync(srcPath, dstPath);
  }
}

function copyDirRecursive(srcDir, dstDir, { forceLfExts = LF_NORMALIZE_EXTS } = {}) {
  fs.mkdirSync(dstDir, { recursive: true });
  for (const entry of fs.readdirSync(srcDir, { withFileTypes: true })) {
    const src = path.join(srcDir, entry.name);
    const dst = path.join(dstDir, entry.name);
    if (entry.isDirectory()) {
      copyDirRecursive(src, dst, { forceLfExts });
    } else if (entry.isFile()) {
      const ext = path.extname(entry.name).toLowerCase();
      copyFileNormalized(src, dst, forceLfExts.has(ext));
    }
  }
}

export function precompressStaticAssets(webDistDir) {
  const generated = [];

  function walk(dir) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile()) {
        if (entry.name.endsWith('.gz')) continue;
        const ext = path.extname(entry.name).toLowerCase();
        if (!PRECOMPRESS_EXTS.has(ext)) continue;
        const raw = fs.readFileSync(full);
        const compressed = zlib.gzipSync(raw, { level: 9 });
        const gzPath = `${full}.gz`;
        fs.writeFileSync(gzPath, compressed);
        generated.push(path.relative(webDistDir, gzPath).replace(/\\/g, '/'));
      }
    }
  }

  walk(webDistDir);
  return generated.sort();
}

export function stageReleaseBundle({
  repoRoot,
  target,
  version,
  gitSha = 'unknown',
  gitTag = null,
  binaryPath,
  webDistDir,
  sdkUmdPath,
  sdkLegalPath = null,
  noticesPath = null,
  sbomPath = null,
  outStageDir,
}) {
  const spec = TARGET_SPECS[target];
  if (!spec) {
    throw new Error(`Unsupported release target: "${target}"`);
  }

  if (fs.existsSync(outStageDir)) {
    fs.rmSync(outStageDir, { recursive: true, force: true });
  }
  fs.mkdirSync(outStageDir, { recursive: true });

  // 1. Server binary
  const stagedBinary = path.join(outStageDir, spec.binaryName);
  fs.copyFileSync(binaryPath, stagedBinary);
  if (spec.os === 'linux' && process.platform !== 'win32') {
    fs.chmodSync(stagedBinary, 0o755);
  }

  // 2. web-dist + statics/XCadSDK.js (+ XCadSDK.js.LEGAL.txt) + level-9 .gz sidecars
  const isLinux = spec.os === 'linux';
  const stagedWebDist = path.join(outStageDir, 'web-dist');
  copyDirRecursive(webDistDir, stagedWebDist, { forceLfExts: new Set() });
  const stagedSdk = path.join(stagedWebDist, 'statics', 'XCadSDK.js');
  fs.mkdirSync(path.dirname(stagedSdk), { recursive: true });
  fs.copyFileSync(sdkUmdPath, stagedSdk);
  const resolvedSdkLegal =
    sdkLegalPath ?? path.join(path.dirname(sdkUmdPath), 'XCadSDK.js.LEGAL.txt');
  if (resolvedSdkLegal && fs.existsSync(resolvedSdkLegal)) {
    copyFileNormalized(
      resolvedSdkLegal,
      path.join(stagedWebDist, 'statics', 'XCadSDK.js.LEGAL.txt'),
      isLinux,
    );
  }
  const resolvedNotices =
    noticesPath ??
    (fs.existsSync(path.join(repoRoot, 'THIRD_PARTY_NOTICES.txt'))
      ? path.join(repoRoot, 'THIRD_PARTY_NOTICES.txt')
      : null);
  if (resolvedNotices && fs.existsSync(resolvedNotices)) {
    copyFileNormalized(
      resolvedNotices,
      path.join(stagedWebDist, 'THIRD_PARTY_NOTICES.txt'),
      isLinux,
    );
  }
  const precompressedFiles = precompressStaticAssets(stagedWebDist);

  // 3. Open-source fonts, hatch patterns, and license metadata
  const assetsSrc = path.join(repoRoot, 'assets');
  if (fs.existsSync(assetsSrc)) {
    copyDirRecursive(assetsSrc, path.join(outStageDir, 'assets'), { forceLfExts: new Set() });
  }

  // 4. Config templates
  const configDir = path.join(outStageDir, 'config');
  fs.mkdirSync(configDir, { recursive: true });
  copyFileNormalized(path.join(repoRoot, '.env.example'), path.join(configDir, '.env.example'), isLinux);
  copyFileNormalized(
    path.join(repoRoot, 'deploy', 'nginx', 'nginx-https.conf.example'),
    path.join(configDir, 'nginx-https.conf.example'),
    isLinux,
  );
  if (isLinux) {
    copyFileNormalized(
      path.join(repoRoot, 'deploy', 'linux', 'xcad.service'),
      path.join(configDir, 'xcad.service'),
      true,
    );
  }

  // 5. Platform operational scripts
  const scriptsDir = path.join(outStageDir, 'scripts');
  fs.mkdirSync(scriptsDir, { recursive: true });
  if (isLinux) {
    for (const sh of ['start.sh', 'stop.sh', 'status.sh', 'install-systemd.sh']) {
      const dst = path.join(scriptsDir, sh);
      copyFileNormalized(path.join(repoRoot, 'deploy', 'linux', sh), dst, true);
      if (process.platform !== 'win32') {
        fs.chmodSync(dst, 0o755);
      }
    }
  } else {
    for (const ps1 of ['start.ps1', 'stop.ps1', 'status.ps1', 'install-service-task.ps1']) {
      copyFileNormalized(
        path.join(repoRoot, 'deploy', 'windows', ps1),
        path.join(scriptsDir, ps1),
        false,
      );
    }
  }

  // 6. Runtime persistence & log directories
  fs.mkdirSync(path.join(outStageDir, 'data'), { recursive: true });
  fs.mkdirSync(path.join(outStageDir, 'logs'), { recursive: true });

  // 7. License, third-party notices, SBOM, deploy guide, and BUILD_INFO.json
  copyFileNormalized(path.join(repoRoot, 'LICENSE'), path.join(outStageDir, 'LICENSE'), isLinux);
  if (resolvedNotices && fs.existsSync(resolvedNotices)) {
    copyFileNormalized(
      resolvedNotices,
      path.join(outStageDir, 'THIRD_PARTY_NOTICES.txt'),
      isLinux,
    );
  }
  const resolvedSbom =
    sbomPath ??
    (fs.existsSync(path.join(repoRoot, 'SBOM.cdx.json'))
      ? path.join(repoRoot, 'SBOM.cdx.json')
      : null);
  if (resolvedSbom && fs.existsSync(resolvedSbom)) {
    copyFileNormalized(resolvedSbom, path.join(outStageDir, 'SBOM.cdx.json'), isLinux);
  }
  copyFileNormalized(
    path.join(repoRoot, 'deploy', 'README-DEPLOY.md'),
    path.join(outStageDir, 'README-DEPLOY.md'),
    isLinux,
  );

  const buildInfo = {
    name: 'xcad',
    version,
    gitSha,
    gitTag,
    target,
    os: spec.os,
    arch: spec.arch,
    binary: spec.binaryName,
    builtAt: new Date().toISOString(),
  };
  fs.writeFileSync(
    path.join(outStageDir, 'BUILD_INFO.json'),
    `${JSON.stringify(buildInfo, null, 2)}\n`,
    'utf8',
  );

  return {
    stageDir: outStageDir,
    buildInfo,
    precompressedFiles,
  };
}

// ---------------------------------------------------------------------------
// Deterministic Pure-Node POSIX USTAR .tar.gz Writer (with PAX fallback)
// ---------------------------------------------------------------------------

function writeOctalField(buf, offset, length, value) {
  const octal = Math.max(0, Math.floor(value)).toString(8);
  const padded = octal.padStart(length - 1, '0');
  if (padded.length > length - 1) {
    throw new Error(`TAR octal overflow for value ${value} in field width ${length}`);
  }
  buf.write(padded, offset, length - 1, 'ascii');
  buf[offset + length - 1] = 0;
}

function splitUstarPath(posixPath) {
  const pathBytes = Buffer.byteLength(posixPath, 'utf8');
  if (pathBytes <= 100) {
    return { name: posixPath, prefix: '', needsPax: false };
  }
  // Try USTAR prefix/name split at '/' boundary
  for (let idx = posixPath.indexOf('/'); idx !== -1; idx = posixPath.indexOf('/', idx + 1)) {
    const prefix = posixPath.slice(0, idx);
    const name = posixPath.slice(idx + 1);
    if (
      name.length > 0 &&
      Buffer.byteLength(prefix, 'utf8') <= 155 &&
      Buffer.byteLength(name, 'utf8') <= 100
    ) {
      return { name, prefix, needsPax: false };
    }
  }
  return {
    name: posixPath.slice(-99),
    prefix: '',
    needsPax: true,
  };
}

function buildPaxRecord(key, value) {
  const payload = ` ${key}=${value}\n`;
  let len = Buffer.byteLength(payload, 'utf8') + 1;
  while (true) {
    const record = `${len}${payload}`;
    const byteLen = Buffer.byteLength(record, 'utf8');
    if (byteLen === len) return Buffer.from(record, 'utf8');
    len = byteLen;
  }
}

function createUstarHeader({ name, prefix = '', mode, size, mtimeSec, typeflag }) {
  const header = Buffer.alloc(512, 0);
  header.write(name, 0, Math.min(Buffer.byteLength(name, 'utf8'), 100), 'utf8');
  writeOctalField(header, 100, 8, mode);
  writeOctalField(header, 108, 8, 0); // uid
  writeOctalField(header, 116, 8, 0); // gid
  writeOctalField(header, 124, 12, size);
  writeOctalField(header, 136, 12, mtimeSec);
  header.fill(0x20, 148, 156); // checksum placeholder spaces
  header[156] = typeflag.charCodeAt(0);
  header.write('ustar\0', 257, 6, 'ascii');
  header.write('00', 263, 2, 'ascii');
  header.write('root', 265, 4, 'ascii');
  header.write('root', 297, 4, 'ascii');
  if (prefix) {
    header.write(prefix, 345, Math.min(Buffer.byteLength(prefix, 'utf8'), 155), 'utf8');
  }

  let checksum = 0;
  for (let i = 0; i < 512; i += 1) {
    checksum += header[i];
  }
  const chkStr = checksum.toString(8).padStart(6, '0');
  header.write(chkStr, 148, 6, 'ascii');
  header[154] = 0;
  header[155] = 0x20;
  return header;
}

function collectEntriesSorted(sourceDir) {
  const items = [];

  function walk(absDir, relPosix) {
    const entries = fs.readdirSync(absDir, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    );
    for (const entry of entries) {
      const childAbs = path.join(absDir, entry.name);
      const childRel = relPosix ? `${relPosix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        items.push({ absPath: childAbs, relPosix: childRel, isDir: true });
        walk(childAbs, childRel);
      } else if (entry.isFile()) {
        items.push({ absPath: childAbs, relPosix: childRel, isDir: false });
      }
    }
  }

  walk(sourceDir, '');
  return items;
}

function writeStreamChunk(stream, chunk) {
  return new Promise((resolve, reject) => {
    const ok = stream.write(chunk, (err) => {
      if (err) reject(err);
    });
    if (ok) {
      resolve();
    } else {
      stream.once('drain', resolve);
    }
  });
}

function streamFileIntoTar(gzipStream, absPath) {
  return new Promise((resolve, reject) => {
    const rs = fs.createReadStream(absPath, { highWaterMark: 256 * 1024 });
    rs.on('error', reject);
    rs.on('data', (chunk) => {
      if (!gzipStream.write(chunk)) {
        rs.pause();
        gzipStream.once('drain', () => rs.resume());
      }
    });
    rs.on('end', resolve);
  });
}

export async function createTarGzArchive(
  sourceDir,
  outTarGzPath,
  { rootDirName, executableMatcher = () => false } = {},
) {
  fs.mkdirSync(path.dirname(outTarGzPath), { recursive: true });
  const gzip = zlib.createGzip({ level: 9 });
  const out = fs.createWriteStream(outTarGzPath);
  const done = new Promise((resolve, reject) => {
    out.on('finish', resolve);
    out.on('error', reject);
    gzip.on('error', reject);
  });
  gzip.pipe(out);

  const nowSec = Math.floor(Date.now() / 1000);
  const prefixRoot = rootDirName ? rootDirName.replace(/\/+$/, '') : '';

  const writeEntryHeader = async (fullPath, mode, size, mtimeSec, typeflag) => {
    const split = splitUstarPath(fullPath);
    if (split.needsPax) {
      const paxPayload = buildPaxRecord('path', fullPath);
      const paxHeader = createUstarHeader({
        name: `PaxHeader/${path.posix.basename(fullPath).slice(0, 80)}`,
        mode: 0o644,
        size: paxPayload.length,
        mtimeSec,
        typeflag: 'x',
      });
      await writeStreamChunk(gzip, paxHeader);
      await writeStreamChunk(gzip, paxPayload);
      const paxPad = (512 - (paxPayload.length % 512)) % 512;
      if (paxPad > 0) {
        await writeStreamChunk(gzip, Buffer.alloc(paxPad, 0));
      }
    }
    const header = createUstarHeader({
      name: split.name,
      prefix: split.prefix,
      mode,
      size,
      mtimeSec,
      typeflag,
    });
    await writeStreamChunk(gzip, header);
  };

  if (prefixRoot) {
    await writeEntryHeader(`${prefixRoot}/`, 0o755, 0, nowSec, '5');
  }

  const entries = collectEntriesSorted(sourceDir);
  for (const item of entries) {
    const stat = fs.statSync(item.absPath);
    const mtimeSec = Math.floor(stat.mtimeMs / 1000);
    const archivePath = prefixRoot ? `${prefixRoot}/${item.relPosix}` : item.relPosix;

    if (item.isDir) {
      await writeEntryHeader(`${archivePath}/`, 0o755, 0, mtimeSec, '5');
      continue;
    }

    const mode = executableMatcher(item.relPosix) ? 0o755 : 0o644;
    await writeEntryHeader(archivePath, mode, stat.size, mtimeSec, '0');
    if (stat.size > 0) {
      await streamFileIntoTar(gzip, item.absPath);
      const pad = (512 - (stat.size % 512)) % 512;
      if (pad > 0) {
        await writeStreamChunk(gzip, Buffer.alloc(pad, 0));
      }
    }
  }

  // Two 512-byte zero blocks terminate the TAR stream
  await writeStreamChunk(gzip, Buffer.alloc(1024, 0));
  gzip.end();
  await done;
}

// ---------------------------------------------------------------------------
// Deterministic Pure-Node PKZIP 2.0 Writer (UTF-8, Deflate + CRC32)
// ---------------------------------------------------------------------------

function toDosTimeDate(date) {
  const year = Math.max(1980, date.getFullYear());
  const dosDate = ((year - 1980) << 9) | ((date.getMonth() + 1) << 5) | date.getDate();
  const dosTime =
    (date.getHours() << 11) | (date.getMinutes() << 5) | Math.floor(date.getSeconds() / 2);
  return { dosTime, dosDate };
}

export function createZipArchive(sourceDir, outZipPath, { rootDirName } = {}) {
  fs.mkdirSync(path.dirname(outZipPath), { recursive: true });
  const prefixRoot = rootDirName ? rootDirName.replace(/\/+$/, '') : '';
  const entries = collectEntriesSorted(sourceDir);

  const localParts = [];
  const centralParts = [];
  let offset = 0;

  const pushEntry = (archiveName, dataBuf, mtimeDate, isDir) => {
    const nameBuf = Buffer.from(archiveName, 'utf8');
    const { dosTime, dosDate } = toDosTimeDate(mtimeDate);
    const crc = isDir ? 0 : zlib.crc32(dataBuf) >>> 0;
    const uncompressedSize = dataBuf.length;
    let method = 0;
    let payload = dataBuf;

    if (!isDir && uncompressedSize > 0) {
      const deflated = zlib.deflateRawSync(dataBuf, { level: 9 });
      if (deflated.length < uncompressedSize) {
        method = 8;
        payload = deflated;
      }
    }
    const compressedSize = payload.length;
    const utf8Flag = 0x0800;

    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(20, 4);
    localHeader.writeUInt16LE(utf8Flag, 6);
    localHeader.writeUInt16LE(method, 8);
    localHeader.writeUInt16LE(dosTime, 10);
    localHeader.writeUInt16LE(dosDate, 12);
    localHeader.writeUInt32LE(crc, 14);
    localHeader.writeUInt32LE(compressedSize, 18);
    localHeader.writeUInt32LE(uncompressedSize, 22);
    localHeader.writeUInt16LE(nameBuf.length, 26);
    localHeader.writeUInt16LE(0, 28);

    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0);
    centralHeader.writeUInt16LE(0x0314, 4); // version made by: Unix/2.0
    centralHeader.writeUInt16LE(20, 6);
    centralHeader.writeUInt16LE(utf8Flag, 8);
    centralHeader.writeUInt16LE(method, 10);
    centralHeader.writeUInt16LE(dosTime, 12);
    centralHeader.writeUInt16LE(dosDate, 14);
    centralHeader.writeUInt32LE(crc, 16);
    centralHeader.writeUInt32LE(compressedSize, 20);
    centralHeader.writeUInt32LE(uncompressedSize, 24);
    centralHeader.writeUInt16LE(nameBuf.length, 28);
    centralHeader.writeUInt16LE(0, 30);
    centralHeader.writeUInt16LE(0, 32);
    centralHeader.writeUInt16LE(0, 34);
    centralHeader.writeUInt16LE(0, 36);
    // External attributes: directory (0x10) or regular file
    centralHeader.writeUInt32LE(isDir ? 0x41ed0010 : 0x81a40000, 38);
    centralHeader.writeUInt32LE(offset, 42);

    localParts.push(localHeader, nameBuf, payload);
    centralParts.push(centralHeader, nameBuf);
    offset += localHeader.length + nameBuf.length + payload.length;
  };

  if (prefixRoot) {
    pushEntry(`${prefixRoot}/`, Buffer.alloc(0), new Date(), true);
  }

  for (const item of entries) {
    const stat = fs.statSync(item.absPath);
    const archivePath = prefixRoot ? `${prefixRoot}/${item.relPosix}` : item.relPosix;
    if (item.isDir) {
      pushEntry(`${archivePath}/`, Buffer.alloc(0), stat.mtime, true);
    } else {
      pushEntry(archivePath, fs.readFileSync(item.absPath), stat.mtime, false);
    }
  }

  const centralDirBuf = Buffer.concat(centralParts);
  const entryCount = centralParts.length / 2;
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entryCount, 8);
  eocd.writeUInt16LE(entryCount, 10);
  eocd.writeUInt32LE(centralDirBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  fs.writeFileSync(outZipPath, Buffer.concat([...localParts, centralDirBuf, eocd]));
}

// ---------------------------------------------------------------------------
// SHA256SUMS.txt Maintenance
// ---------------------------------------------------------------------------

export function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  const fd = fs.openSync(filePath, 'r');
  try {
    const buf = Buffer.allocUnsafe(256 * 1024);
    while (true) {
      const n = fs.readSync(fd, buf, 0, buf.length, null);
      if (n === 0) break;
      hash.update(buf.subarray(0, n));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest('hex');
}

export function updateSha256Sums(outDir, artifactPaths) {
  fs.mkdirSync(outDir, { recursive: true });
  const sumsPath = path.join(outDir, 'SHA256SUMS.txt');
  const map = new Map();

  if (fs.existsSync(sumsPath)) {
    const existing = fs.readFileSync(sumsPath, 'utf8');
    for (const line of existing.split(/\r?\n/)) {
      const m = line.match(/^([0-9a-f]{64})  (.+)$/);
      if (m) {
        map.set(m[2], m[1]);
      }
    }
  }

  for (const artifactPath of artifactPaths) {
    const fileName = path.basename(artifactPath);
    map.set(fileName, sha256File(artifactPath));
  }

  const lines = [...map.entries()]
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([file, digest]) => `${digest}  ${file}`);
  fs.writeFileSync(sumsPath, `${lines.join('\n')}\n`, 'utf8');
  return sumsPath;
}

// ---------------------------------------------------------------------------
// Linux ELF64 GLIBC <= 2.28 & Base-ABI Portability Verifier
// ---------------------------------------------------------------------------

function readNullTerminatedString(buf, offset) {
  if (offset < 0 || offset >= buf.length) return '';
  let end = offset;
  while (end < buf.length && buf[end] !== 0) {
    end += 1;
  }
  return buf.subarray(offset, end).toString('utf8');
}

function parseGlibcSymbolTag(tag) {
  const m = /^GLIBC_(\d+)\.(\d+)(?:\.(\d+))?$/.exec(tag);
  if (!m) return null;
  return {
    raw: tag,
    major: Number(m[1]),
    minor: Number(m[2]),
    patch: m[3] !== undefined ? Number(m[3]) : 0,
  };
}

function compareVersionTuples(a, b) {
  if (a.major !== b.major) return a.major - b.major;
  if (a.minor !== b.minor) return a.minor - b.minor;
  return (a.patch ?? 0) - (b.patch ?? 0);
}

export function inspectLinuxElfBinary(
  elfBuf,
  {
    target = null,
    requireStatic = false,
    maxMajor = LINUX_GLIBC_CEILING.major,
    maxMinor = LINUX_GLIBC_CEILING.minor,
  } = {},
) {
  const errors = [];
  if (!Buffer.isBuffer(elfBuf) || elfBuf.length < 64) {
    return {
      ok: false,
      isStatic: false,
      hasInterp: false,
      machine: null,
      needed: [],
      runpaths: [],
      glibcVersions: [],
      maxGlibc: null,
      errors: ['Binary is smaller than an ELF64 header (64 bytes)'],
    };
  }

  if (
    elfBuf[0] !== 0x7f ||
    elfBuf[1] !== 0x45 ||
    elfBuf[2] !== 0x4c ||
    elfBuf[3] !== 0x46 ||
    elfBuf[4] !== 2 ||
    elfBuf[5] !== 1
  ) {
    return {
      ok: false,
      isStatic: false,
      hasInterp: false,
      machine: null,
      needed: [],
      runpaths: [],
      glibcVersions: [],
      maxGlibc: null,
      errors: ['Binary is not a valid 64-bit little-endian ELF64 executable'],
    };
  }

  const machine = elfBuf.readUInt16LE(18);
  if (target && TARGET_SPECS[target]?.elfMachine && machine !== TARGET_SPECS[target].elfMachine) {
    errors.push(
      `ELF e_machine ${machine} does not match expected architecture for ${target} (expected ${TARGET_SPECS[target].elfMachine})`,
    );
  }

  const phoff = Number(elfBuf.readBigUInt64LE(32));
  const shoff = Number(elfBuf.readBigUInt64LE(40));
  const phentsize = elfBuf.readUInt16LE(54);
  const phnum = elfBuf.readUInt16LE(56);
  const shentsize = elfBuf.readUInt16LE(58);
  const shnum = elfBuf.readUInt16LE(60);

  const sections = [];
  if (shoff > 0 && shentsize >= 64 && shnum > 0 && shoff + shnum * shentsize <= elfBuf.length) {
    for (let i = 0; i < shnum; i += 1) {
      const base = shoff + i * shentsize;
      sections.push({
        shType: elfBuf.readUInt32LE(base + 4),
        shOffset: Number(elfBuf.readBigUInt64LE(base + 24)),
        shSize: Number(elfBuf.readBigUInt64LE(base + 32)),
        shLink: elfBuf.readUInt32LE(base + 40),
        shInfo: elfBuf.readUInt32LE(base + 44),
      });
    }
  }

  // Helper to translate virtual address -> file offset via PT_LOAD segments when section headers are absent
  const loadSegments = [];
  let ptDynamic = null;
  let hasInterp = false;
  if (phoff > 0 && phentsize >= 56 && phnum > 0 && phoff + phnum * phentsize <= elfBuf.length) {
    for (let i = 0; i < phnum; i += 1) {
      const base = phoff + i * phentsize;
      const pType = elfBuf.readUInt32LE(base);
      const pOffset = Number(elfBuf.readBigUInt64LE(base + 8));
      const pVaddr = Number(elfBuf.readBigUInt64LE(base + 16));
      const pFilesz = Number(elfBuf.readBigUInt64LE(base + 32));
      if (pType === 1) {
        loadSegments.push({ pOffset, pVaddr, pFilesz });
      } else if (pType === 2) {
        ptDynamic = { offset: pOffset, size: pFilesz };
      } else if (pType === 3) {
        hasInterp = true; // PT_INTERP dynamic loader requested
      }
    }
  }

  const vaddrToOffset = (vaddr) => {
    for (const seg of loadSegments) {
      if (vaddr >= seg.pVaddr && vaddr < seg.pVaddr + seg.pFilesz) {
        return seg.pOffset + (vaddr - seg.pVaddr);
      }
    }
    return -1;
  };

  const dynSec = sections.find((s) => s.shType === 6); // SHT_DYNAMIC
  const verneedSec = sections.find((s) => s.shType === 0x6ffffffe); // SHT_GNU_verneed

  let dynSlice = null;
  let dynstrSlice = null;
  if (dynSec && dynSec.shOffset + dynSec.shSize <= elfBuf.length) {
    dynSlice = elfBuf.subarray(dynSec.shOffset, dynSec.shOffset + dynSec.shSize);
    const linkedStr = sections[dynSec.shLink];
    if (linkedStr && linkedStr.shOffset + linkedStr.shSize <= elfBuf.length) {
      dynstrSlice = elfBuf.subarray(linkedStr.shOffset, linkedStr.shOffset + linkedStr.shSize);
    }
  } else if (ptDynamic && ptDynamic.offset + ptDynamic.size <= elfBuf.length) {
    dynSlice = elfBuf.subarray(ptDynamic.offset, ptDynamic.offset + ptDynamic.size);
  }

  const neededOffsets = [];
  const runpathOffsets = [];
  let dtStrtabVaddr = null;
  let dtStrsz = 0;
  let dtVerneedVaddr = null;
  let dtVerneedNum = 0;

  if (dynSlice) {
    for (let pos = 0; pos + 16 <= dynSlice.length; pos += 16) {
      const tag = Number(dynSlice.readBigInt64LE(pos));
      const val = Number(dynSlice.readBigUInt64LE(pos + 8));
      if (tag === 0) break; // DT_NULL
      if (tag === 1) neededOffsets.push(val); // DT_NEEDED
      else if (tag === 15 || tag === 29) runpathOffsets.push(val); // DT_RPATH / DT_RUNPATH
      else if (tag === 5) dtStrtabVaddr = val; // DT_STRTAB
      else if (tag === 10) dtStrsz = val; // DT_STRSZ
      else if (tag === 0x6ffffffe) dtVerneedVaddr = val; // DT_VERNEED
      else if (tag === 0x6fffffff) dtVerneedNum = val; // DT_VERNEEDNUM
    }
  }

  if (!dynstrSlice && dtStrtabVaddr !== null && dtStrsz > 0) {
    const strOff = vaddrToOffset(dtStrtabVaddr);
    if (strOff >= 0 && strOff + dtStrsz <= elfBuf.length) {
      dynstrSlice = elfBuf.subarray(strOff, strOff + dtStrsz);
    }
  }

  const needed = [];
  const runpaths = [];
  if (dynstrSlice) {
    for (const off of neededOffsets) {
      const name = readNullTerminatedString(dynstrSlice, off);
      if (name) needed.push(name);
    }
    for (const off of runpathOffsets) {
      const rp = readNullTerminatedString(dynstrSlice, off);
      if (rp) runpaths.push(rp);
    }
  }

  for (const lib of needed) {
    if (!ALLOWED_LINUX_BASE_LIBRARIES.has(lib)) {
      errors.push(
        `Disallowed external shared library dependency DT_NEEDED "${lib}" (allowed base ABI: ${[...ALLOWED_LINUX_BASE_LIBRARIES].join(', ')})`,
      );
    }
  }

  for (const rp of runpaths) {
    errors.push(`Disallowed ELF RPATH/RUNPATH "${rp}" leaked from build environment`);
  }

  let verneedSlice = null;
  let verneedStrSlice = dynstrSlice;
  let maxVerneedEntries = 256;
  if (verneedSec && verneedSec.shSize > 0 && verneedSec.shOffset + verneedSec.shSize <= elfBuf.length) {
    verneedSlice = elfBuf.subarray(verneedSec.shOffset, verneedSec.shOffset + verneedSec.shSize);
    const linkedStr = sections[verneedSec.shLink];
    if (linkedStr && linkedStr.shOffset + linkedStr.shSize <= elfBuf.length) {
      verneedStrSlice = elfBuf.subarray(linkedStr.shOffset, linkedStr.shOffset + linkedStr.shSize);
    }
    if (verneedSec.shInfo > 0) maxVerneedEntries = verneedSec.shInfo;
  } else if (dtVerneedVaddr !== null && dtVerneedNum > 0) {
    const vnOff = vaddrToOffset(dtVerneedVaddr);
    if (vnOff >= 0 && vnOff < elfBuf.length) {
      verneedSlice = elfBuf.subarray(vnOff);
      maxVerneedEntries = dtVerneedNum;
    }
  }

  const glibcSet = new Map();
  if (verneedSlice && verneedStrSlice) {
    let vnPos = 0;
    let entriesVisited = 0;
    while (vnPos >= 0 && vnPos + 16 <= verneedSlice.length && entriesVisited < maxVerneedEntries) {
      entriesVisited += 1;
      const vnCnt = verneedSlice.readUInt16LE(vnPos + 2);
      const vnAux = verneedSlice.readUInt32LE(vnPos + 8);
      const vnNext = verneedSlice.readUInt32LE(vnPos + 12);

      let auxPos = vnPos + vnAux;
      for (let j = 0; j < vnCnt && auxPos >= 0 && auxPos + 16 <= verneedSlice.length; j += 1) {
        const vnaNameOff = verneedSlice.readUInt32LE(auxPos + 8);
        const vnaNext = verneedSlice.readUInt32LE(auxPos + 12);
        const verName = readNullTerminatedString(verneedStrSlice, vnaNameOff);
        const parsed = parseGlibcSymbolTag(verName);
        if (parsed) {
          glibcSet.set(parsed.raw, parsed);
        }
        if (vnaNext === 0) break;
        auxPos += vnaNext;
      }

      if (vnNext === 0) break;
      vnPos += vnNext;
    }
  }

  const glibcParsed = [...glibcSet.values()].sort(compareVersionTuples);
  const glibcVersions = glibcParsed.map((g) => g.raw);
  const maxEntry = glibcParsed.length > 0 ? glibcParsed[glibcParsed.length - 1] : null;
  const maxGlibc = maxEntry
    ? maxEntry.patch > 0
      ? `${maxEntry.major}.${maxEntry.minor}.${maxEntry.patch}`
      : `${maxEntry.major}.${maxEntry.minor}`
    : null;

  const ceilingTuple = { major: maxMajor, minor: maxMinor, patch: 999 };
  const offending = glibcParsed.filter((g) => compareVersionTuples(g, ceilingTuple) > 0);
  if (offending.length > 0) {
    errors.push(
      `Linux binary requires ${offending.map((g) => g.raw).join(', ')}, exceeding baseline ceiling GLIBC_${maxMajor}.${maxMinor}`,
    );
  }

  const isStatic = !hasInterp && needed.length === 0 && glibcVersions.length === 0;
  if (requireStatic && !isStatic) {
    if (hasInterp) {
      errors.push('Linux binary requests a dynamic linker (PT_INTERP), expected pure-static musl ELF');
    }
    if (needed.length > 0) {
      errors.push(
        `Linux binary has dynamic DT_NEEDED dependencies [${needed.join(', ')}], expected 0 for pure-static musl ELF`,
      );
    }
    if (glibcVersions.length > 0) {
      errors.push(
        `Linux binary references GLIBC symbol versions [${glibcVersions.join(', ')}], expected 0 for pure-static musl ELF`,
      );
    }
  }

  return {
    ok: errors.length === 0,
    isStatic,
    hasInterp,
    machine,
    needed,
    runpaths,
    glibcVersions,
    maxGlibc,
    errors,
  };
}

export function verifyLinuxElfGlibcCeiling(elfBuf, opts = {}) {
  return inspectLinuxElfBinary(elfBuf, { ...opts, requireStatic: false });
}

export function parseGlibcVersionOutput(outputText) {
  if (typeof outputText !== 'string') return null;
  const firstLine = outputText.split(/\r?\n/)[0] ?? '';
  const m = /(\d+)\.(\d+)\s*$/.exec(firstLine.trim()) ?? /glibc\s+(\d+)\.(\d+)/i.exec(outputText);
  if (!m) return null;
  return { major: Number(m[1]), minor: Number(m[2]) };
}

export function detectHostGlibcVersion(platform = process.platform) {
  if (platform !== 'linux') return null;
  for (const [cmd, args] of [
    ['getconf', ['GNU_LIBC_VERSION']],
    ['ldd', ['--version']],
  ]) {
    try {
      const out = execFileSync(cmd, args, {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      const parsed = parseGlibcVersionOutput(out);
      if (parsed) return parsed;
    } catch {
      // Try next probe
    }
  }
  return null;
}

export function resolveLinuxBuildStrategy({
  target,
  hostTarget,
  hostGlibc,
  hasDocker,
  linuxBuilder = 'auto',
}) {
  if (linuxBuilder === 'docker') {
    if (!hasDocker) {
      throw new Error(`--linux-builder=docker requested for "${target}", but docker CLI is not available.`);
    }
    return 'docker';
  }
  if (linuxBuilder === 'host') {
    if (target !== hostTarget) {
      throw new Error(
        `--linux-builder=host cannot cross-build "${target}" on host target "${hostTarget ?? 'unsupported'}".`,
      );
    }
    return 'host';
  }
  if (linuxBuilder !== 'auto') {
    throw new Error(`Invalid --linux-builder mode: "${linuxBuilder}" (expected auto, docker, or host)`);
  }

  if (target !== hostTarget) {
    if (!hasDocker) {
      throw new Error(`docker CLI is required to cross-build "${target}" on non-matching host.`);
    }
    return 'docker';
  }

  // Whenever Docker is available on a glibc Linux host, prefer the Alpine static musl builder
  // so release archives ship zero-dependency static Linux binaries (0 DT_NEEDED, 0 glibc).
  if (hasDocker && hostGlibc) {
    return 'docker';
  }

  const hostExceedsBaseline =
    !hostGlibc ||
    hostGlibc.major > LINUX_GLIBC_CEILING.major ||
    (hostGlibc.major === LINUX_GLIBC_CEILING.major && hostGlibc.minor > LINUX_GLIBC_CEILING.minor);

  if (hostExceedsBaseline) {
    if (!hasDocker) {
      const detected = hostGlibc ? `${hostGlibc.major}.${hostGlibc.minor}` : 'unknown';
      throw new Error(
        `Host glibc (${detected}) exceeds baseline GLIBC_${LINUX_GLIBC_CEILING.major}.${LINUX_GLIBC_CEILING.minor} and docker CLI is unavailable to run the static musl Alpine builder.`,
      );
    }
    return 'docker';
  }

  return 'host';
}

// ---------------------------------------------------------------------------
// Host / Cross-OS Build Execution
// ---------------------------------------------------------------------------

function commandExists(cmd, env = process.env) {
  try {
    execFileSync(cmd, ['--version'], { env, stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

function hasWindowsMsvcOnPath(env = process.env) {
  try {
    const out = execFileSync('where.exe', ['cl.exe'], {
      env,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    return out.length > 0;
  } catch {
    return false;
  }
}

function findWindowsVcvars64() {
  const pf86 = process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)';
  const pf = process.env.ProgramFiles ?? 'C:\\Program Files';
  const vswhere = path.join(pf86, 'Microsoft Visual Studio', 'Installer', 'vswhere.exe');
  if (fs.existsSync(vswhere)) {
    try {
      const installPath = execFileSync(
        vswhere,
        [
          '-latest',
          '-products',
          '*',
          '-requires',
          'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
          '-property',
          'installationPath',
        ],
        { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] },
      ).trim();
      if (installPath) {
        const candidate = path.join(installPath, 'VC', 'Auxiliary', 'Build', 'vcvars64.bat');
        if (fs.existsSync(candidate)) return candidate;
      }
    } catch {
      // Fall through to well-known locations
    }
  }

  const roots = [pf, pf86];
  const years = ['2022', '2019'];
  const editions = ['BuildTools', 'Community', 'Professional', 'Enterprise'];
  for (const root of roots) {
    for (const year of years) {
      for (const edition of editions) {
        const candidate = path.join(
          root,
          'Microsoft Visual Studio',
          year,
          edition,
          'VC',
          'Auxiliary',
          'Build',
          'vcvars64.bat',
        );
        if (fs.existsSync(candidate)) return candidate;
      }
    }
  }
  return null;
}

function buildHostServerBinary(repoRoot, gitSha) {
  const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
  const envPath = process.env.PATH ?? process.env.Path ?? '';
  const buildEnv = {
    ...process.env,
    PATH: `${cargoBin}${path.delimiter}${envPath}`,
    XCAD_GIT_SHA: gitSha,
  };

  if (process.platform === 'win32' && !hasWindowsMsvcOnPath(buildEnv)) {
    const vcvars = findWindowsVcvars64();
    if (!vcvars) {
      throw new Error(
        'cl.exe is not on PATH and vcvars64.bat could not be located. Install Visual Studio C++ Build Tools or run inside a Developer Command Prompt.',
      );
    }
    console.log(`[package-release] Wrapping cargo build with ${vcvars}`);
    execFileSync(
      'cmd.exe',
      ['/d', '/s', '/c', `"call "${vcvars}" >nul && cargo build --release --locked -p xcad-server"`],
      { cwd: repoRoot, env: buildEnv, stdio: 'inherit', windowsVerbatimArguments: true },
    );
  } else {
    execFileSync('cargo', ['build', '--release', '--locked', '-p', 'xcad-server'], {
      cwd: repoRoot,
      env: buildEnv,
      stdio: 'inherit',
    });
  }

  const binName = process.platform === 'win32' ? 'xcad-server.exe' : 'xcad-server';
  const binPath = path.join(repoRoot, 'target', 'release', binName);
  if (!fs.existsSync(binPath)) {
    throw new Error(`Expected built server binary at ${binPath}`);
  }
  return binPath;
}

function buildLinuxBinaryViaDocker(repoRoot, target, gitSha, tempExportRoot) {
  const spec = TARGET_SPECS[target];
  if (!spec?.dockerPlatform) {
    throw new Error(`Target "${target}" does not support Docker binary-export`);
  }
  if (!commandExists('docker')) {
    throw new Error(`docker CLI is required to cross-build "${target}" from ${process.platform}/${process.arch}`);
  }
  const destDir = path.join(tempExportRoot, target);
  fs.mkdirSync(destDir, { recursive: true });
  console.log(`[package-release] Exporting ${target} (${spec.dockerPlatform}) via docker buildx (static musl Alpine server-builder)...`);
  execFileSync(
    'docker',
    [
      'buildx',
      'build',
      '--target',
      'server-binary-export',
      '--platform',
      spec.dockerPlatform,
      '--build-arg',
      `XCAD_GIT_SHA=${gitSha}`,
      '--output',
      `type=local,dest=${destDir}`,
      '.',
    ],
    { cwd: repoRoot, stdio: 'inherit' },
  );
  const binPath = path.join(destDir, 'xcad-server');
  if (!fs.existsSync(binPath)) {
    throw new Error(`docker server-binary-export did not produce ${binPath}`);
  }
  return {
    binaryPath: binPath,
  };
}

function runPnpm(repoRoot, args) {
  const cmd = process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm';
  execFileSync(cmd, args, {
    cwd: repoRoot,
    stdio: 'inherit',
    shell: process.platform === 'win32',
  });
}

function parseCliArgs(argv) {
  let targetArg = 'all';
  let requireTag = false;
  let skipFrontend = false;
  let outDir = 'dist-release';
  let linuxBuilder = 'auto';

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--target' && argv[i + 1]) {
      targetArg = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--target=')) {
      targetArg = arg.slice('--target='.length);
    } else if (arg === '--linux-builder' && argv[i + 1]) {
      linuxBuilder = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--linux-builder=')) {
      linuxBuilder = arg.slice('--linux-builder='.length);
    } else if (arg === '--require-tag') {
      requireTag = true;
    } else if (arg === '--skip-frontend') {
      skipFrontend = true;
    } else if (arg === '--out-dir' && argv[i + 1]) {
      outDir = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--out-dir=')) {
      outDir = arg.slice('--out-dir='.length);
    } else if (arg === '--help' || arg === '-h') {
      console.log(
        'Usage: node scripts/package-release.mjs [--target host|windows-x64|linux-x64|linux-arm64|all] [--linux-builder auto|docker|host] [--require-tag] [--skip-frontend] [--out-dir dist-release]',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return { targetArg, requireTag, skipFrontend, outDir, linuxBuilder };
}

async function main() {
  const repoRoot = path.resolve(import.meta.dirname, '..');
  const opts = parseCliArgs(process.argv.slice(2));

  // 1. Version & Git tag parity gate
  const gitCtx = detectGitContext(repoRoot);
  const parity = verifyVersionParity(repoRoot, {
    gitTag: gitCtx.gitTag,
    isDirty: gitCtx.isDirty,
    requireTag: opts.requireTag,
  });
  if (!parity.ok) {
    console.error('[package-release] Version parity check FAILED:');
    for (const err of parity.errors) console.error(`  - ${err}`);
    process.exit(1);
  }
  const version = parity.version;
  console.log(`[package-release] Version=${version} SHA=${gitCtx.gitSha} Tag=${gitCtx.gitTag ?? 'none'}`);

  // 2. Resolve targets
  const resolved = resolveTargetsForCli(opts.targetArg);
  if (resolved.notice) {
    console.log(`[package-release] ${resolved.notice}`);
  }
  const targets = resolved.targets;

  // 3. Build WASM + frontend packages unless --skip-frontend
  if (!opts.skipFrontend) {
    console.log('[package-release] Building WASM core and frontend bundles...');
    runPnpm(repoRoot, ['build:wasm']);
    runPnpm(repoRoot, ['-r', 'build']);
  }

  const webDistDir = path.join(repoRoot, 'packages', 'xcad-web', 'dist');
  const sdkUmdPath = path.join(repoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js');
  const sdkLegalPath = path.join(
    repoRoot,
    'packages',
    'xcad-sdk',
    'dist',
    'umd',
    'XCadSDK.js.LEGAL.txt',
  );
  for (const required of [
    path.join(webDistDir, 'index.html'),
    path.join(webDistDir, 'assets', 'OFL.txt'),
    sdkUmdPath,
    sdkLegalPath,
  ]) {
    if (!fs.existsSync(required)) {
      throw new Error(`Missing required frontend build output: ${required}. Run without --skip-frontend.`);
    }
  }

  const sdkHygiene = scanBufferForForbiddenTokens(fs.readFileSync(sdkUmdPath), 'XCadSDK.js');
  if (!sdkHygiene.ok) {
    throw new Error(
      `Standalone SDK hygiene gate FAILED: ${sdkHygiene.matches.map((m) => `${m.id} (${m.count})`).join(', ')}`,
    );
  }

  const outDir = path.resolve(repoRoot, opts.outDir);
  fs.mkdirSync(outDir, { recursive: true });
  const tempWorkDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-release-stage-'));
  const producedArchives = [];

  try {
    console.log('[package-release] Generating THIRD_PARTY_NOTICES.txt and CycloneDX 1.5 SBOM.cdx.json...');
    const compliance = generateThirdPartyComplianceArtifacts({
      repoRoot,
      outDir: path.join(tempWorkDir, 'legal'),
      sdkLegalOutPath: path.join(tempWorkDir, 'legal', 'XCadSDK.js.LEGAL.txt'),
    });

    let hostTarget = null;
    try {
      hostTarget = resolveHostTarget();
    } catch {
      hostTarget = null;
    }

    const hasDocker = commandExists('docker');
    const hostGlibc = detectHostGlibcVersion();

    for (const target of targets) {
      const spec = TARGET_SPECS[target];
      let binaryPath;
      if (spec.os === 'linux') {
        const strategy = resolveLinuxBuildStrategy({
          target,
          hostTarget,
          hostGlibc,
          hasDocker,
          linuxBuilder: opts.linuxBuilder,
        });
        if (strategy === 'host') {
          binaryPath = buildHostServerBinary(repoRoot, gitCtx.gitSha);
        } else {
          const exported = buildLinuxBinaryViaDocker(repoRoot, target, gitCtx.gitSha, tempWorkDir);
          binaryPath = exported.binaryPath;
        }
        const abiCheck = inspectLinuxElfBinary(fs.readFileSync(binaryPath), {
          target,
          requireStatic: strategy === 'docker',
        });
        if (!abiCheck.ok) {
          throw new Error(
            `Linux binary portability gate FAILED for ${target}:\n  - ${abiCheck.errors.join('\n  - ')}`,
          );
        }
        console.log(
          `[package-release] Verified ${target} ELF64 ABI: static=${abiCheck.isStatic}, max GLIBC=${abiCheck.maxGlibc ?? 'none'}, DT_NEEDED=[${abiCheck.needed.join(', ')}]`,
        );
      } else if (target === hostTarget) {
        binaryPath = buildHostServerBinary(repoRoot, gitCtx.gitSha);
      } else {
        throw new Error(
          `Cannot build target "${target}" on host ${process.platform}/${process.arch}. Build windows-x64 on a Windows x64 host.`,
        );
      }

      const binHygiene = scanBufferForForbiddenTokens(
        fs.readFileSync(binaryPath),
        `${target}/${spec.binaryName}`,
      );
      if (!binHygiene.ok) {
        throw new Error(
          `Server binary hygiene gate FAILED for ${target}: ${binHygiene.matches.map((m) => `${m.id} (${m.count})`).join(', ')}`,
        );
      }

      const bundleName = bundleNameForTarget(version, target);
      const stageDir = path.join(tempWorkDir, 'stage', bundleName);
      stageReleaseBundle({
        repoRoot,
        target,
        version,
        gitSha: gitCtx.gitSha,
        gitTag: gitCtx.gitTag,
        binaryPath,
        webDistDir,
        sdkUmdPath,
        sdkLegalPath,
        noticesPath: compliance.noticesPath,
        sbomPath: compliance.sbomPath,
        outStageDir: stageDir,
      });

      const archivePath = path.join(outDir, `${bundleName}.${spec.archiveExt}`);
      if (spec.archiveExt === 'tar.gz') {
        await createTarGzArchive(stageDir, archivePath, {
          rootDirName: bundleName,
          executableMatcher: (relPosix) =>
            relPosix === 'xcad-server' || (relPosix.startsWith('scripts/') && relPosix.endsWith('.sh')),
        });
      } else {
        createZipArchive(stageDir, archivePath, { rootDirName: bundleName });
      }
      producedArchives.push(archivePath);
      console.log(`[package-release] Wrote ${archivePath}`);
    }

    const sumsPath = updateSha256Sums(outDir, producedArchives);
    console.log(`[package-release] Updated ${sumsPath}`);
  } finally {
    fs.rmSync(tempWorkDir, { recursive: true, force: true });
  }
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  main().catch((err) => {
    console.error(`[package-release] ERROR: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}
