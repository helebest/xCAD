#!/usr/bin/env node
/**
 * Dual-mode CAD upload & first-screen latency benchmark utility for xCAD.
 *
 * Measures end-to-end first-screen readiness for both:
 *  1. Standalone Mode (`POST /api/v1/drawings` + primary layout `LOD0` `.xcf` fetch)
 *  2. Integrated Mode (`POST /openapi/v1/conversions` + webhook arrival + `XCadSDK`-aligned
 *     `HTTP 206 Range` `ProgressiveArchive` `TAG_SUBF` probe & `SUBFRAME_KIND_LOD0` fetch)
 *
 * Usage:
 *   # Benchmark Mode
 *   node scripts/bench-upload-latency.mjs <cad-file-1> [<cad-file-2> ...] \
 *     [--xcad-origin http://127.0.0.1:8090] \
 *     [--mock-host-origin http://127.0.0.1:8095] \
 *     [--label baseline] \
 *     [--out .verify/proof/bench.json]
 *
 *   # Comparison Mode
 *   node scripts/bench-upload-latency.mjs --compare <before.json> <after.json> \
 *     [--out-md .verify/proof/comparison.md]
 *
 *   # Self-Test Mode (ephemeral local mocks, < 1s)
 *   node scripts/bench-upload-latency.mjs --self-test
 */

import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { performance } from 'node:perf_hooks';
import { fileURLToPath, pathToFileURL } from 'node:url';

// XCF1 binary wire constants (aligned 1:1 with packages/xcad-wasm-worker/src/xcf-types.ts)
export const XCF_HEADER_BYTES = 32;
export const XCF_CHUNK_HEADER_BYTES = 8;
export const XCF_SUBF_RECORD_BYTES = 48;

export const XCF_MODE_COMPACT = 0;
export const XCF_MODE_PROGRESSIVE_LOD0 = 1;
export const XCF_MODE_PROGRESSIVE_TILE = 2;
export const XCF_MODE_SEARCH_INDEX = 3;
export const XCF_MODE_PROGRESSIVE_ARCHIVE = 4;

export const SUBFRAME_KIND_LOD0 = 0;
export const SUBFRAME_KIND_TILE = 1;
export const SUBFRAME_KIND_SEARCH_INDEX = 2;

export const INITIAL_RANGE_PROBE_BYTES = 65536;
export const DEFAULT_POLL_INTERVAL_MS = 50;
export const DEFAULT_POLL_TIMEOUT_MS = 300_000;
export const CLEANUP_TIMEOUT_MS = 5_000;

function createDeadlineSignal(deadlineMs, contextLabel) {
  const remaining = deadlineMs - performance.now();
  if (remaining <= 0) {
    throw new Error(`Timed out waiting for ${contextLabel}`);
  }
  return AbortSignal.timeout(Math.max(1, Math.ceil(remaining)));
}

function assertUniqueFileNames(names, contextLabel) {
  const seen = new Set();
  for (const name of names) {
    if (seen.has(name)) {
      throw new Error(
        `Duplicate fileName "${name}" in ${contextLabel}; benchmark inputs must have distinct file names`,
      );
    }
    seen.add(name);
  }
}

function roundMs(value) {
  return Number(value.toFixed(3));
}

function formatU64Hex(lo, hi) {
  return `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
}

function normalizeOrigin(origin) {
  return String(origin).trim().replace(/\/+$/, '');
}

function resolveEndpointUrl(origin, relOrAbs) {
  if (/^https?:\/\//i.test(relOrAbs)) {
    return relOrAbs;
  }
  const suffix = relOrAbs.startsWith('/') ? relOrAbs : `/${relOrAbs}`;
  return `${normalizeOrigin(origin)}${suffix}`;
}

function xcfModeToLabel(mode) {
  switch (mode) {
    case XCF_MODE_COMPACT:
      return 'compact';
    case XCF_MODE_PROGRESSIVE_LOD0:
      return 'progressive-lod0';
    case XCF_MODE_PROGRESSIVE_TILE:
      return 'progressive-tile';
    case XCF_MODE_SEARCH_INDEX:
      return 'search-index';
    case XCF_MODE_PROGRESSIVE_ARCHIVE:
      return 'progressive-archive';
    default:
      return `unknown(${mode})`;
  }
}

function concatUint8Arrays(a, b) {
  const merged = new Uint8Array(a.byteLength + b.byteLength);
  merged.set(a, 0);
  merged.set(b, a.byteLength);
  return merged;
}

/**
 * Parses an HTTP `Server-Timing` header (e.g. `parse;dur=12.500, vec;dur=8.250, pack;dur=1.750`)
 * into a metric-name -> duration-in-ms map.
 */
export function parseServerTiming(headerValue) {
  const metrics = {};
  if (!headerValue || typeof headerValue !== 'string') {
    return metrics;
  }
  for (const part of headerValue.split(',')) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const segments = trimmed.split(';').map((s) => s.trim());
    const name = segments[0];
    if (!name) continue;
    for (let i = 1; i < segments.length; i += 1) {
      const m = /^dur\s*=\s*([0-9]+(?:\.[0-9]+)?)$/i.exec(segments[i]);
      if (m) {
        const val = Number(m[1]);
        if (Number.isFinite(val)) {
          metrics[name] = roundMs(val);
        }
      }
    }
  }
  return metrics;
}

/**
 * Parses `Content-Range: bytes <start>-<end>/<total|*>` into `{ start, end, total }` or `null`.
 */
export function parseContentRange(headerValue) {
  if (!headerValue || typeof headerValue !== 'string') return null;
  const match = /^bytes\s+(\d+)-(\d+)\/(\d+|\*)$/i.exec(headerValue.trim());
  if (!match) return null;
  const start = Number(match[1]);
  const end = Number(match[2]);
  const total = match[3] === '*' ? null : Number(match[3]);
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 0 || end < start) {
    return null;
  }
  if (total !== null && (!Number.isSafeInteger(total) || total <= end)) {
    return null;
  }
  return { start, end, total };
}

/**
 * Parses `Content-Range: bytes <start>-<end>/<total>` and returns `<total>` or `null`.
 */
export function parseContentRangeTotalLength(headerValue) {
  const parsed = parseContentRange(headerValue);
  return parsed ? parsed.total : null;
}

/**
 * Inspects the fixed 32-byte `XCF1` header (and optional 8-byte `TAG_SUBF` chunk header at
 * offset 32 when `mode === XCF_MODE_PROGRESSIVE_ARCHIVE`), matching `inspectXcfHeader` in
 * `packages/xcad-wasm-worker/src/index.ts`.
 */
export function inspectXcfHeader(input) {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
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
  const mode = modeFlags & 0x0f;
  const compression = (modeFlags >>> 4) & 0x0f;
  if (
    mode !== XCF_MODE_COMPACT &&
    mode !== XCF_MODE_PROGRESSIVE_LOD0 &&
    mode !== XCF_MODE_PROGRESSIVE_TILE &&
    mode !== XCF_MODE_SEARCH_INDEX &&
    mode !== XCF_MODE_PROGRESSIVE_ARCHIVE
  ) {
    throw new Error(`Unsupported XCF stream mode: ${mode}`);
  }
  const chunkCount = view.getUint32(8, true);
  const rawByteLen = view.getUint32(12, true);
  const checksumXxh3Hex = formatU64Hex(view.getUint32(16, true), view.getUint32(20, true));

  const out = {
    version,
    mode,
    compression,
    chunkCount,
    rawByteLen,
    checksumXxh3Hex,
  };

  if (mode === XCF_MODE_PROGRESSIVE_ARCHIVE && bytes.byteLength >= XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES) {
    const tag = String.fromCharCode(bytes[32], bytes[33], bytes[34], bytes[35]);
    if (tag !== 'SUBF') {
      throw new Error(`Expected TAG_SUBF at offset 32 in ProgressiveArchive, got '${tag}'`);
    }
    const subfPayloadLen = view.getUint32(36, true);
    out.subfPayloadLen = subfPayloadLen;
    out.subfRequiredBytes = XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES + subfPayloadLen;
  }

  return out;
}

/**
 * Parses the `TAG_SUBF` subframe directory of a `ProgressiveArchive` (`mode = 4`, `Raw(0)`),
 * matching `parseProgressiveArchiveDirectory` in `packages/xcad-wasm-worker/src/index.ts`.
 */
export function parseProgressiveArchiveDirectory(input) {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  const info = inspectXcfHeader(bytes);
  if (info.mode !== XCF_MODE_PROGRESSIVE_ARCHIVE) {
    throw new Error(`Expected ProgressiveArchive(4) frame for SUBF directory, got mode ${info.mode}`);
  }
  if (info.compression !== 0) {
    throw new Error(
      `ProgressiveArchive outer container must be Raw(0), got compression ${info.compression}`,
    );
  }
  if (
    bytes.byteLength < XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES ||
    info.subfPayloadLen === undefined
  ) {
    throw new Error(
      `Truncated SUBF chunk header: need at least ${XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES} bytes, got ${bytes.byteLength}`,
    );
  }
  const subfPayloadLen = info.subfPayloadLen;
  if (subfPayloadLen % XCF_SUBF_RECORD_BYTES !== 0) {
    throw new Error(
      `Invalid SUBF payload length ${subfPayloadLen}: not a multiple of ${XCF_SUBF_RECORD_BYTES}`,
    );
  }
  const requiredBytes = XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES + subfPayloadLen;
  if (bytes.byteLength < requiredBytes) {
    throw new Error(
      `Truncated SUBF directory: need ${requiredBytes} bytes, got ${bytes.byteLength}`,
    );
  }

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const count = subfPayloadLen / XCF_SUBF_RECORD_BYTES;
  const subframes = new Array(count);
  let lod0 = null;
  const tiles = [];
  let searchIndex = null;

  for (let i = 0; i < count; i += 1) {
    const o = XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES + i * XCF_SUBF_RECORD_BYTES;
    const offsetLo = view.getUint32(o, true);
    const offsetHi = view.getUint32(o + 4, true);
    const fileOffset = offsetHi * 0x1_0000_0000 + offsetLo;
    const byteLen = view.getUint32(o + 8, true);
    const rawLen = view.getUint32(o + 12, true);
    const etagLo = view.getUint32(o + 16, true);
    const etagHi = view.getUint32(o + 20, true);
    const bboxRte = [
      view.getFloat32(o + 24, true),
      view.getFloat32(o + 28, true),
      view.getFloat32(o + 32, true),
      view.getFloat32(o + 36, true),
    ];
    const hilbertCode = view.getUint32(o + 40, true);
    const tileId = view.getUint16(o + 44, true);
    const subframeKind = bytes[o + 46];
    const flags = bytes[o + 47];

    if (
      subframeKind !== SUBFRAME_KIND_LOD0 &&
      subframeKind !== SUBFRAME_KIND_TILE &&
      subframeKind !== SUBFRAME_KIND_SEARCH_INDEX
    ) {
      throw new Error(`Unknown SUBF subframe_kind ${subframeKind} at index ${i}`);
    }

    const entry = {
      fileOffset,
      byteLen,
      rawLen,
      etagXxh3Hex: formatU64Hex(etagLo, etagHi),
      bboxRte,
      hilbertCode,
      tileId,
      subframeKind,
      flags,
    };
    subframes[i] = entry;
    if (subframeKind === SUBFRAME_KIND_LOD0) {
      if (!lod0) lod0 = entry;
    } else if (subframeKind === SUBFRAME_KIND_TILE) {
      tiles.push(entry);
    } else if (subframeKind === SUBFRAME_KIND_SEARCH_INDEX) {
      if (!searchIndex) searchIndex = entry;
    }
  }

  return {
    version: info.version,
    chunkCount: info.chunkCount,
    rawByteLen: info.rawByteLen,
    checksumXxh3Hex: info.checksumXxh3Hex,
    subfByteOffset: XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES,
    subfPayloadLen,
    subframes,
    lod0,
    tiles,
    searchIndex,
  };
}

function verifySubframeWireChecksum(bytes, expectedEtagXxh3Hex, label) {
  if (bytes.byteLength < XCF_HEADER_BYTES) {
    throw new Error(`${label} truncated (${bytes.byteLength} < ${XCF_HEADER_BYTES})`);
  }
  const dv = new DataView(bytes.buffer, bytes.byteOffset, XCF_HEADER_BYTES);
  const lo = dv.getUint32(16, true);
  const hi = dv.getUint32(20, true);
  const actual = formatU64Hex(lo, hi);
  if (actual !== expectedEtagXxh3Hex.toLowerCase()) {
    throw new Error(
      `${label} SUBF wire checksum mismatch: expected ${expectedEtagXxh3Hex}, got ${actual}`,
    );
  }
}

async function fetchRangeChunk(url, offset, length, baseHeaders = {}, getSignal = null) {
  if (length <= 0) {
    return {
      status: 206,
      rangeHeader: null,
      bytes: new Uint8Array(0),
      transferredBytes: 0,
      totalLength: null,
    };
  }
  const end = offset + length - 1;
  const rangeHeader = `bytes=${offset}-${end}`;
  const resp = await fetch(url, {
    method: 'GET',
    headers: {
      ...baseHeaders,
      Range: rangeHeader,
    },
    signal: typeof getSignal === 'function' ? getSignal() : undefined,
  });
  if (resp.status === 206) {
    const cr = parseContentRange(resp.headers.get('content-range'));
    if (!cr || cr.start !== offset) {
      throw new Error(
        `Invalid or mismatched Content-Range (${resp.headers.get('content-range') ?? 'missing'}) for ${url} (${rangeHeader})`,
      );
    }
    const buf = new Uint8Array(await resp.arrayBuffer());
    const declaredSpan = cr.end - cr.start + 1;
    if (buf.byteLength !== declaredSpan || buf.byteLength !== length) {
      throw new Error(
        `Incomplete 206 Range body for ${url} (${rangeHeader}): expected ${length} bytes (Content-Range span ${declaredSpan}), got ${buf.byteLength}`,
      );
    }
    return {
      status: 206,
      rangeHeader,
      bytes: buf,
      transferredBytes: buf.byteLength,
      totalLength: cr.total,
    };
  }
  if (resp.status === 200) {
    const full = new Uint8Array(await resp.arrayBuffer());
    if (offset + length > full.byteLength) {
      throw new Error(
        `Range fallback response truncated (${offset + length} > ${full.byteLength}) for ${url}`,
      );
    }
    return {
      status: 200,
      rangeHeader,
      bytes: full.subarray(offset, offset + length),
      transferredBytes: full.byteLength,
      totalLength: full.byteLength,
    };
  }
  const errBody = await resp.text().catch(() => '');
  throw new Error(
    `Range request failed for ${url} (${rangeHeader}): HTTP ${resp.status} ${errBody.slice(0, 200)}`,
  );
}

/**
 * Replicates `XCadSDK` `resolveStandaloneXcfSource` (`packages/xcad-sdk/src/standalone-loader.ts`)
 * first-screen network reads against a standalone `.xcf` URL:
 *  - Request 1: `GET` with `Range: bytes=0-65535` (64 KiB probe)
 *  - If `ProgressiveArchive`: ensures `TAG_SUBF` directory is loaded, locates `SUBFRAME_KIND_LOD0`,
 *    and when `LOD0` extends past the initial probe, issues Request 2 for the exact `LOD0` byte
 *    range (`206 Partial Content`) without downloading trailing tiles.
 *  - If server ignores `Range` and responds `200 OK` on a `ProgressiveArchive`: streams incrementally
 *    only through `TAG_SUBF` + `LOD0` and cancels the remaining trailing-tile stream immediately.
 *  - If `Compact` (or single-frame) and total length > probe size: fetches remaining bytes.
 */
export async function fetchFirstScreenRangeXcf(url, baseHeaders = {}, getSignal = null) {
  const requests = [];
  let transferredBytes = 0;

  const probeRange = `bytes=0-${INITIAL_RANGE_PROBE_BYTES - 1}`;
  const probeResp = await fetch(url, {
    method: 'GET',
    headers: {
      ...baseHeaders,
      Range: probeRange,
    },
    signal: typeof getSignal === 'function' ? getSignal() : undefined,
  });

  if (probeResp.status === 206) {
    const probeCr = parseContentRange(probeResp.headers.get('content-range'));
    if (!probeCr || probeCr.start !== 0) {
      throw new Error(
        `Invalid or mismatched probe Content-Range (${probeResp.headers.get('content-range') ?? 'missing'}) for ${url}`,
      );
    }
    let prefix = new Uint8Array(await probeResp.arrayBuffer());
    const expectedProbeSpan = probeCr.end - probeCr.start + 1;
    const expectedProbeLen =
      probeCr.total !== null
        ? Math.min(INITIAL_RANGE_PROBE_BYTES, probeCr.total)
        : expectedProbeSpan;
    if (prefix.byteLength !== expectedProbeSpan || prefix.byteLength !== expectedProbeLen) {
      throw new Error(
        `Incomplete 206 probe body for ${url}: expected ${expectedProbeLen} bytes, got ${prefix.byteLength}`,
      );
    }
    transferredBytes += prefix.byteLength;
    requests.push({ range: probeRange, status: 206, byteLen: prefix.byteLength });
    const totalLength = probeCr.total;
    const inspection = inspectXcfHeader(prefix);

    if (inspection.mode === XCF_MODE_PROGRESSIVE_ARCHIVE) {
      const reqSubf = inspection.subfRequiredBytes ?? XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES;
      if (prefix.byteLength < reqSubf) {
        const extra = await fetchRangeChunk(
          url,
          prefix.byteLength,
          reqSubf - prefix.byteLength,
          baseHeaders,
          getSignal,
        );
        transferredBytes += extra.transferredBytes;
        requests.push({
          range: extra.rangeHeader,
          status: extra.status,
          byteLen: extra.transferredBytes,
        });
        prefix = concatUint8Arrays(prefix, extra.bytes);
      }

      const directory = parseProgressiveArchiveDirectory(prefix);
      const lod0 = directory.lod0;
      if (!lod0) {
        throw new Error(`ProgressiveArchive at ${url} is missing a SUBFRAME_KIND_LOD0 entry`);
      }

      const lod0End = lod0.fileOffset + lod0.byteLen;
      let lod0Bytes;
      if (prefix.byteLength >= lod0End) {
        lod0Bytes = prefix.subarray(lod0.fileOffset, lod0End);
      } else {
        const lod0Fetch = await fetchRangeChunk(
          url,
          lod0.fileOffset,
          lod0.byteLen,
          baseHeaders,
          getSignal,
        );
        transferredBytes += lod0Fetch.transferredBytes;
        requests.push({
          range: lod0Fetch.rangeHeader,
          status: lod0Fetch.status,
          byteLen: lod0Fetch.transferredBytes,
        });
        lod0Bytes = lod0Fetch.bytes;
      }
      if (lod0Bytes.byteLength !== lod0.byteLen) {
        throw new Error(
          `Incomplete Archive Lod0 bytes (${lod0Bytes.byteLength} !== ${lod0.byteLen}) at ${url}`,
        );
      }
      verifySubframeWireChecksum(lod0Bytes, lod0.etagXxh3Hex, 'Archive Lod0');

      return {
        xcfModeCode: inspection.mode,
        xcfMode: xcfModeToLabel(inspection.mode),
        archiveTotalByteLen: totalLength,
        firstScreenTransferredBytes: transferredBytes,
        lod0ByteLen: lod0Bytes.byteLength,
        tileCountFromSubf: directory.tiles.length,
        hasSearchSubframe: directory.searchIndex !== null,
        requests,
      };
    }

    // Compact / single-frame returned 206 Partial Content
    if (totalLength !== null && totalLength > prefix.byteLength) {
      const tail = await fetchRangeChunk(
        url,
        prefix.byteLength,
        totalLength - prefix.byteLength,
        baseHeaders,
        getSignal,
      );
      transferredBytes += tail.transferredBytes;
      requests.push({
        range: tail.rangeHeader,
        status: tail.status,
        byteLen: tail.transferredBytes,
      });
      prefix = concatUint8Arrays(prefix, tail.bytes);
    } else if (totalLength === null) {
      const fullResp = await fetch(url, {
        method: 'GET',
        headers: baseHeaders,
        signal: typeof getSignal === 'function' ? getSignal() : undefined,
      });
      if (!fullResp.ok) {
        throw new Error(`Failed full fallback fetch for ${url}: HTTP ${fullResp.status}`);
      }
      const fullBytes = new Uint8Array(await fullResp.arrayBuffer());
      transferredBytes += fullBytes.byteLength;
      requests.push({ range: null, status: fullResp.status, byteLen: fullBytes.byteLength });
      prefix = fullBytes;
    }

    return {
      xcfModeCode: inspection.mode,
      xcfMode: xcfModeToLabel(inspection.mode),
      archiveTotalByteLen: totalLength ?? prefix.byteLength,
      firstScreenTransferredBytes: transferredBytes,
      lod0ByteLen: prefix.byteLength,
      tileCountFromSubf: 0,
      hasSearchSubframe: false,
      requests,
    };
  }

  if (probeResp.status === 200) {
    const contentLenHeader = Number(probeResp.headers.get('content-length'));
    const declaredTotalLen =
      Number.isSafeInteger(contentLenHeader) && contentLenHeader > 0 ? contentLenHeader : null;

    if (!probeResp.body) {
      const fullBytes = new Uint8Array(await probeResp.arrayBuffer());
      transferredBytes += fullBytes.byteLength;
      requests.push({ range: probeRange, status: 200, byteLen: fullBytes.byteLength });
      const inspection = inspectXcfHeader(fullBytes);
      let lod0ByteLen = fullBytes.byteLength;
      let tileCountFromSubf = 0;
      let hasSearchSubframe = false;
      if (inspection.mode === XCF_MODE_PROGRESSIVE_ARCHIVE) {
        const directory = parseProgressiveArchiveDirectory(fullBytes);
        if (!directory.lod0) {
          throw new Error(`ProgressiveArchive at ${url} is missing a SUBFRAME_KIND_LOD0 entry`);
        }
        const lod0 = directory.lod0;
        const lod0End = lod0.fileOffset + lod0.byteLen;
        if (lod0End > fullBytes.byteLength) {
          throw new Error(
            `Truncated HTTP 200 ProgressiveArchive at ${url}: LOD0 end ${lod0End} exceeds body ${fullBytes.byteLength}`,
          );
        }
        const lod0Bytes = fullBytes.subarray(lod0.fileOffset, lod0End);
        verifySubframeWireChecksum(lod0Bytes, lod0.etagXxh3Hex, 'Archive Lod0');
        lod0ByteLen = lod0Bytes.byteLength;
        tileCountFromSubf = directory.tiles.length;
        hasSearchSubframe = directory.searchIndex !== null;
      }
      return {
        xcfModeCode: inspection.mode,
        xcfMode: xcfModeToLabel(inspection.mode),
        archiveTotalByteLen: declaredTotalLen ?? fullBytes.byteLength,
        firstScreenTransferredBytes: transferredBytes,
        lod0ByteLen,
        tileCountFromSubf,
        hasSearchSubframe,
        requests,
      };
    }

    // Incremental HTTP 200 stream reader: stops & cancels right after LOD0 for ProgressiveArchive
    const reader = probeResp.body.getReader();
    const chunks = [];
    let receivedLen = 0;
    let streamDone = false;

    const readAtLeast = async (minBytes) => {
      while (!streamDone && receivedLen < minBytes) {
        const { done, value } = await reader.read();
        if (done) {
          streamDone = true;
          break;
        }
        if (value && value.byteLength > 0) {
          chunks.push(value);
          receivedLen += value.byteLength;
        }
      }
    };

    const flattenBuffered = () => {
      const out = new Uint8Array(receivedLen);
      let off = 0;
      for (const ch of chunks) {
        out.set(ch, off);
        off += ch.byteLength;
      }
      chunks.length = 0;
      chunks.push(out);
      return out;
    };

    try {
      await readAtLeast(XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES);
      let buffered = flattenBuffered();
      const inspection = inspectXcfHeader(buffered);

      if (inspection.mode === XCF_MODE_PROGRESSIVE_ARCHIVE) {
        const reqSubf = inspection.subfRequiredBytes ?? XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES;
        if (receivedLen < reqSubf) {
          await readAtLeast(reqSubf);
          buffered = flattenBuffered();
        }
        const directory = parseProgressiveArchiveDirectory(buffered);
        if (!directory.lod0) {
          throw new Error(`ProgressiveArchive at ${url} is missing a SUBFRAME_KIND_LOD0 entry`);
        }
        const lod0 = directory.lod0;
        const lod0End = lod0.fileOffset + lod0.byteLen;
        if (receivedLen < lod0End) {
          await readAtLeast(lod0End);
          buffered = flattenBuffered();
        }
        if (buffered.byteLength < lod0End) {
          throw new Error(
            `Truncated HTTP 200 ProgressiveArchive stream at ${url}: LOD0 end ${lod0End} exceeds stream length ${buffered.byteLength}`,
          );
        }
        transferredBytes += buffered.byteLength;
        requests.push({ range: probeRange, status: 200, byteLen: buffered.byteLength });
        await reader.cancel().catch(() => {});
        const lod0Bytes = buffered.subarray(lod0.fileOffset, lod0End);
        verifySubframeWireChecksum(lod0Bytes, lod0.etagXxh3Hex, 'Archive Lod0');
        let inferredArchiveLen = buffered.byteLength;
        for (const sf of directory.subframes) {
          inferredArchiveLen = Math.max(inferredArchiveLen, sf.fileOffset + sf.byteLen);
        }
        return {
          xcfModeCode: inspection.mode,
          xcfMode: xcfModeToLabel(inspection.mode),
          archiveTotalByteLen: declaredTotalLen ?? inferredArchiveLen,
          firstScreenTransferredBytes: transferredBytes,
          lod0ByteLen: lod0Bytes.byteLength,
          tileCountFromSubf: directory.tiles.length,
          hasSearchSubframe: directory.searchIndex !== null,
          requests,
        };
      }

      // Compact / single-frame: read remaining body to EOF
      await readAtLeast(Number.MAX_SAFE_INTEGER);
      const fullBytes = flattenBuffered();
      transferredBytes += fullBytes.byteLength;
      requests.push({ range: probeRange, status: 200, byteLen: fullBytes.byteLength });
      return {
        xcfModeCode: inspection.mode,
        xcfMode: xcfModeToLabel(inspection.mode),
        archiveTotalByteLen: declaredTotalLen ?? fullBytes.byteLength,
        firstScreenTransferredBytes: transferredBytes,
        lod0ByteLen: fullBytes.byteLength,
        tileCountFromSubf: 0,
        hasSearchSubframe: false,
        requests,
      };
    } finally {
      reader.releaseLock();
    }
  }

  const errBody = await probeResp.text().catch(() => '');
  throw new Error(
    `Failed standalone XCF probe for ${url}: HTTP ${probeResp.status} ${errBody.slice(0, 200)}`,
  );
}

function authHeadersFromEnv() {
  const token = process.env.XCAD_API_TOKEN;
  return token ? { Authorization: `Bearer ${token}` } : {};
}

async function resetMockHost(mockHostOrigin, signal) {
  const resp = await fetch(`${normalizeOrigin(mockHostOrigin)}/biz-api/config`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ reset: true }),
    signal,
  });
  if (!resp.ok) {
    const text = await resp.text().catch(() => '');
    throw new Error(
      `Failed to reset mock host (${mockHostOrigin}/biz-api/config): HTTP ${resp.status} ${text.slice(0, 200)}`,
    );
  }
}

/**
 * Benchmarks Standalone First-Screen Ready:
 *  POST /api/v1/drawings -> parse Server-Timing -> GET primary layout xcfUrl -> DELETE drawing.
 */
export async function benchmarkStandalone({ filePath, fileBytes, xcadOrigin }) {
  const fileName = path.basename(filePath);
  const fileByteLen = fileBytes.byteLength;
  const origin = normalizeOrigin(xcadOrigin);
  const headers = authHeadersFromEnv();
  let createdDocId = null;

  try {
    const form = new FormData();
    form.append('file', new Blob([fileBytes], { type: 'application/octet-stream' }), fileName);

    const t0 = performance.now();
    const uploadResp = await fetch(`${origin}/api/v1/drawings`, {
      method: 'POST',
      headers,
      body: form,
    });
    if (!uploadResp.ok) {
      const body = await uploadResp.text().catch(() => '');
      throw new Error(
        `Standalone upload failed for ${fileName}: HTTP ${uploadResp.status} ${body.slice(0, 300)}`,
      );
    }

    const serverTiming = parseServerTiming(uploadResp.headers.get('server-timing'));
    const detail = await uploadResp.json();
    const tUploadDone = performance.now();

    createdDocId = detail.docId ?? null;
    const layouts = Array.isArray(detail.layouts) ? detail.layouts : [];
    if (layouts.length === 0) {
      throw new Error(`Standalone upload for ${fileName} returned 0 layouts`);
    }
    const primaryLayout =
      layouts.find((lay) => lay.layoutIndex === 0) ?? layouts[0];
    if (!primaryLayout.xcfUrl) {
      throw new Error(`Standalone primary layout for ${fileName} is missing xcfUrl`);
    }

    const xcfUrl = resolveEndpointUrl(origin, primaryLayout.xcfUrl);
    const tLod0Start = performance.now();
    const lod0Resp = await fetch(xcfUrl, { method: 'GET', headers });
    if (!lod0Resp.ok) {
      const body = await lod0Resp.text().catch(() => '');
      throw new Error(
        `Standalone LOD0 download failed (${xcfUrl}): HTTP ${lod0Resp.status} ${body.slice(0, 200)}`,
      );
    }
    const lod0Buf = await lod0Resp.arrayBuffer();
    const tLod0Done = performance.now();

    return {
      fileByteLen,
      uploadAndConvertMs: roundMs(tUploadDone - t0),
      lod0DownloadMs: roundMs(tLod0Done - tLod0Start),
      lod0ByteLen: lod0Buf.byteLength,
      totalFirstScreenMs: roundMs(tLod0Done - t0),
      serverTiming,
      layoutCount: layouts.length,
      primCount: Number(primaryLayout.primCount ?? 0),
      tileCount: Number(primaryLayout.tileCount ?? 0),
    };
  } finally {
    if (createdDocId) {
      try {
        const delResp = await fetch(
          `${origin}/api/v1/drawings/${encodeURIComponent(createdDocId)}`,
          { method: 'DELETE', headers },
        );
        if (!delResp.ok) {
          console.error(
            `[bench-upload-latency] warning: cleanup DELETE /api/v1/drawings/${createdDocId} returned HTTP ${delResp.status}`,
          );
        }
      } catch (err) {
        console.error(
          `[bench-upload-latency] warning: cleanup DELETE failed for ${createdDocId}:`,
          err instanceof Error ? err.message : String(err),
        );
      }
    }
  }
}

/**
 * Benchmarks Integrated First-Screen Ready:
 *  reset mock host -> POST /openapi/v1/conversions (scope=single, includeSearch=false, notifyUrl)
 *  -> poll job status & mock host webhook -> Range 206 LOD0 fetch -> reset mock host.
 */
export async function benchmarkIntegrated({
  filePath,
  fileBytes,
  xcadOrigin,
  mockHostOrigin,
  pollIntervalMs = DEFAULT_POLL_INTERVAL_MS,
  pollTimeoutMs = DEFAULT_POLL_TIMEOUT_MS,
}) {
  const fileName = path.basename(filePath);
  const origin = normalizeOrigin(xcadOrigin);
  const mockOrigin = normalizeOrigin(mockHostOrigin);
  const headers = authHeadersFromEnv();
  const notifyUrl = `${mockOrigin}/biz-api/webhook/xcad`;

  await resetMockHost(mockOrigin, AbortSignal.timeout(Math.min(pollTimeoutMs, CLEANUP_TIMEOUT_MS)));

  try {
    const form = new FormData();
    form.append('file', new Blob([fileBytes], { type: 'application/octet-stream' }), fileName);
    form.append('scope', 'single');
    form.append('includeSearch', 'false');
    form.append('notifyUrl', notifyUrl);

    const t0 = performance.now();
    const deadline = t0 + pollTimeoutMs;
    const enqueueResp = await fetch(`${origin}/openapi/v1/conversions`, {
      method: 'POST',
      headers,
      body: form,
      signal: createDeadlineSignal(deadline, `integrated conversion enqueue (${fileName})`),
    });
    if (!enqueueResp.ok) {
      const body = await enqueueResp.text().catch(() => '');
      throw new Error(
        `Integrated conversion enqueue failed for ${fileName}: HTTP ${enqueueResp.status} ${body.slice(0, 300)}`,
      );
    }
    const queuedJob = await enqueueResp.json();
    const tEnqueued = performance.now();
    const jobId = queuedJob.jobId;
    if (!jobId) {
      throw new Error(`Integrated conversion response missing jobId for ${fileName}`);
    }

    let finalJob = queuedJob;
    let mockDrawing = null;

    while (true) {
      if (finalJob.status !== 'succeeded') {
        const jobResp = await fetch(
          `${origin}/openapi/v1/conversions/${encodeURIComponent(jobId)}`,
          {
            method: 'GET',
            headers,
            signal: createDeadlineSignal(deadline, `conversion job status ${jobId}`),
          },
        );
        if (!jobResp.ok) {
          const body = await jobResp.text().catch(() => '');
          throw new Error(
            `Polling conversion job ${jobId} failed: HTTP ${jobResp.status} ${body.slice(0, 200)}`,
          );
        }
        finalJob = await jobResp.json();
        if (finalJob.status === 'failed') {
          throw new Error(
            `Integrated conversion job ${jobId} failed for ${fileName}: ${finalJob.errorMessage || 'unknown error'}`,
          );
        }
      }

      const drawingsResp = await fetch(`${mockOrigin}/biz-api/drawings`, {
        method: 'GET',
        signal: createDeadlineSignal(deadline, `mock host webhook poll (${jobId})`),
      });
      if (!drawingsResp.ok) {
        const body = await drawingsResp.text().catch(() => '');
        throw new Error(
          `Polling mock host /biz-api/drawings failed: HTTP ${drawingsResp.status} ${body.slice(0, 200)}`,
        );
      }
      const drawingsPayload = await drawingsResp.json();
      const list = Array.isArray(drawingsPayload.drawings) ? drawingsPayload.drawings : [];
      mockDrawing = list.find((d) => d && d.fileId === jobId) ?? null;

      if (finalJob.status === 'succeeded' && mockDrawing) {
        break;
      }

      const remaining = deadline - performance.now();
      if (remaining <= 0) {
        throw new Error(
          `Timed out after ${pollTimeoutMs} ms waiting for conversion job ${jobId} (status=${finalJob.status}, webhookReceived=${Boolean(mockDrawing)})`,
        );
      }
      await new Promise((resolve) => setTimeout(resolve, Math.min(pollIntervalMs, remaining)));
    }

    const tWebhookReady = performance.now();
    const mockLayouts = Array.isArray(mockDrawing.layouts) ? mockDrawing.layouts : [];
    if (mockLayouts.length === 0 || !mockLayouts[0].fileUrl) {
      throw new Error(`Mock host webhook drawing ${jobId} is missing primary layout fileUrl`);
    }
    const primaryMockLayout = mockLayouts[0];
    const primaryArtifact =
      Array.isArray(finalJob.artifacts) && finalJob.artifacts.length > 0
        ? finalJob.artifacts[0]
        : null;

    const layoutFileUrl = resolveEndpointUrl(mockOrigin, primaryMockLayout.fileUrl);
    const tRangeStart = performance.now();
    const rangeResult = await fetchFirstScreenRangeXcf(layoutFileUrl, {}, () =>
      createDeadlineSignal(deadline, `Range LOD0 fetch (${fileName})`),
    );
    const tRangeDone = performance.now();

    const serverJobRunningMs =
      typeof finalJob.startedAtMs === 'number' && typeof finalJob.finishedAtMs === 'number'
        ? roundMs(Math.max(0, finalJob.finishedAtMs - finalJob.startedAtMs))
        : null;

    const archiveTotalByteLen =
      rangeResult.archiveTotalByteLen ??
      (primaryArtifact && typeof primaryArtifact.byteLen === 'number'
        ? primaryArtifact.byteLen
        : Number(primaryMockLayout.byteLen || 0));

    return {
      enqueueMs: roundMs(tEnqueued - t0),
      serverJobRunningMs,
      webhookReadyMs: roundMs(tWebhookReady - t0),
      rangeLod0FetchMs: roundMs(tRangeDone - tRangeStart),
      totalFirstScreenMs: roundMs(tRangeDone - t0),
      archiveTotalByteLen,
      firstScreenTransferredBytes: rangeResult.firstScreenTransferredBytes,
      xcfMode: primaryArtifact?.xcfMode || rangeResult.xcfMode,
      primCount: Number(primaryArtifact?.primCount ?? 0),
      tileCount: Number(primaryArtifact?.tileCount ?? rangeResult.tileCountFromSubf ?? 0),
      searchRunCount: Number(primaryArtifact?.searchRunCount ?? 0),
      rangeRequestCount: rangeResult.requests.length,
    };
  } finally {
    try {
      await resetMockHost(mockOrigin, AbortSignal.timeout(CLEANUP_TIMEOUT_MS));
    } catch (err) {
      console.error(
        '[bench-upload-latency] warning: mock host reset cleanup failed:',
        err instanceof Error ? err.message : String(err),
      );
    }
  }
}

export async function runBenchmarkSuite({
  files,
  xcadOrigin,
  mockHostOrigin,
  label = 'benchmark',
  outPath = null,
  pollIntervalMs = DEFAULT_POLL_INTERVAL_MS,
  pollTimeoutMs = DEFAULT_POLL_TIMEOUT_MS,
  quiet = false,
}) {
  const normXcad = normalizeOrigin(xcadOrigin);
  const normMock = normalizeOrigin(mockHostOrigin);
  assertUniqueFileNames(
    files.map((rawFile) => path.basename(path.resolve(rawFile))),
    'benchmark suite input files',
  );
  const results = [];

  for (const rawFile of files) {
    const resolvedPath = path.resolve(rawFile);
    if (!fs.existsSync(resolvedPath)) {
      throw new Error(`CAD file not found: ${resolvedPath}`);
    }
    const fileBytes = fs.readFileSync(resolvedPath);
    const fileName = path.basename(resolvedPath);

    if (!quiet) {
      console.log(
        `[bench] (${label}) ${fileName} (${formatBytes(fileBytes.byteLength)}) — running Standalone + Integrated...`,
      );
    }

    const standalone = await benchmarkStandalone({
      filePath: resolvedPath,
      fileBytes,
      xcadOrigin: normXcad,
    });
    const integrated = await benchmarkIntegrated({
      filePath: resolvedPath,
      fileBytes,
      xcadOrigin: normXcad,
      mockHostOrigin: normMock,
      pollIntervalMs,
      pollTimeoutMs,
    });

    results.push({
      fileName,
      fileByteLen: fileBytes.byteLength,
      standalone,
      integrated,
    });
  }

  const report = {
    label,
    timestamp: new Date().toISOString(),
    xcadOrigin: normXcad,
    mockHostOrigin: normMock,
    results,
  };

  if (outPath) {
    const resolvedOut = path.resolve(outPath);
    fs.mkdirSync(path.dirname(resolvedOut), { recursive: true });
    fs.writeFileSync(resolvedOut, `${JSON.stringify(report, null, 2)}\n`, 'utf8');
  }

  if (!quiet) {
    printBenchmarkSummary(report);
  }

  return report;
}

export function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return 'N/A';
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

function formatMs(ms) {
  if (!Number.isFinite(ms)) return 'N/A';
  return `${ms.toFixed(1)} ms`;
}

function formatSpeedup(beforeMs, afterMs) {
  if (!Number.isFinite(beforeMs) || !Number.isFinite(afterMs) || beforeMs <= 0 || afterMs <= 0) {
    return 'N/A';
  }
  return `${(beforeMs / afterMs).toFixed(2)}x`;
}

function formatReduction(beforeMs, afterMs) {
  if (!Number.isFinite(beforeMs) || !Number.isFinite(afterMs) || beforeMs <= 0 || afterMs < 0) {
    return 'N/A';
  }
  return `${((1 - afterMs / beforeMs) * 100).toFixed(1)}%`;
}

function printBenchmarkSummary(report) {
  console.log('');
  console.log(`=== xCAD Upload First-Screen Benchmark (${report.label}) ===`);
  console.log(`Timestamp:  ${report.timestamp}`);
  console.log(`xCAD API:   ${report.xcadOrigin}`);
  console.log(`Mock Host:  ${report.mockHostOrigin}`);
  console.log('');

  for (const item of report.results) {
    const s = item.standalone;
    const g = item.integrated;
    const stParts = Object.entries(s.serverTiming || {})
      .map(([k, v]) => `${k}=${v.toFixed(1)}ms`)
      .join(', ');
    const transferPct =
      g.archiveTotalByteLen > 0
        ? `${((g.firstScreenTransferredBytes / g.archiveTotalByteLen) * 100).toFixed(1)}%`
        : 'N/A';

    console.log(`File: ${item.fileName} (${formatBytes(item.fileByteLen)})`);
    console.log(
      `  Standalone First-Screen: ${formatMs(s.totalFirstScreenMs)} ` +
        `(upload+convert=${formatMs(s.uploadAndConvertMs)}, lod0Download=${formatMs(s.lod0DownloadMs)}, ` +
        `lod0=${formatBytes(s.lod0ByteLen)}, layouts=${s.layoutCount}, prims=${s.primCount}, tiles=${s.tileCount}` +
        `${stParts ? `, Server-Timing=[${stParts}]` : ''})`,
    );
    console.log(
      `  Integrated First-Screen: ${formatMs(g.totalFirstScreenMs)} ` +
        `(enqueue=${formatMs(g.enqueueMs)}, serverJob=${formatMs(g.serverJobRunningMs)}, ` +
        `webhookReady=${formatMs(g.webhookReadyMs)}, rangeLod0=${formatMs(g.rangeLod0FetchMs)}, ` +
        `transfer=${formatBytes(g.firstScreenTransferredBytes)}/${formatBytes(g.archiveTotalByteLen)} [${transferPct}], ` +
        `mode=${g.xcfMode}, prims=${g.primCount}, tiles=${g.tileCount}, searchRuns=${g.searchRunCount})`,
    );
  }
  console.log('');
}

/**
 * Generates a Markdown comparison report matching files by `fileName` across two benchmark JSON reports.
 */
export function buildComparisonMarkdown(beforeReport, afterReport) {
  const beforeResults = Array.isArray(beforeReport?.results) ? beforeReport.results : [];
  const afterResults = Array.isArray(afterReport?.results) ? afterReport.results : [];
  assertUniqueFileNames(
    beforeResults.map((item) => item.fileName),
    `before report (${beforeReport?.label || 'before'})`,
  );
  assertUniqueFileNames(
    afterResults.map((item) => item.fileName),
    `after report (${afterReport?.label || 'after'})`,
  );

  const afterByName = new Map();
  for (const item of afterResults) {
    afterByName.set(item.fileName, item);
  }

  const matched = [];
  const unmatchedBefore = [];
  for (const b of beforeResults) {
    const a = afterByName.get(b.fileName);
    if (a) {
      matched.push({ fileName: b.fileName, before: b, after: a });
    } else {
      unmatchedBefore.push(b.fileName);
    }
  }

  if (matched.length === 0) {
    throw new Error('No matching fileName entries found between before and after benchmark reports');
  }

  const lines = [];
  lines.push('# xCAD Upload & First-Screen Latency Comparison');
  lines.push('');
  lines.push(`- **Before**: \`${beforeReport.label || 'before'}\` (${beforeReport.timestamp || 'n/a'})`);
  lines.push(`- **After**: \`${afterReport.label || 'after'}\` (${afterReport.timestamp || 'n/a'})`);
  lines.push('');
  lines.push('## First-Screen Ready Latency Summary');
  lines.push('');
  lines.push('| File | Size | Flow | Before (ms) | After (ms) | Speedup | Latency Reduction |');
  lines.push('| --- | ---: | --- | ---: | ---: | ---: | ---: |');

  for (const { fileName, before, after } of matched) {
    const sizeLabel = formatBytes(before.fileByteLen ?? after.fileByteLen);
    const sBefore = before.standalone?.totalFirstScreenMs;
    const sAfter = after.standalone?.totalFirstScreenMs;
    lines.push(
      `| \`${fileName}\` | ${sizeLabel} | Standalone First-Screen | ${sBefore?.toFixed(1) ?? 'N/A'} | ${sAfter?.toFixed(1) ?? 'N/A'} | ${formatSpeedup(sBefore, sAfter)} | ${formatReduction(sBefore, sAfter)} |`,
    );

    const iBefore = before.integrated?.totalFirstScreenMs;
    const iAfter = after.integrated?.totalFirstScreenMs;
    lines.push(
      `| \`${fileName}\` | ${sizeLabel} | Integrated First-Screen | ${iBefore?.toFixed(1) ?? 'N/A'} | ${iAfter?.toFixed(1) ?? 'N/A'} | ${formatSpeedup(iBefore, iAfter)} | ${formatReduction(iBefore, iAfter)} |`,
    );
  }

  lines.push('');
  lines.push('## Server & Transfer Sub-Stage Breakdown');
  lines.push('');
  lines.push('| File | Sub-Stage | Before (ms) | After (ms) | Speedup | Latency Reduction |');
  lines.push('| --- | --- | ---: | ---: | ---: | ---: |');

  for (const { fileName, before, after } of matched) {
    const subStages = [
      ['Standalone: Server parse', before.standalone?.serverTiming?.parse, after.standalone?.serverTiming?.parse],
      ['Standalone: Server vec', before.standalone?.serverTiming?.vec, after.standalone?.serverTiming?.vec],
      ['Standalone: Server pack', before.standalone?.serverTiming?.pack, after.standalone?.serverTiming?.pack],
      ['Standalone: Upload + Convert', before.standalone?.uploadAndConvertMs, after.standalone?.uploadAndConvertMs],
      ['Standalone: LOD0 Download', before.standalone?.lod0DownloadMs, after.standalone?.lod0DownloadMs],
      ['Integrated: Enqueue', before.integrated?.enqueueMs, after.integrated?.enqueueMs],
      ['Integrated: Server Job Running', before.integrated?.serverJobRunningMs, after.integrated?.serverJobRunningMs],
      ['Integrated: Webhook Ready', before.integrated?.webhookReadyMs, after.integrated?.webhookReadyMs],
      ['Integrated: Range LOD0 Fetch', before.integrated?.rangeLod0FetchMs, after.integrated?.rangeLod0FetchMs],
    ];
    for (const [label, bVal, aVal] of subStages) {
      if (!Number.isFinite(bVal) && !Number.isFinite(aVal)) continue;
      lines.push(
        `| \`${fileName}\` | ${label} | ${Number.isFinite(bVal) ? bVal.toFixed(1) : 'N/A'} | ${Number.isFinite(aVal) ? aVal.toFixed(1) : 'N/A'} | ${formatSpeedup(bVal, aVal)} | ${formatReduction(bVal, aVal)} |`,
      );
    }
  }

  lines.push('');
  lines.push('## Integrated Archive Transfer Efficiency');
  lines.push('');
  lines.push('| File | Mode (After) | Archive Size | First-Screen Transfer | Transfer Ratio | Prims | Tiles | Search Runs |');
  lines.push('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |');
  for (const { fileName, after } of matched) {
    const g = after.integrated || {};
    const ratio =
      g.archiveTotalByteLen > 0
        ? `${((g.firstScreenTransferredBytes / g.archiveTotalByteLen) * 100).toFixed(1)}%`
        : 'N/A';
    lines.push(
      `| \`${fileName}\` | \`${g.xcfMode || 'unknown'}\` | ${formatBytes(g.archiveTotalByteLen)} | ${formatBytes(g.firstScreenTransferredBytes)} | ${ratio} | ${g.primCount ?? 0} | ${g.tileCount ?? 0} | ${g.searchRunCount ?? 0} |`,
    );
  }

  if (unmatchedBefore.length > 0) {
    lines.push('');
    lines.push(`> Note: Unmatched files from before report: ${unmatchedBefore.map((f) => `\`${f}\``).join(', ')}`);
  }

  lines.push('');
  return lines.join('\n');
}

export function runCompareMode(beforePath, afterPath, outMdPath = null, quiet = false) {
  const beforeReport = JSON.parse(fs.readFileSync(path.resolve(beforePath), 'utf8'));
  const afterReport = JSON.parse(fs.readFileSync(path.resolve(afterPath), 'utf8'));
  const md = buildComparisonMarkdown(beforeReport, afterReport);
  if (outMdPath) {
    const resolvedOut = path.resolve(outMdPath);
    fs.mkdirSync(path.dirname(resolvedOut), { recursive: true });
    fs.writeFileSync(resolvedOut, md, 'utf8');
  }
  if (!quiet) {
    process.stdout.write(md);
  }
  return md;
}

// ---------------------------------------------------------------------------
// Built-in Self-Test (--self-test) with ephemeral HTTP mocks & synthetic XCF1
// ---------------------------------------------------------------------------

function buildSyntheticXcfFrame({ mode, compression = 0, payloadBytes, etagLo, etagHi }) {
  const totalLen = XCF_HEADER_BYTES + payloadBytes;
  const buf = new Uint8Array(totalLen);
  const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  // Magic "XCF1"
  buf[0] = 0x58;
  buf[1] = 0x43;
  buf[2] = 0x46;
  buf[3] = 0x31;
  dv.setUint16(4, 1, true); // version = 1
  dv.setUint16(6, ((compression & 0x0f) << 4) | (mode & 0x0f), true);
  dv.setUint32(8, 1, true); // chunkCount
  dv.setUint32(12, totalLen, true); // rawByteLen
  dv.setUint32(16, etagLo >>> 0, true);
  dv.setUint32(20, etagHi >>> 0, true);
  for (let i = XCF_HEADER_BYTES; i < totalLen; i += 1) {
    buf[i] = (i * 31) & 0xff;
  }
  return buf;
}

function buildSyntheticProgressiveArchive({ lod0Size, tileSizes }) {
  const lod0Etag = [0x11223344, 0x55667788];
  const lod0Frame = buildSyntheticXcfFrame({
    mode: XCF_MODE_PROGRESSIVE_LOD0,
    compression: 1,
    payloadBytes: lod0Size - XCF_HEADER_BYTES,
    etagLo: lod0Etag[0],
    etagHi: lod0Etag[1],
  });

  const tileFrames = tileSizes.map((sz, idx) => {
    const lo = (0xa0000000 + idx + 1) >>> 0;
    const hi = (0xb0000000 + idx + 1) >>> 0;
    return {
      tileId: idx,
      etagLo: lo,
      etagHi: hi,
      frame: buildSyntheticXcfFrame({
        mode: XCF_MODE_PROGRESSIVE_TILE,
        compression: 1,
        payloadBytes: sz - XCF_HEADER_BYTES,
        etagLo: lo,
        etagHi: hi,
      }),
    };
  });

  const subframeCount = 1 + tileFrames.length;
  const subfPayloadLen = subframeCount * XCF_SUBF_RECORD_BYTES;
  const headerAndSubfBytes = XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES + subfPayloadLen;
  // Pad start of BLOB payload to 8-byte alignment
  const blobChunkHeaderOff = (headerAndSubfBytes + 7) & ~7;
  const firstSubframeOff = blobChunkHeaderOff + XCF_CHUNK_HEADER_BYTES;

  const entries = [];
  let cursor = firstSubframeOff;
  entries.push({
    fileOffset: cursor,
    byteLen: lod0Frame.byteLength,
    rawLen: lod0Frame.byteLength * 2,
    etagLo: lod0Etag[0],
    etagHi: lod0Etag[1],
    tileId: 0,
    subframeKind: SUBFRAME_KIND_LOD0,
    bytes: lod0Frame,
  });
  cursor += lod0Frame.byteLength;

  for (const tf of tileFrames) {
    entries.push({
      fileOffset: cursor,
      byteLen: tf.frame.byteLength,
      rawLen: tf.frame.byteLength * 2,
      etagLo: tf.etagLo,
      etagHi: tf.etagHi,
      tileId: tf.tileId,
      subframeKind: SUBFRAME_KIND_TILE,
      bytes: tf.frame,
    });
    cursor += tf.frame.byteLength;
  }

  const totalBytes = cursor;
  const archive = new Uint8Array(totalBytes);
  const dv = new DataView(archive.buffer);

  // Outer XCF1 header: mode = ProgressiveArchive (4), compression = Raw (0)
  archive[0] = 0x58;
  archive[1] = 0x43;
  archive[2] = 0x46;
  archive[3] = 0x31;
  dv.setUint16(4, 1, true);
  dv.setUint16(6, XCF_MODE_PROGRESSIVE_ARCHIVE, true);
  dv.setUint32(8, 2, true); // SUBF + BLOB
  dv.setUint32(12, totalBytes, true);
  dv.setUint32(16, 0xdeadbeef, true);
  dv.setUint32(20, 0xcafebabe, true);

  // TAG_SUBF chunk header at offset 32
  archive[32] = 0x53; // S
  archive[33] = 0x55; // U
  archive[34] = 0x42; // B
  archive[35] = 0x46; // F
  dv.setUint32(36, subfPayloadLen, true);

  for (let i = 0; i < entries.length; i += 1) {
    const e = entries[i];
    const o = XCF_HEADER_BYTES + XCF_CHUNK_HEADER_BYTES + i * XCF_SUBF_RECORD_BYTES;
    const offsetLo = e.fileOffset >>> 0;
    const offsetHi = Math.floor(e.fileOffset / 0x1_0000_0000) >>> 0;
    dv.setUint32(o, offsetLo, true);
    dv.setUint32(o + 4, offsetHi, true);
    dv.setUint32(o + 8, e.byteLen, true);
    dv.setUint32(o + 12, e.rawLen, true);
    dv.setUint32(o + 16, e.etagLo, true);
    dv.setUint32(o + 20, e.etagHi, true);
    dv.setFloat32(o + 24, 0, true);
    dv.setFloat32(o + 28, 0, true);
    dv.setFloat32(o + 32, 1000, true);
    dv.setFloat32(o + 36, 1000, true);
    dv.setUint32(o + 40, i, true);
    dv.setUint16(o + 44, e.tileId, true);
    archive[o + 46] = e.subframeKind;
    archive[o + 47] = 0;
  }

  // TAG_BLOB chunk header
  archive[blobChunkHeaderOff] = 0x42; // B
  archive[blobChunkHeaderOff + 1] = 0x4c; // L
  archive[blobChunkHeaderOff + 2] = 0x4f; // O
  archive[blobChunkHeaderOff + 3] = 0x42; // B
  dv.setUint32(blobChunkHeaderOff + 4, totalBytes - firstSubframeOff, true);

  for (const e of entries) {
    archive.set(e.bytes, e.fileOffset);
  }

  return { archive, lod0Frame, lod0Entry: entries[0] };
}

function readHttpBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

function serveBufferWithRange(req, res, buf) {
  const total = buf.byteLength;
  const rangeHeader = req.headers.range;
  if (rangeHeader && /^bytes=\d*-\d*$/i.test(rangeHeader.trim())) {
    const m = /^bytes=(\d*)-(\d*)$/i.exec(rangeHeader.trim());
    let start = m[1] ? Number(m[1]) : 0;
    let end = m[2] ? Number(m[2]) : total - 1;
    start = Math.max(0, Math.min(total - 1, start));
    end = Math.max(start, Math.min(total - 1, end));
    const slice = buf.subarray(start, end + 1);
    res.writeHead(206, {
      'Content-Type': 'application/octet-stream',
      'Accept-Ranges': 'bytes',
      'Content-Range': `bytes ${start}-${end}/${total}`,
      'Content-Length': slice.byteLength,
    });
    res.end(slice);
    return;
  }
  res.writeHead(200, {
    'Content-Type': 'application/octet-stream',
    'Accept-Ranges': 'bytes',
    'Content-Length': total,
  });
  res.end(buf);
}

function listenEphemeral(server) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      resolve({ port: addr.port, origin: `http://127.0.0.1:${addr.port}` });
    });
  });
}

function closeServer(server) {
  return new Promise((resolve) => server.close(() => resolve()));
}

export async function runSelfTest() {
  const startedAt = performance.now();

  // Synthetic fixtures:
  // 1. ProgressiveArchive where LOD0 extends beyond 64 KiB probe (80 KiB LOD0 + two 100 KiB trailing tiles)
  const progArchiveLargeLod0 = buildSyntheticProgressiveArchive({
    lod0Size: 80 * 1024,
    tileSizes: [100 * 1024, 100 * 1024],
  });
  // 2. ProgressiveArchive where LOD0 fits inside initial 64 KiB probe (16 KiB LOD0 + 100 KiB trailing tile)
  const progArchiveSmallLod0 = buildSyntheticProgressiveArchive({
    lod0Size: 16 * 1024,
    tileSizes: [100 * 1024],
  });
  // 3. Compact frame exceeding 64 KiB (96 KiB total)
  const compactLargeFrame = buildSyntheticXcfFrame({
    mode: XCF_MODE_COMPACT,
    compression: 1,
    payloadBytes: 96 * 1024 - XCF_HEADER_BYTES,
    etagLo: 0x01020304,
    etagHi: 0x05060708,
  });

  const stats = {
    deletedDocs: [],
    mockResets: 0,
    rangeHeadersReceived: [],
    conversionRequests: [],
  };

  let activeArchiveBytes = progArchiveLargeLod0.archive;
  let activeXcfModeLabel = 'progressive-archive';
  let activeTileCount = 2;
  const jobs = new Map();
  let jobCounter = 0;

  // Ephemeral mock xcad-server
  const xcadServer = http.createServer(async (req, res) => {
    const reqUrl = new URL(req.url || '/', 'http://127.0.0.1');
    const pathname = reqUrl.pathname;
    const method = (req.method || 'GET').toUpperCase();

    if (method === 'POST' && pathname === '/api/v1/drawings') {
      await readHttpBody(req);
      const docId = `doc-selftest-${Date.now()}`;
      const body = JSON.stringify({
        docId,
        title: 'synthetic-plan',
        layouts: [
          {
            layoutId: 'lay-0',
            layoutIndex: 0,
            name: 'Model',
            primCount: 4200,
            tileCount: activeTileCount,
            xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-0/xcf`,
          },
          {
            layoutId: 'lay-1',
            layoutIndex: 1,
            name: 'Layout1',
            primCount: 120,
            tileCount: 0,
            xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-1/xcf`,
          },
        ],
      });
      res.writeHead(201, {
        'Content-Type': 'application/json; charset=utf-8',
        'Server-Timing': 'parse;dur=42.500, vec;dur=19.250, pack;dur=3.125',
      });
      res.end(body);
      return;
    }

    if (method === 'GET' && /^\/api\/v1\/drawings\/[^/]+\/layouts\/[^/]+\/xcf$/.test(pathname)) {
      res.writeHead(200, {
        'Content-Type': 'application/octet-stream',
        'Content-Length': progArchiveLargeLod0.lod0Frame.byteLength,
      });
      res.end(progArchiveLargeLod0.lod0Frame);
      return;
    }

    if (method === 'DELETE' && pathname.startsWith('/api/v1/drawings/')) {
      const docId = decodeURIComponent(pathname.slice('/api/v1/drawings/'.length));
      stats.deletedDocs.push(docId);
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ deleted: true, docId }));
      return;
    }

    if (method === 'POST' && pathname === '/openapi/v1/conversions') {
      const rawBody = (await readHttpBody(req)).toString('utf8');
      const notifyMatch = /name="notifyUrl"\r\n\r\n([^\r\n]+)/.exec(rawBody);
      const scopeMatch = /name="scope"\r\n\r\n([^\r\n]+)/.exec(rawBody);
      const includeSearchMatch = /name="includeSearch"\r\n\r\n([^\r\n]+)/.exec(rawBody);
      const notifyUrl = notifyMatch ? notifyMatch[1].trim() : '';
      stats.conversionRequests.push({
        scope: scopeMatch ? scopeMatch[1].trim() : null,
        includeSearch: includeSearchMatch ? includeSearchMatch[1].trim() : null,
        notifyUrl,
      });

      const jobId = `job-selftest-${++jobCounter}`;
      const startedAtMs = Date.now();
      const jobRecord = {
        jobId,
        status: 'running',
        scope: 'single',
        includeSearch: false,
        sourceFilename: 'synthetic-plan.dwg',
        createdAtMs: startedAtMs,
        startedAtMs,
        finishedAtMs: null,
        layouts: [],
        artifacts: [],
      };
      jobs.set(jobId, jobRecord);

      const snapshotBytes = activeArchiveBytes;
      const snapshotMode = activeXcfModeLabel;
      const snapshotTiles = activeTileCount;

      setTimeout(async () => {
        const finishedAtMs = startedAtMs + 25;
        const artifact = {
          artifactId: 'art-0',
          layoutIndex: 0,
          layoutNickName: 'Model',
          layoutGlobalName: '*Model_Space',
          layoutHandleHex: '1F',
          isPaper: false,
          xcfMode: snapshotMode,
          encoderVersion: 1,
          primCount: 4200,
          tileCount: snapshotTiles,
          inlineRasterCount: 0,
          searchRunCount: 0,
          byteLen: snapshotBytes.byteLength,
          etag: '5566778811223344',
          xcfUrl: `/openapi/v1/conversions/${jobId}/artifacts/art-0`,
        };
        jobRecord.status = 'succeeded';
        jobRecord.finishedAtMs = finishedAtMs;
        jobRecord.artifacts = [artifact];
        jobRecord.layouts = [
          {
            layoutIndex: 0,
            layoutNickName: 'Model',
            layoutGlobalName: '*Model_Space',
            layoutHandleHex: '1F',
            isPaper: false,
          },
        ];
        if (notifyUrl) {
          await fetch(notifyUrl, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(jobRecord),
          }).catch(() => {});
        }
      }, 20);

      res.writeHead(202, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(jobRecord));
      return;
    }

    if (method === 'GET' && /^\/openapi\/v1\/conversions\/[^/]+$/.test(pathname)) {
      const jobId = decodeURIComponent(pathname.slice('/openapi/v1/conversions/'.length));
      const job = jobs.get(jobId);
      if (!job) {
        res.writeHead(404, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: 'not_found' }));
        return;
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(job));
      return;
    }

    if (method === 'GET' && /^\/openapi\/v1\/conversions\/[^/]+\/artifacts\/[^/]+$/.test(pathname)) {
      serveBufferWithRange(req, res, activeArchiveBytes);
      return;
    }

    res.writeHead(404, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: 'not_found', pathname }));
  });

  // Ephemeral mock business host
  const mockDrawings = new Map();
  const mockUpstreams = new Map();
  let xcadOriginBound = '';

  const mockHostServer = http.createServer(async (req, res) => {
    const reqUrl = new URL(req.url || '/', 'http://127.0.0.1');
    const pathname = reqUrl.pathname;
    const method = (req.method || 'GET').toUpperCase();

    if (method === 'POST' && pathname === '/biz-api/config') {
      const body = JSON.parse((await readHttpBody(req)).toString('utf8') || '{}');
      if (body.reset) {
        stats.mockResets += 1;
        mockDrawings.clear();
        mockUpstreams.clear();
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true }));
      return;
    }

    if (method === 'POST' && pathname === '/biz-api/webhook/xcad') {
      const payload = JSON.parse((await readHttpBody(req)).toString('utf8') || '{}');
      const jobId = payload.jobId;
      const layouts = (payload.artifacts || []).map((art, i) => {
        const key = `${jobId}-lay-${i}.xcf`;
        mockUpstreams.set(key, `${xcadOriginBound}${art.xcfUrl}`);
        return {
          layoutIndex: art.layoutIndex,
          nickName: art.layoutNickName,
          globalName: art.layoutGlobalName,
          handle: art.layoutHandleHex,
          storageKey: key,
          fileUrl: `/biz-api/files/${encodeURIComponent(key)}`,
          byteLen: art.byteLen,
        };
      });
      mockDrawings.set(jobId, {
        fileId: jobId,
        fileName: payload.sourceFilename,
        status: payload.status,
        layouts,
      });
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true, fileId: jobId }));
      return;
    }

    if (method === 'GET' && pathname === '/biz-api/drawings') {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ drawings: Array.from(mockDrawings.values()) }));
      return;
    }

    if (method === 'GET' && pathname.startsWith('/biz-api/files/')) {
      const key = decodeURIComponent(pathname.slice('/biz-api/files/'.length));
      const upstream = mockUpstreams.get(key);
      if (!upstream) {
        res.writeHead(404, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: 'not_found' }));
        return;
      }
      stats.rangeHeadersReceived.push(req.headers.range || null);
      const fwdHeaders = {};
      if (req.headers.range) fwdHeaders.Range = req.headers.range;
      const upstreamRes = await fetch(upstream, { method: 'GET', headers: fwdHeaders });
      const buf = Buffer.from(await upstreamRes.arrayBuffer());
      const outHeaders = {
        'Content-Type': 'application/octet-stream',
        'Content-Length': buf.byteLength,
      };
      for (const h of ['accept-ranges', 'content-range']) {
        const v = upstreamRes.headers.get(h);
        if (v) outHeaders[h] = v;
      }
      res.writeHead(upstreamRes.status, outHeaders);
      res.end(buf);
      return;
    }

    res.writeHead(404, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: 'not_found', pathname }));
  });

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xcad-bench-selftest-'));
  const cadFixturePath = path.join(tmpDir, 'synthetic-plan.dwg');
  const beforeJsonPath = path.join(tmpDir, 'before.json');
  const afterJsonPath = path.join(tmpDir, 'after.json');
  const compareMdPath = path.join(tmpDir, 'compare.md');

  try {
    fs.writeFileSync(cadFixturePath, Buffer.alloc(4096, 0x41));
    const xcadBound = await listenEphemeral(xcadServer);
    const mockBound = await listenEphemeral(mockHostServer);
    xcadOriginBound = xcadBound.origin;

    // Case 1: ProgressiveArchive with 80 KiB LOD0 (> 64 KiB probe) + 200 KiB trailing tiles
    const report = await runBenchmarkSuite({
      files: [cadFixturePath],
      xcadOrigin: xcadBound.origin,
      mockHostOrigin: mockBound.origin,
      label: 'selftest-after',
      outPath: afterJsonPath,
      pollIntervalMs: 10,
      pollTimeoutMs: 5000,
      quiet: true,
    });

    assert.equal(report.results.length, 1);
    const entry = report.results[0];
    assert.equal(entry.fileName, 'synthetic-plan.dwg');
    assert.equal(entry.standalone.fileByteLen, 4096);
    assert.equal(entry.standalone.layoutCount, 2);
    assert.equal(entry.standalone.primCount, 4200);
    assert.equal(entry.standalone.tileCount, 2);
    assert.equal(entry.standalone.lod0ByteLen, progArchiveLargeLod0.lod0Frame.byteLength);
    assert.deepEqual(entry.standalone.serverTiming, { parse: 42.5, vec: 19.25, pack: 3.125 });

    // Verify cleanup ran
    assert.equal(stats.deletedDocs.length, 1, 'expected DELETE /api/v1/drawings/:docId cleanup');
    assert.equal(stats.mockResets, 2, 'expected pre + post mock host resets');

    // Verify OpenAPI form params
    assert.equal(stats.conversionRequests.length, 1);
    assert.equal(stats.conversionRequests[0].scope, 'single');
    assert.equal(stats.conversionRequests[0].includeSearch, 'false');
    assert.equal(stats.conversionRequests[0].notifyUrl, `${mockBound.origin}/biz-api/webhook/xcad`);

    // Verify 206 Range slicing skipped the 200 KiB trailing tiles
    assert.equal(stats.rangeHeadersReceived.length, 2, 'expected exactly 2 HTTP 206 Range requests');
    assert.equal(stats.rangeHeadersReceived[0], 'bytes=0-65535');
    const lod0Start = progArchiveLargeLod0.lod0Entry.fileOffset;
    const lod0End = lod0Start + progArchiveLargeLod0.lod0Entry.byteLen - 1;
    assert.equal(stats.rangeHeadersReceived[1], `bytes=${lod0Start}-${lod0End}`);
    assert.equal(entry.integrated.archiveTotalByteLen, progArchiveLargeLod0.archive.byteLength);
    assert.equal(
      entry.integrated.firstScreenTransferredBytes,
      INITIAL_RANGE_PROBE_BYTES + progArchiveLargeLod0.lod0Frame.byteLength,
    );
    assert.ok(
      entry.integrated.firstScreenTransferredBytes < entry.integrated.archiveTotalByteLen,
      'first-screen transfer must be strictly less than full archive (trailing tiles not downloaded)',
    );
    assert.equal(entry.integrated.xcfMode, 'progressive-archive');
    assert.equal(entry.integrated.searchRunCount, 0);
    assert.equal(entry.integrated.serverJobRunningMs, 25);

    // Case 2: ProgressiveArchive where LOD0 fits inside initial 64 KiB probe (1 request only)
    stats.rangeHeadersReceived.length = 0;
    activeArchiveBytes = progArchiveSmallLod0.archive;
    activeTileCount = 1;
    const smallLod0Res = await benchmarkIntegrated({
      filePath: cadFixturePath,
      fileBytes: fs.readFileSync(cadFixturePath),
      xcadOrigin: xcadBound.origin,
      mockHostOrigin: mockBound.origin,
      pollIntervalMs: 10,
      pollTimeoutMs: 5000,
    });
    assert.equal(stats.rangeHeadersReceived.length, 1, 'LOD0 inside 64 KiB should need only 1 probe');
    assert.equal(smallLod0Res.firstScreenTransferredBytes, INITIAL_RANGE_PROBE_BYTES);
    assert.ok(smallLod0Res.firstScreenTransferredBytes < smallLod0Res.archiveTotalByteLen);

    // Case 3: Compact mode > 64 KiB (fetches remaining tail via Range Request 2)
    stats.rangeHeadersReceived.length = 0;
    activeArchiveBytes = compactLargeFrame;
    activeXcfModeLabel = 'compact';
    activeTileCount = 0;
    const compactRes = await benchmarkIntegrated({
      filePath: cadFixturePath,
      fileBytes: fs.readFileSync(cadFixturePath),
      xcadOrigin: xcadBound.origin,
      mockHostOrigin: mockBound.origin,
      pollIntervalMs: 10,
      pollTimeoutMs: 5000,
    });
    assert.equal(stats.rangeHeadersReceived.length, 2, 'Compact > 64 KiB should fetch tail');
    assert.equal(stats.rangeHeadersReceived[1], `bytes=65536-${compactLargeFrame.byteLength - 1}`);
    assert.equal(compactRes.firstScreenTransferredBytes, compactLargeFrame.byteLength);
    assert.equal(compactRes.xcfMode, 'compact');

    // Case 4: Comparison Mode (--compare) Markdown table verification
    const syntheticBefore = {
      label: 'selftest-before',
      timestamp: '2026-12-23T00:00:00.000Z',
      xcadOrigin: xcadBound.origin,
      mockHostOrigin: mockBound.origin,
      results: [
        {
          fileName: 'synthetic-plan.dwg',
          fileByteLen: 4096,
          standalone: {
            ...entry.standalone,
            uploadAndConvertMs: entry.standalone.uploadAndConvertMs * 4,
            totalFirstScreenMs: 200.0,
            serverTiming: { parse: 170.0, vec: 77.0, pack: 12.5 },
          },
          integrated: {
            ...entry.integrated,
            serverJobRunningMs: 100.0,
            webhookReadyMs: 160.0,
            totalFirstScreenMs: 250.0,
          },
        },
      ],
    };
    const syntheticAfter = {
      ...report,
      results: [
        {
          ...entry,
          standalone: { ...entry.standalone, totalFirstScreenMs: 50.0 },
          integrated: { ...entry.integrated, totalFirstScreenMs: 50.0 },
        },
      ],
    };
    fs.writeFileSync(beforeJsonPath, JSON.stringify(syntheticBefore, null, 2), 'utf8');
    fs.writeFileSync(afterJsonPath, JSON.stringify(syntheticAfter, null, 2), 'utf8');

    const md = runCompareMode(beforeJsonPath, afterJsonPath, compareMdPath, true);
    assert.ok(fs.existsSync(compareMdPath), 'expected comparison markdown file to be written');
    assert.ok(md.includes('Standalone First-Screen'), 'markdown must include Standalone row');
    assert.ok(md.includes('Integrated First-Screen'), 'markdown must include Integrated row');
    assert.ok(md.includes('4.00x'), 'expected 4.00x Standalone speedup (200/50)');
    assert.ok(md.includes('75.0%'), 'expected 75.0% Standalone latency reduction');
    assert.ok(md.includes('5.00x'), 'expected 5.00x Integrated speedup (250/50)');
    assert.ok(md.includes('80.0%'), 'expected 80.0% Integrated latency reduction');
    assert.ok(md.includes('Standalone: Server parse'), 'markdown must include Server-Timing parse row');
    assert.ok(md.includes('Integrated: Server Job Running'), 'markdown must include server job row');

    // Case 5: Reject duplicate fileName entries in runBenchmarkSuite & buildComparisonMarkdown
    await assert.rejects(
      () =>
        runBenchmarkSuite({
          files: [cadFixturePath, cadFixturePath],
          xcadOrigin: xcadBound.origin,
          mockHostOrigin: mockBound.origin,
          quiet: true,
        }),
      /Duplicate fileName/,
    );
    assert.throws(
      () =>
        buildComparisonMarkdown(
          { results: [{ fileName: 'dup.dwg' }, { fileName: 'dup.dwg' }] },
          syntheticAfter,
        ),
      /Duplicate fileName/,
    );

    // Case 6: Reject truncated 206 LOD0 Range responses & stream HTTP 200 ProgressiveArchive incrementally
    const customServer = http.createServer(async (req, res) => {
      if (req.url === '/trunc-206.xcf') {
        const hdrOnly = progArchiveLargeLod0.archive.subarray(
          progArchiveLargeLod0.lod0Entry.fileOffset,
          progArchiveLargeLod0.lod0Entry.fileOffset + XCF_HEADER_BYTES,
        );
        if ((req.headers.range || '').startsWith('bytes=0-')) {
          const probe = progArchiveLargeLod0.archive.subarray(0, INITIAL_RANGE_PROBE_BYTES);
          res.writeHead(206, {
            'Content-Type': 'application/octet-stream',
            'Content-Range': `bytes 0-${probe.byteLength - 1}/${progArchiveLargeLod0.archive.byteLength}`,
            'Content-Length': probe.byteLength,
          });
          res.end(probe);
          return;
        }
        res.writeHead(206, {
          'Content-Type': 'application/octet-stream',
          'Content-Range': `bytes ${progArchiveLargeLod0.lod0Entry.fileOffset}-${progArchiveLargeLod0.lod0Entry.fileOffset + progArchiveLargeLod0.lod0Entry.byteLen - 1}/${progArchiveLargeLod0.archive.byteLength}`,
          'Content-Length': hdrOnly.byteLength,
        });
        res.end(hdrOnly);
        return;
      }
      if (req.url === '/stream-200.xcf') {
        const lod0EndByte =
          progArchiveLargeLod0.lod0Entry.fileOffset + progArchiveLargeLod0.lod0Entry.byteLen;
        res.writeHead(200, {
          'Content-Type': 'application/octet-stream',
          'Content-Length': progArchiveLargeLod0.archive.byteLength,
        });
        res.write(progArchiveLargeLod0.archive.subarray(0, lod0EndByte));
        // Trailing tiles delayed indefinitely until client cancels stream on LOD0 completion
        req.on('close', () => {
          if (!res.writableEnded) res.end();
        });
        return;
      }
      res.writeHead(404).end();
    });
    const customBound = await new Promise((resolve) => {
      customServer.listen(0, '127.0.0.1', () => {
        const addr = customServer.address();
        resolve({ origin: `http://127.0.0.1:${addr.port}` });
      });
    });
    try {
      await assert.rejects(
        () => fetchFirstScreenRangeXcf(`${customBound.origin}/trunc-206.xcf`),
        /Incomplete 206 Range body/,
      );
      const streamed200 = await fetchFirstScreenRangeXcf(`${customBound.origin}/stream-200.xcf`);
      const expectedLod0End =
        progArchiveLargeLod0.lod0Entry.fileOffset + progArchiveLargeLod0.lod0Entry.byteLen;
      assert.equal(streamed200.firstScreenTransferredBytes, expectedLod0End);
      assert.equal(streamed200.archiveTotalByteLen, progArchiveLargeLod0.archive.byteLength);
      assert.ok(streamed200.firstScreenTransferredBytes < streamed200.archiveTotalByteLen);
    } finally {
      await closeServer(customServer);
    }

    const elapsedMs = roundMs(performance.now() - startedAt);
    console.log(
      `[bench-upload-latency] SELF-TEST PASS in ${elapsedMs} ms ` +
        `(ProgressiveArchive 206 Range 2-req & 1-req, Compact tail-range, cleanup, and --compare Markdown verified).`,
    );
  } finally {
    await Promise.all([closeServer(xcadServer), closeServer(mockHostServer)]);
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

// ---------------------------------------------------------------------------
// CLI Entrypoint
// ---------------------------------------------------------------------------

function printUsage() {
  console.log(`Usage:
  Benchmark Mode:
    node scripts/bench-upload-latency.mjs <cad-file-1> [<cad-file-2> ...] \\
      [--xcad-origin http://127.0.0.1:8090] \\
      [--mock-host-origin http://127.0.0.1:8095] \\
      [--label <name>] \\
      [--out <json-path>]

  Comparison Mode:
    node scripts/bench-upload-latency.mjs --compare <before.json> <after.json> \\
      [--out-md <md-path>]

  Self-Test Mode:
    node scripts/bench-upload-latency.mjs --self-test`);
}

function parseCliArgs(argv) {
  const args = {
    selfTest: false,
    help: false,
    compare: null,
    outMd: null,
    xcadOrigin: process.env.XCAD_SERVER_ORIGIN || 'http://127.0.0.1:8090',
    mockHostOrigin: process.env.XCAD_MOCK_HOST_ORIGIN || 'http://127.0.0.1:8095',
    label: 'benchmark',
    out: null,
    files: [],
  };

  for (let i = 0; i < argv.length; i += 1) {
    const tok = argv[i];
    if (tok === '--self-test') {
      args.selfTest = true;
    } else if (tok === '--help' || tok === '-h') {
      args.help = true;
    } else if (tok === '--compare') {
      const beforePath = argv[i + 1];
      const afterPath = argv[i + 2];
      if (!beforePath || !afterPath || beforePath.startsWith('--') || afterPath.startsWith('--')) {
        throw new Error('--compare requires two arguments: <before.json> <after.json>');
      }
      args.compare = [beforePath, afterPath];
      i += 2;
    } else if (tok === '--out-md') {
      if (!argv[i + 1]) throw new Error('--out-md requires a file path');
      args.outMd = argv[i + 1];
      i += 1;
    } else if (tok === '--xcad-origin') {
      if (!argv[i + 1]) throw new Error('--xcad-origin requires a URL');
      args.xcadOrigin = argv[i + 1];
      i += 1;
    } else if (tok === '--mock-host-origin') {
      if (!argv[i + 1]) throw new Error('--mock-host-origin requires a URL');
      args.mockHostOrigin = argv[i + 1];
      i += 1;
    } else if (tok === '--label') {
      if (!argv[i + 1]) throw new Error('--label requires a value');
      args.label = argv[i + 1];
      i += 1;
    } else if (tok === '--out') {
      if (!argv[i + 1]) throw new Error('--out requires a file path');
      args.out = argv[i + 1];
      i += 1;
    } else if (tok.startsWith('-')) {
      throw new Error(`Unknown option: ${tok}`);
    } else {
      args.files.push(tok);
    }
  }

  return args;
}

const isMain =
  process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;

if (isMain) {
  (async () => {
    const parsed = parseCliArgs(process.argv.slice(2));
    if (parsed.help) {
      printUsage();
      return;
    }
    if (parsed.selfTest) {
      await runSelfTest();
      return;
    }
    if (parsed.compare) {
      runCompareMode(parsed.compare[0], parsed.compare[1], parsed.outMd);
      return;
    }
    if (parsed.files.length === 0) {
      printUsage();
      process.exitCode = 1;
      return;
    }
    await runBenchmarkSuite({
      files: parsed.files,
      xcadOrigin: parsed.xcadOrigin,
      mockHostOrigin: parsed.mockHostOrigin,
      label: parsed.label,
      outPath: parsed.out,
    });
  })().catch((err) => {
    console.error(`[bench-upload-latency] ERROR: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}
