import initWasm, {
  WasmMarkupEngine,
  WasmSnapPackBuilder,
  WasmSnapScene,
  WasmXcfStreamValidator,
  xcad_core_handshake,
  xcad_markup_hit_test,
  xcad_measure_eval,
  xcad_solve_similarity_2pt,
  xcf_compute_raw_checksum_parts,
  xcf_decompress_to_raw,
  xcf_validate_frame,
} from '../pkg/xcad_core.js';
import {
  CompiledSearchIndex,
  simpleCaseFoldScalar,
  simpleCaseFoldString,
} from './search-index.js';
import {
  LAYER_FLAG_ACI7,
  LAYER_FLAG_FROZEN,
  LAYER_FLAG_LOCKED,
  LAYER_FLAG_PLOTTABLE,
  LAYER_FLAG_VISIBLE,
  LAYOUT_FLAG_ACTIVE,
  LAYOUT_FLAG_UCSICON_OFF,
  RAS0_MIME_BMP,
  RAS0_MIME_GIF,
  RAS0_MIME_JPEG,
  RAS0_MIME_PNG,
  SNAP_CHUNK_ARC0,
  SNAP_CHUNK_LIN0,
  SNAP_CHUNK_RNG0,
  SNAP_CHUNK_RNL0,
  SNAP_CHUNK_RNV0,
  SNAP_CHUNK_SEG0,
  SUBFRAME_KIND_LOD0,
  SUBFRAME_KIND_SEARCH_INDEX,
  SUBFRAME_KIND_TILE,
  XCF_ARC0_RECORD_BYTES,
  XCF_CHR0_RECORD_BYTES,
  XCF_DRAW_ORDER_MASK,
  XCF_ENT0_RECORD_BYTES,
  XCF_HEADER_BYTES,
  XCF_IMG0_RECORD_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LAYM_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_ARCHIVE,
  XCF_MODE_PROGRESSIVE_LOD0,
  XCF_MODE_PROGRESSIVE_TILE,
  XCF_MODE_SEARCH_INDEX,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_RAS0_HEADER_BYTES,
  XCF_RNG0_RECORD_BYTES,
  XCF_RNL0_RECORD_BYTES,
  XCF_RNV0_RECORD_BYTES,
  XCF_SEG0_RECORD_BYTES,
  XCF_SRH0_RECORD_BYTES,
  XCF_SUBF_RECORD_BYTES,
  XCF_TIL0_RECORD_BYTES,
  XCF_TRI0_RECORD_BYTES,
  XCF_TXT0_RECORD_BYTES,
  XCF_VPC0_RECORD_BYTES,
  XCF_VPT0_RECORD_BYTES,
  type SceneBackgroundHydrationResult,
  type SearchIndexSummary,
  type TextSearchMatch,
  type TextSearchOptions,
  type WorkerIndexRequest,
  type WorkerIndexResponse,
  type WorkerRequest,
  type WorkerResponse,
  type XcfChunkSlice,
  type XcfHeaderInspection,
  type XcfImageMeta,
  type XcfIndexRange,
  type XcfIndexedPayload,
  type XcfInlineRasterSlice,
  type XcfKnownTag,
  type XcfLayerMeta,
  type XcfLayoutMeta,
  type XcfModeValue,
  type XcfProgressiveArchiveDirectory,
  type XcfRangeTables,
  type XcfSceneHeadMeta,
  type XcfSubframeEntry,
  type XcfSubframeKind,
  type XcfTileMeta,
  type XcfViewportMeta,
} from './xcf-types.js';

export * from './xcf-types.js';
export { CompiledSearchIndex, simpleCaseFoldScalar, simpleCaseFoldString } from './search-index.js';
export {
  WasmMarkupEngine,
  WasmSnapPackBuilder,
  WasmSnapScene,
  xcad_markup_hit_test,
  xcad_measure_eval,
  xcad_solve_similarity_2pt,
};

export interface Similarity2dSolution {
  scale: number;
  rotationRad: number;
  translationWcs: [number, number];
  rteResidual?: [number, number];
}

/**
 * Closed-form `f64` 2-point similarity solver mapping `(b1, b2) -> (a1, a2)` via `xcad-core` WASM.
 * Returns `null` on degenerate or non-finite input pairs (`||delta|| <= 1e-9`).
 */
export function solveSimilarity2Pt(
  a1: readonly [number, number],
  a2: readonly [number, number],
  b1: readonly [number, number],
  b2: readonly [number, number],
  origins?: { originA: readonly [number, number]; originB: readonly [number, number] },
): Similarity2dSolution | null {
  const args = origins
    ? new Float64Array([
        a1[0],
        a1[1],
        a2[0],
        a2[1],
        b1[0],
        b1[1],
        b2[0],
        b2[1],
        origins.originA[0],
        origins.originA[1],
        origins.originB[0],
        origins.originB[1],
      ])
    : new Float64Array([a1[0], a1[1], a2[0], a2[1], b1[0], b1[1], b2[0], b2[1]]);
  const res = xcad_solve_similarity_2pt(args);
  if (res.length < 4) return null;
  const out: Similarity2dSolution = {
    scale: res[0]!,
    rotationRad: res[1]!,
    translationWcs: [res[2]!, res[3]!],
  };
  if (res.length >= 6) {
    out.rteResidual = [res[4]!, res[5]!];
  }
  return out;
}

export const MEASURE_SCENE_OP_RESOLVE_SPACE = 0;
export const MEASURE_SCENE_OP_SPACE_INFO = 1;
export const MEASURE_SCENE_OP_UNPROJECT_RTE = 2;
export const MEASURE_SCENE_OP_POINT_IN_VIEWPORT = 3;
export const MEASURE_SCENE_OP_PICK_RING = 4;

export const MEASURE_EVAL_OP_INSUNITS_TO_MM = 0;
export const MEASURE_EVAL_OP_SOURCE_MM_FOR_SPACE = 1;
export const MEASURE_EVAL_OP_POLYGON_AREA = 2;
export const MEASURE_EVAL_OP_ANGLE_LINES = 3;
export const MEASURE_EVAL_OP_ANGLE_3PT = 4;
export const MEASURE_EVAL_OP_ARC_3PT = 5;

/** Synchronous `$INSUNITS (0..=24)` millimeters-per-unit lookup via compiled `xcad-core` WASM. */
export function xcadInsunitsToMm(
  insunits: number,
  measurement: number,
  sourceOverride: number | null = null,
): number {
  const res = xcad_measure_eval(
    MEASURE_EVAL_OP_INSUNITS_TO_MM,
    new Float64Array([insunits, measurement, sourceOverride === null ? -1 : sourceOverride]),
  );
  return res[0] ?? 1.0;
}

/** Synchronous per-space source millimeters-per-unit lookup via compiled `xcad-core` WASM. */
export function xcadSourceMmForSpace(
  spaceCode: number,
  insunits: number,
  measurement: number,
  sourceOverride: number | null = null,
): number {
  const res = xcad_measure_eval(
    MEASURE_EVAL_OP_SOURCE_MM_FOR_SPACE,
    new Float64Array([
      spaceCode,
      insunits,
      measurement,
      sourceOverride === null ? -1 : sourceOverride,
    ]),
  );
  return res[0] ?? 1.0;
}

/** Default chunk size (256 KiB) for streaming JS ArrayBuffers into WASM without full-frame copy. */
export const DEFAULT_STREAM_CHUNK_BYTES = 256 * 1024;

/** Builds the canonical scene cache key `${docId}:${layoutId}`. */
export function makeSceneKey(docId: string, layoutId: string): string {
  return `${docId}:${layoutId}`;
}

declare const __XCAD_UMD_STANDALONE__: boolean | undefined;
declare const __XCAD_INLINE_WASM_BASE64__: string | undefined;
declare const __XCAD_INLINE_WORKER_CODE__: string | undefined;

const WASM_MODULE_CACHE_KEY = Symbol.for('xcad.sdk.wasmModuleCacheV2');

// Capture compile-time esbuild `define` strings ONCE so large inline payloads are never duplicated in UMD.
const INLINE_WASM_BASE64: string =
  typeof __XCAD_INLINE_WASM_BASE64__ === 'string' ? __XCAD_INLINE_WASM_BASE64__ : '';
const INLINE_WORKER_CODE: string =
  typeof __XCAD_INLINE_WORKER_CODE__ === 'string' ? __XCAD_INLINE_WORKER_CODE__ : '';

let initPromise: Promise<void> | null = null;
let wasmLinearMemory: WebAssembly.Memory | null = null;
let localCachedWasmModule: WebAssembly.Module | null = null;
let localWasmCacheFingerprint: string | null = null;

function fnv1a32Hex(input: string | Uint8Array): string {
  let h = 0x811c9dc5;
  if (typeof input === 'string') {
    for (let i = 0; i < input.length; i += 1) {
      h ^= input.charCodeAt(i) & 0xff;
      h = Math.imul(h, 0x01000193) >>> 0;
    }
  } else {
    for (let i = 0; i < input.byteLength; i += 1) {
      h ^= input[i]!;
      h = Math.imul(h, 0x01000193) >>> 0;
    }
  }
  return h.toString(16).padStart(8, '0');
}

function getInlineWasmFingerprint(): string | null {
  if (INLINE_WASM_BASE64.length > 0) {
    if (!localWasmCacheFingerprint) {
      localWasmCacheFingerprint = `inline:${INLINE_WASM_BASE64.length}:${fnv1a32Hex(INLINE_WASM_BASE64)}`;
    }
    return localWasmCacheFingerprint;
  }
  return localWasmCacheFingerprint;
}

function getGlobalWasmCacheMap(): Map<string, WebAssembly.Module> {
  const g = globalThis as Record<symbol, unknown>;
  let map = g[WASM_MODULE_CACHE_KEY];
  if (!(map instanceof Map)) {
    map = new Map<string, WebAssembly.Module>();
    g[WASM_MODULE_CACHE_KEY] = map;
  }
  return map as Map<string, WebAssembly.Module>;
}

function decodeBase64ToBytes(base64: string): Uint8Array<ArrayBuffer> {
  if (typeof atob === 'function') {
    const bin = atob(base64);
    const out = new Uint8Array(new ArrayBuffer(bin.length));
    for (let i = 0; i < bin.length; i += 1) {
      out[i] = bin.charCodeAt(i);
    }
    return out;
  }
  const buf = Buffer.from(base64, 'base64');
  const out = new Uint8Array(new ArrayBuffer(buf.byteLength));
  out.set(buf);
  return out;
}

/** Returns the fingerprint-scoped cached `WebAssembly.Module` shared across repeated loads of the same SDK bundle and Workers. */
export function getCachedWasmModule(): WebAssembly.Module | null {
  if (localCachedWasmModule) return localCachedWasmModule;
  const fp = getInlineWasmFingerprint();
  if (!fp) return null;
  const existing = getGlobalWasmCacheMap().get(fp);
  if (existing && typeof WebAssembly !== 'undefined' && existing instanceof WebAssembly.Module) {
    localCachedWasmModule = existing;
    return existing;
  }
  return null;
}

function setCachedWasmModule(mod: WebAssembly.Module, fingerprint?: string): void {
  localCachedWasmModule = mod;
  const fp = fingerprint ?? getInlineWasmFingerprint();
  if (fp) {
    localWasmCacheFingerprint = fp;
    getGlobalWasmCacheMap().set(fp, mod);
  }
}

/**
 * Initializes `xcad-core` directly from a pre-compiled `WebAssembly.Module` (received via
 * Structured Clone inside a Dedicated Blob Worker or reused from module cache) with zero
 * Base64 decode and zero WASM JIT recompilation.
 */
export async function initCoreFromWasmModule(module: WebAssembly.Module): Promise<void> {
  setCachedWasmModule(module);
  if (!initPromise) {
    initPromise = (async () => {
      const output = await initWasm({ module_or_path: module });
      wasmLinearMemory = output.memory;
    })();
  }
  return initPromise;
}

function isNodeRuntime(): boolean {
  return (
    typeof process !== 'undefined' &&
    typeof process.versions === 'object' &&
    process.versions !== null &&
    typeof process.versions.node === 'string'
  );
}

async function resolveNodeWasmBytes(wasmUrl: URL): Promise<Uint8Array<ArrayBuffer>> {
  const fsSpecifier = 'node:fs/promises';
  const fsSyncSpecifier = 'node:fs';
  const pathSpecifier = 'node:path';
  const urlSpecifier = 'node:url';

  const { readFile } = (await import(/* @vite-ignore */ fsSpecifier)) as typeof import('node:fs/promises');
  const { existsSync } = (await import(/* @vite-ignore */ fsSyncSpecifier)) as typeof import('node:fs');
  const pathMod = (await import(/* @vite-ignore */ pathSpecifier)) as typeof import('node:path');
  const { fileURLToPath } = (await import(/* @vite-ignore */ urlSpecifier)) as typeof import('node:url');

  const candidates: string[] = [];
  if (wasmUrl.protocol === 'file:') {
    candidates.push(fileURLToPath(wasmUrl));
  }
  if (wasmUrl.pathname.startsWith('/@fs/')) {
    let fsPath = decodeURIComponent(wasmUrl.pathname.slice('/@fs'.length));
    if (/^\/[A-Za-z]:\//.test(fsPath)) {
      fsPath = fsPath.slice(1);
    }
    candidates.push(fsPath);
  }
  if (typeof import.meta.dirname === 'string') {
    candidates.push(pathMod.resolve(import.meta.dirname, '../pkg/xcad_core_bg.wasm'));
  }
  candidates.push(
    pathMod.resolve(process.cwd(), 'packages/xcad-wasm-worker/pkg/xcad_core_bg.wasm'),
    pathMod.resolve(process.cwd(), '../xcad-wasm-worker/pkg/xcad_core_bg.wasm'),
  );

  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      const raw = await readFile(candidate);
      const copy = new Uint8Array(new ArrayBuffer(raw.byteLength));
      copy.set(raw);
      return copy;
    }
  }
  throw new Error(`Unable to locate xcad_core_bg.wasm from ${wasmUrl.href}`);
}

/**
 * Initializes the compiled `xcad-core` WebAssembly module once across both
 * browser/Worker (`__XCAD_INLINE_WASM_BASE64__`, `WebAssembly.Module` cache, or URL fetch)
 * and Node.js (`fs/promises` readFile) runtimes.
 */
export async function ensureCoreInitialized(): Promise<void> {
  if (!initPromise) {
    initPromise = (async () => {
      const cached = getCachedWasmModule();
      if (cached) {
        const output = await initWasm({ module_or_path: cached });
        wasmLinearMemory = output.memory;
        return;
      }

      if (INLINE_WASM_BASE64.length > 0) {
        const fp = getInlineWasmFingerprint()!;
        const bytes = decodeBase64ToBytes(INLINE_WASM_BASE64);
        const compiled = await WebAssembly.compile(bytes);
        setCachedWasmModule(compiled, fp);
        const output = await initWasm({ module_or_path: compiled });
        wasmLinearMemory = output.memory;
        return;
      }

      if (typeof __XCAD_UMD_STANDALONE__ === 'undefined' || !__XCAD_UMD_STANDALONE__) {
        const wasmUrl = new URL('../pkg/xcad_core_bg.wasm', import.meta.url);
        if (isNodeRuntime()) {
          const bytes = await resolveNodeWasmBytes(wasmUrl);
          const fp = `raw:${bytes.byteLength}:${fnv1a32Hex(bytes)}`;
          const fromGlobal = getGlobalWasmCacheMap().get(fp);
          const compiled = fromGlobal ?? (await WebAssembly.compile(bytes));
          setCachedWasmModule(compiled, fp);
          const output = await initWasm({ module_or_path: compiled });
          wasmLinearMemory = output.memory;
          return;
        }
        const resp = await fetch(wasmUrl);
        if (!resp.ok) {
          throw new Error(`Failed to fetch xcad_core_bg.wasm: HTTP ${resp.status}`);
        }
        const bytes = new Uint8Array(await resp.arrayBuffer());
        const fp = `raw:${bytes.byteLength}:${fnv1a32Hex(bytes)}`;
        const fromGlobal = getGlobalWasmCacheMap().get(fp);
        const compiled = fromGlobal ?? (await WebAssembly.compile(bytes));
        setCachedWasmModule(compiled, fp);
        const output = await initWasm({ module_or_path: compiled });
        wasmLinearMemory = output.memory;
        return;
      }

      throw new Error('WASM module is not initialized (missing inline WASM or pre-compiled module)');
    })();
  }
  return initPromise;
}

/**
 * Returns the active `WebAssembly.Memory.buffer` reference (for invariant checks ensuring
 * it is never passed as a `Transferable`).
 */
export function getWasmMemoryBuffer(): ArrayBuffer | null {
  return wasmLinearMemory ? wasmLinearMemory.buffer : null;
}

/**
 * Executes the real `xcad-core` WASM handshake and returns `"XCF1:v1"`.
 */
export async function getCoreHandshake(): Promise<string> {
  await ensureCoreInitialized();
  return xcad_core_handshake();
}

/**
 * Validates an XCF v1 binary frame using `xcad-core` WASM.
 */
export async function validateXcfFrame(bytes: Uint8Array): Promise<boolean> {
  await ensureCoreInitialized();
  return xcf_validate_frame(bytes);
}

/**
 * Computes the canonical streaming XXH3-64 checksum (`[lo32, hi32]`) for a 32-byte header
 * and raw chunk stream via `xcad-core` WASM.
 */
export async function computeXcfRawChecksumParts(
  header32: Uint8Array,
  rawChunks: Uint8Array,
): Promise<[number, number]> {
  await ensureCoreInitialized();
  const parts = xcf_compute_raw_checksum_parts(header32, rawChunks);
  return [parts[0] ?? 0, parts[1] ?? 0];
}

function tagU32ToString(tagU32: number): string {
  return String.fromCharCode(
    tagU32 & 0xff,
    (tagU32 >>> 8) & 0xff,
    (tagU32 >>> 16) & 0xff,
    (tagU32 >>> 24) & 0xff,
  );
}

function formatU64Hex(lo: number, hi: number): string {
  return `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
}

function originF64ToBits(origin: readonly [number, number]): [number, number, number, number] {
  const scratch = new ArrayBuffer(16);
  const dv = new DataView(scratch);
  dv.setFloat64(0, origin[0], true);
  dv.setFloat64(8, origin[1], true);
  return [
    dv.getUint32(0, true),
    dv.getUint32(4, true),
    dv.getUint32(8, true),
    dv.getUint32(12, true),
  ];
}

function originBitsEqual(
  a: readonly [number, number, number, number],
  b: readonly [number, number, number, number],
): boolean {
  return a[0] === b[0] && a[1] === b[1] && a[2] === b[2] && a[3] === b[3];
}

const KNOWN_TAGS = new Set<XcfKnownTag>([
  'HEAD',
  'STR0',
  'LAY0',
  'LYR0',
  'VPT0',
  'VPC0',
  'LIN0',
  'TRI0',
  'TXT0',
  'ENT0',
  'SRH0',
  'CHR0',
  'IMG0',
  'TIL0',
  'ARC0',
  'SEG0',
  'RNG0',
  'RNL0',
  'RNV0',
  'LAYM',
  'RAS0',
  'SUBF',
  'BLOB',
]);

function toUint8View(input: ArrayBuffer | Uint8Array): Uint8Array {
  return input instanceof Uint8Array ? input : new Uint8Array(input);
}

/**
 * Inspects the fixed 32-byte `XCF1` header (and optional 8-byte `TAG_SUBF` chunk header at
 * offset `32` when `mode === XCF_MODE_PROGRESSIVE_ARCHIVE`) from a full or partial prefix buffer.
 */
export function inspectXcfHeader(slice: ArrayBuffer | Uint8Array): XcfHeaderInspection {
  const bytes = toUint8View(slice);
  if (bytes.byteLength < XCF_HEADER_BYTES) {
    throw new Error(`Truncated XCF header (${bytes.byteLength} < ${XCF_HEADER_BYTES})`);
  }
  if (
    bytes[0] !== 0x58 ||
    bytes[1] !== 0x43 ||
    bytes[2] !== 0x46 ||
    bytes[3] !== 0x31
  ) {
    throw new Error('Invalid XCF magic (expected XCF1)');
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const version = view.getUint16(4, true);
  if (version !== 1) {
    throw new Error(`Unsupported XCF protocol version: ${version}`);
  }
  const modeFlags = view.getUint16(6, true);
  if ((modeFlags & 0xff00) !== 0) {
    throw new Error(`Invalid XCF mode_flags reserved bits: 0x${modeFlags.toString(16)}`);
  }
  const modeBits = modeFlags & 0x0f;
  const compression = (modeFlags >>> 4) & 0x0f;
  if (
    modeBits !== XCF_MODE_COMPACT &&
    modeBits !== XCF_MODE_PROGRESSIVE_LOD0 &&
    modeBits !== XCF_MODE_PROGRESSIVE_TILE &&
    modeBits !== XCF_MODE_SEARCH_INDEX &&
    modeBits !== XCF_MODE_PROGRESSIVE_ARCHIVE
  ) {
    throw new Error(`Unsupported XCF stream mode: ${modeBits}`);
  }
  const chunkCount = view.getUint32(8, true);
  const rawByteLen = view.getUint32(12, true);
  const checksumXxh3Hex = formatU64Hex(view.getUint32(16, true), view.getUint32(20, true));

  const out: XcfHeaderInspection = {
    version,
    mode: modeBits as XcfModeValue,
    compression,
    chunkCount,
    rawByteLen,
    checksumXxh3Hex,
  };

  if (modeBits === XCF_MODE_PROGRESSIVE_ARCHIVE && bytes.byteLength >= XCF_HEADER_BYTES + 8) {
    const tag = String.fromCharCode(bytes[32]!, bytes[33]!, bytes[34]!, bytes[35]!);
    if (tag !== 'SUBF') {
      throw new Error(`Expected TAG_SUBF at offset 32 in ProgressiveArchive, got '${tag}'`);
    }
    const subfPayloadLen = view.getUint32(36, true);
    out.subfPayloadLen = subfPayloadLen;
    out.subfRequiredBytes = XCF_HEADER_BYTES + 8 + subfPayloadLen;
  }

  return out;
}

/**
 * Parses the `TAG_SUBF` subframe directory of a `ProgressiveArchive` (`mode = 4`, `Raw(0)`)
 * container directly from a partial prefix slice (`>= 40 + subfPayloadLen` bytes) or full file.
 */
export function parseProgressiveArchiveDirectory(
  headerSlice: ArrayBuffer | Uint8Array,
): XcfProgressiveArchiveDirectory {
  const bytes = toUint8View(headerSlice);
  const info = inspectXcfHeader(bytes);
  if (info.mode !== XCF_MODE_PROGRESSIVE_ARCHIVE) {
    throw new Error(
      `Expected ProgressiveArchive(4) frame for SUBF directory, got mode ${info.mode}`,
    );
  }
  if (info.compression !== 0) {
    throw new Error(
      `ProgressiveArchive outer container must be Raw(0), got compression ${info.compression}`,
    );
  }
  if (bytes.byteLength < XCF_HEADER_BYTES + 8 || info.subfPayloadLen === undefined) {
    throw new Error(
      `Truncated SUBF chunk header: need at least ${XCF_HEADER_BYTES + 8} bytes, got ${bytes.byteLength}`,
    );
  }
  const subfPayloadLen = info.subfPayloadLen;
  if (subfPayloadLen % XCF_SUBF_RECORD_BYTES !== 0) {
    throw new Error(
      `Invalid SUBF payload length ${subfPayloadLen}: not a multiple of ${XCF_SUBF_RECORD_BYTES}`,
    );
  }
  const requiredBytes = XCF_HEADER_BYTES + 8 + subfPayloadLen;
  if (bytes.byteLength < requiredBytes) {
    throw new Error(
      `Truncated SUBF directory: need ${requiredBytes} bytes, got ${bytes.byteLength}`,
    );
  }

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const count = subfPayloadLen / XCF_SUBF_RECORD_BYTES;
  const subframes: XcfSubframeEntry[] = new Array(count);
  let lod0: XcfSubframeEntry | null = null;
  const tiles: XcfSubframeEntry[] = [];
  let searchIndex: XcfSubframeEntry | null = null;

  for (let i = 0; i < count; i += 1) {
    const o = XCF_HEADER_BYTES + 8 + i * XCF_SUBF_RECORD_BYTES;
    const offsetLo = view.getUint32(o, true);
    const offsetHi = view.getUint32(o + 4, true);
    const fileOffset = offsetHi * 0x1_0000_0000 + offsetLo;
    const byteLen = view.getUint32(o + 8, true);
    const rawLen = view.getUint32(o + 12, true);
    const etagLo = view.getUint32(o + 16, true);
    const etagHi = view.getUint32(o + 20, true);
    const bboxRte: [number, number, number, number] = [
      view.getFloat32(o + 24, true),
      view.getFloat32(o + 28, true),
      view.getFloat32(o + 32, true),
      view.getFloat32(o + 36, true),
    ];
    const hilbertCode = view.getUint32(o + 40, true);
    const tileId = view.getUint16(o + 44, true);
    const kindRaw = bytes[o + 46]!;
    const flags = bytes[o + 47]!;

    if (
      kindRaw !== SUBFRAME_KIND_LOD0 &&
      kindRaw !== SUBFRAME_KIND_TILE &&
      kindRaw !== SUBFRAME_KIND_SEARCH_INDEX
    ) {
      throw new Error(`Unknown SUBF subframe_kind ${kindRaw} at index ${i}`);
    }

    const entry: XcfSubframeEntry = {
      fileOffset,
      byteLen,
      rawLen,
      etagXxh3Hex: formatU64Hex(etagLo, etagHi),
      bboxRte,
      hilbertCode,
      tileId,
      subframeKind: kindRaw as XcfSubframeKind,
      flags,
    };
    subframes[i] = entry;
    if (entry.subframeKind === SUBFRAME_KIND_LOD0) {
      if (!lod0) lod0 = entry;
    } else if (entry.subframeKind === SUBFRAME_KIND_TILE) {
      tiles.push(entry);
    } else if (entry.subframeKind === SUBFRAME_KIND_SEARCH_INDEX) {
      if (!searchIndex) searchIndex = entry;
    }
  }

  return {
    version: info.version,
    chunkCount: info.chunkCount,
    rawByteLen: info.rawByteLen,
    checksumXxh3Hex: info.checksumXxh3Hex,
    subfByteOffset: XCF_HEADER_BYTES + 8,
    subfPayloadLen,
    subframes,
    lod0,
    tiles,
    searchIndex,
  };
}

function isKnownTag(tag: string): tag is XcfKnownTag {
  return KNOWN_TAGS.has(tag as XcfKnownTag);
}

function unpackFlatIndex(flat: Uint32Array): {
  chunks: XcfChunkSlice[];
  chunkMap: Partial<Record<XcfKnownTag, XcfChunkSlice>>;
  chunksByTag: Partial<Record<XcfKnownTag, XcfChunkSlice[]>>;
  ranges: XcfRangeTables;
} {
  if (flat.length < 7) {
    throw new Error('WASM XCF stream index payload is truncated');
  }
  const chunkCount = flat[0]!;
  const lineLyrN = flat[1]!;
  const lineVpN = flat[2]!;
  const triLyrN = flat[3]!;
  const triVpN = flat[4]!;
  const textLyrN = flat[5]!;
  const textVpN = flat[6]!;

  let cursor = 7;
  const chunks: XcfChunkSlice[] = [];
  const chunkMap: Partial<Record<XcfKnownTag, XcfChunkSlice>> = {};
  const chunksByTag: Partial<Record<XcfKnownTag, XcfChunkSlice[]>> = {};

  for (let i = 0; i < chunkCount; i += 1) {
    const tag = tagU32ToString(flat[cursor]!);
    const byteOffset = flat[cursor + 1]!;
    const byteLength = flat[cursor + 2]!;
    cursor += 3;
    const entry: XcfChunkSlice = { tag, byteOffset, byteLength };
    chunks.push(entry);
    if (isKnownTag(tag)) {
      if (!chunkMap[tag]) {
        chunkMap[tag] = entry;
      }
      const list = chunksByTag[tag];
      if (list) {
        list.push(entry);
      } else {
        chunksByTag[tag] = [entry];
      }
    }
  }

  const readRanges = (count: number): XcfIndexRange[] => {
    const arr: XcfIndexRange[] = new Array(count);
    for (let i = 0; i < count; i += 1) {
      arr[i] = {
        key: flat[cursor]!,
        start: flat[cursor + 1]!,
        count: flat[cursor + 2]!,
      };
      cursor += 3;
    }
    return arr;
  };

  const ranges: XcfRangeTables = {
    lineLayerRanges: readRanges(lineLyrN),
    lineViewportRanges: readRanges(lineVpN),
    triLayerRanges: readRanges(triLyrN),
    triViewportRanges: readRanges(triVpN),
    textLayerRanges: readRanges(textLyrN),
    textViewportRanges: readRanges(textVpN),
  };

  return { chunks, chunkMap, chunksByTag, ranges };
}

const utf8Decoder = new TextDecoder('utf-8', { fatal: true });

function readPoolString(strPool: Uint8Array, off: number, len: number): string {
  if (off + len > strPool.byteLength) {
    throw new Error(`Invalid STR0 slice (${off}..${off + len} > ${strPool.byteLength})`);
  }
  return utf8Decoder.decode(strPool.subarray(off, off + len));
}

function formatHandleUpperHex(lo: number, hi: number): string {
  const val = (BigInt(hi >>> 0) << 32n) | BigInt(lo >>> 0);
  return val.toString(16).toUpperCase();
}

function ras0MimeKindToString(mimeKind: number): string {
  switch (mimeKind) {
    case RAS0_MIME_PNG:
      return 'image/png';
    case RAS0_MIME_JPEG:
      return 'image/jpeg';
    case RAS0_MIME_BMP:
      return 'image/bmp';
    case RAS0_MIME_GIF:
      return 'image/gif';
    default:
      return 'application/octet-stream';
  }
}

function align8(n: number): number {
  return (n + 7) & ~7;
}

/**
 * Parses 8-byte aligned inline raster image entries from one or more `TAG_RAS0` chunk slices.
 */
export function parseInlineRasters(
  view: DataView,
  rawBuffer: ArrayBuffer,
  slices: readonly XcfChunkSlice[] | undefined,
): XcfInlineRasterSlice[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfInlineRasterSlice[] = [];
  for (const slice of slices) {
    const sliceEnd = slice.byteOffset + slice.byteLength;
    let cursor = slice.byteOffset;
    while (cursor + XCF_RAS0_HEADER_BYTES <= sliceEnd) {
      const hashLo = view.getUint32(cursor, true);
      const hashHi = view.getUint32(cursor + 4, true);
      const byteLength = view.getUint32(cursor + 8, true);
      const mimeKind = view.getUint8(cursor + 12);
      const flags = view.getUint8(cursor + 13);
      const imgOffset = cursor + XCF_RAS0_HEADER_BYTES;
      if (imgOffset + byteLength > sliceEnd) {
        throw new Error(
          `Truncated RAS0 entry payload (${imgOffset + byteLength} > ${sliceEnd})`,
        );
      }
      out.push({
        assetHashHex: formatU64Hex(hashLo, hashHi),
        mimeType: ras0MimeKindToString(mimeKind),
        mimeKind,
        flags,
        byteOffset: imgOffset,
        byteLength,
        bytes: new Uint8Array(rawBuffer, imgOffset, byteLength),
      });
      const step = align8(XCF_RAS0_HEADER_BYTES + byteLength);
      if (step <= 0) break;
      cursor += step;
    }
  }
  return out;
}

function parseHeadMeta(
  view: DataView,
  slice: XcfChunkSlice,
): { head: XcfSceneHeadMeta; originF64Bits: [number, number, number, number] } {
  const o = slice.byteOffset;
  const originF64Bits: [number, number, number, number] = [
    view.getUint32(o + 32, true),
    view.getUint32(o + 36, true),
    view.getUint32(o + 40, true),
    view.getUint32(o + 44, true),
  ];
  const encoderVersionRaw = view.getUint16(o + 58, true);
  return {
    originF64Bits,
    head: {
      wcsExtents: [
        view.getFloat64(o, true),
        view.getFloat64(o + 8, true),
        view.getFloat64(o + 16, true),
        view.getFloat64(o + 24, true),
      ],
      originF64: [view.getFloat64(o + 32, true), view.getFloat64(o + 40, true)],
      ltscale: view.getFloat32(o + 48, true),
      insUnits: view.getUint16(o + 52, true),
      measurement: view.getUint8(o + 54),
      layoutKind: view.getUint8(o + 55),
      psltscale: view.getUint8(o + 56),
      bgHint: view.getUint8(o + 57),
      ...(encoderVersionRaw > 0 ? { encoderVersion: encoderVersionRaw } : {}),
    },
  };
}

function parseLayoutsMeta(
  view: DataView,
  slices: readonly XcfChunkSlice[] | undefined,
  strPool: Uint8Array,
  laymSlices?: readonly XcfChunkSlice[] | undefined,
): XcfLayoutMeta[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfLayoutMeta[] = [];
  for (const slice of slices) {
    const count = Math.floor(slice.byteLength / XCF_LAY0_RECORD_BYTES);
    for (let i = 0; i < count; i += 1) {
      const o = slice.byteOffset + i * XCF_LAY0_RECORD_BYTES;
      const nameOff = view.getUint32(o + 32, true);
      const nameLen = view.getUint32(o + 36, true);
      const flags = view.getUint8(o + 47);
      out.push({
        extentsF64: [
          view.getFloat64(o, true),
          view.getFloat64(o + 8, true),
          view.getFloat64(o + 16, true),
          view.getFloat64(o + 24, true),
        ],
        name: readPoolString(strPool, nameOff, nameLen),
        primCount: view.getUint32(o + 40, true),
        layoutId: view.getUint16(o + 44, true),
        isPaper: view.getUint8(o + 46) !== 0,
        flags,
        ucsIconOff: (flags & LAYOUT_FLAG_UCSICON_OFF) !== 0,
        isActive: (flags & LAYOUT_FLAG_ACTIVE) !== 0,
      });
    }
  }

  if (laymSlices && laymSlices.length > 0) {
    let idx = 0;
    for (const slice of laymSlices) {
      const count = Math.floor(slice.byteLength / XCF_LAYM_RECORD_BYTES);
      for (let i = 0; i < count && idx < out.length; i += 1, idx += 1) {
        const o = slice.byteOffset + i * XCF_LAYM_RECORD_BYTES;
        const handleLo = view.getUint32(o, true);
        const handleHi = view.getUint32(o + 4, true);
        const globalNameOff = view.getUint32(o + 8, true);
        const globalNameLen = view.getUint32(o + 12, true);
        const target = out[idx]!;
        target.handleHex = formatHandleUpperHex(handleLo, handleHi);
        target.globalName = readPoolString(strPool, globalNameOff, globalNameLen);
      }
    }
  }

  return out;
}

function parseLayersMeta(
  view: DataView,
  slices: readonly XcfChunkSlice[] | undefined,
  strPool: Uint8Array,
): XcfLayerMeta[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfLayerMeta[] = [];
  for (const slice of slices) {
    const count = Math.floor(slice.byteLength / XCF_LYR0_RECORD_BYTES);
    for (let i = 0; i < count; i += 1) {
      const o = slice.byteOffset + i * XCF_LYR0_RECORD_BYTES;
      const nameOff = view.getUint32(o, true);
      const nameLen = view.getUint32(o + 4, true);
      const primCount = view.getUint32(o + 8, true);
      const r = view.getUint8(o + 12);
      const g = view.getUint8(o + 13);
      const b = view.getUint8(o + 14);
      const a = view.getUint8(o + 15);
      const layerId = view.getUint16(o + 16, true);
      const flags = view.getUint16(o + 18, true);
      const defaultLwt01mm = view.getUint8(o + 20);
      const aciIndex = view.getUint8(o + 21);
      out.push({
        layerId,
        name: readPoolString(strPool, nameOff, nameLen),
        primCount,
        rgba: [r, g, b, a],
        flags,
        visible: (flags & LAYER_FLAG_VISIBLE) !== 0,
        frozen: (flags & LAYER_FLAG_FROZEN) !== 0,
        locked: (flags & LAYER_FLAG_LOCKED) !== 0,
        plottable: (flags & LAYER_FLAG_PLOTTABLE) !== 0,
        isAci7: (flags & LAYER_FLAG_ACI7) !== 0,
        defaultLwt01mm,
        aciIndex,
      });
    }
  }
  return out;
}

function parseViewportsMeta(
  view: DataView,
  slices: readonly XcfChunkSlice[] | undefined,
): XcfViewportMeta[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfViewportMeta[] = [];
  for (const slice of slices) {
    const count = Math.floor(slice.byteLength / XCF_VPT0_RECORD_BYTES);
    for (let i = 0; i < count; i += 1) {
      const o = slice.byteOffset + i * XCF_VPT0_RECORD_BYTES;
      out.push({
        modelTargetF64: [
          view.getFloat64(o, true),
          view.getFloat64(o + 8, true),
          view.getFloat64(o + 16, true),
        ],
        viewDirF64: [
          view.getFloat64(o + 24, true),
          view.getFloat64(o + 32, true),
          view.getFloat64(o + 40, true),
        ],
        viewCenterDcs: [view.getFloat64(o + 48, true), view.getFloat64(o + 56, true)],
        viewTwistRad: view.getFloat64(o + 64, true),
        scaleF64: view.getFloat64(o + 72, true),
        paperCenterRte: [view.getFloat32(o + 80, true), view.getFloat32(o + 84, true)],
        paperSize: [view.getFloat32(o + 88, true), view.getFloat32(o + 92, true)],
        clipVertStart: view.getUint32(o + 96, true),
        clipVertCount: view.getUint32(o + 100, true),
        viewportId: view.getUint8(o + 104),
        flags: view.getUint8(o + 105),
      });
    }
  }
  return out;
}

function parseTilesMeta(
  view: DataView,
  slices: readonly XcfChunkSlice[] | undefined,
): XcfTileMeta[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfTileMeta[] = [];
  for (const slice of slices) {
    const count = Math.floor(slice.byteLength / XCF_TIL0_RECORD_BYTES);
    for (let i = 0; i < count; i += 1) {
      const o = slice.byteOffset + i * XCF_TIL0_RECORD_BYTES;
      const etagLo = view.getUint32(o + 32, true);
      const etagHi = view.getUint32(o + 36, true);
      out.push({
        bboxRte: [
          view.getFloat32(o, true),
          view.getFloat32(o + 4, true),
          view.getFloat32(o + 8, true),
          view.getFloat32(o + 12, true),
        ],
        hilbertCode: view.getUint32(o + 16, true),
        primCount: view.getUint32(o + 20, true),
        rawByteLen: view.getUint32(o + 24, true),
        entityCount: view.getUint32(o + 28, true),
        etagXxh3Hex: formatU64Hex(etagLo, etagHi),
        tileId: view.getUint16(o + 40, true),
        gridX: view.getUint8(o + 42),
        gridY: view.getUint8(o + 43),
        gridOrder: view.getUint8(o + 44),
        flags: view.getUint8(o + 45),
      });
    }
  }
  return out;
}

function parseImagesMeta(
  view: DataView,
  slices: readonly XcfChunkSlice[] | undefined,
  strPool: Uint8Array,
): XcfImageMeta[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfImageMeta[] = [];
  for (const slice of slices) {
    const count = Math.floor(slice.byteLength / XCF_IMG0_RECORD_BYTES);
    for (let i = 0; i < count; i += 1) {
      const o = slice.byteOffset + i * XCF_IMG0_RECORD_BYTES;
      const hashLo = view.getUint32(o + 24, true);
      const hashHi = view.getUint32(o + 28, true);
      const assetHash64Hex = hashLo === 0 && hashHi === 0 ? '' : formatU64Hex(hashLo, hashHi);
      const orderAndFlags = view.getUint32(o + 40, true);
      const nameOff = view.getUint32(o + 48, true);
      const nameLen = view.getUint32(o + 52, true);
      out.push({
        originRte: [view.getFloat32(o, true), view.getFloat32(o + 4, true)],
        uExtent: [view.getFloat32(o + 8, true), view.getFloat32(o + 12, true)],
        vExtent: [view.getFloat32(o + 16, true), view.getFloat32(o + 20, true)],
        assetHash64Hex,
        clipVertStart: view.getUint32(o + 32, true),
        clipVertCount: view.getUint32(o + 36, true),
        orderAndFlags,
        drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
        flags: (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff,
        entityIdx: view.getUint32(o + 44, true),
        name: readPoolString(strPool, nameOff, nameLen),
        pixelWidth: view.getUint16(o + 56, true),
        pixelHeight: view.getUint16(o + 58, true),
        layerId: view.getUint16(o + 60, true),
        viewportId: view.getUint8(o + 62),
        alpha: view.getUint8(o + 63),
      });
    }
  }
  return out;
}

function sumChunkRecords(slices: readonly XcfChunkSlice[] | undefined, recordBytes: number): number {
  if (!slices) return 0;
  let total = 0;
  for (const s of slices) {
    total += Math.floor(s.byteLength / recordBytes);
  }
  return total;
}

function ensureStandaloneJsArrayBuffer(view: Uint8Array): ArrayBuffer {
  const memBuf = getWasmMemoryBuffer();
  if (
    view.buffer instanceof ArrayBuffer &&
    view.buffer !== memBuf &&
    view.byteOffset === 0 &&
    view.byteLength === view.buffer.byteLength
  ) {
    return view.buffer;
  }
  const copy = new Uint8Array(view.byteLength);
  copy.set(view);
  return copy.buffer;
}

function buildSnapPackFromChunks(
  rawBuffer: ArrayBuffer,
  chunksByTag: Partial<Record<XcfKnownTag, XcfChunkSlice[]>>,
  chunkSize: number,
): ArrayBuffer {
  const builder = new WasmSnapPackBuilder();
  try {
    const feed = (tag: XcfKnownTag, kind: number): void => {
      const slices = chunksByTag[tag];
      if (!slices || slices.length === 0) return;
      for (const s of slices) {
        if (s.byteLength === 0) continue;
        builder.begin_chunk(kind);
        for (let off = 0; off < s.byteLength; off += chunkSize) {
          const len = Math.min(chunkSize, s.byteLength - off);
          builder.push_bytes(new Uint8Array(rawBuffer, s.byteOffset + off, len));
        }
      }
    };
    feed('LIN0', SNAP_CHUNK_LIN0);
    feed('SEG0', SNAP_CHUNK_SEG0);
    feed('ARC0', SNAP_CHUNK_ARC0);
    feed('RNG0', SNAP_CHUNK_RNG0);
    feed('RNL0', SNAP_CHUNK_RNL0);
    feed('RNV0', SNAP_CHUNK_RNV0);
    const packBytes = builder.finish();
    return ensureStandaloneJsArrayBuffer(packBytes);
  } finally {
    builder.free();
  }
}

export interface ValidateAndIndexOptions {
  /** Maximum bytes per streaming slice fed into `WasmXcfStreamValidator` (default `256 KiB`). */
  chunkSize?: number;
  /** Expected `LOD0.head.origin_f64` for strict bit-identical tile lock validation. */
  expectedOriginF64?: readonly [number, number] | readonly [number, number, number];
  /** Expected raw IEEE-754 little-endian bits `[xLo, xHi, yLo, yHi]` of `HEAD.origin_f64`. */
  expectedOriginF64Bits?: readonly [number, number, number, number];
  /** Expected 16-char lowercase hex XXH3-64 checksum (`TIL0.etag_xxh3`) for tile lock validation. */
  expectedEtagXxh3?: string;
  /** When `true`, skips building `WasmSnapPackBuilder` in Phase A so geometry returns immediately. */
  skipSnapPack?: boolean;
}

/**
 * Validates an XCF v1 `ArrayBuffer` (`Raw(0)` or `Deflate(1)`) by streaming slices into
 * `xcad-core` WASM (`WasmXcfStreamValidator`) without copying the full frame permanently
 * into WASM linear memory, and returns the chunk directory, layer/viewport ranges,
 * scene/tile/image metadata, and a standalone JS-owned `ArrayBuffer` safe for zero-copy
 * `Transferable` handoff.
 */
export async function validateAndIndexXcf(
  inputBuffer: ArrayBuffer,
  options: ValidateAndIndexOptions = {},
): Promise<XcfIndexedPayload> {
  await ensureCoreInitialized();

  if (inputBuffer.byteLength < XCF_HEADER_BYTES) {
    throw new Error(`Truncated XCF header (${inputBuffer.byteLength} < ${XCF_HEADER_BYTES})`);
  }

  const chunkSize = Math.max(256, options.chunkSize ?? DEFAULT_STREAM_CHUNK_BYTES);
  const headerView = new DataView(inputBuffer, 0, XCF_HEADER_BYTES);
  const modeFlags = headerView.getUint16(6, true);
  const modeBits = modeFlags & 0x0f;
  const compressionBits = (modeFlags >>> 4) & 0x0f;

  if (
    modeBits !== XCF_MODE_COMPACT &&
    modeBits !== XCF_MODE_PROGRESSIVE_LOD0 &&
    modeBits !== XCF_MODE_PROGRESSIVE_TILE &&
    modeBits !== XCF_MODE_SEARCH_INDEX
  ) {
    throw new Error(`Unsupported XCF stream mode: ${modeBits}`);
  }
  const mode = modeBits as XcfModeValue;

  let rawBuffer: ArrayBuffer = inputBuffer;
  let wasDecompressed = false;

  if (compressionBits === 1) {
    // Deflate(1): decompress into a standalone JS ArrayBuffer outside WASM linear memory.
    const rawBytes = xcf_decompress_to_raw(new Uint8Array(inputBuffer));
    rawBuffer = ensureStandaloneJsArrayBuffer(rawBytes);
    wasDecompressed = true;
  } else if (compressionBits !== 0) {
    throw new Error(`Unsupported XCF compression codec: ${compressionBits}`);
  }

  // Stream the Raw(0) JS ArrayBuffer in bounded slices into WasmXcfStreamValidator.
  const validator = new WasmXcfStreamValidator();
  let flatIndex: Uint32Array;
  try {
    const total = rawBuffer.byteLength;
    for (let offset = 0; offset < total; offset += chunkSize) {
      const len = Math.min(chunkSize, total - offset);
      validator.push(new Uint8Array(rawBuffer, offset, len));
    }
    flatIndex = validator.finish();
  } finally {
    validator.free();
  }

  const rawHeaderView = new DataView(rawBuffer, 0, XCF_HEADER_BYTES);
  const checksumLo = rawHeaderView.getUint32(16, true);
  const checksumHi = rawHeaderView.getUint32(20, true);
  const checksumXxh3Hex = formatU64Hex(checksumLo, checksumHi);

  const { chunks, chunkMap, chunksByTag, ranges } = unpackFlatIndex(flatIndex);
  const headChunk = chunkMap.HEAD;
  if (!headChunk) {
    throw new Error('Missing HEAD chunk after streaming validation');
  }

  const view = new DataView(rawBuffer);
  const strChunk = chunkMap.STR0;
  const strPool = strChunk
    ? new Uint8Array(rawBuffer, strChunk.byteOffset, strChunk.byteLength)
    : new Uint8Array(0);

  const { head, originF64Bits } = parseHeadMeta(view, headChunk);

  // Strict tile/frame lock validations when requested.
  if (options.expectedOriginF64Bits) {
    if (!originBitsEqual(originF64Bits, options.expectedOriginF64Bits)) {
      throw new Error(
        `Tile origin_f64 mismatch: expected bits [${options.expectedOriginF64Bits.join(',')}], got [${originF64Bits.join(',')}]`,
      );
    }
  } else if (options.expectedOriginF64) {
    const expectedBits = originF64ToBits([
      options.expectedOriginF64[0],
      options.expectedOriginF64[1],
    ]);
    if (!originBitsEqual(originF64Bits, expectedBits)) {
      throw new Error(
        `Tile origin_f64 mismatch: expected [${options.expectedOriginF64[0]}, ${options.expectedOriginF64[1]}], got [${head.originF64[0]}, ${head.originF64[1]}]`,
      );
    }
  }

  if (options.expectedEtagXxh3 !== undefined) {
    const normalizedExpected = options.expectedEtagXxh3.trim().toLowerCase();
    if (checksumXxh3Hex !== normalizedExpected) {
      throw new Error(
        `Tile checksum_xxh3 mismatch: expected '${normalizedExpected}', got '${checksumXxh3Hex}'`,
      );
    }
  }

  const layouts = parseLayoutsMeta(view, chunksByTag.LAY0, strPool, chunksByTag.LAYM);
  const layers = parseLayersMeta(view, chunksByTag.LYR0, strPool);
  const viewports = parseViewportsMeta(view, chunksByTag.VPT0);
  const tiles = parseTilesMeta(view, chunksByTag.TIL0);
  const images = parseImagesMeta(view, chunksByTag.IMG0, strPool);
  const inlineRasters = parseInlineRasters(view, rawBuffer, chunksByTag.RAS0);
  const searchRunsCount = sumChunkRecords(chunksByTag.SRH0, XCF_SRH0_RECORD_BYTES);
  const charBoxesCount = sumChunkRecords(chunksByTag.CHR0, XCF_CHR0_RECORD_BYTES);

  const counts = {
    lines: sumChunkRecords(chunksByTag.LIN0, XCF_LIN0_RECORD_BYTES),
    tris: sumChunkRecords(chunksByTag.TRI0, XCF_TRI0_RECORD_BYTES),
    texts: sumChunkRecords(chunksByTag.TXT0, XCF_TXT0_RECORD_BYTES),
    entities: sumChunkRecords(chunksByTag.ENT0, XCF_ENT0_RECORD_BYTES),
    clipVerts: sumChunkRecords(chunksByTag.VPC0, XCF_VPC0_RECORD_BYTES),
  };

  // Ensure all TXT0 string references across all repeated TXT0 chunks are valid UTF-8.
  const txtChunks = chunksByTag.TXT0 ?? [];
  if (counts.texts > 0) {
    const STR0_VALIDATE_CHUNK_BYTES = 64 * 1024;
    let wholePoolValidUtf8 = true;
    if (strPool.byteLength > 0) {
      const streamDecoder = new TextDecoder('utf-8', { fatal: true });
      try {
        for (let off = 0; off < strPool.byteLength; off += STR0_VALIDATE_CHUNK_BYTES) {
          const end = Math.min(off + STR0_VALIDATE_CHUNK_BYTES, strPool.byteLength);
          const isLast = end === strPool.byteLength;
          streamDecoder.decode(strPool.subarray(off, end), { stream: !isLast });
        }
      } catch {
        wholePoolValidUtf8 = false;
      }
    }
    const validateSlice = (off: number, len: number): void => {
      if (off + len > strPool.byteLength) {
        throw new Error(`Invalid STR0 slice (${off}..${off + len} > ${strPool.byteLength})`);
      }
      if (len === 0) return;
      if (wholePoolValidUtf8) {
        const startByte = strPool[off]!;
        const endByte = off + len < strPool.byteLength ? strPool[off + len]! : 0;
        if ((startByte & 0xc0) === 0x80 || (endByte & 0xc0) === 0x80) {
          throw new Error(`Invalid UTF-8 boundary in STR0 slice (${off}..${off + len})`);
        }
      } else {
        readPoolString(strPool, off, len);
      }
    };
    for (const txtChunk of txtChunks) {
      const txtCount = Math.floor(txtChunk.byteLength / XCF_TXT0_RECORD_BYTES);
      for (let i = 0; i < txtCount; i += 1) {
        const o = txtChunk.byteOffset + i * XCF_TXT0_RECORD_BYTES;
        validateSlice(view.getUint32(o + 36, true), view.getUint32(o + 40, true));
        validateSlice(view.getUint32(o + 44, true), view.getUint32(o + 48, true));
      }
    }
  }

  const analyticCounts = {
    arcs: sumChunkRecords(chunksByTag.ARC0, XCF_ARC0_RECORD_BYTES),
    segs: sumChunkRecords(chunksByTag.SEG0, XCF_SEG0_RECORD_BYTES),
    rings: sumChunkRecords(chunksByTag.RNG0, XCF_RNG0_RECORD_BYTES),
    ringLoops: sumChunkRecords(chunksByTag.RNL0, XCF_RNL0_RECORD_BYTES),
    ringVerts: sumChunkRecords(chunksByTag.RNV0, XCF_RNV0_RECORD_BYTES),
  };

  const snapPackBuffer =
    mode !== XCF_MODE_SEARCH_INDEX && !options.skipSnapPack
      ? buildSnapPackFromChunks(rawBuffer, chunksByTag, chunkSize)
      : undefined;

  return {
    buffer: rawBuffer,
    wasDecompressed,
    mode,
    checksumXxh3Hex,
    originF64Bits,
    chunks,
    chunkMap,
    chunksByTag,
    head,
    layouts,
    layers,
    viewports,
    tiles,
    images,
    ...(inlineRasters.length > 0 ? { inlineRasters } : {}),
    ...(searchRunsCount > 0 ? { hasInlineSearch: true } : {}),
    searchRunsCount,
    charBoxesCount,
    counts,
    ranges,
    ...(snapPackBuffer !== undefined ? { snapPackBuffer } : {}),
    analyticCounts,
  };
}

interface PendingSnapChunk {
  kind: number;
  bytes: Uint8Array;
}

interface PendingInlineSearch {
  buffer: ArrayBuffer;
  strSlice: XcfChunkSlice;
  srhSlice: XcfChunkSlice;
  chrSlice: XcfChunkSlice;
}

interface SceneCacheEntry {
  originF64Bits: [number, number, number, number];
  tileEtags: Map<number, string>;
  searchIndex: CompiledSearchIndex | null;
  pendingSearch: PendingInlineSearch | null;
  pendingSnapChunks: PendingSnapChunk[] | null;
  chunkSize: number;
}

function extractPendingSnapChunks(
  rawBuffer: ArrayBuffer,
  chunksByTag: Partial<Record<XcfKnownTag, XcfChunkSlice[]>>,
): PendingSnapChunk[] | null {
  const specs: Array<[XcfKnownTag, number]> = [
    ['LIN0', SNAP_CHUNK_LIN0],
    ['SEG0', SNAP_CHUNK_SEG0],
    ['ARC0', SNAP_CHUNK_ARC0],
    ['RNG0', SNAP_CHUNK_RNG0],
    ['RNL0', SNAP_CHUNK_RNL0],
    ['RNV0', SNAP_CHUNK_RNV0],
  ];
  const out: PendingSnapChunk[] = [];
  for (const [tag, kind] of specs) {
    const slices = chunksByTag[tag];
    if (!slices) continue;
    for (const s of slices) {
      if (s.byteLength <= 0) continue;
      const copy = new Uint8Array(s.byteLength);
      copy.set(new Uint8Array(rawBuffer, s.byteOffset, s.byteLength));
      out.push({ kind, bytes: copy });
    }
  }
  return out.length > 0 ? out : null;
}

function buildSnapPackFromPending(
  chunks: readonly PendingSnapChunk[],
  chunkSize: number,
): ArrayBuffer {
  const builder = new WasmSnapPackBuilder();
  try {
    for (const chunk of chunks) {
      if (chunk.bytes.byteLength === 0) continue;
      builder.begin_chunk(chunk.kind);
      for (let off = 0; off < chunk.bytes.byteLength; off += chunkSize) {
        const end = Math.min(off + chunkSize, chunk.bytes.byteLength);
        builder.push_bytes(chunk.bytes.subarray(off, end));
      }
    }
    const packBytes = builder.finish();
    return ensureStandaloneJsArrayBuffer(packBytes);
  } finally {
    builder.free();
  }
}

function extractPendingInlineSearch(payload: XcfIndexedPayload): PendingInlineSearch | null {
  if (payload.searchRunsCount <= 0) return null;
  const raw = new Uint8Array(payload.buffer);
  const strSliceOrig = payload.chunkMap.STR0;
  const srhSlices = payload.chunksByTag.SRH0 ?? [];
  const chrSlices = payload.chunksByTag.CHR0 ?? [];
  const strLen = strSliceOrig ? strSliceOrig.byteLength : 0;
  let srhLen = 0;
  for (const s of srhSlices) srhLen += s.byteLength;
  let chrLen = 0;
  for (const s of chrSlices) chrLen += s.byteLength;
  if (srhLen === 0) return null;

  const strAligned = align8(strLen);
  const srhAligned = align8(srhLen);
  const totalBytes = strAligned + srhAligned + chrLen;
  const packed = new Uint8Array(totalBytes);

  if (strSliceOrig && strLen > 0) {
    packed.set(raw.subarray(strSliceOrig.byteOffset, strSliceOrig.byteOffset + strLen), 0);
  }
  let srhCursor = strAligned;
  for (const s of srhSlices) {
    packed.set(raw.subarray(s.byteOffset, s.byteOffset + s.byteLength), srhCursor);
    srhCursor += s.byteLength;
  }
  let chrCursor = strAligned + srhAligned;
  for (const s of chrSlices) {
    packed.set(raw.subarray(s.byteOffset, s.byteOffset + s.byteLength), chrCursor);
    chrCursor += s.byteLength;
  }

  return {
    buffer: packed.buffer,
    strSlice: { tag: 'STR0', byteOffset: 0, byteLength: strLen },
    srhSlice: { tag: 'SRH0', byteOffset: strAligned, byteLength: srhLen },
    chrSlice: { tag: 'CHR0', byteOffset: strAligned + srhAligned, byteLength: chrLen },
  };
}

function compilePendingSearch(pending: PendingInlineSearch): CompiledSearchIndex {
  const syntheticPayload = {
    buffer: pending.buffer,
    chunkMap: {
      STR0: pending.strSlice,
      SRH0: pending.srhSlice,
      CHR0: pending.chrSlice,
    },
    chunksByTag: {
      SRH0: [pending.srhSlice],
      CHR0: [pending.chrSlice],
    },
  } as unknown as XcfIndexedPayload;
  return new CompiledSearchIndex(syntheticPayload);
}

/**
 * In-process scene registry shared by both the Web Worker (`worker.ts`) and same-process fallback.
 * Maintains `sceneKey = "${docId}:${layoutId}"` isolation for `origin_f64` tile locks,
 * `TIL0` checksum verification, and compiled `search.xcf` (`SRH0 + CHR0`) indices.
 */
export class WorkerSceneRegistry {
  private readonly scenes = new Map<string, SceneCacheEntry>();

  async mountScene(
    sceneKey: string,
    buffer: ArrayBuffer,
    chunkSize?: number,
    options?: { deferBackground?: boolean },
  ): Promise<XcfIndexedPayload> {
    const deferBackground = Boolean(options?.deferBackground);
    const resolvedChunkSize = Math.max(256, chunkSize ?? DEFAULT_STREAM_CHUNK_BYTES);
    const payload = await validateAndIndexXcf(buffer, {
      chunkSize: resolvedChunkSize,
      skipSnapPack: deferBackground,
    });
    if (
      payload.mode !== XCF_MODE_COMPACT &&
      payload.mode !== XCF_MODE_PROGRESSIVE_LOD0
    ) {
      throw new Error(
        `mountScene expected Compact(0) or ProgressiveLod0(1) frame, got mode ${payload.mode}`,
      );
    }
    const tileEtags = new Map<number, string>();
    for (const t of payload.tiles) {
      tileEtags.set(t.tileId, t.etagXxh3Hex);
    }
    const pendingSearch = extractPendingInlineSearch(payload);
    const pendingSnapChunks = deferBackground
      ? extractPendingSnapChunks(payload.buffer, payload.chunksByTag)
      : null;

    this.scenes.set(sceneKey, {
      originF64Bits: payload.originF64Bits,
      tileEtags,
      searchIndex: null,
      pendingSearch,
      pendingSnapChunks,
      chunkSize: resolvedChunkSize,
    });
    return payload;
  }

  /**
   * Phase-B background hydration: builds deferred `WasmSnapPackBuilder` and compiles inline
   * `SRH0`/`CHR0` `CompiledSearchIndex` without blocking Phase-A geometry paint.
   */
  async hydrateSceneBackground(sceneKey: string): Promise<SceneBackgroundHydrationResult> {
    await ensureCoreInitialized();
    const entry = this.scenes.get(sceneKey);
    if (!entry) {
      return {};
    }
    const result: SceneBackgroundHydrationResult = {};
    if (entry.pendingSnapChunks) {
      const snapChunks = entry.pendingSnapChunks;
      entry.pendingSnapChunks = null;
      result.snapPackBuffer = buildSnapPackFromPending(snapChunks, entry.chunkSize);
    }
    if (entry.pendingSearch && !entry.searchIndex) {
      const pending = entry.pendingSearch;
      entry.pendingSearch = null;
      entry.searchIndex = compilePendingSearch(pending);
      result.searchSummary = entry.searchIndex.getSummary();
    }
    return result;
  }

  async mountTile(
    sceneKey: string,
    tileId: number,
    buffer: ArrayBuffer,
    expectedEtagXxh3?: string,
    chunkSize?: number,
  ): Promise<XcfIndexedPayload> {
    const entry = this.scenes.get(sceneKey);
    if (!entry) {
      throw new Error(`Cannot mount tile ${tileId}: scene '${sceneKey}' is not mounted`);
    }
    const dirEtag = entry.tileEtags.get(tileId);
    if (!dirEtag) {
      throw new Error(
        `Cannot mount tile ${tileId} for scene '${sceneKey}': tile_id is not present in LOD0 TIL0 directory`,
      );
    }
    // Validate frame structure and bit-identical origin_f64 first, then enforce strict TIL0 checksum_xxh3 lock.
    const payload = await validateAndIndexXcf(buffer, {
      ...(chunkSize !== undefined ? { chunkSize } : {}),
      expectedOriginF64Bits: entry.originF64Bits,
    });
    if (
      expectedEtagXxh3 !== undefined &&
      expectedEtagXxh3.trim().toLowerCase() !== dirEtag.trim().toLowerCase()
    ) {
      throw new Error(
        `Cannot mount tile ${tileId} for scene '${sceneKey}': caller etag '${expectedEtagXxh3}' does not match LOD0 TIL0 '${dirEtag}'`,
      );
    }
    if (payload.checksumXxh3Hex.toLowerCase() !== dirEtag.trim().toLowerCase()) {
      throw new Error(
        `Tile checksum_xxh3 mismatch: expected ${dirEtag}, got ${payload.checksumXxh3Hex}`,
      );
    }
    if (payload.mode !== XCF_MODE_PROGRESSIVE_TILE) {
      throw new Error(
        `mountTile expected ProgressiveTile(2) frame, got mode ${payload.mode}`,
      );
    }
    return payload;
  }

  async mountSearchIndex(
    sceneKey: string,
    buffer: ArrayBuffer,
    chunkSize?: number,
  ): Promise<SearchIndexSummary> {
    const existing = this.scenes.get(sceneKey);
    const payload = await validateAndIndexXcf(buffer, {
      ...(chunkSize !== undefined ? { chunkSize } : {}),
      ...(existing ? { expectedOriginF64Bits: existing.originF64Bits } : {}),
    });
    if (payload.mode !== XCF_MODE_SEARCH_INDEX) {
      throw new Error(
        `mountSearchIndex expected SearchIndex(3) frame, got mode ${payload.mode}`,
      );
    }
    const compiled = new CompiledSearchIndex(payload);
    if (existing) {
      existing.searchIndex = compiled;
      existing.pendingSearch = null;
    } else {
      this.scenes.set(sceneKey, {
        originF64Bits: payload.originF64Bits,
        tileEtags: new Map(),
        searchIndex: compiled,
        pendingSearch: null,
        pendingSnapChunks: null,
        chunkSize: Math.max(256, chunkSize ?? DEFAULT_STREAM_CHUNK_BYTES),
      });
    }
    return compiled.getSummary();
  }

  searchText(
    sceneKey: string,
    query: string,
    options?: TextSearchOptions,
  ): TextSearchMatch[] {
    const entry = this.scenes.get(sceneKey);
    if (!entry) {
      return [];
    }
    if (!entry.searchIndex && entry.pendingSearch) {
      const pending = entry.pendingSearch;
      entry.pendingSearch = null;
      entry.searchIndex = compilePendingSearch(pending);
    }
    if (!entry.searchIndex) {
      return [];
    }
    return entry.searchIndex.search(query, options);
  }

  hasSearchIndex(sceneKey: string): boolean {
    const entry = this.scenes.get(sceneKey);
    return Boolean(entry && (entry.searchIndex || entry.pendingSearch));
  }

  evictScene(sceneKey: string): void {
    this.scenes.delete(sceneKey);
  }

  getCachedSceneKeys(): string[] {
    return Array.from(this.scenes.keys());
  }

  clear(): void {
    this.scenes.clear();
  }
}

export interface XcfWorkerBridgeOptions {
  /** Disable spawning a browser Web Worker and force same-process fallback (useful in tests). */
  disableWorker?: boolean;
  /** Streaming chunk size fed to WASM (default `256 KiB`). */
  chunkSize?: number;
  /** Optional inline worker JS source (defaults to build-injected `__XCAD_INLINE_WORKER_CODE__` in UMD). */
  inlineWorkerCode?: string;
}

interface PendingJob {
  resolve: (value: unknown) => void;
  reject: (reason: Error) => void;
}

/**
 * Manages a dedicated Web Worker for streaming XCF v1 validation and zero-copy
 * `ArrayBuffer` `Transferable` ownership handoff, with automatic same-process
 * fallback in Node.js / Vitest environments where Web Workers are unavailable.
 */
export class XcfWorkerBridge {
  private worker: Worker | null = null;
  private workerBlobUrl: string | null = null;
  private workerWasmReady: Promise<void> | null = null;
  private workerFailed = false;
  private disposed = false;
  private nextId = 1;
  protected readonly chunkSize: number;
  private readonly disableWorker: boolean;
  private readonly inlineWorkerCode: string | null;
  private readonly pending = new Map<number, PendingJob>();

  constructor(options: XcfWorkerBridgeOptions = {}) {
    this.disableWorker = options.disableWorker ?? false;
    this.chunkSize = options.chunkSize ?? DEFAULT_STREAM_CHUNK_BYTES;
    const injectedCode = INLINE_WORKER_CODE.length > 0 ? INLINE_WORKER_CODE : null;
    this.inlineWorkerCode = options.inlineWorkerCode ?? injectedCode;
  }

  protected ensureWorker(): Worker | null {
    if (this.disableWorker || this.workerFailed || typeof Worker === 'undefined') {
      return null;
    }
    if (this.worker) {
      return this.worker;
    }
    let createdBlobUrl: string | null = null;
    try {
      let worker: Worker;
      if (this.inlineWorkerCode !== null && typeof Blob !== 'undefined' && typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
        const blob = new Blob([this.inlineWorkerCode], { type: 'application/javascript' });
        createdBlobUrl = URL.createObjectURL(blob);
        this.workerBlobUrl = createdBlobUrl;
        worker = new Worker(createdBlobUrl);
      } else if (typeof __XCAD_UMD_STANDALONE__ === 'undefined' || !__XCAD_UMD_STANDALONE__) {
        worker = new Worker(new URL('./worker.js', import.meta.url), {
          type: 'module',
        });
      } else {
        this.workerFailed = true;
        return null;
      }

      worker.onmessage = (event: MessageEvent<WorkerResponse | WorkerIndexResponse>) => {
        const msg = event.data;
        const job = this.pending.get(msg.id);
        if (!job) return;
        this.pending.delete(msg.id);
        if (!msg.ok) {
          job.reject(new Error(msg.error));
          return;
        }
        if ('kind' in msg) {
          if (msg.kind === 'index') {
            job.resolve(msg.payload);
          } else if (msg.kind === 'searchSummary') {
            job.resolve(msg.summary);
          } else if (msg.kind === 'searchMatches') {
            job.resolve(msg.matches);
          } else if (msg.kind === 'hydrateBackground') {
            job.resolve(msg.result);
          } else {
            job.resolve(undefined);
          }
        } else {
          job.resolve(msg.payload);
        }
      };
      worker.onerror = (event) => {
        const message = event.message || 'XCF Worker error';
        this.workerFailed = true;
        this.terminateWorker(new Error(message));
      };
      this.worker = worker;

      // Share the fingerprint-scoped compiled WebAssembly.Module via Structured Clone so every
      // Blob/Dedicated Worker skips Base64 decode & WASM JIT compilation (< 15 ms rebuild).
      const onWasmInitError = (err: unknown) => {
        if (this.disposed || this.worker !== worker) return;
        this.workerFailed = true;
        this.terminateWorker(err instanceof Error ? err : new Error(String(err)));
      };

      const cached = getCachedWasmModule();
      if (cached) {
        this.workerWasmReady = this.postWorkerRequestDirect<void>(worker, (id) => ({
          id,
          type: 'initWasmModule',
          module: cached,
        })).catch(onWasmInitError);
      } else if (createdBlobUrl !== null) {
        this.workerWasmReady = ensureCoreInitialized()
          .then(() => {
            const mod = getCachedWasmModule();
            if (!mod) {
              throw new Error('Failed to obtain compiled WebAssembly.Module for inline Worker');
            }
            if (this.disposed || this.worker !== worker) return;
            return this.postWorkerRequestDirect<void>(worker, (id) => ({
              id,
              type: 'initWasmModule',
              module: mod,
            }));
          })
          .catch(onWasmInitError);
      }

      return worker;
    } catch {
      const toRevoke = this.workerBlobUrl ?? createdBlobUrl;
      if (toRevoke && typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
        URL.revokeObjectURL(toRevoke);
      }
      this.workerBlobUrl = null;
      this.workerFailed = true;
      return null;
    }
  }

  /**
   * Ensures any spawned Worker has completed `initWasmModule` before callers transfer
   * `ArrayBuffer`s. Returns `null` if worker initialization failed so callers cleanly fall back
   * to main-thread execution without detaching buffers.
   */
  protected async ensureReadyWorker(): Promise<Worker | null> {
    const worker = this.ensureWorker();
    if (!worker) return null;
    if (this.workerWasmReady) {
      await this.workerWasmReady;
    }
    if (this.disposed || this.workerFailed || this.worker !== worker) {
      return null;
    }
    return worker;
  }

  private postWorkerRequestDirect<T>(
    worker: Worker,
    buildRequest: (id: number) => WorkerRequest,
    transfer: Transferable[] = [],
  ): Promise<T> {
    const id = this.nextId;
    this.nextId += 1;
    return new Promise<T>((resolve, reject) => {
      this.pending.set(id, {
        resolve: resolve as (value: unknown) => void,
        reject,
      });
      const request = buildRequest(id);
      try {
        worker.postMessage(request, transfer);
      } catch (err) {
        this.pending.delete(id);
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  protected postWorkerRequest<T>(
    worker: Worker,
    buildRequest: (id: number) => WorkerRequest,
    transfer: Transferable[] = [],
  ): Promise<T> {
    if (this.workerWasmReady) {
      return this.workerWasmReady.then(() => {
        if (this.disposed || this.worker !== worker) {
          throw new Error('XcfWorkerBridge has been disposed');
        }
        return this.postWorkerRequestDirect<T>(worker, buildRequest, transfer);
      });
    }
    return this.postWorkerRequestDirect<T>(worker, buildRequest, transfer);
  }

  private terminateWorker(rejectReason?: Error): void {
    this.workerWasmReady = null;
    if (this.worker) {
      this.worker.terminate();
      this.worker = null;
    }
    if (this.workerBlobUrl) {
      if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
        URL.revokeObjectURL(this.workerBlobUrl);
      }
      this.workerBlobUrl = null;
    }
    if (rejectReason) {
      for (const job of this.pending.values()) {
        job.reject(rejectReason);
      }
      this.pending.clear();
    }
  }

  /** Returns true when a real browser Web Worker is currently active. */
  isUsingWorker(): boolean {
    return this.worker !== null;
  }

  /** Returns whether `dispose()` / `destroy()` has been called. */
  isDisposed(): boolean {
    return this.disposed;
  }

  protected assertActive(): void {
    if (this.disposed) {
      throw new Error('XcfWorkerBridge has been disposed');
    }
  }

  protected assertTransferableBuffer(buffer: ArrayBuffer): void {
    const memBuf = getWasmMemoryBuffer();
    if (memBuf && buffer === memBuf) {
      throw new Error('Refusing to transfer WebAssembly.Memory.buffer');
    }
  }

  /**
   * Transfers ownership of `buffer` to the Worker (when available), validates & indexes
   * the XCF stream via `xcad-core` WASM, and transfers the JS `ArrayBuffer` zero-copy back.
   * Automatically falls back to same-process execution when Web Workers are absent.
   */
  async indexXcfBuffer(buffer: ArrayBuffer): Promise<XcfIndexedPayload> {
    this.assertActive();
    this.assertTransferableBuffer(buffer);

    const worker = await this.ensureReadyWorker();
    this.assertActive();
    if (!worker) {
      return validateAndIndexXcf(buffer, { chunkSize: this.chunkSize });
    }

    return this.postWorkerRequest<XcfIndexedPayload>(
      worker,
      (id): WorkerIndexRequest => ({
        id,
        type: 'index',
        buffer,
        chunkSize: this.chunkSize,
      }),
      [buffer],
    );
  }

  /** Terminates any owned Worker and rejects pending jobs. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.terminateWorker(new Error('XcfWorkerBridge disposed'));
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}

/**
 * Workbench-shared persistent single Worker bridge caching per-layout scene state
 * (`sceneKey = "${docId}:${layoutId}"`) for `LOD0` origin locks, progressive tile
 * checksum validation, and off-main-thread `search.xcf` (`SRH0 + CHR0`) full-text search.
 */
export class SharedXcfWorkerBridge extends XcfWorkerBridge {
  private readonly localRegistry = new WorkerSceneRegistry();
  private readonly trackedScenes = new Set<string>();
  private readonly scenesWithSearch = new Set<string>();

  async mountScene(
    sceneKey: string,
    buffer: ArrayBuffer,
    options?: { deferBackground?: boolean },
  ): Promise<XcfIndexedPayload> {
    this.assertActive();
    this.assertTransferableBuffer(buffer);
    const deferBackground = Boolean(options?.deferBackground);

    const worker = await this.ensureReadyWorker();
    this.assertActive();
    const payload = worker
      ? await this.postWorkerRequest<XcfIndexedPayload>(
          worker,
          (id) => ({
            id,
            type: 'mountScene',
            sceneKey,
            buffer,
            chunkSize: this.chunkSize,
            ...(deferBackground ? { deferBackground: true } : {}),
          }),
          [buffer],
        )
      : await this.localRegistry.mountScene(sceneKey, buffer, this.chunkSize, {
          deferBackground,
        });

    this.trackedScenes.add(sceneKey);
    if (payload.hasInlineSearch) {
      this.scenesWithSearch.add(sceneKey);
    } else {
      this.scenesWithSearch.delete(sceneKey);
    }
    return payload;
  }

  /**
   * Phase-B background hydration: builds deferred SnapPack and compiles inline `SRH0`/`CHR0`
   * inside the Worker after Phase-A geometry paint.
   */
  async hydrateSceneBackground(sceneKey: string): Promise<SceneBackgroundHydrationResult> {
    this.assertActive();
    const worker = await this.ensureReadyWorker();
    this.assertActive();
    const result = worker
      ? await this.postWorkerRequest<SceneBackgroundHydrationResult>(worker, (id) => ({
          id,
          type: 'hydrateSceneBackground',
          sceneKey,
        }))
      : await this.localRegistry.hydrateSceneBackground(sceneKey);
    if (result.searchSummary && result.searchSummary.runCount > 0) {
      this.scenesWithSearch.add(sceneKey);
    }
    return result;
  }

  async mountTile(
    sceneKey: string,
    tileId: number,
    buffer: ArrayBuffer,
    expectedEtagXxh3?: string,
  ): Promise<XcfIndexedPayload> {
    this.assertActive();
    this.assertTransferableBuffer(buffer);

    const worker = await this.ensureReadyWorker();
    this.assertActive();
    if (worker) {
      return this.postWorkerRequest<XcfIndexedPayload>(
        worker,
        (id) => ({
          id,
          type: 'mountTile',
          sceneKey,
          tileId,
          buffer,
          ...(expectedEtagXxh3 !== undefined ? { expectedEtagXxh3 } : {}),
          chunkSize: this.chunkSize,
        }),
        [buffer],
      );
    }
    return this.localRegistry.mountTile(
      sceneKey,
      tileId,
      buffer,
      expectedEtagXxh3,
      this.chunkSize,
    );
  }

  async mountSearchIndex(sceneKey: string, buffer: ArrayBuffer): Promise<SearchIndexSummary> {
    this.assertActive();
    this.assertTransferableBuffer(buffer);

    const worker = await this.ensureReadyWorker();
    this.assertActive();
    const summary = worker
      ? await this.postWorkerRequest<SearchIndexSummary>(
          worker,
          (id) => ({
            id,
            type: 'mountSearch',
            sceneKey,
            buffer,
            chunkSize: this.chunkSize,
          }),
          [buffer],
        )
      : await this.localRegistry.mountSearchIndex(sceneKey, buffer, this.chunkSize);

    this.trackedScenes.add(sceneKey);
    this.scenesWithSearch.add(sceneKey);
    return summary;
  }

  async searchText(
    sceneKey: string,
    query: string,
    options: TextSearchOptions = {},
  ): Promise<TextSearchMatch[]> {
    this.assertActive();
    if (query.length === 0) return [];

    const worker = await this.ensureReadyWorker();
    this.assertActive();
    if (worker) {
      return this.postWorkerRequest<TextSearchMatch[]>(worker, (id) => ({
        id,
        type: 'searchText',
        sceneKey,
        query,
        options,
      }));
    }
    return this.localRegistry.searchText(sceneKey, query, options);
  }

  hasSearchIndex(sceneKey: string): boolean {
    return this.scenesWithSearch.has(sceneKey);
  }

  getCachedSceneKeys(): string[] {
    return Array.from(this.trackedScenes);
  }

  evictScene(sceneKey: string): void {
    this.trackedScenes.delete(sceneKey);
    this.scenesWithSearch.delete(sceneKey);
    this.localRegistry.evictScene(sceneKey);
    if (!this.isDisposed()) {
      const worker = this.ensureWorker();
      if (worker) {
        void this.postWorkerRequest<void>(worker, (id) => ({
          id,
          type: 'evictScene',
          sceneKey,
        })).catch(() => {
          // Ignore eviction rejections if worker is shutting down.
        });
      }
    }
  }

  override dispose(): void {
    this.trackedScenes.clear();
    this.scenesWithSearch.clear();
    this.localRegistry.clear();
    super.dispose();
  }
}
