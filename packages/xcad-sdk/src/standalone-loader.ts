import {
  XCF_HEADER_BYTES,
  XCF_MODE_PROGRESSIVE_ARCHIVE,
  inspectXcfHeader,
  parseProgressiveArchiveDirectory,
  type XcfInlineRasterSlice,
  type XcfProgressiveArchiveDirectory,
  type XcfSubframeEntry,
} from 'xcad-wasm-worker';
import {
  buildTileDescriptorsFromArchive,
  type TileFetchClientLike,
  type TileStreamDescriptor,
} from './tile-streamer.js';
import type { LoadStandaloneXcfOptions, StandaloneXcfSource } from './types.js';

const INITIAL_RANGE_PROBE_BYTES = 65536;

function createAbortError(): Error {
  const err = new Error('The operation was aborted');
  err.name = 'AbortError';
  return err;
}

function combineAbortSignals(
  a?: AbortSignal,
  b?: AbortSignal,
): { signal: AbortSignal; cleanup: () => void } {
  const controller = new AbortController();
  const onAbort = () => controller.abort();
  if (a?.aborted || b?.aborted) {
    controller.abort();
    return { signal: controller.signal, cleanup: () => {} };
  }
  a?.addEventListener('abort', onAbort, { once: true });
  b?.addEventListener('abort', onAbort, { once: true });
  return {
    signal: controller.signal,
    cleanup: () => {
      a?.removeEventListener('abort', onAbort);
      b?.removeEventListener('abort', onAbort);
    },
  };
}

function parseContentRangeTotalLength(header: string | null): number | null {
  if (!header) return null;
  const match = /^bytes\s+\d+-\d+\/(\d+)$/i.exec(header.trim());
  if (!match) return null;
  const total = Number(match[1]);
  return Number.isSafeInteger(total) && total >= 0 ? total : null;
}

function parseDecodedContentLength(headers: Headers | undefined): number | null {
  const enc = headers?.get?.('Content-Encoding')?.trim().toLowerCase() ?? '';
  if (enc && enc !== 'identity') return null;
  const header = headers?.get?.('Content-Length') ?? null;
  if (!header) return null;
  const trimmed = header.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const total = Number(trimmed);
  return Number.isSafeInteger(total) && total > 0 ? total : null;
}

async function readResponseArrayBuffer(
  resp: Response,
  signal?: AbortSignal,
  onBytes?: (loaded: number) => void,
): Promise<ArrayBuffer> {
  if (onBytes && resp.body && typeof resp.body.getReader === 'function') {
    const reader = resp.body.getReader();
    const chunks: Uint8Array[] = [];
    let loaded = 0;
    try {
      while (true) {
        if (signal?.aborted) {
          void reader.cancel().catch(() => {});
          throw createAbortError();
        }
        const { done, value } = await reader.read();
        if (done) break;
        if (value && value.byteLength > 0) {
          chunks.push(value);
          loaded += value.byteLength;
          onBytes(loaded);
        }
      }
    } catch (err) {
      void reader.cancel().catch(() => {});
      if (signal?.aborted) throw createAbortError();
      throw err;
    }
    const merged = new Uint8Array(loaded);
    let offset = 0;
    for (const c of chunks) {
      merged.set(c, offset);
      offset += c.byteLength;
    }
    return merged.buffer;
  }
  const buf = await resp.arrayBuffer();
  onBytes?.(buf.byteLength);
  return buf;
}

function normalizeToUint8Array(source: ArrayBuffer | Uint8Array): Uint8Array {
  return source instanceof Uint8Array ? source : new Uint8Array(source);
}

function toStandaloneArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  if (
    bytes.buffer instanceof ArrayBuffer &&
    bytes.byteOffset === 0 &&
    bytes.byteLength === bytes.buffer.byteLength
  ) {
    return bytes.buffer;
  }
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

function concatUint8Arrays(a: Uint8Array, b: Uint8Array): Uint8Array<ArrayBuffer> {
  const merged = new Uint8Array(new ArrayBuffer(a.byteLength + b.byteLength));
  merged.set(a, 0);
  merged.set(b, a.byteLength);
  return merged;
}

interface StreamWaiter {
  _requiredBytes: number;
  _resolve: () => void;
  _reject: (err: Error) => void;
  _cleanup: () => void;
}

/**
 * Incrementally buffers an HTTP `200 OK` `ReadableStream<Uint8Array>` so `Lod0` can mount
 * immediately as soon as prefix bytes arrive, while tiles and `SearchIndex` hydrate on demand.
 */
export class IncrementalArchiveStreamBuffer {
  private _buf: Uint8Array = new Uint8Array(65536);
  private _receivedLen = 0;
  private _done = false;
  private _cancelled = false;
  private _streamError: Error | null = null;
  private readonly _waiters = new Set<StreamWaiter>();
  private readonly _doneWaiters = new Set<StreamWaiter>();
  private readonly _reader: ReadableStreamDefaultReader<Uint8Array>;
  private _onProgress: ((receivedBytes: number) => void) | null;

  constructor(stream: ReadableStream<Uint8Array>, onProgress?: (receivedBytes: number) => void) {
    this._reader = stream.getReader();
    this._onProgress = onProgress ?? null;
    void this._pump();
  }

  clearProgressListener(): void {
    this._onProgress = null;
  }

  private async _pump(): Promise<void> {
    try {
      while (!this._cancelled) {
        const { done, value } = await this._reader.read();
        if (done) {
          this._markDone();
          return;
        }
        if (value && value.byteLength > 0) {
          this._append(value);
        }
      }
    } catch (err) {
      if (!this._cancelled) {
        void this._reader.cancel().catch(() => {});
        this._markError(err instanceof Error ? err : new Error(String(err)));
      }
    }
  }

  private _ensureCapacity(required: number): void {
    if (required <= this._buf.byteLength) return;
    let nextCap = Math.max(65536, this._buf.byteLength);
    while (nextCap < required) {
      nextCap *= 2;
    }
    const next = new Uint8Array(nextCap);
    next.set(this._buf.subarray(0, this._receivedLen), 0);
    this._buf = next;
  }

  private _append(chunk: Uint8Array): void {
    const nextLen = this._receivedLen + chunk.byteLength;
    this._ensureCapacity(nextLen);
    this._buf.set(chunk, this._receivedLen);
    this._receivedLen = nextLen;
    this._onProgress?.(nextLen);

    for (const waiter of Array.from(this._waiters)) {
      if (this._receivedLen >= waiter._requiredBytes) {
        this._waiters.delete(waiter);
        waiter._cleanup();
        waiter._resolve();
      }
    }
  }

  private _markDone(): void {
    this._done = true;
    for (const waiter of Array.from(this._waiters)) {
      this._waiters.delete(waiter);
      waiter._cleanup();
      if (this._receivedLen >= waiter._requiredBytes) {
        waiter._resolve();
      } else {
        waiter._reject(
          new Error(
            `Truncated XCF stream: expected at least ${waiter._requiredBytes} bytes, received ${this._receivedLen}`,
          ),
        );
      }
    }
    for (const waiter of Array.from(this._doneWaiters)) {
      this._doneWaiters.delete(waiter);
      waiter._cleanup();
      waiter._resolve();
    }
  }

  private _markError(err: Error): void {
    this._streamError = err;
    for (const waiter of Array.from(this._waiters)) {
      this._waiters.delete(waiter);
      waiter._cleanup();
      waiter._reject(err);
    }
    for (const waiter of Array.from(this._doneWaiters)) {
      this._doneWaiters.delete(waiter);
      waiter._cleanup();
      waiter._reject(err);
    }
  }

  waitForBytes(requiredBytes: number, signal?: AbortSignal): Promise<void> {
    if (signal?.aborted || this._cancelled) {
      return Promise.reject(createAbortError());
    }
    if (this._receivedLen >= requiredBytes) {
      return Promise.resolve();
    }
    if (this._streamError) {
      return Promise.reject(this._streamError);
    }
    if (this._done) {
      return Promise.reject(
        new Error(
          `Truncated XCF stream: expected at least ${requiredBytes} bytes, received ${this._receivedLen}`,
        ),
      );
    }
    return new Promise<void>((resolve, reject) => {
      const onAbort = () => {
        this._waiters.delete(waiter);
        reject(createAbortError());
      };
      const waiter: StreamWaiter = {
        _requiredBytes: requiredBytes,
        _resolve: resolve,
        _reject: reject,
        _cleanup: () => {
          signal?.removeEventListener('abort', onAbort);
        },
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      this._waiters.add(waiter);
    });
  }

  peekPrefix(length: number): Uint8Array {
    return this._buf.subarray(0, Math.min(length, this._receivedLen));
  }

  sliceSync(offset: number, length: number): ArrayBuffer {
    const end = offset + length;
    if (end > this._receivedLen) {
      throw new Error(`Stream slice out of bounds (${end} > ${this._receivedLen})`);
    }
    return this._buf.slice(offset, end).buffer;
  }

  async readRange(offset: number, length: number, signal?: AbortSignal): Promise<ArrayBuffer> {
    await this.waitForBytes(offset + length, signal);
    return this.sliceSync(offset, length);
  }

  async waitForAll(signal?: AbortSignal): Promise<ArrayBuffer> {
    if (signal?.aborted || this._cancelled) {
      throw createAbortError();
    }
    if (this._streamError) {
      throw this._streamError;
    }
    if (!this._done) {
      await new Promise<void>((resolve, reject) => {
        const onAbort = () => {
          this._doneWaiters.delete(waiter);
          reject(createAbortError());
        };
        const waiter: StreamWaiter = {
          _requiredBytes: 0,
          _resolve: resolve,
          _reject: reject,
          _cleanup: () => {
            signal?.removeEventListener('abort', onAbort);
          },
        };
        signal?.addEventListener('abort', onAbort, { once: true });
        this._doneWaiters.add(waiter);
      });
    }
    return this._buf.slice(0, this._receivedLen).buffer;
  }

  cancel(): void {
    if (this._cancelled) return;
    this._cancelled = true;
    const abortErr = createAbortError();
    for (const waiter of Array.from(this._waiters)) {
      this._waiters.delete(waiter);
      waiter._cleanup();
      waiter._reject(abortErr);
    }
    for (const waiter of Array.from(this._doneWaiters)) {
      this._doneWaiters.delete(waiter);
      waiter._cleanup();
      waiter._reject(abortErr);
    }
    void this._reader.cancel().catch(() => {
      // Ignore cancellation errors on already-closed streams.
    });
  }
}

export type ResolvedStandaloneXcf =
  | {
      kind: 'singleFrame';
      buffer: ArrayBuffer;
    }
  | {
      kind: 'progressiveArchive';
      directory: XcfProgressiveArchiveDirectory;
      lod0Buffer: ArrayBuffer;
      tileDescriptors: TileStreamDescriptor[];
      tileClient: TileFetchClientLike;
      fetchSearchIndex: ((signal?: AbortSignal) => Promise<ArrayBuffer>) | null;
      eagerIndexSearch: boolean;
      cancel: () => void;
    };

function verifySubframeWireChecksum(buffer: ArrayBuffer, expectedEtagXxh3Hex: string, label: string): void {
  if (buffer.byteLength < XCF_HEADER_BYTES) {
    throw new Error(`${label} truncated (${buffer.byteLength} < ${XCF_HEADER_BYTES})`);
  }
  const dv = new DataView(buffer, 0, XCF_HEADER_BYTES);
  const lo = dv.getUint32(16, true);
  const hi = dv.getUint32(20, true);
  const actual = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
  if (actual !== expectedEtagXxh3Hex.toLowerCase()) {
    throw new Error(
      `${label} SUBF wire checksum mismatch: expected ${expectedEtagXxh3Hex}, got ${actual}`,
    );
  }
}

function buildTileLookupMap(tiles: readonly XcfSubframeEntry[]): Map<string, XcfSubframeEntry> {
  const descriptors = buildTileDescriptorsFromArchive(tiles);
  const map = new Map<string, XcfSubframeEntry>();
  for (let i = 0; i < tiles.length; i += 1) {
    map.set(descriptors[i]!.tileUrl, tiles[i]!);
  }
  return map;
}

function resolveFromMemoryBytes(bytes: Uint8Array): ResolvedStandaloneXcf {
  const header = inspectXcfHeader(bytes);
  if (header.mode !== XCF_MODE_PROGRESSIVE_ARCHIVE) {
    return { kind: 'singleFrame', buffer: toStandaloneArrayBuffer(bytes) };
  }
  const directory = parseProgressiveArchiveDirectory(bytes);
  const lod0 = directory.lod0;
  if (!lod0) {
    throw new Error('ProgressiveArchive is missing a Lod0 subframe entry');
  }
  if (lod0.fileOffset + lod0.byteLen > bytes.byteLength) {
    throw new Error(
      `ProgressiveArchive Lod0 subframe out of bounds (${lod0.fileOffset + lod0.byteLen} > ${bytes.byteLength})`,
    );
  }
  const lod0Buffer = bytes.slice(lod0.fileOffset, lod0.fileOffset + lod0.byteLen).buffer;
  verifySubframeWireChecksum(lod0Buffer, lod0.etagXxh3Hex, 'Archive Lod0');
  const tileDescriptors = buildTileDescriptorsFromArchive(directory.tiles);
  const tileMap = buildTileLookupMap(directory.tiles);

  const tileClient: TileFetchClientLike = {
    async fetchTileXcf(tileUrl: string, signal?: AbortSignal): Promise<ArrayBuffer> {
      if (signal?.aborted) throw createAbortError();
      const entry = tileMap.get(tileUrl);
      if (!entry) {
        throw new Error(`Unknown archive tile URL: ${tileUrl}`);
      }
      if (entry.fileOffset + entry.byteLen > bytes.byteLength) {
        throw new Error(
          `Archive tile ${entry.tileId} out of bounds (${entry.fileOffset + entry.byteLen} > ${bytes.byteLength})`,
        );
      }
      const buf = bytes.slice(entry.fileOffset, entry.fileOffset + entry.byteLen).buffer;
      verifySubframeWireChecksum(buf, entry.etagXxh3Hex, `Archive tile ${entry.tileId}`);
      return buf;
    },
  };

  const searchEntry = directory.searchIndex;
  const fetchSearchIndex = searchEntry
    ? async (signal?: AbortSignal): Promise<ArrayBuffer> => {
        if (signal?.aborted) throw createAbortError();
        if (searchEntry.fileOffset + searchEntry.byteLen > bytes.byteLength) {
          throw new Error(
            `Archive SearchIndex out of bounds (${searchEntry.fileOffset + searchEntry.byteLen} > ${bytes.byteLength})`,
          );
        }
        const buf = bytes.slice(searchEntry.fileOffset, searchEntry.fileOffset + searchEntry.byteLen)
          .buffer;
        verifySubframeWireChecksum(buf, searchEntry.etagXxh3Hex, 'Archive SearchIndex');
        return buf;
      }
    : null;

  return {
    kind: 'progressiveArchive',
    directory,
    lod0Buffer,
    tileDescriptors,
    tileClient,
    fetchSearchIndex,
    eagerIndexSearch: true,
    cancel: () => {},
  };
}

async function fetchExactRange(
  fetchFn: typeof fetch,
  url: string,
  baseHeaders: Record<string, string>,
  offset: number,
  length: number,
  signal?: AbortSignal,
  onBytes?: (loaded: number) => void,
): Promise<ArrayBuffer> {
  if (signal?.aborted) throw createAbortError();
  if (length <= 0) return new ArrayBuffer(0);
  const end = offset + length - 1;
  const resp = await fetchFn(url, {
    method: 'GET',
    headers: {
      ...baseHeaders,
      Range: `bytes=${offset}-${end}`,
    },
    ...(signal ? { signal } : {}),
  });
  if (resp.status === 206) {
    return readResponseArrayBuffer(resp, signal, onBytes);
  }
  if (resp.status === 200) {
    const full = new Uint8Array(await readResponseArrayBuffer(resp, signal, onBytes));
    if (offset + length > full.byteLength) {
      throw new Error(
        `Range fallback response truncated (${offset + length} > ${full.byteLength})`,
      );
    }
    return full.slice(offset, offset + length).buffer;
  }
  throw new Error(`Range request failed for ${url} (bytes=${offset}-${end}): HTTP ${resp.status}`);
}

/**
 * Resolves a standalone `.xcf` source (`ArrayBuffer`, `Uint8Array`, or HTTP/HTTPS URL) into
 * either a single `Compact`/`Lod0` frame or a progressive archive streaming handle (`206 Range`
 * or `200 ReadableStream` incremental early `Lod0` mount).
 */
export async function resolveStandaloneXcfSource(
  source: StandaloneXcfSource,
  options: LoadStandaloneXcfOptions = {},
): Promise<ResolvedStandaloneXcf> {
  if (options.signal?.aborted) {
    throw createAbortError();
  }
  if (typeof source !== 'string') {
    return resolveFromMemoryBytes(normalizeToUint8Array(source));
  }

  const fetchFn = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  const baseHeaders: Record<string, string> = { ...(options.headers ?? {}) };
  const signal = options.signal;
  const onProgress = options.onProgress;
  const emitDownload = (
    loadedBytes: number,
    totalBytes: number | null,
    percentOverride?: number | null,
  ) => {
    if (!onProgress) return;
    const percent =
      percentOverride !== undefined
        ? percentOverride
        : totalBytes && totalBytes > 0
          ? Math.min(82, Math.max(0, Math.round((loadedBytes / totalBytes) * 82)))
          : null;
    onProgress({ phase: 'download', loadedBytes, totalBytes, percent });
  };
  onProgress?.({ phase: 'probe', loadedBytes: 0, totalBytes: null, percent: null });

  const probeResp = await fetchFn(source, {
    method: 'GET',
    headers: {
      ...baseHeaders,
      Range: `bytes=0-${INITIAL_RANGE_PROBE_BYTES - 1}`,
    },
    ...(signal ? { signal } : {}),
  });

  if (probeResp.status === 206) {
    let prefix = new Uint8Array(await probeResp.arrayBuffer());
    const totalLength = parseContentRangeTotalLength(probeResp.headers?.get?.('Content-Range') ?? null);
    const inspection = inspectXcfHeader(prefix);

    if (inspection.mode === XCF_MODE_PROGRESSIVE_ARCHIVE) {
      const reqSubf = inspection.subfRequiredBytes ?? XCF_HEADER_BYTES + 8;
      if (prefix.byteLength < reqSubf) {
        const extraBuf = await fetchExactRange(
          fetchFn,
          source,
          baseHeaders,
          prefix.byteLength,
          reqSubf - prefix.byteLength,
          signal,
        );
        prefix = concatUint8Arrays(prefix, new Uint8Array(extraBuf));
      }
      const directory = parseProgressiveArchiveDirectory(prefix);
      const lod0 = directory.lod0;
      if (!lod0) {
        throw new Error('ProgressiveArchive is missing a Lod0 subframe entry');
      }
      const lod0End = lod0.fileOffset + lod0.byteLen;
      const initialReported = Math.min(prefix.byteLength, lod0End);
      emitDownload(initialReported, lod0End);
      const lod0Buffer =
        prefix.byteLength >= lod0End
          ? prefix.slice(lod0.fileOffset, lod0End).buffer
          : await fetchExactRange(
              fetchFn,
              source,
              baseHeaders,
              lod0.fileOffset,
              lod0.byteLen,
              signal,
              (n) =>
                emitDownload(
                  Math.max(initialReported, Math.min(lod0End, lod0.fileOffset + n)),
                  lod0End,
                ),
            );
      emitDownload(lod0End, lod0End, 82);
      verifySubframeWireChecksum(lod0Buffer, lod0.etagXxh3Hex, 'Archive Lod0');

      const archiveAbort = new AbortController();
      const onParentAbort = () => archiveAbort.abort();
      if (signal?.aborted) {
        archiveAbort.abort();
      } else {
        signal?.addEventListener('abort', onParentAbort, { once: true });
      }

      const tileDescriptors = buildTileDescriptorsFromArchive(directory.tiles);
      const tileMap = buildTileLookupMap(directory.tiles);
      const tileClient: TileFetchClientLike = {
        async fetchTileXcf(tileUrl: string, tileSignal?: AbortSignal): Promise<ArrayBuffer> {
          const entry = tileMap.get(tileUrl);
          if (!entry) {
            throw new Error(`Unknown archive tile URL: ${tileUrl}`);
          }
          const linked = combineAbortSignals(archiveAbort.signal, tileSignal);
          try {
            const buf = await fetchExactRange(
              fetchFn,
              source,
              baseHeaders,
              entry.fileOffset,
              entry.byteLen,
              linked.signal,
            );
            verifySubframeWireChecksum(buf, entry.etagXxh3Hex, `Archive tile ${entry.tileId}`);
            return buf;
          } finally {
            linked.cleanup();
          }
        },
      };

      const searchEntry = directory.searchIndex;
      const fetchSearchIndex = searchEntry
        ? async (searchSignal?: AbortSignal): Promise<ArrayBuffer> => {
            const linked = combineAbortSignals(archiveAbort.signal, searchSignal);
            try {
              const buf = await fetchExactRange(
                fetchFn,
                source,
                baseHeaders,
                searchEntry.fileOffset,
                searchEntry.byteLen,
                linked.signal,
              );
              verifySubframeWireChecksum(buf, searchEntry.etagXxh3Hex, 'Archive SearchIndex');
              return buf;
            } finally {
              linked.cleanup();
            }
          }
        : null;

      return {
        kind: 'progressiveArchive',
        directory,
        lod0Buffer,
        tileDescriptors,
        tileClient,
        fetchSearchIndex,
        eagerIndexSearch: false,
        cancel: () => {
          signal?.removeEventListener('abort', onParentAbort);
          archiveAbort.abort();
        },
      };
    }

    // Non-archive (Compact / Lod0) returned 206 Partial Content:
    if (totalLength !== null && prefix.byteLength >= totalLength) {
      emitDownload(totalLength, totalLength, 82);
      return { kind: 'singleFrame', buffer: toStandaloneArrayBuffer(prefix) };
    }
    if (totalLength !== null && totalLength > prefix.byteLength) {
      emitDownload(prefix.byteLength, totalLength);
      const tailBuf = await fetchExactRange(
        fetchFn,
        source,
        baseHeaders,
        prefix.byteLength,
        totalLength - prefix.byteLength,
        signal,
        (n) => emitDownload(Math.min(totalLength, prefix.byteLength + n), totalLength),
      );
      emitDownload(totalLength, totalLength, 82);
      return {
        kind: 'singleFrame',
        buffer: toStandaloneArrayBuffer(concatUint8Arrays(prefix, new Uint8Array(tailBuf))),
      };
    }
    const fullResp = await fetchFn(source, {
      method: 'GET',
      headers: baseHeaders,
      ...(signal ? { signal } : {}),
    });
    if (!fullResp.ok) {
      throw new Error(`Failed to fetch standalone XCF (${source}): HTTP ${fullResp.status}`);
    }
    const fullLen = parseDecodedContentLength(fullResp.headers);
    const fullBuf = await readResponseArrayBuffer(fullResp, signal, (n) => emitDownload(n, fullLen));
    emitDownload(fullBuf.byteLength, fullLen ?? fullBuf.byteLength, 82);
    return resolveFromMemoryBytes(new Uint8Array(fullBuf));
  }

  if (probeResp.status === 200) {
    const contentLength = parseDecodedContentLength(probeResp.headers);
    if (probeResp.body && typeof probeResp.body.getReader === 'function') {
      let targetBytes = contentLength;
      const streamBuf = new IncrementalArchiveStreamBuffer(
        probeResp.body,
        onProgress
          ? (received) =>
              emitDownload(targetBytes ? Math.min(received, targetBytes) : received, targetBytes)
          : undefined,
      );
      try {
        await streamBuf.waitForBytes(XCF_HEADER_BYTES, signal);
        const header32 = inspectXcfHeader(streamBuf.peekPrefix(XCF_HEADER_BYTES));
        if (header32.mode === XCF_MODE_PROGRESSIVE_ARCHIVE) {
          await streamBuf.waitForBytes(XCF_HEADER_BYTES + 8, signal);
          const header40 = inspectXcfHeader(streamBuf.peekPrefix(XCF_HEADER_BYTES + 8));
          const reqSubf = header40.subfRequiredBytes ?? XCF_HEADER_BYTES + 8;
          await streamBuf.waitForBytes(reqSubf, signal);
          const directory = parseProgressiveArchiveDirectory(streamBuf.peekPrefix(reqSubf));
          const lod0 = directory.lod0;
          if (!lod0) {
            throw new Error('ProgressiveArchive is missing a Lod0 subframe entry');
          }
          const lod0End = lod0.fileOffset + lod0.byteLen;
          targetBytes = lod0End;
          emitDownload(Math.min(streamBuf.peekPrefix(lod0End).byteLength, lod0End), lod0End);
          // Wait ONLY until Lod0 bytes have arrived so first paint happens immediately!
          const lod0Buffer = await streamBuf.readRange(lod0.fileOffset, lod0.byteLen, signal);
          streamBuf.clearProgressListener();
          emitDownload(lod0End, lod0End, 82);
          verifySubframeWireChecksum(lod0Buffer, lod0.etagXxh3Hex, 'Archive Lod0');
          const tileDescriptors = buildTileDescriptorsFromArchive(directory.tiles);
          const tileMap = buildTileLookupMap(directory.tiles);
          const tileClient: TileFetchClientLike = {
            async fetchTileXcf(tileUrl: string, tileSignal?: AbortSignal): Promise<ArrayBuffer> {
              const entry = tileMap.get(tileUrl);
              if (!entry) {
                throw new Error(`Unknown archive tile URL: ${tileUrl}`);
              }
              const buf = await streamBuf.readRange(entry.fileOffset, entry.byteLen, tileSignal);
              verifySubframeWireChecksum(buf, entry.etagXxh3Hex, `Archive tile ${entry.tileId}`);
              return buf;
            },
          };
          const searchEntry = directory.searchIndex;
          const fetchSearchIndex = searchEntry
            ? async (searchSignal?: AbortSignal): Promise<ArrayBuffer> => {
                const buf = await streamBuf.readRange(
                  searchEntry.fileOffset,
                  searchEntry.byteLen,
                  searchSignal,
                );
                verifySubframeWireChecksum(buf, searchEntry.etagXxh3Hex, 'Archive SearchIndex');
                return buf;
              }
            : null;
          return {
            kind: 'progressiveArchive',
            directory,
            lod0Buffer,
            tileDescriptors,
            tileClient,
            fetchSearchIndex,
            eagerIndexSearch: false,
            cancel: () => streamBuf.cancel(),
          };
        }

        // Compact / single-frame over 200 stream: drain full frame.
        const fullBuffer = await streamBuf.waitForAll(signal);
        streamBuf.clearProgressListener();
        emitDownload(fullBuffer.byteLength, targetBytes ?? fullBuffer.byteLength, 82);
        return { kind: 'singleFrame', buffer: fullBuffer };
      } catch (err) {
        streamBuf.cancel();
        throw err;
      }
    }

    const fullBytes = new Uint8Array(await probeResp.arrayBuffer());
    emitDownload(fullBytes.byteLength, contentLength ?? fullBytes.byteLength, 82);
    return resolveFromMemoryBytes(fullBytes);
  }

  throw new Error(`Failed to fetch standalone XCF (${source}): HTTP ${probeResp.status}`);
}

export interface DecodedInlineRaster {
  source: ImageBitmap | HTMLImageElement;
  close: () => void;
}

/**
 * Decodes an inline `TAG_RAS0` raster slice into an uploadable GPU texture source via
 * `createImageBitmap` (preferred, off-main-thread decode) or `HTMLImageElement` fallback (`0` HTTP requests).
 */
export async function decodeInlineRasterSlice(
  slice: XcfInlineRasterSlice,
  signal?: AbortSignal,
): Promise<DecodedInlineRaster | null> {
  if (signal?.aborted) return null;
  const bytesCopy = new Uint8Array(slice.bytes.byteLength);
  bytesCopy.set(slice.bytes);
  const blob = new Blob([bytesCopy], { type: slice.mimeType });

  if (typeof createImageBitmap === 'function') {
    try {
      const bitmap = await createImageBitmap(blob, {
        imageOrientation: 'flipY',
        premultiplyAlpha: 'none',
      });
      if (signal?.aborted) {
        bitmap.close();
        return null;
      }
      return {
        source: bitmap,
        close: () => bitmap.close(),
      };
    } catch {
      // Fall through to HTMLImageElement fallback when createImageBitmap rejects or fails.
    }
  }

  if (
    typeof Image !== 'undefined' &&
    typeof URL !== 'undefined' &&
    typeof URL.createObjectURL === 'function'
  ) {
    const objectUrl = URL.createObjectURL(blob);
    try {
      const img = await new Promise<HTMLImageElement>((resolve, reject) => {
        const el = new Image();
        const onAbort = () => {
          el.onload = null;
          el.onerror = null;
          reject(createAbortError());
        };
        if (signal?.aborted) {
          onAbort();
          return;
        }
        signal?.addEventListener('abort', onAbort, { once: true });
        el.onload = () => {
          signal?.removeEventListener('abort', onAbort);
          resolve(el);
        };
        el.onerror = () => {
          signal?.removeEventListener('abort', onAbort);
          reject(new Error(`Failed to decode inline raster ${slice.assetHashHex}`));
        };
        el.src = objectUrl;
      });
      if (signal?.aborted) return null;
      return {
        source: img,
        close: () => {},
      };
    } finally {
      URL.revokeObjectURL(objectUrl);
    }
  }

  return null;
}
