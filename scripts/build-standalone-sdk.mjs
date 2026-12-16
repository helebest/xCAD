/**
 * Builds the single-file, zero-dependency UMD bundle `packages/xcad-sdk/dist/umd/XCadSDK.js`.
 *
 * Pipeline:
 * 1. Base64-encodes `packages/xcad-wasm-worker/pkg/xcad_core_bg.wasm` ONCE (main bundle only).
 * 2. Pre-bundles `packages/xcad-wasm-worker/src/worker.ts` into a minified IIFE string so
 *    the runtime spawns an inline Blob Dedicated Worker with zero external `.worker.js`/`.wasm` URLs.
 * 3. Bundles `packages/xcad-sdk/src/standalone/umd-entry.ts` with esbuild into an idempotent
 *    UMD envelope (`CommonJS` / `AMD` / `globalThis.XCadSDK`) safe for 3+ repeated `<script>` loads.
 * 4. Enforces hard build-time gates:
 *    - Zero `import.meta` references and zero top-level `import`/`export` statements;
 *    - 3x idempotent execution in a single classic JS VM context;
 *    - Raw minified size < 650 KiB (665,600 B) and gzipped size < 220 KiB (225,280 B).
 */
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import zlib from 'node:zlib';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');

export const MAX_RAW_BYTES = 650 * 1024; // 665,600 bytes
export const MAX_GZIP_BYTES = 220 * 1024; // 225,280 bytes

const WASM_PATH = path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'pkg', 'xcad_core_bg.wasm');
const WORKER_ENTRY = path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'src', 'worker.ts');
const UMD_ENTRY = path.join(repoRoot, 'packages', 'xcad-sdk', 'src', 'standalone', 'umd-entry.ts');
const OUT_FILE = path.join(repoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js');

function resolveEsbuild() {
  const candidates = [
    () => {
      const req = createRequire(path.join(repoRoot, 'package.json'));
      return req('esbuild');
    },
    () => {
      const rootReq = createRequire(path.join(repoRoot, 'package.json'));
      const vitestPath = rootReq.resolve('vitest');
      const vitestReq = createRequire(vitestPath);
      const vitePath = vitestReq.resolve('vite');
      const viteReq = createRequire(vitePath);
      return viteReq('esbuild');
    },
    () => {
      const webReq = createRequire(path.join(repoRoot, 'packages', 'xcad-web', 'package.json'));
      const vitePath = webReq.resolve('vite');
      const viteReq = createRequire(vitePath);
      return viteReq('esbuild');
    },
  ];
  let lastErr;
  for (const loader of candidates) {
    try {
      const mod = loader();
      if (mod && typeof mod.build === 'function') {
        return mod;
      }
    } catch (err) {
      lastErr = err;
    }
  }
  throw new Error(
    `[build-standalone-sdk] unable to resolve esbuild from workspace node_modules: ${lastErr?.message ?? 'unknown error'}`,
  );
}

/**
 * Strips `new URL('xcad_core_bg.wasm', import.meta.url)` inside wasm-bindgen's glue JS
 * during standalone UMD/Worker bundling so zero `import.meta` references remain.
 */
function createStripWasmImportMetaPlugin() {
  return {
    name: 'xcad-strip-wasm-import-meta',
    setup(build) {
      build.onLoad({ filter: /xcad_core\.js$/ }, async (args) => {
        const raw = await fs.promises.readFile(args.path, 'utf8');
        const patched = raw.replace(
          /new URL\(\s*['"]xcad_core_bg\.wasm['"]\s*,\s*import\.meta\.url\s*\)/g,
          'undefined',
        );
        return { contents: patched, loader: 'js' };
      });
    },
  };
}

export function wrapIdempotentUmd(iifeBody) {
  return [
    '(function(root,factory){',
    'if(typeof exports==="object"&&typeof module==="object"){module.exports=factory();}',
    'else if(typeof define==="function"&&define.amd){define([],factory);}',
    'else{var sdk=factory();if(root){root.XCadSDK=sdk;}}',
    '})(typeof globalThis!=="undefined"?globalThis:(typeof self!=="undefined"?self:this),function(){',
    iifeBody.trim(),
    'var __m=typeof __XCAD_UMD_MOD__!=="undefined"?__XCAD_UMD_MOD__:undefined;',
    'var __c=__m&&(__m.default||__m.XCadSDK||__m);',
    'if(__c&&typeof __c==="function"&&__m&&__m.SDK_VERSION&&!__c.SDK_VERSION){__c.SDK_VERSION=__m.SDK_VERSION;}',
    'return __c;',
    '});',
  ].join('\n');
}

export function verifyStandaloneUmdBundle(umdCode) {
  if (/\bimport\.meta\b/.test(umdCode)) {
    throw new Error('[build-standalone-sdk] FAIL: residual import.meta reference found in UMD output');
  }

  // Verify classic non-module JS syntax (rejects top-level import/export) and 3x idempotent execution.
  let script;
  try {
    script = new vm.Script(umdCode, { filename: 'XCadSDK.js' });
  } catch (err) {
    throw new Error(`[build-standalone-sdk] FAIL: UMD output is not valid classic JS: ${err.message}`);
  }

  const sandbox = {
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    URL,
    Blob,
    TextEncoder,
    TextDecoder,
    Uint8Array,
    Int32Array,
    Uint32Array,
    Float32Array,
    Float64Array,
    ArrayBuffer,
    DataView,
    Map,
    Set,
    WeakMap,
    Promise,
    Symbol,
    Math,
    Date,
    Error,
    TypeError,
    RangeError,
    Object,
    Array,
    JSON,
    Number,
    String,
    Boolean,
    RegExp,
    atob: globalThis.atob,
    btoa: globalThis.btoa,
    performance: globalThis.performance,
    WebAssembly: globalThis.WebAssembly,
  };
  sandbox.globalThis = sandbox;
  sandbox.self = sandbox;
  sandbox.window = sandbox;
  const ctx = vm.createContext(sandbox);

  for (let round = 1; round <= 3; round += 1) {
    try {
      script.runInContext(ctx);
    } catch (err) {
      throw new Error(
        `[build-standalone-sdk] FAIL: UMD script threw on execution round ${round}/3: ${err.message}`,
      );
    }
    if (typeof sandbox.XCadSDK !== 'function') {
      throw new Error(
        `[build-standalone-sdk] FAIL: globalThis.XCadSDK is "${typeof sandbox.XCadSDK}" after round ${round}/3 (expected function)`,
      );
    }
  }

  // Verify CommonJS export path as well.
  const cjsSandbox = { ...sandbox, module: { exports: {} }, exports: {} };
  cjsSandbox.globalThis = cjsSandbox;
  cjsSandbox.self = cjsSandbox;
  cjsSandbox.window = cjsSandbox;
  delete cjsSandbox.XCadSDK;
  script.runInContext(vm.createContext(cjsSandbox));
  if (typeof cjsSandbox.module.exports !== 'function') {
    throw new Error(
      `[build-standalone-sdk] FAIL: CommonJS module.exports is "${typeof cjsSandbox.module.exports}" (expected function)`,
    );
  }

  const rawBuf = Buffer.from(umdCode, 'utf8');
  const gzBuf = zlib.gzipSync(rawBuf, { level: 9 });
  if (rawBuf.length >= MAX_RAW_BYTES) {
    throw new Error(
      `[build-standalone-sdk] FAIL: raw size ${rawBuf.length} B (${(rawBuf.length / 1024).toFixed(2)} KiB) exceeds ${MAX_RAW_BYTES} B (650 KiB) gate`,
    );
  }
  if (gzBuf.length >= MAX_GZIP_BYTES) {
    throw new Error(
      `[build-standalone-sdk] FAIL: gzip size ${gzBuf.length} B (${(gzBuf.length / 1024).toFixed(2)} KiB) exceeds ${MAX_GZIP_BYTES} B (220 KiB) gate`,
    );
  }
  return { rawBytes: rawBuf.length, gzipBytes: gzBuf.length };
}

export async function buildStandaloneSdk() {
  if (!fs.existsSync(WASM_PATH)) {
    throw new Error(
      `[build-standalone-sdk] missing compiled WASM at ${WASM_PATH}; run "pnpm build:wasm" first`,
    );
  }
  if (!fs.existsSync(WORKER_ENTRY)) {
    throw new Error(`[build-standalone-sdk] missing worker entry at ${WORKER_ENTRY}`);
  }
  if (!fs.existsSync(UMD_ENTRY)) {
    throw new Error(`[build-standalone-sdk] missing UMD entry at ${UMD_ENTRY}`);
  }

  const esbuild = resolveEsbuild();
  const wasmBytes = await fs.promises.readFile(WASM_PATH);
  const wasmBase64 = wasmBytes.toString('base64');
  const stripPlugin = createStripWasmImportMetaPlugin();

  // 1. Pre-bundle Dedicated Worker (WASM is transferred as compiled WebAssembly.Module from main thread).
  const workerResult = await esbuild.build({
    entryPoints: [WORKER_ENTRY],
    bundle: true,
    write: false,
    format: 'iife',
    minify: true,
    target: 'es2020',
    platform: 'browser',
    legalComments: 'none',
    plugins: [stripPlugin],
    define: {
      __XCAD_UMD_STANDALONE__: 'true',
      __XCAD_INLINE_WASM_BASE64__: '""',
      __XCAD_INLINE_WORKER_CODE__: '""',
    },
  });
  const workerCode = workerResult.outputFiles[0].text;
  if (/\bimport\.meta\b/.test(workerCode)) {
    throw new Error('[build-standalone-sdk] FAIL: residual import.meta reference found in worker bundle');
  }

  // 2. Bundle Main Standalone XCadSDK with inlined WASM Base64 + inlined Worker IIFE string.
  const mainResult = await esbuild.build({
    entryPoints: [UMD_ENTRY],
    bundle: true,
    write: false,
    format: 'iife',
    globalName: '__XCAD_UMD_MOD__',
    minify: true,
    target: 'es2020',
    platform: 'browser',
    legalComments: 'none',
    plugins: [stripPlugin],
    define: {
      __XCAD_UMD_STANDALONE__: 'true',
      __XCAD_INLINE_WASM_BASE64__: JSON.stringify(wasmBase64),
      __XCAD_INLINE_WORKER_CODE__: JSON.stringify(workerCode),
    },
  });
  const mainIife = mainResult.outputFiles[0].text;
  const umdCode = wrapIdempotentUmd(mainIife);

  const stats = verifyStandaloneUmdBundle(umdCode);

  await fs.promises.mkdir(path.dirname(OUT_FILE), { recursive: true });
  await fs.promises.writeFile(OUT_FILE, umdCode, 'utf8');

  console.log(
    `[build-standalone-sdk] PASS: ${path.relative(repoRoot, OUT_FILE).replace(/\\/g, '/')} — raw ${(stats.rawBytes / 1024).toFixed(2)} KiB (${stats.rawBytes} B < 650 KiB), gzip ${(stats.gzipBytes / 1024).toFixed(2)} KiB (${stats.gzipBytes} B < 220 KiB), worker ${(Buffer.byteLength(workerCode, 'utf8') / 1024).toFixed(2)} KiB, wasm-b64 ${(Buffer.byteLength(wasmBase64, 'utf8') / 1024).toFixed(2)} KiB`,
  );
  return stats;
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  buildStandaloneSdk().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  });
}
