import { describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  LAYOUT_FLAG_ACTIVE,
  LAYOUT_FLAG_UCSICON_OFF,
  RAS0_MIME_BMP,
  RAS0_MIME_GIF,
  RAS0_MIME_JPEG,
  RAS0_MIME_PNG,
  SUBFRAME_KIND_LOD0,
  SUBFRAME_KIND_SEARCH_INDEX,
  SUBFRAME_KIND_TILE,
  SharedXcfWorkerBridge,
  XcfWorkerBridge,
  XCF_CHR0_RECORD_BYTES,
  XCF_HEADER_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LAYM_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_ARCHIVE,
  XCF_RAS0_HEADER_BYTES,
  XCF_SRH0_RECORD_BYTES,
  XCF_SUBF_RECORD_BYTES,
  computeXcfRawChecksumParts,
  ensureCoreInitialized,
  getCachedWasmModule,
  inspectXcfHeader,
  parseInlineRasters,
  parseProgressiveArchiveDirectory,
  validateAndIndexXcf,
} from './index.js';

function align8(n: number): number {
  return (n + 7) & ~7;
}

function buildSubfPrefixFrame(
  entries: Array<{
    fileOffset: number;
    byteLen: number;
    rawLen: number;
    etagLo: number;
    etagHi: number;
    bboxRte: [number, number, number, number];
    hilbertCode: number;
    tileId: number;
    subframeKind: number;
    flags: number;
  }>,
  options: { extraTailBytes?: number; mode?: number; compression?: number } = {},
): Uint8Array {
  const payloadLen = entries.length * XCF_SUBF_RECORD_BYTES;
  const paddedPayloadLen = align8(payloadLen);
  const subfChunkLen = 8 + paddedPayloadLen;
  const extraTailBytes = options.extraTailBytes ?? 0;
  const buf = new Uint8Array(XCF_HEADER_BYTES + subfChunkLen + extraTailBytes);
  const dv = new DataView(buf.buffer);

  // Outer XCF1 header (32 bytes)
  buf[0] = 'X'.charCodeAt(0);
  buf[1] = 'C'.charCodeAt(0);
  buf[2] = 'F'.charCodeAt(0);
  buf[3] = '1'.charCodeAt(0);
  dv.setUint16(4, 1, true);
  const mode = options.mode ?? XCF_MODE_PROGRESSIVE_ARCHIVE;
  const compression = options.compression ?? 0;
  dv.setUint16(6, (mode & 0x0f) | ((compression & 0x0f) << 4), true);
  dv.setUint32(8, 2, true); // SUBF + BLOB
  dv.setUint32(12, subfChunkLen + extraTailBytes, true);
  dv.setUint32(16, 0x89abcdef, true);
  dv.setUint32(20, 0x01234567, true);

  // TAG_SUBF chunk at offset 32
  buf[32] = 'S'.charCodeAt(0);
  buf[33] = 'U'.charCodeAt(0);
  buf[34] = 'B'.charCodeAt(0);
  buf[35] = 'F'.charCodeAt(0);
  dv.setUint32(36, payloadLen, true);

  entries.forEach((e, idx) => {
    const o = 40 + idx * XCF_SUBF_RECORD_BYTES;
    dv.setBigUint64(o, BigInt(e.fileOffset), true);
    dv.setUint32(o + 8, e.byteLen, true);
    dv.setUint32(o + 12, e.rawLen, true);
    dv.setUint32(o + 16, e.etagLo >>> 0, true);
    dv.setUint32(o + 20, e.etagHi >>> 0, true);
    dv.setFloat32(o + 24, e.bboxRte[0], true);
    dv.setFloat32(o + 28, e.bboxRte[1], true);
    dv.setFloat32(o + 32, e.bboxRte[2], true);
    dv.setFloat32(o + 36, e.bboxRte[3], true);
    dv.setUint32(o + 40, e.hilbertCode >>> 0, true);
    dv.setUint16(o + 44, e.tileId & 0xffff, true);
    buf[o + 46] = e.subframeKind & 0xff;
    buf[o + 47] = e.flags & 0xff;
  });

  return buf;
}

describe('standalone XCF extensions (SUBF / LAYM / RAS0 / inline search)', () => {
  it('parses ProgressiveArchive TAG_SUBF directory from an exact partial prefix slice without needing BLOB bytes', () => {
    const prefix = buildSubfPrefixFrame([
      {
        fileOffset: 256,
        byteLen: 1024,
        rawLen: 4096,
        etagLo: 0x11112222,
        etagHi: 0x33334444,
        bboxRte: [-100, -50, 100, 50],
        hilbertCode: 0,
        tileId: 0,
        subframeKind: SUBFRAME_KIND_LOD0,
        flags: 0,
      },
      {
        fileOffset: 1280,
        byteLen: 2048,
        rawLen: 8192,
        etagLo: 0xaaaabbbb,
        etagHi: 0xccccdddd,
        bboxRte: [0, 0, 50, 50],
        hilbertCode: 7,
        tileId: 3,
        subframeKind: SUBFRAME_KIND_TILE,
        flags: 1,
      },
      {
        fileOffset: 3328,
        byteLen: 512,
        rawLen: 1536,
        etagLo: 0x55556666,
        etagHi: 0x77778888,
        bboxRte: [-100, -50, 100, 50],
        hilbertCode: 0,
        tileId: 0,
        subframeKind: SUBFRAME_KIND_SEARCH_INDEX,
        flags: 0,
      },
    ]);

    // Inspect header on just the first 40 bytes (before SUBF payload finishes arriving).
    const headerOnly = inspectXcfHeader(prefix.subarray(0, 40));
    expect(headerOnly.mode).toBe(XCF_MODE_PROGRESSIVE_ARCHIVE);
    expect(headerOnly.compression).toBe(0);
    expect(headerOnly.subfPayloadLen).toBe(3 * XCF_SUBF_RECORD_BYTES);
    expect(headerOnly.subfRequiredBytes).toBe(40 + 3 * XCF_SUBF_RECORD_BYTES);

    // Parse full SUBF directory from exact prefix (40 + subfPayloadLen bytes).
    const exactPrefix = prefix.subarray(0, 40 + 3 * XCF_SUBF_RECORD_BYTES);
    const dir = parseProgressiveArchiveDirectory(exactPrefix);
    expect(dir.version).toBe(1);
    expect(dir.checksumXxh3Hex).toBe('0123456789abcdef');
    expect(dir.subframes).toHaveLength(3);
    expect(dir.lod0).toEqual({
      fileOffset: 256,
      byteLen: 1024,
      rawLen: 4096,
      etagXxh3Hex: '3333444411112222',
      bboxRte: [-100, -50, 100, 50],
      hilbertCode: 0,
      tileId: 0,
      subframeKind: SUBFRAME_KIND_LOD0,
      flags: 0,
    });
    expect(dir.tiles).toHaveLength(1);
    expect(dir.tiles[0]).toEqual({
      fileOffset: 1280,
      byteLen: 2048,
      rawLen: 8192,
      etagXxh3Hex: 'ccccddddaaaabbbb',
      bboxRte: [0, 0, 50, 50],
      hilbertCode: 7,
      tileId: 3,
      subframeKind: SUBFRAME_KIND_TILE,
      flags: 1,
    });
    expect(dir.searchIndex).toEqual({
      fileOffset: 3328,
      byteLen: 512,
      rawLen: 1536,
      etagXxh3Hex: '7777888855556666',
      bboxRte: [-100, -50, 100, 50],
      hilbertCode: 0,
      tileId: 0,
      subframeKind: SUBFRAME_KIND_SEARCH_INDEX,
      flags: 0,
    });

    // Rejects truncated prefix slice shorter than 40 + subfPayloadLen.
    expect(() => parseProgressiveArchiveDirectory(prefix.subarray(0, 40 + 16))).toThrow(
      /truncated SUBF/i,
    );
  });

  it('parses 8-byte aligned TAG_RAS0 inline raster slices with PNG/JPEG/BMP/GIF MIME types', () => {
    const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d]); // 5 bytes -> padded to 8
    const jpegBytes = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46]); // 8 bytes -> padded to 8
    const bmpBytes = new Uint8Array([0x42, 0x4d, 0x01]); // 3 bytes -> padded to 8
    const gifBytes = new Uint8Array([0x47, 0x49, 0x46, 0x38, 0x39, 0x61]); // 6 bytes -> padded to 8

    const entries = [
      { hashLo: 0x89abcdef, hashHi: 0x01234567, mimeKind: RAS0_MIME_PNG, flags: 1, bytes: pngBytes },
      { hashLo: 0x11223344, hashHi: 0x55667788, mimeKind: RAS0_MIME_JPEG, flags: 0, bytes: jpegBytes },
      { hashLo: 0xaabbccdd, hashHi: 0xeeff0011, mimeKind: RAS0_MIME_BMP, flags: 2, bytes: bmpBytes },
      { hashLo: 0x00000001, hashHi: 0x00000000, mimeKind: RAS0_MIME_GIF, flags: 0, bytes: gifBytes },
    ];
    const totalLen = entries.reduce(
      (sum, e) => sum + align8(XCF_RAS0_HEADER_BYTES + e.bytes.byteLength),
      0,
    );
    const ras0 = new Uint8Array(totalLen);
    const dv = new DataView(ras0.buffer);
    let cursor = 0;
    for (const e of entries) {
      dv.setUint32(cursor, e.hashLo >>> 0, true);
      dv.setUint32(cursor + 4, e.hashHi >>> 0, true);
      dv.setUint32(cursor + 8, e.bytes.byteLength, true);
      ras0[cursor + 12] = e.mimeKind;
      ras0[cursor + 13] = e.flags;
      ras0.set(e.bytes, cursor + XCF_RAS0_HEADER_BYTES);
      cursor += align8(XCF_RAS0_HEADER_BYTES + e.bytes.byteLength);
    }

    const parsed = parseInlineRasters(dv, ras0.buffer, [
      { tag: 'RAS0', byteOffset: 0, byteLength: ras0.byteLength },
    ]);
    expect(parsed).toHaveLength(4);
    expect(parsed[0]).toMatchObject({
      assetHashHex: '0123456789abcdef',
      mimeType: 'image/png',
      mimeKind: RAS0_MIME_PNG,
      flags: 1,
      byteLength: 5,
    });
    expect(Array.from(parsed[0]!.bytes)).toEqual(Array.from(pngBytes));
    expect(parsed[1]).toMatchObject({
      assetHashHex: '5566778811223344',
      mimeType: 'image/jpeg',
      byteLength: 8,
    });
    expect(parsed[2]).toMatchObject({
      assetHashHex: 'eeff0011aabbccdd',
      mimeType: 'image/bmp',
      byteLength: 3,
    });
    expect(parsed[3]).toMatchObject({
      assetHashHex: '0000000000000001',
      mimeType: 'image/gif',
      byteLength: 6,
    });
  });

  it('defers SnapPack build in Phase A when deferBackground=true and hydrates it in Phase B', async () => {
    const pushChunk = (chunks: Uint8Array[], tag: string, payload: Uint8Array) => {
      const padded = align8(payload.byteLength);
      const b = new Uint8Array(8 + padded);
      for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
      new DataView(b.buffer).setUint32(4, payload.byteLength, true);
      b.set(payload, 8);
      chunks.push(b);
    };

    const head = new Uint8Array(64);
    const hdv = new DataView(head.buffer);
    hdv.setFloat64(0, 0, true);
    hdv.setFloat64(8, 0, true);
    hdv.setFloat64(16, 100, true);
    hdv.setFloat64(24, 100, true);
    hdv.setFloat32(48, 1.0, true);
    hdv.setUint16(52, 4, true);
    hdv.setUint8(54, 1);

    const strBytes = new TextEncoder().encode('0Model');
    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const ldv = new DataView(lyr.buffer);
    ldv.setUint32(0, 0, true);
    ldv.setUint32(4, 1, true);
    ldv.setUint16(16, 0, true);
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);

    const lay = new Uint8Array(XCF_LAY0_RECORD_BYTES);
    const layDv = new DataView(lay.buffer);
    layDv.setUint32(32, 1, true);
    layDv.setUint32(36, 5, true);
    layDv.setUint32(40, 1, true);
    layDv.setUint16(44, 0, true);
    lay[46] = 0;
    lay[47] = LAYOUT_FLAG_ACTIVE | LAYOUT_FLAG_UCSICON_OFF;

    const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
    const linDv = new DataView(lin.buffer);
    linDv.setFloat32(0, 0, true);
    linDv.setFloat32(4, 0, true);
    linDv.setFloat32(8, 50, true);
    linDv.setFloat32(12, 25, true);
    lin[16] = 255;
    lin[17] = 255;
    lin[18] = 255;
    lin[19] = 255;
    linDv.setUint16(20, 0, true);
    linDv.setUint32(24, 1 & XCF_MAX_DRAW_ORDER, true);

    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', head);
    pushChunk(chunks, 'STR0', strBytes);
    pushChunk(chunks, 'LAY0', lay);
    pushChunk(chunks, 'LYR0', lyr);
    pushChunk(chunks, 'LIN0', lin);

    const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
    const raw = new Uint8Array(rawLen);
    let off = 0;
    for (const c of chunks) {
      raw.set(c, off);
      off += c.byteLength;
    }
    const hdr = new Uint8Array(XCF_HEADER_BYTES);
    hdr[0] = 'X'.charCodeAt(0);
    hdr[1] = 'C'.charCodeAt(0);
    hdr[2] = 'F'.charCodeAt(0);
    hdr[3] = '1'.charCodeAt(0);
    const fdv = new DataView(hdr.buffer);
    fdv.setUint16(4, 1, true);
    fdv.setUint16(6, XCF_MODE_COMPACT, true);
    fdv.setUint32(8, chunks.length, true);
    fdv.setUint32(12, rawLen, true);
    const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
    fdv.setUint32(16, lo, true);
    fdv.setUint32(20, hi, true);
    const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
    frame.set(hdr, 0);
    frame.set(raw, XCF_HEADER_BYTES);

    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    // Phase A: fast geometry-only return (no snapPackBuffer yet)
    const phaseA = await bridge.mountScene('standalone:0', frame.buffer, {
      deferBackground: true,
    });
    expect(phaseA.counts.lines).toBe(1);
    expect(phaseA.snapPackBuffer).toBeUndefined();
    expect(phaseA.layouts[0]?.isActive).toBe(true);
    expect(phaseA.layouts[0]?.ucsIconOff).toBe(true);

    // Phase B: hydrate SnapPack asynchronously in background
    const phaseB = await bridge.hydrateSceneBackground('standalone:0');
    expect(phaseB.snapPackBuffer).toBeInstanceOf(ArrayBuffer);
    expect(phaseB.snapPackBuffer!.byteLength).toBeGreaterThan(0);

    // Second hydration call is idempotent no-op
    const phaseB2 = await bridge.hydrateSceneBackground('standalone:0');
    expect(phaseB2.snapPackBuffer).toBeUndefined();

    bridge.dispose();
  });

  it('validates & indexes Compact XCF with TAG_LAYM, TAG_RAS0, HEAD.encoderVersion, and inline SRH0/CHR0 via refreshed WASM', async () => {
    const pushChunk = (chunks: Uint8Array[], tag: string, payload: Uint8Array) => {
      const padded = align8(payload.byteLength);
      const b = new Uint8Array(8 + padded);
      for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
      new DataView(b.buffer).setUint32(4, payload.byteLength, true);
      b.set(payload, 8);
      chunks.push(b);
    };

    const encoder = new TextEncoder();
    const strParts: Uint8Array[] = [];
    let strLen = 0;
    const pushStr = (s: string): [number, number] => {
      const bytes = encoder.encode(s);
      const off = strLen;
      strParts.push(bytes);
      strLen += bytes.byteLength;
      return [off, bytes.byteLength];
    };

    const [lyrNameOff, lyrNameLen] = pushStr('0');
    const [lay0NameOff, lay0NameLen] = pushStr('Model');
    const [lay0GlobalOff, lay0GlobalLen] = pushStr('*Model_Space');
    const [lay1NameOff, lay1NameLen] = pushStr('布局1');
    const [lay1GlobalOff, lay1GlobalLen] = pushStr('*Paper_Space');
    const searchRunText = 'AXIS-01柱位';
    const [srhOff, srhLen] = pushStr(searchRunText);

    const strPool = new Uint8Array(strLen);
    let strOff = 0;
    for (const p of strParts) {
      strPool.set(p, strOff);
      strOff += p.byteLength;
    }

    // HEAD with encoderVersion = 3 in reserved[0..2] (offset 58..60)
    const head = new Uint8Array(64);
    const hdv = new DataView(head.buffer);
    hdv.setFloat64(0, 0, true);
    hdv.setFloat64(8, 0, true);
    hdv.setFloat64(16, 200, true);
    hdv.setFloat64(24, 100, true);
    hdv.setFloat32(48, 1.0, true);
    hdv.setUint16(52, 4, true);
    hdv.setUint8(54, 1);
    hdv.setUint16(58, 3, true); // encoderVersion = 3

    // LAY0 (2 layouts: Model active, 布局1 inactive paper)
    const lay0 = new Uint8Array(2 * XCF_LAY0_RECORD_BYTES);
    const lay0Dv = new DataView(lay0.buffer);
    lay0Dv.setUint32(32, lay0NameOff, true);
    lay0Dv.setUint32(36, lay0NameLen, true);
    lay0Dv.setUint32(40, 1, true);
    lay0Dv.setUint16(44, 0, true);
    lay0[46] = 0;
    lay0[47] = LAYOUT_FLAG_ACTIVE;

    const l1 = XCF_LAY0_RECORD_BYTES;
    lay0Dv.setUint32(l1 + 32, lay1NameOff, true);
    lay0Dv.setUint32(l1 + 36, lay1NameLen, true);
    lay0Dv.setUint32(l1 + 40, 0, true);
    lay0Dv.setUint16(l1 + 44, 1, true);
    lay0[l1 + 46] = 1;
    lay0[l1 + 47] = 0;

    // LAYM (2 parallel 16-byte entries)
    const laym = new Uint8Array(2 * XCF_LAYM_RECORD_BYTES);
    const laymDv = new DataView(laym.buffer);
    laymDv.setBigUint64(0, 0x1fn, true);
    laymDv.setUint32(8, lay0GlobalOff, true);
    laymDv.setUint32(12, lay0GlobalLen, true);

    laymDv.setBigUint64(16, 0x1a2bn, true);
    laymDv.setUint32(24, lay1GlobalOff, true);
    laymDv.setUint32(28, lay1GlobalLen, true);

    // LYR0
    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const lyrDv = new DataView(lyr.buffer);
    lyrDv.setUint32(0, lyrNameOff, true);
    lyrDv.setUint32(4, lyrNameLen, true);
    lyrDv.setUint16(16, 0, true);
    lyrDv.setUint16(18, LAYER_FLAG_VISIBLE, true);

    // LIN0
    const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
    const linDv = new DataView(lin.buffer);
    linDv.setFloat32(0, 0, true);
    linDv.setFloat32(4, 0, true);
    linDv.setFloat32(8, 100, true);
    linDv.setFloat32(12, 0, true);
    lin[16] = 255;
    lin[17] = 255;
    lin[18] = 255;
    lin[19] = 255;
    linDv.setUint16(20, 0, true);
    linDv.setUint32(24, 1 & XCF_MAX_DRAW_ORDER, true);

    // RAS0 (1 inline PNG entry, 5 bytes payload -> 8-byte aligned to 24B)
    const pngStub = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d]);
    const ras0 = new Uint8Array(align8(XCF_RAS0_HEADER_BYTES + pngStub.byteLength));
    const rasDv = new DataView(ras0.buffer);
    rasDv.setUint32(0, 0x89abcdef, true);
    rasDv.setUint32(4, 0x01234567, true);
    rasDv.setUint32(8, pngStub.byteLength, true);
    ras0[12] = RAS0_MIME_PNG;
    ras0[13] = 0;
    ras0.set(pngStub, XCF_RAS0_HEADER_BYTES);

    // Inline SRH0 + CHR0 inside Compact frame
    const scalarCount = Array.from(searchRunText).length;
    const srh = new Uint8Array(XCF_SRH0_RECORD_BYTES);
    const srhDv = new DataView(srh.buffer);
    srhDv.setFloat32(0, 10, true);
    srhDv.setFloat32(4, 20, true);
    srhDv.setFloat32(8, 90, true);
    srhDv.setFloat32(12, 35, true);
    srhDv.setUint32(16, srhOff, true);
    srhDv.setUint32(20, srhLen, true);
    srhDv.setUint32(24, 0, true);
    srhDv.setUint32(28, scalarCount, true);
    srhDv.setUint32(32, 0xffffffff, true);
    srhDv.setUint16(36, 0, true);

    const chr = new Uint8Array(scalarCount * XCF_CHR0_RECORD_BYTES);
    const chrDv = new DataView(chr.buffer);
    for (let i = 0; i < scalarCount; i += 1) {
      const o = i * XCF_CHR0_RECORD_BYTES;
      chrDv.setFloat32(o, 10 + i * 8, true);
      chrDv.setFloat32(o + 4, 20, true);
      chrDv.setFloat32(o + 8, 8, true);
      chrDv.setFloat32(o + 20, 15, true);
    }

    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', head);
    pushChunk(chunks, 'STR0', strPool);
    pushChunk(chunks, 'LAY0', lay0);
    pushChunk(chunks, 'LAYM', laym);
    pushChunk(chunks, 'LYR0', lyr);
    pushChunk(chunks, 'LIN0', lin);
    pushChunk(chunks, 'RAS0', ras0);
    pushChunk(chunks, 'SRH0', srh);
    pushChunk(chunks, 'CHR0', chr);

    const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
    const raw = new Uint8Array(rawLen);
    let off = 0;
    for (const c of chunks) {
      raw.set(c, off);
      off += c.byteLength;
    }
    const hdr = new Uint8Array(XCF_HEADER_BYTES);
    hdr[0] = 'X'.charCodeAt(0);
    hdr[1] = 'C'.charCodeAt(0);
    hdr[2] = 'F'.charCodeAt(0);
    hdr[3] = '1'.charCodeAt(0);
    const fdv = new DataView(hdr.buffer);
    fdv.setUint16(4, 1, true);
    fdv.setUint16(6, XCF_MODE_COMPACT, true);
    fdv.setUint32(8, chunks.length, true);
    fdv.setUint32(12, rawLen, true);
    const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
    fdv.setUint32(16, lo, true);
    fdv.setUint32(20, hi, true);
    const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
    frame.set(hdr, 0);
    frame.set(raw, XCF_HEADER_BYTES);

    // 1. validateAndIndexXcf extracts encoderVersion, LAYM, RAS0, and inline search metadata
    const indexed = await validateAndIndexXcf(frame.buffer.slice(0));
    expect(indexed.head.encoderVersion).toBe(3);
    expect(indexed.layouts).toHaveLength(2);
    expect(indexed.layouts[0]).toMatchObject({
      name: 'Model',
      globalName: '*Model_Space',
      handleHex: '1F',
      isActive: true,
    });
    expect(indexed.layouts[1]).toMatchObject({
      name: '布局1',
      globalName: '*Paper_Space',
      handleHex: '1A2B',
      isActive: false,
      isPaper: true,
    });
    expect(indexed.inlineRasters).toHaveLength(1);
    expect(indexed.inlineRasters![0]).toMatchObject({
      assetHashHex: '0123456789abcdef',
      mimeType: 'image/png',
      byteLength: 5,
    });
    expect(Array.from(indexed.inlineRasters![0]!.bytes)).toEqual(Array.from(pngStub));
    expect(indexed.hasInlineSearch).toBe(true);

    // 2. SharedXcfWorkerBridge Phase A + Phase B background hydration & inline search
    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const mounted = await bridge.mountScene('compact-full:0', frame.buffer, {
      deferBackground: true,
    });
    expect(mounted.snapPackBuffer).toBeUndefined();
    expect(mounted.hasInlineSearch).toBe(true);
    expect(bridge.hasSearchIndex('compact-full:0')).toBe(true);

    // Phase B builds both SnapPack and CompiledSearchIndex in background
    const hydrated = await bridge.hydrateSceneBackground('compact-full:0');
    expect(hydrated.snapPackBuffer).toBeInstanceOf(ArrayBuffer);
    expect(hydrated.searchSummary).toEqual({
      runCount: 1,
      charBoxCount: scalarCount,
      totalChars: scalarCount,
    });

    const matches = await bridge.searchText('compact-full:0', 'axis-01柱位');
    expect(matches).toHaveLength(1);
    expect(matches[0]!.text).toBe(searchRunText);
    expect(matches[0]!.charBoxes).toHaveLength(scalarCount);

    bridge.dispose();
  });

  it('caches compiled WebAssembly.Module by fingerprint, revokes Blob URL on dispose() or CSP throw, and falls back on initWasmModule error', async () => {
    await ensureCoreInitialized();
    const mod1 = getCachedWasmModule();
    expect(mod1).toBeInstanceOf(WebAssembly.Module);
    const cacheKey = Symbol.for('xcad.sdk.wasmModuleCacheV2');
    const cacheMap = (globalThis as Record<symbol, unknown>)[cacheKey] as Map<
      string,
      WebAssembly.Module
    >;
    expect(cacheMap).toBeInstanceOf(Map);
    expect(Array.from(cacheMap.values())).toContain(mod1);

    // Secondary init reuses cached module instantaneously
    const t0 = performance.now();
    await ensureCoreInitialized();
    expect(performance.now() - t0).toBeLessThan(15);
    expect(getCachedWasmModule()).toBe(mod1);

    const origWorker = (globalThis as unknown as { Worker?: unknown }).Worker;
    const origCreate = URL.createObjectURL;
    const origRevoke = URL.revokeObjectURL;

    // 1. Happy path: Blob Worker receives initWasmModule and revokes URL on dispose()
    const posted: unknown[] = [];
    let terminated = false;
    const revokedUrls: string[] = [];

    (URL as unknown as { createObjectURL: () => string }).createObjectURL = () => 'blob:xcad-worker-1';
    (URL as unknown as { revokeObjectURL: (u: string) => void }).revokeObjectURL = (u: string) => {
      revokedUrls.push(u);
    };
    class MockWorker {
      onmessage: ((ev: { data: unknown }) => void) | null = null;
      onerror: ((ev: unknown) => void) | null = null;
      constructor(public url: string) {}
      postMessage(msg: { id: number; type: string }) {
        posted.push(msg);
        if (msg.type === 'initWasmModule') {
          queueMicrotask(() => {
            this.onmessage?.({ data: { id: msg.id, ok: true, kind: 'wasmInitialized' } });
          });
        }
      }
      terminate() {
        terminated = true;
      }
    }
    (globalThis as unknown as { Worker: unknown }).Worker = MockWorker;

    try {
      const bridge = new XcfWorkerBridge({ inlineWorkerCode: '/* inline worker */' });
      const fakeBuf = new ArrayBuffer(8);
      const p = bridge.indexXcfBuffer(fakeBuf);
      await new Promise((r) => setTimeout(r, 15));
      expect(bridge.isUsingWorker()).toBe(true);
      expect((posted[0] as { type: string; module: unknown })?.type).toBe('initWasmModule');
      expect((posted[0] as { module: unknown })?.module).toBe(mod1);

      bridge.dispose();
      await expect(p).rejects.toThrow(/disposed/i);
      expect(terminated).toBe(true);
      expect(revokedUrls).toEqual(['blob:xcad-worker-1']);

      // 2. CSP blocks `new Worker(blobUrl)`: revokes blobUrl immediately without leak
      revokedUrls.length = 0;
      (URL as unknown as { createObjectURL: () => string }).createObjectURL = () =>
        'blob:xcad-csp-blocked';
      class CspThrowingWorker {
        constructor() {
          throw new Error('CSP blocked blob worker');
        }
      }
      (globalThis as unknown as { Worker: unknown }).Worker = CspThrowingWorker;
      const cspBridge = new XcfWorkerBridge({ inlineWorkerCode: '/* csp blocked */' });
      await expect(cspBridge.indexXcfBuffer(new ArrayBuffer(8))).rejects.toThrow(/Truncated XCF/i);
      expect(revokedUrls).toEqual(['blob:xcad-csp-blocked']);
      cspBridge.dispose();

      // 3. Worker initWasmModule failure terminates worker, revokes blobUrl, and falls back without detaching buffer
      revokedUrls.length = 0;
      let failWorkerTerminated = false;
      (URL as unknown as { createObjectURL: () => string }).createObjectURL = () =>
        'blob:xcad-init-fail';
      class FailingInitWorker {
        onmessage: ((ev: { data: unknown }) => void) | null = null;
        onerror: ((ev: unknown) => void) | null = null;
        postMessage(msg: { id: number; type: string }) {
          if (msg.type === 'initWasmModule') {
            queueMicrotask(() => {
              this.onmessage?.({ data: { id: msg.id, ok: false, error: 'WASM compile denied' } });
            });
          } else {
            throw new Error('Should not post job after initWasmModule failure');
          }
        }
        terminate() {
          failWorkerTerminated = true;
        }
      }
      (globalThis as unknown as { Worker: unknown }).Worker = FailingInitWorker;
      const fallbackBridge = new XcfWorkerBridge({ inlineWorkerCode: '/* fail init */' });
      const callerBuf = new ArrayBuffer(8);
      await expect(fallbackBridge.indexXcfBuffer(callerBuf)).rejects.toThrow(/Truncated XCF/i);
      expect(failWorkerTerminated).toBe(true);
      expect(revokedUrls).toEqual(['blob:xcad-init-fail']);
      expect(callerBuf.byteLength).toBe(8); // Buffer was NOT detached into dead worker!
      fallbackBridge.dispose();
    } finally {
      (globalThis as unknown as { Worker?: unknown }).Worker = origWorker;
      URL.createObjectURL = origCreate;
      URL.revokeObjectURL = origRevoke;
    }
  });
});
