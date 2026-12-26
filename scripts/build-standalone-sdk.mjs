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
import { readProprietaryCopyrightLine } from './check-licenses.mjs';
import {
  generateSdkLegalNotice,
  scanBufferForForbiddenTokens,
} from './generate-third-party-notices.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');

export const MAX_RAW_BYTES = 650 * 1024; // 665,600 bytes
export const MAX_GZIP_BYTES = 220 * 1024; // 225,280 bytes

const WASM_PATH = path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'pkg', 'xcad_core_bg.wasm');
const WORKER_ENTRY = path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'src', 'worker.ts');
const UMD_ENTRY = path.join(repoRoot, 'packages', 'xcad-sdk', 'src', 'standalone', 'umd-entry.ts');
const OUT_FILE = path.join(repoRoot, 'packages', 'xcad-sdk', 'dist', 'umd', 'XCadSDK.js');
const OUT_LEGAL_FILE = path.join(
  repoRoot,
  'packages',
  'xcad-sdk',
  'dist',
  'umd',
  'XCadSDK.js.LEGAL.txt',
);

export function formatSdkLegalBanner(copyrightLine) {
  return `/*! xCAD SDK | ${copyrightLine} | Third-party notices: XCadSDK.js.LEGAL.txt */\n`;
}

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
 * during standalone UMD/Worker bundling so zero `import.meta` references remain, and
 * minifies inline GLSL/CSS template literals at build time so source stays human-readable.
 */
// Standard immutable Khronos WebGL2 / OpenGL ES 3.0 numeric constants for UMD inlining.
const WEBGL2_SPEC_CONSTANTS = {
  POINTS: 0x0000,
  LINES: 0x0001,
  TRIANGLES: 0x0004,
  TRIANGLE_FAN: 0x0006,
  ZERO: 0x0000,
  ONE: 0x0001,
  SRC_ALPHA: 0x0302,
  ONE_MINUS_SRC_ALPHA: 0x0303,
  NEVER: 0x0200,
  LESS: 0x0201,
  EQUAL: 0x0202,
  LEQUAL: 0x0203,
  GREATER: 0x0204,
  NOTEQUAL: 0x0205,
  GEQUAL: 0x0206,
  ALWAYS: 0x0207,
  KEEP: 0x1e00,
  REPLACE: 0x1e01,
  INCR: 0x1e02,
  DECR: 0x1e03,
  INVERT: 0x150a,
  DEPTH_BUFFER_BIT: 0x0100,
  STENCIL_BUFFER_BIT: 0x0400,
  COLOR_BUFFER_BIT: 0x4000,
  BLEND: 0x0be2,
  DEPTH_TEST: 0x0b71,
  STENCIL_TEST: 0x0b90,
  SCISSOR_TEST: 0x0c11,
  UNPACK_ALIGNMENT: 0x0cf5,
  TEXTURE_2D: 0x0de1,
  TEXTURE_2D_ARRAY: 0x8c1a,
  TEXTURE0: 0x84c0,
  NEAREST: 0x2600,
  LINEAR: 0x2601,
  CLAMP_TO_EDGE: 0x812f,
  TEXTURE_MAG_FILTER: 0x2800,
  TEXTURE_MIN_FILTER: 0x2801,
  TEXTURE_WRAP_S: 0x2802,
  TEXTURE_WRAP_T: 0x2803,
  UNSIGNED_BYTE: 0x1401,
  UNSIGNED_SHORT: 0x1403,
  UNSIGNED_INT: 0x1405,
  FLOAT: 0x1406,
  RED: 0x1903,
  RGBA: 0x1908,
  R8: 0x8229,
  RGBA8: 0x8058,
  DEPTH24_STENCIL8: 0x88f0,
  ARRAY_BUFFER: 0x8892,
  ELEMENT_ARRAY_BUFFER: 0x8893,
  UNIFORM_BUFFER: 0x8a11,
  STATIC_DRAW: 0x88e4,
  DYNAMIC_DRAW: 0x88e8,
  FRAGMENT_SHADER: 0x8b30,
  VERTEX_SHADER: 0x8b31,
  COMPILE_STATUS: 0x8b81,
  LINK_STATUS: 0x8b82,
  FRAMEBUFFER: 0x8d40,
  RENDERBUFFER: 0x8d41,
  READ_FRAMEBUFFER: 0x8ca8,
  DRAW_FRAMEBUFFER: 0x8ca9,
  COLOR_ATTACHMENT0: 0x8ce0,
  DEPTH_STENCIL_ATTACHMENT: 0x821a,
  FRAMEBUFFER_COMPLETE: 0x8cd5,
  MAX_SAMPLES: 0x8d57,
  MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
  MAX_RENDERBUFFER_SIZE: 0x84e8,
  INVALID_INDEX: 0xffffffff,
};

const WEBGL2_CONST_RE = new RegExp(
  `(?<!\\.)\\b(?:this\\.(?:_ctx\\.)?gl|this\\._gl|gl)\\.(${Object.keys(WEBGL2_SPEC_CONSTANTS).join('|')})\\b`,
  'g',
);

const GLSL_INTERNAL_RENAMES = [
  ['isLayerVisible', '_lv'],
  ['drawOrderToNdcZ', '_dz'],
  ['relativeLuminance', '_rl'],
  ['resolveAci7Color', '_ra'],
  ['resolveSceneColor', '_rs'],
  ['DELTA_L_MIN', '_dl'],
];

function stripTsComments(src) {
  return src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/(^|[^:\\])\/\/[^\n]*/g, '$1');
}

function inlineWebgl2Constants(src) {
  return src.replace(WEBGL2_CONST_RE, (_m, name) => String(WEBGL2_SPEC_CONSTANTS[name]));
}

function minifyGlslLiteral(body) {
  const out = [];
  for (const rawLine of body
    .replace(/\/\/[^\n]*/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split('\n')) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    if (trimmed.startsWith('#')) {
      if (out.length && !out[out.length - 1].endsWith('\n')) out.push('\n');
      out.push(`${trimmed}\n`);
    } else {
      out.push(
        trimmed
          .replace(/\s+/g, ' ')
          .replace(/\s*([,;(){}[\]+\-*/%=<>!&|^?:~])\s*/g, '$1'),
      );
    }
  }
  let glsl = out.join('');
  for (const [from, to] of GLSL_INTERNAL_RENAMES) {
    glsl = glsl.replace(new RegExp(`\\b${from}\\b`, 'g'), to);
  }
  return glsl;
}

function minifyCssRuleLine(body) {
  return body
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/\s+/g, ' ')
    .replace(/\s*([{}:;,>~])\s*/g, '$1')
    .replace(/;}/g, '}')
    .replace(/white-space:nowrap/g, 'white-space: nowrap')
    .trim();
}

function prefixSafePrivateMembers(tsSource) {
  const codeNoComments = stripTsComments(tsSource);
  const privateNames = new Set();
  const declRe = /^\s*private\s+(?:(?:readonly|async|static)\s+)*([a-z][A-Za-z0-9_]*)\b/gm;
  for (const m of codeNoComments.matchAll(declRe)) {
    const name = m[1];
    if (
      name &&
      name !== 'constructor' &&
      name !== 'readonly' &&
      name !== 'async' &&
      name !== 'static' &&
      name.length >= 4 &&
      !name.startsWith('_')
    ) {
      privateNames.add(name);
    }
  }
  let out = tsSource;
  for (const name of privateNames) {
    const clean = stripTsComments(out);
    const declMatches =
      clean.match(new RegExp(`^\\s*private\\s+(?:(?:readonly|async|static)\\s+)*${name}\\b`, 'gm'))
        ?.length ?? 0;
    const thisDotMatches = clean.match(new RegExp(`\\bthis\\.${name}\\b`, 'g'))?.length ?? 0;
    const anyDotMatches = clean.match(new RegExp(`\\.${name}\\b`, 'g'))?.length ?? 0;
    // Safe when declared once as `private ... name` and EVERY `.name` access in the file is `this.name`.
    if (declMatches !== 1 || thisDotMatches < 1 || anyDotMatches !== thisDotMatches) {
      continue;
    }
    const declReplace = new RegExp(
      `(^\\s*private\\s+(?:(?:readonly|async|static)\\s+)*)${name}\\b`,
      'gm',
    );
    const thisReplace = new RegExp(`\\bthis\\.${name}\\b`, 'g');
    out = out.replace(declReplace, `$1_p_${name}`).replace(thisReplace, `this._p_${name}`);
  }
  return out;
}

function createStripWasmImportMetaPlugin() {
  return {
    name: 'xcad-strip-wasm-import-meta',
    setup(build) {
      build.onLoad(
        {
          filter:
            /[\\/](?:xcad-sdk|xcad-wasm-worker)[\\/]src[\\/](?:index|worker|search-index|viewer|renderer|gpu-context|glyph-atlas|tile-streamer|standalone-loader|measurement|compare-overlay|camera|ucs-icon|resource-pool|watermark|capture|embed-bridge|markup[\\/](?:manager|ent0-table|params)|collab[\\/]collab-client|standalone[\\/](?:hud|annotation-popovers|annotations-engine|xcad-sdk|tips))\.ts$/,
        },
        async (args) => {
          let raw = await fs.promises.readFile(args.path, 'utf8');
          if (args.path.endsWith(path.join('xcad-wasm-worker', 'src', 'index.ts'))) {
            // Strip Node.js-only `fs`/`import.meta` fallback paths and inflate build-time deflate-raw WASM.
            const decodeCall = 'const bytes = decodeBase64ToBytes(INLINE_WASM_BASE64);';
            if (!raw.includes(decodeCall)) {
              throw new Error(
                '[build-standalone-sdk] FAIL: expected inline WASM decode call not found in xcad-wasm-worker/src/index.ts',
              );
            }
            const inflateHelper = `async function inflateInlineWasm(compressed: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  if (typeof DecompressionStream !== 'undefined') {
    try {
      const ds = new DecompressionStream('deflate');
      const writer = ds.writable.getWriter();
      const writeDone = writer.write(compressed).then(() => writer.close());
      const reader = ds.readable.getReader();
      const chunks: Uint8Array[] = [];
      let total = 0;
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        total += value.byteLength;
      }
      await writeDone;
      const out = new Uint8Array(new ArrayBuffer(total));
      let off = 0;
      for (const c of chunks) {
        out.set(c, off);
        off += c.byteLength;
      }
      return out;
    } catch {
      // Fall through to Node zlib fallback when DecompressionStream('deflate') is unavailable.
    }
  }
  if (typeof process !== 'undefined' && process.versions?.node) {
    const zSpec = 'node:' + 'zlib';
    const z = (await import(/* @vite-ignore */ zSpec)) as { inflateSync: (b: Uint8Array) => Uint8Array };
    const rawBuf = z.inflateSync(compressed);
    const out = new Uint8Array(new ArrayBuffer(rawBuf.byteLength));
    out.set(rawBuf);
    return out;
  }
  throw new Error('DecompressionStream(deflate) is unavailable');
}\n`;
            raw = raw
              .replace(
                /async function resolveNodeWasmBytes[\s\S]*?\n\}\r?\n/,
                `${inflateHelper}async function resolveNodeWasmBytes(): Promise<Uint8Array<ArrayBuffer>> { throw new Error("node"); }\n`,
              )
              .replace(
                decodeCall,
                'const bytes = await inflateInlineWasm(decodeBase64ToBytes(INLINE_WASM_BASE64));',
              )
              .replace(
                /new URL\(['"]\.\.\/pkg\/xcad_core_bg\.wasm['"],\s*import\.meta\.url\)/g,
                'new URL("http://localhost")',
              );
          }
          if (/[\\/](?:renderer|gpu-context|glyph-atlas)\.ts$/.test(args.path)) {
            raw = inlineWebgl2Constants(raw);
          }
          return { contents: prefixSafePrivateMembers(raw), loader: 'ts' };
        },
      );
      build.onLoad({ filter: /xcad_core\.js$/ }, async (args) => {
        const raw = await fs.promises.readFile(args.path, 'utf8');
        const patched = raw
          .replace(
            /new URL\(\s*['"]xcad_core_bg\.wasm['"]\s*,\s*import\.meta\.url\s*\)/g,
            'undefined',
          )
          .replace(
            /if \(Symbol\.dispose\) \w+\.prototype\[Symbol\.dispose\] = \w+\.prototype\.free;/g,
            '',
          )
          .replace(
            /const (\w+Finalization) = \(typeof FinalizationRegistry === 'undefined'\)\s*\?\s*\{ register: \(\) => \{\}, unregister: \(\) => \{\} \}\s*:\s*new FinalizationRegistry\(([^\n]+)\);/g,
            'const $1 = /*#__PURE__*/(() => typeof FinalizationRegistry === "undefined" ? { register() {}, unregister() {} } : new FinalizationRegistry($2))();',
          )
          .replace(
            /async function __wbg_load\(module, imports\) \{[\s\S]*?\n\}\r?\n\r?\nfunction initSync/,
            'async function __wbg_load(module, imports) { const instance = await WebAssembly.instantiate(module, imports); return instance instanceof WebAssembly.Instance ? { instance, module } : instance; }\nfunction initSync',
          )
          .replace(/\bthis\.__wbg_ptr\b/g, 'this._w')
          .replace(/\bwasm\.__wbindgen_add_to_stack_pointer\b/g, '_wsp')
          .replace(/\bwasm\.__wbindgen_export2\b/g, '_wx2')
          .replace(/\bwasm\.__wbindgen_export\b/g, '_wx1')
          .replace(
            'let wasmModule, wasmInstance, wasm;',
            'let wasmModule, wasmInstance, wasm, _wsp, _wx1, _wx2;',
          )
          .replace(
            'wasm = instance.exports;',
            'wasm = instance.exports; _wsp = wasm.__wbindgen_add_to_stack_pointer; _wx1 = wasm.__wbindgen_export; _wx2 = wasm.__wbindgen_export2;',
          );
        return { contents: patched, loader: 'js' };
      });
      build.onLoad({ filter: /[\\/]shaders\.ts$/ }, async (args) => {
        const raw = stripTsComments(await fs.promises.readFile(args.path, 'utf8'));
        const patched = raw.replace(/`([^`]*)`/g, (match, body) => {
          if (body.includes('#version')) {
            return `\`${minifyGlslLiteral(body)}\``;
          }
          if (body.startsWith('${COMMON_HEADER}')) {
            const rest = body.slice('${COMMON_HEADER}'.length);
            return `\`\${COMMON_HEADER}\n${minifyGlslLiteral(rest)}\``;
          }
          return match;
        });
        return { contents: patched, loader: 'ts' };
      });
      build.onLoad({ filter: /[\\/]standalone[\\/]styles\.ts$/ }, async (args) => {
        const raw = await fs.promises.readFile(args.path, 'utf8');
        const rules = [...raw.matchAll(/^\s*`([^`]*)`,\s*$/gm)].map((m) =>
          minifyCssRuleLine(
            m[1].replaceAll('${P}', '.xcad-sdk-stage .xcad-sdk-').replaceAll('${S}', '.xcad-sdk-stage'),
          ),
        );
        if (!rules.length) return { contents: raw, loader: 'ts' };
        const css = rules.join('\n');
        let expr;
        if (!css.includes('$') && !css.includes('~')) {
          expr = `${JSON.stringify(css.replaceAll('.xcad-sdk-stage .xcad-sdk-', '$').replaceAll('.xcad-sdk-stage', '~'))}.replaceAll('$','.xcad-sdk-stage .xcad-sdk-').replaceAll('~','.xcad-sdk-stage')`;
        } else if (!css.includes('$')) {
          expr = `${JSON.stringify(css.replaceAll('.xcad-sdk-stage .xcad-sdk-', '$'))}.replaceAll('$','.xcad-sdk-stage .xcad-sdk-')`;
        } else {
          expr = JSON.stringify(css);
        }
        const patched = raw.replace(
          /export const XCAD_SDK_SCOPED_CSS = \[[\s\S]*?\]\.join\('\\n'\);/,
          () => `export const XCAD_SDK_SCOPED_CSS = ${expr};`,
        );
        return { contents: patched, loader: 'ts' };
      });
      build.onLoad({ filter: /[\\/]standalone[\\/]icons\.ts$/ }, async (args) => {
        const raw = await fs.promises.readFile(args.path, 'utf8');
        const blockMatch = raw.match(/export const REMIX_ICON_PATHS = \{([\s\S]*?)\} as const;/);
        if (!blockMatch) return { contents: raw, loader: 'ts' };
        const names = [];
        const paths = [];
        for (const m of blockMatch[1].matchAll(/^\s*(\w+):\s*("(?:[^"\\]|\\.)+"),\s*$/gm)) {
          names.push(m[1]);
          paths.push(JSON.parse(m[2]));
        }
        if (!names.length) return { contents: raw, loader: 'ts' };
        const replacement = `export const REMIX_ICON_PATHS = (() => { const ks = ${JSON.stringify(names.join('|'))}.split('|'); const vs = ${JSON.stringify(paths.join('|'))}.split('|'); const out: Record<string, string> = {}; for (let i = 0; i < ks.length; i += 1) out[ks[i]!] = vs[i]!; return out as Readonly<Record<string, string>>; })();`;
        const patched = raw
          .replace(/export const REMIX_ICON_PATHS = \{[\s\S]*?\} as const;/, () => replacement)
          .replace(/export type RemixIconName = keyof typeof REMIX_ICON_PATHS;/, () => 'export type RemixIconName = string;');
        return { contents: patched, loader: 'ts' };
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
  const hygiene = scanBufferForForbiddenTokens(rawBuf, 'XCadSDK.js');
  if (!hygiene.ok) {
    throw new Error(
      `[build-standalone-sdk] FAIL: forbidden legacy/trademark token(s) found in XCadSDK.js: ${hygiene.matches.map((m) => `${m.id} (${m.count})`).join(', ')}`,
    );
  }
  const gzBuf6 = zlib.gzipSync(rawBuf, { level: 6 });
  if (rawBuf.length >= MAX_RAW_BYTES) {
    throw new Error(
      `[build-standalone-sdk] FAIL: raw size ${rawBuf.length} B (${(rawBuf.length / 1024).toFixed(2)} KiB) exceeds ${MAX_RAW_BYTES} B (650 KiB) gate`,
    );
  }
  if (gzBuf6.length >= MAX_GZIP_BYTES) {
    throw new Error(
      `[build-standalone-sdk] FAIL: gzip(6) size ${gzBuf6.length} B (${(gzBuf6.length / 1024).toFixed(2)} KiB) exceeds ${MAX_GZIP_BYTES} B (220 KiB) gate`,
    );
  }
  return { rawBytes: rawBuf.length, gzipBytes: gzBuf6.length };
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
  const wasmBase64 = zlib.deflateSync(wasmBytes, { level: 9 }).toString('base64');
  const stripPlugin = createStripWasmImportMetaPlugin();

  // 1. Pre-bundle Dedicated Worker (WASM is transferred as compiled WebAssembly.Module from main thread).
  const workerResult = await esbuild.build({
    entryPoints: [WORKER_ENTRY],
    bundle: true,
    write: false,
    format: 'iife',
    minify: true,
    charset: 'utf8',
    mangleProps: /^_[a-z]/,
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
  const workerCode = workerResult.outputFiles[0].text.trim();
  if (/\bimport\.meta\b/.test(workerCode)) {
    throw new Error('[build-standalone-sdk] FAIL: residual import.meta reference found in worker bundle');
  }

  // 2. Bundle Main Standalone XCadSDK with hoisted WASM Base64 (keeps JS contiguous for gzip's
  //    32 KiB LZ77 sliding window) and unescaped inline Worker IIFE wrapper.
  const WORKER_MARKER = '__XCAD_INLINE_WORKER_CODE_MARKER__';
  const mainResult = await esbuild.build({
    entryPoints: [UMD_ENTRY],
    bundle: true,
    write: false,
    format: 'iife',
    globalName: '__XCAD_UMD_MOD__',
    minify: true,
    charset: 'utf8',
    mangleProps: /^_[a-z]/,
    target: 'es2020',
    platform: 'browser',
    legalComments: 'none',
    alias: {
      'xcad-wasm-worker': path.join(repoRoot, 'packages', 'xcad-wasm-worker', 'src', 'index.ts'),
    },
    plugins: [stripPlugin],
    define: {
      __XCAD_UMD_STANDALONE__: 'true',
      __XCAD_INLINE_WASM_BASE64__: '__XCAD_WASM_B64__',
      __XCAD_INLINE_WORKER_CODE__: JSON.stringify(WORKER_MARKER),
    },
  });
  const markerLiteral = JSON.stringify(WORKER_MARKER);
  if (!mainResult.outputFiles[0].text.includes(markerLiteral)) {
    throw new Error('[build-standalone-sdk] FAIL: inline worker marker missing from main bundle');
  }
  const mainIife =
    `var __XCAD_WASM_B64__=${JSON.stringify(wasmBase64)};\n` +
    mainResult.outputFiles[0].text.replace(
      markerLiteral,
      () => `("("+(function(){${workerCode}})+")()")`,
    );
  const copyrightLine = readProprietaryCopyrightLine(repoRoot);
  const umdCode = formatSdkLegalBanner(copyrightLine) + wrapIdempotentUmd(mainIife);

  const stats = verifyStandaloneUmdBundle(umdCode);

  await fs.promises.mkdir(path.dirname(OUT_FILE), { recursive: true });
  await fs.promises.writeFile(OUT_FILE, umdCode, 'utf8');
  const legalMeta = generateSdkLegalNotice({ repoRoot, outPath: OUT_LEGAL_FILE });

  console.log(
    `[build-standalone-sdk] PASS: ${path.relative(repoRoot, OUT_FILE).replace(/\\/g, '/')} (+ ${path.basename(OUT_LEGAL_FILE)}, ${legalMeta.bytes} B) — raw ${(stats.rawBytes / 1024).toFixed(2)} KiB (${stats.rawBytes} B < 650 KiB), gzip ${(stats.gzipBytes / 1024).toFixed(2)} KiB (${stats.gzipBytes} B < 220 KiB), worker ${(Buffer.byteLength(workerCode, 'utf8') / 1024).toFixed(2)} KiB, wasm-b64 ${(Buffer.byteLength(wasmBase64, 'utf8') / 1024).toFixed(2)} KiB`,
  );
  return { ...stats, legalPath: OUT_LEGAL_FILE, legalBytes: legalMeta.bytes, copyrightLine };
}

const isDirectRun =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isDirectRun) {
  buildStandaloneSdk().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  });
}
