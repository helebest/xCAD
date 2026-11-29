import initWasm, {
  WasmXcfStreamValidator,
  xcad_core_handshake,
  xcf_compute_raw_checksum_parts,
  xcf_decompress_to_raw,
  xcf_validate_frame,
} from '../pkg/xcad_core.js';
import {
  LAYER_FLAG_ACI7,
  LAYER_FLAG_FROZEN,
  LAYER_FLAG_LOCKED,
  LAYER_FLAG_PLOTTABLE,
  LAYER_FLAG_VISIBLE,
  XCF_ENT0_RECORD_BYTES,
  XCF_HEADER_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_TRI0_RECORD_BYTES,
  XCF_TXT0_RECORD_BYTES,
  XCF_VPC0_RECORD_BYTES,
  XCF_VPT0_RECORD_BYTES,
  type WorkerIndexRequest,
  type WorkerIndexResponse,
  type XcfChunkSlice,
  type XcfIndexRange,
  type XcfIndexedPayload,
  type XcfKnownTag,
  type XcfLayerMeta,
  type XcfLayoutMeta,
  type XcfRangeTables,
  type XcfSceneHeadMeta,
  type XcfViewportMeta,
} from './xcf-types.js';

export * from './xcf-types.js';

/** Default chunk size (256 KiB) for streaming JS ArrayBuffers into WASM without full-frame copy. */
export const DEFAULT_STREAM_CHUNK_BYTES = 256 * 1024;

let initPromise: Promise<void> | null = null;
let wasmLinearMemory: WebAssembly.Memory | null = null;

function isNodeRuntime(): boolean {
  return (
    typeof process !== 'undefined' &&
    typeof process.versions === 'object' &&
    process.versions !== null &&
    typeof process.versions.node === 'string'
  );
}

async function resolveNodeWasmBytes(wasmUrl: URL): Promise<Uint8Array> {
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
      return readFile(candidate);
    }
  }
  throw new Error(`Unable to locate xcad_core_bg.wasm from ${wasmUrl.href}`);
}

/**
 * Initializes the compiled `xcad-core` WebAssembly module once across both
 * browser/Worker (`fetch` + URL) and Node.js (`fs/promises` readFile) runtimes.
 */
export async function ensureCoreInitialized(): Promise<void> {
  if (!initPromise) {
    initPromise = (async () => {
      const wasmUrl = new URL('../pkg/xcad_core_bg.wasm', import.meta.url);
      const output = isNodeRuntime()
        ? await initWasm({ module_or_path: await resolveNodeWasmBytes(wasmUrl) })
        : await initWasm({ module_or_path: wasmUrl });
      wasmLinearMemory = output.memory;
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
]);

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

function parseHeadMeta(view: DataView, slice: XcfChunkSlice): XcfSceneHeadMeta {
  const o = slice.byteOffset;
  return {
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
  };
}

function parseLayoutsMeta(
  view: DataView,
  slices: readonly XcfChunkSlice[] | undefined,
  strPool: Uint8Array,
): XcfLayoutMeta[] {
  if (!slices || slices.length === 0) return [];
  const out: XcfLayoutMeta[] = [];
  for (const slice of slices) {
    const count = Math.floor(slice.byteLength / XCF_LAY0_RECORD_BYTES);
    for (let i = 0; i < count; i += 1) {
      const o = slice.byteOffset + i * XCF_LAY0_RECORD_BYTES;
      const nameOff = view.getUint32(o + 32, true);
      const nameLen = view.getUint32(o + 36, true);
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
        flags: view.getUint8(o + 47),
      });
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

export interface ValidateAndIndexOptions {
  /** Maximum bytes per streaming slice fed into `WasmXcfStreamValidator` (default `64 KiB`). */
  chunkSize?: number;
}

/**
 * Validates an XCF v1 `ArrayBuffer` (`Raw(0)` or `Deflate(1)`) by streaming slices into
 * `xcad-core` WASM (`WasmXcfStreamValidator`) without copying the full frame permanently
 * into WASM linear memory, and returns the chunk directory, layer/viewport ranges,
 * scene metadata, and a standalone JS-owned `ArrayBuffer` safe for zero-copy `Transferable`
 * handoff.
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
  const compressionBits = (modeFlags >>> 4) & 0x0f;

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

  const head = parseHeadMeta(view, headChunk);
  const layouts = parseLayoutsMeta(view, chunksByTag.LAY0, strPool);
  const layers = parseLayersMeta(view, chunksByTag.LYR0, strPool);
  const viewports = parseViewportsMeta(view, chunksByTag.VPT0);

  const counts = {
    lines: sumChunkRecords(chunksByTag.LIN0, XCF_LIN0_RECORD_BYTES),
    tris: sumChunkRecords(chunksByTag.TRI0, XCF_TRI0_RECORD_BYTES),
    texts: sumChunkRecords(chunksByTag.TXT0, XCF_TXT0_RECORD_BYTES),
    entities: sumChunkRecords(chunksByTag.ENT0, XCF_ENT0_RECORD_BYTES),
    clipVerts: sumChunkRecords(chunksByTag.VPC0, XCF_VPC0_RECORD_BYTES),
  };

  // Ensure all TXT0 string references across all repeated TXT0 chunks are valid UTF-8.
  // Fast path: stream-validate STR0 in bounded 64 KiB chunks (without allocating a single
  // pool-sized JS string) and verify slice bounds + UTF-8 char boundaries.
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

  return {
    buffer: rawBuffer,
    wasDecompressed,
    chunks,
    chunkMap,
    chunksByTag,
    head,
    layouts,
    layers,
    viewports,
    counts,
    ranges,
  };
}

export interface XcfWorkerBridgeOptions {
  /** Disable spawning a browser Web Worker and force same-process fallback (useful in tests). */
  disableWorker?: boolean;
  /** Streaming chunk size fed to WASM (default `64 KiB`). */
  chunkSize?: number;
}

interface PendingJob {
  resolve: (value: XcfIndexedPayload) => void;
  reject: (reason: Error) => void;
}

/**
 * Manages a dedicated Web Worker for streaming XCF v1 validation and zero-copy
 * `ArrayBuffer` `Transferable` ownership handoff, with automatic same-process
 * fallback in Node.js / Vitest environments where Web Workers are unavailable.
 */
export class XcfWorkerBridge {
  private worker: Worker | null = null;
  private workerFailed = false;
  private disposed = false;
  private nextId = 1;
  private readonly chunkSize: number;
  private readonly disableWorker: boolean;
  private readonly pending = new Map<number, PendingJob>();

  constructor(options: XcfWorkerBridgeOptions = {}) {
    this.disableWorker = options.disableWorker ?? false;
    this.chunkSize = options.chunkSize ?? DEFAULT_STREAM_CHUNK_BYTES;
  }

  private ensureWorker(): Worker | null {
    if (this.disableWorker || this.workerFailed || typeof Worker === 'undefined') {
      return null;
    }
    if (this.worker) {
      return this.worker;
    }
    try {
      const worker = new Worker(new URL('./worker.js', import.meta.url), {
        type: 'module',
      });
      worker.onmessage = (event: MessageEvent<WorkerIndexResponse>) => {
        const msg = event.data;
        const job = this.pending.get(msg.id);
        if (!job) return;
        this.pending.delete(msg.id);
        if (msg.ok) {
          job.resolve(msg.payload);
        } else {
          job.reject(new Error(msg.error));
        }
      };
      worker.onerror = (event) => {
        const message = event.message || 'XCF Worker error';
        this.workerFailed = true;
        this.terminateWorker(new Error(message));
      };
      this.worker = worker;
      return worker;
    } catch {
      this.workerFailed = true;
      return null;
    }
  }

  private terminateWorker(rejectReason?: Error): void {
    if (this.worker) {
      this.worker.terminate();
      this.worker = null;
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

  /**
   * Transfers ownership of `buffer` to the Worker (when available), validates & indexes
   * the XCF stream via `xcad-core` WASM, and transfers the JS `ArrayBuffer` zero-copy back.
   * Automatically falls back to same-process execution when Web Workers are absent.
   */
  async indexXcfBuffer(buffer: ArrayBuffer): Promise<XcfIndexedPayload> {
    if (this.disposed) {
      throw new Error('XcfWorkerBridge has been disposed');
    }
    const memBuf = getWasmMemoryBuffer();
    if (memBuf && buffer === memBuf) {
      throw new Error('Refusing to transfer WebAssembly.Memory.buffer');
    }

    const worker = this.ensureWorker();
    if (!worker) {
      return validateAndIndexXcf(buffer, { chunkSize: this.chunkSize });
    }

    const id = this.nextId;
    this.nextId += 1;

    return new Promise<XcfIndexedPayload>((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      const request: WorkerIndexRequest = {
        id,
        type: 'index',
        buffer,
        chunkSize: this.chunkSize,
      };
      try {
        worker.postMessage(request, [buffer]);
      } catch (err) {
        this.pending.delete(id);
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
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
