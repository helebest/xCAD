#!/usr/bin/env node
/**
 * Cross-platform self-contained release packager for xCAD.
 *
 * Usage:
 *   node scripts/package-release.mjs [--target host|windows-x64|linux-x64|linux-arm64|all] [--require-tag] [--skip-frontend] [--out-dir dist-release]
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import zlib from 'node:zlib';
import { detectGitContext, verifyVersionParity } from './bump-version.mjs';

export const PRECOMPRESS_EXTS = new Set(['.js', '.mjs', '.css', '.wasm', '.svg', '.json']);
const LF_NORMALIZE_EXTS = new Set(['.sh', '.service']);

const TARGET_SPECS = {
  'windows-x64': {
    os: 'windows',
    arch: 'x86_64',
    archiveExt: 'zip',
    binaryName: 'xcad-server.exe',
    dockerPlatform: null,
  },
  'linux-x64': {
    os: 'linux',
    arch: 'x86_64',
    archiveExt: 'tar.gz',
    binaryName: 'xcad-server',
    dockerPlatform: 'linux/amd64',
  },
  'linux-arm64': {
    os: 'linux',
    arch: 'arm64',
    archiveExt: 'tar.gz',
    binaryName: 'xcad-server',
    dockerPlatform: 'linux/arm64',
  },
};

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

  // 2. web-dist + statics/XCadSDK.js + level-9 .gz sidecars
  const stagedWebDist = path.join(outStageDir, 'web-dist');
  copyDirRecursive(webDistDir, stagedWebDist, { forceLfExts: new Set() });
  const stagedSdk = path.join(stagedWebDist, 'statics', 'XCadSDK.js');
  fs.mkdirSync(path.dirname(stagedSdk), { recursive: true });
  fs.copyFileSync(sdkUmdPath, stagedSdk);
  const precompressedFiles = precompressStaticAssets(stagedWebDist);

  // 3. Open-source fonts, hatch patterns, and license metadata
  const assetsSrc = path.join(repoRoot, 'assets');
  if (fs.existsSync(assetsSrc)) {
    copyDirRecursive(assetsSrc, path.join(outStageDir, 'assets'), { forceLfExts: new Set() });
  }

  // 4. Config templates
  const isLinux = spec.os === 'linux';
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

  // 7. License, deploy guide, and BUILD_INFO.json
  copyFileNormalized(path.join(repoRoot, 'LICENSE'), path.join(outStageDir, 'LICENSE'), isLinux);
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
  console.log(`[package-release] Exporting ${target} (${spec.dockerPlatform}) via docker buildx...`);
  execFileSync(
    'docker',
    [
      'buildx',
      'build',
      '--target',
      'binary-export',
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
    throw new Error(`docker binary-export did not produce ${binPath}`);
  }
  return {
    binaryPath: binPath,
    exportedWebDist: path.join(destDir, 'web-dist'),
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

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--target' && argv[i + 1]) {
      targetArg = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--target=')) {
      targetArg = arg.slice('--target='.length);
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
        'Usage: node scripts/package-release.mjs [--target host|windows-x64|linux-x64|linux-arm64|all] [--require-tag] [--skip-frontend] [--out-dir dist-release]',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return { targetArg, requireTag, skipFrontend, outDir };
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
  for (const required of [
    path.join(webDistDir, 'index.html'),
    path.join(webDistDir, 'assets', 'OFL.txt'),
    sdkUmdPath,
  ]) {
    if (!fs.existsSync(required)) {
      throw new Error(`Missing required frontend build output: ${required}. Run without --skip-frontend.`);
    }
  }

  const outDir = path.resolve(repoRoot, opts.outDir);
  fs.mkdirSync(outDir, { recursive: true });
  const tempWorkDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-release-stage-'));
  const producedArchives = [];

  try {
    let hostTarget = null;
    try {
      hostTarget = resolveHostTarget();
    } catch {
      hostTarget = null;
    }

    for (const target of targets) {
      const spec = TARGET_SPECS[target];
      let binaryPath;
      if (target === hostTarget) {
        binaryPath = buildHostServerBinary(repoRoot, gitCtx.gitSha);
      } else if (spec.os === 'linux') {
        const exported = buildLinuxBinaryViaDocker(repoRoot, target, gitCtx.gitSha, tempWorkDir);
        binaryPath = exported.binaryPath;
      } else {
        throw new Error(
          `Cannot build target "${target}" on host ${process.platform}/${process.arch}. Build windows-x64 on a Windows x64 host.`,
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
