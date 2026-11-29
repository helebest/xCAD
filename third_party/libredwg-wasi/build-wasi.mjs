#!/usr/bin/env node
/**
 * Reproducible WASI build & SHA-256 verification script for third_party/libredwg-wasi.
 *
 * Usage:
 *   node third_party/libredwg-wasi/build-wasi.mjs --verify
 *   node third_party/libredwg-wasi/build-wasi.mjs --build [--wasi-sdk <dir>]
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const WASI_SDK_VERSION = '34.0';
const UPSTREAM_ARCHIVE = 'libredwg-0.15-src.tar.xz';
const UPSTREAM_DIR_NAME = 'libredwg-0.15';
const OUTPUT_WASM_REL = 'bin/libredwg_wasi.wasm';

const baseDir = import.meta.dirname;
const archivePath = path.join(baseDir, UPSTREAM_ARCHIVE);
const outputWasmPath = path.join(baseDir, OUTPUT_WASM_REL);
const shaManifestPath = path.join(baseDir, 'SHA256SUMS');

const LIBREDWG_SOURCES = [
  'dwg.c',
  'common.c',
  'codepages.c',
  'bits.c',
  'mman.c',
  'logging.c',
  'decode.c',
  'decode2.c',
  'decode_r11.c',
  'decode_r2007.c',
  'downconvert.c',
  'reedsolomon.c',
  'print.c',
  'free.c',
  'acds.c',
  'hash.c',
  'dynapi.c',
  'classes.c',
  'dwg_api.c',
  'objects.c',
  'geom.c',
];

function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  hash.update(fs.readFileSync(filePath));
  return hash.digest('hex');
}

function verifyManifest() {
  if (!fs.existsSync(shaManifestPath)) {
    console.error(`[libredwg-wasi] ERROR: missing ${shaManifestPath}`);
    process.exit(1);
  }
  const lines = fs
    .readFileSync(shaManifestPath, 'utf8')
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith('#'));

  if (lines.length < 2) {
    console.error('[libredwg-wasi] ERROR: SHA256SUMS must list both wasm binary and upstream source archive');
    process.exit(1);
  }

  const seen = new Set();
  for (const line of lines) {
    const match = line.match(/^([0-9a-f]{64})\s+\*?(.+)$/i);
    if (!match) {
      console.error(`[libredwg-wasi] ERROR: malformed SHA256SUMS line: ${line}`);
      process.exit(1);
    }
    const expected = match[1].toLowerCase();
    const relPath = match[2].replace(/\\/g, '/');
    const fullPath = path.join(baseDir, relPath);
    if (!fs.existsSync(fullPath)) {
      console.error(`[libredwg-wasi] ERROR: missing file referenced in SHA256SUMS: ${relPath}`);
      process.exit(1);
    }
    const actual = sha256File(fullPath);
    if (actual !== expected) {
      console.error(
        `[libredwg-wasi] ERROR: SHA-256 mismatch for ${relPath}\n  expected: ${expected}\n  actual:   ${actual}`,
      );
      process.exit(1);
    }
    seen.add(relPath);
    console.log(`[libredwg-wasi] OK ${relPath} (${actual})`);
  }

  for (const req of [OUTPUT_WASM_REL, UPSTREAM_ARCHIVE]) {
    if (!seen.has(req)) {
      console.error(`[libredwg-wasi] ERROR: SHA256SUMS is missing required entry ${req}`);
      process.exit(1);
    }
  }
  console.log('[libredwg-wasi] PASS: SHA256SUMS verified.');
}

function resolveWasiSdk(cliArg) {
  const candidates = [
    cliArg,
    process.env.WASI_SDK_PATH,
    process.env.LOCALAPPDATA
      ? path.join(process.env.LOCALAPPDATA, 'xcad-tools', `wasi-sdk-${WASI_SDK_VERSION}-x86_64-windows`)
      : null,
    `/opt/wasi-sdk-${WASI_SDK_VERSION}`,
    '/opt/wasi-sdk',
  ].filter(Boolean);

  for (const dir of candidates) {
    const ext = process.platform === 'win32' ? '.exe' : '';
    const clang = path.join(dir, 'bin', `clang${ext}`);
    if (fs.existsSync(clang)) {
      return { sdkDir: dir, clang };
    }
  }
  console.error(
    `[libredwg-wasi] ERROR: could not locate pinned wasi-sdk-${WASI_SDK_VERSION}. Set WASI_SDK_PATH or pass --wasi-sdk <dir>.`,
  );
  process.exit(1);
}

function resolveSysroot(sdkDir) {
  for (const rel of ['share/wasi-sysroot', 'wasi-sysroot']) {
    const p = path.join(sdkDir, rel);
    if (fs.existsSync(p)) return p;
  }
  console.error(`[libredwg-wasi] ERROR: wasi-sysroot not found under ${sdkDir}`);
  process.exit(1);
}

function buildWasi(cliSdkArg) {
  if (!fs.existsSync(archivePath)) {
    console.error(`[libredwg-wasi] ERROR: missing pinned upstream archive ${archivePath}`);
    process.exit(1);
  }
  const { sdkDir, clang } = resolveWasiSdk(cliSdkArg);
  const sysroot = resolveSysroot(sdkDir);
  const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
  const envPath = process.env.PATH ?? process.env.Path ?? '';
  const env = { ...process.env, PATH: `${cargoBin}${path.delimiter}${envPath}` };

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-libredwg-wasi-'));
  try {
    console.log(`[libredwg-wasi] Extracting ${UPSTREAM_ARCHIVE} into temp build dir...`);
    const localArchive = path.join(tmpRoot, UPSTREAM_ARCHIVE);
    fs.copyFileSync(archivePath, localArchive);
    execFileSync('tar', ['-xf', UPSTREAM_ARCHIVE], { cwd: tmpRoot, stdio: 'inherit', env });
    fs.rmSync(localArchive, { force: true });

    const srcRoot = path.join(tmpRoot, UPSTREAM_DIR_NAME);
    const srcDir = path.join(srcRoot, 'src');
    const incDir = path.join(srcRoot, 'include');
    const objDir = path.join(tmpRoot, 'obj');
    fs.mkdirSync(objDir, { recursive: true });

    // Place deterministic WASI config.h and version.c inside extracted src dir.
    fs.copyFileSync(path.join(baseDir, 'wasi_config.h'), path.join(srcDir, 'config.h'));
    fs.copyFileSync(path.join(baseDir, 'version.c'), path.join(srcDir, 'version.c'));

    const commonFlags = [
      '--target=wasm32-wasip1',
      `--sysroot=${sysroot}`,
      '-O2',
      '-g0',
      '-ffunction-sections',
      '-fdata-sections',
      '-DNDEBUG',
      '-DDISABLE_DXF',
      '-DDISABLE_JSON',
      '-DHAVE_CONFIG_H',
      `-ffile-prefix-map=${tmpRoot}=/build`,
      `-ffile-prefix-map=${baseDir}=/bridge`,
      `-ffile-prefix-map=${sdkDir}=/wasi-sdk`,
      `-I${srcDir}`,
      `-I${incDir}`,
      '-Wno-everything',
    ];

    const objs = [];
    const cFiles = [
      ...LIBREDWG_SOURCES.map((f) => ({ src: path.join(srcDir, f), name: f })),
      { src: path.join(srcDir, 'version.c'), name: 'version.c' },
      { src: path.join(baseDir, 'xcad_dwg_bridge.c'), name: 'xcad_dwg_bridge.c' },
    ];

    for (const entry of cFiles) {
      const objPath = path.join(objDir, `${entry.name}.o`);
      execFileSync(clang, [...commonFlags, '-c', entry.src, '-o', objPath], {
        stdio: 'inherit',
        env,
      });
      objs.push(objPath);
    }

    fs.mkdirSync(path.dirname(outputWasmPath), { recursive: true });
    const rawWasm = path.join(tmpRoot, 'libredwg_wasi.raw.wasm');
    console.log('[libredwg-wasi] Linking wasm32-wasi reactor module...');
    execFileSync(
      clang,
      [
        '--target=wasm32-wasip1',
        `--sysroot=${sysroot}`,
        '-mexec-model=reactor',
        '-Wl,-z,stack-size=1048576',
        '-Wl,--gc-sections',
        '-Wl,--strip-all',
        '-Wl,--export=xcad_alloc',
        '-Wl,--export=xcad_free',
        '-Wl,--export=xcad_parse_dwg',
        ...objs,
        '-lm',
        '-o',
        rawWasm,
      ],
      { stdio: 'inherit', env },
    );

    console.log('[libredwg-wasi] Running wasm-opt -Oz --strip-debug...');
    execFileSync(
      'wasm-opt',
      [
        '-Oz',
        '--strip-debug',
        '--strip-producers',
        '--enable-bulk-memory',
        '--enable-nontrapping-float-to-int',
        '--enable-sign-ext',
        '--enable-mutable-globals',
        rawWasm,
        '-o',
        outputWasmPath,
      ],
      { stdio: 'inherit', env },
    );

    const wasmSha = sha256File(outputWasmPath);
    const srcSha = sha256File(archivePath);
    const manifest = `${wasmSha}  ${OUTPUT_WASM_REL}\n${srcSha}  ${UPSTREAM_ARCHIVE}\n`;
    fs.writeFileSync(shaManifestPath, manifest, 'utf8');

    const stat = fs.statSync(outputWasmPath);
    console.log(
      `[libredwg-wasi] Built ${OUTPUT_WASM_REL}: ${stat.size} bytes (${(stat.size / 1024).toFixed(1)} KiB), sha256=${wasmSha}`,
    );
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

const args = process.argv.slice(2);
if (args.includes('--verify')) {
  verifyManifest();
} else if (args.includes('--build')) {
  const sdkIdx = args.indexOf('--wasi-sdk');
  const sdkArg = sdkIdx >= 0 ? args[sdkIdx + 1] : null;
  buildWasi(sdkArg);
  verifyManifest();
} else {
  console.log('Usage: node build-wasi.mjs --verify | --build [--wasi-sdk <dir>]');
  process.exit(1);
}
