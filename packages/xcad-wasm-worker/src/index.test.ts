import { deflateSync } from 'node:zlib';
import fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_ACI7,
  LAYER_FLAG_VISIBLE,
  LAYOUT_FLAG_UCSICON_OFF,
  LINE_FLAG_ACI7,
  TRI_FLAG_TRANSLUCENT,
  XCF_HEADER_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TRI0_RECORD_BYTES,
  XCF_TXT0_RECORD_BYTES,
  XCF_VPC0_RECORD_BYTES,
  XCF_VPT0_RECORD_BYTES,
  XcfWorkerBridge,
  computeXcfRawChecksumParts,
  getCoreHandshake,
  getWasmMemoryBuffer,
  validateAndIndexXcf,
} from './index.js';

interface SyntheticSceneSpec {
  layers: Array<{ id: number; name: string; rgba: [number, number, number, number]; aci7?: boolean }>;
  lines: Array<{
    p0: [number, number];
    p1: [number, number];
    layerId: number;
    viewportId: number;
    drawOrder: number;
    flags: number;
  }>;
  tris: Array<{
    v0: [number, number];
    v1: [number, number];
    v2: [number, number];
    layerId: number;
    viewportId: number;
    drawOrder: number;
    flags: number;
  }>;
  texts: Array<{
    anchor: [number, number];
    text: string;
    layerId: number;
    viewportId: number;
    drawOrder: number;
  }>;
  viewports?: Array<{
    viewportId: number;
    clipVerts: Array<[number, number]>;
  }>;
}

function align8(n: number): number {
  return (n + 7) & ~7;
}

function pushChunk(chunks: Uint8Array[], tag: string, payload: Uint8Array): void {
  const paddedLen = align8(payload.byteLength);
  const block = new Uint8Array(8 + paddedLen);
  for (let i = 0; i < 4; i += 1) {
    block[i] = tag.charCodeAt(i);
  }
  const dv = new DataView(block.buffer);
  dv.setUint32(4, payload.byteLength, true);
  block.set(payload, 8);
  chunks.push(block);
}

async function encodeSyntheticXcf(
  spec: SyntheticSceneSpec,
  compression: 'raw' | 'deflate' = 'raw',
): Promise<ArrayBuffer> {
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

  const chunks: Uint8Array[] = [];

  // HEAD (64 bytes)
  const headBuf = new Uint8Array(64);
  const headDv = new DataView(headBuf.buffer);
  headDv.setFloat64(0, -100, true);
  headDv.setFloat64(8, -100, true);
  headDv.setFloat64(16, 100, true);
  headDv.setFloat64(24, 100, true);
  headDv.setFloat64(32, 0, true);
  headDv.setFloat64(40, 0, true);
  headDv.setFloat32(48, 1.0, true);
  headDv.setUint16(52, 4, true);
  headDv.setUint8(54, 1);
  headDv.setUint8(55, spec.viewports && spec.viewports.length > 0 ? 1 : 0);
  headDv.setUint8(56, 1);
  headDv.setUint8(57, 0);
  pushChunk(chunks, 'HEAD', headBuf);

  // LYR0
  const lyrBuf = new Uint8Array(spec.layers.length * XCF_LYR0_RECORD_BYTES);
  const lyrDv = new DataView(lyrBuf.buffer);
  spec.layers.forEach((lyr, i) => {
    const [off, len] = pushStr(lyr.name);
    const base = i * XCF_LYR0_RECORD_BYTES;
    lyrDv.setUint32(base, off, true);
    lyrDv.setUint32(base + 4, len, true);
    lyrDv.setUint32(base + 8, 0, true);
    lyrBuf[base + 12] = lyr.rgba[0];
    lyrBuf[base + 13] = lyr.rgba[1];
    lyrBuf[base + 14] = lyr.rgba[2];
    lyrBuf[base + 15] = lyr.rgba[3];
    lyrDv.setUint16(base + 16, lyr.id, true);
    lyrDv.setUint16(base + 18, LAYER_FLAG_VISIBLE | (lyr.aci7 ? LAYER_FLAG_ACI7 : 0), true);
    lyrBuf[base + 20] = 25;
    lyrBuf[base + 21] = lyr.aci7 ? 7 : 1;
  });

  // VPT0 + VPC0
  const vps = spec.viewports ?? [];
  const clipVerts: Array<[number, number]> = [];
  const vptBuf = new Uint8Array(vps.length * XCF_VPT0_RECORD_BYTES);
  const vptDv = new DataView(vptBuf.buffer);
  vps.forEach((vp, i) => {
    const start = clipVerts.length;
    for (const pt of vp.clipVerts) clipVerts.push(pt);
    const base = i * XCF_VPT0_RECORD_BYTES;
    vptDv.setFloat64(base + 40, 1.0, true); // view_dir_z = 1
    vptDv.setFloat64(base + 72, 1.0, true); // scale_f64 = 1
    vptDv.setFloat32(base + 80, 0, true);
    vptDv.setFloat32(base + 84, 0, true);
    vptDv.setFloat32(base + 88, 100, true);
    vptDv.setFloat32(base + 92, 100, true);
    vptDv.setUint32(base + 96, start, true);
    vptDv.setUint32(base + 100, vp.clipVerts.length, true);
    vptBuf[base + 104] = vp.viewportId;
    vptBuf[base + 105] = vp.clipVerts.length >= 3 ? 1 : 0;
  });

  const vpcBuf = new Uint8Array(clipVerts.length * XCF_VPC0_RECORD_BYTES);
  const vpcDv = new DataView(vpcBuf.buffer);
  clipVerts.forEach((pt, i) => {
    vpcDv.setFloat32(i * 8, pt[0], true);
    vpcDv.setFloat32(i * 8 + 4, pt[1], true);
  });

  // LIN0
  const linBuf = new Uint8Array(spec.lines.length * XCF_LIN0_RECORD_BYTES);
  const linDv = new DataView(linBuf.buffer);
  spec.lines.forEach((l, i) => {
    const base = i * XCF_LIN0_RECORD_BYTES;
    linDv.setFloat32(base, l.p0[0], true);
    linDv.setFloat32(base + 4, l.p0[1], true);
    linDv.setFloat32(base + 8, l.p1[0], true);
    linDv.setFloat32(base + 12, l.p1[1], true);
    linBuf[base + 16] = 255;
    linBuf[base + 17] = 255;
    linBuf[base + 18] = 255;
    linBuf[base + 19] = 255;
    linDv.setUint16(base + 20, l.layerId, true);
    linBuf[base + 22] = l.viewportId;
    linBuf[base + 23] = 25;
    const ord = ((l.drawOrder & XCF_MAX_DRAW_ORDER) | ((l.flags & 0xff) << XCF_ORDER_FLAGS_SHIFT)) >>> 0;
    linDv.setUint32(base + 24, ord, true);
    linDv.setUint32(base + 28, i, true);
  });

  // TRI0
  const triBuf = new Uint8Array(spec.tris.length * XCF_TRI0_RECORD_BYTES);
  const triDv = new DataView(triBuf.buffer);
  spec.tris.forEach((t, i) => {
    const base = i * XCF_TRI0_RECORD_BYTES;
    triDv.setFloat32(base, t.v0[0], true);
    triDv.setFloat32(base + 4, t.v0[1], true);
    triDv.setFloat32(base + 8, t.v1[0], true);
    triDv.setFloat32(base + 12, t.v1[1], true);
    triDv.setFloat32(base + 16, t.v2[0], true);
    triDv.setFloat32(base + 20, t.v2[1], true);
    triBuf[base + 24] = 255;
    triBuf[base + 25] = 0;
    triBuf[base + 26] = 0;
    triBuf[base + 27] = (t.flags & TRI_FLAG_TRANSLUCENT) !== 0 ? 128 : 255;
    triDv.setUint16(base + 28, t.layerId, true);
    triBuf[base + 30] = t.viewportId;
    triBuf[base + 31] = 0;
    const ord = ((t.drawOrder & XCF_MAX_DRAW_ORDER) | ((t.flags & 0xff) << XCF_ORDER_FLAGS_SHIFT)) >>> 0;
    triDv.setUint32(base + 32, ord, true);
    triDv.setUint32(base + 36, i, true);
  });

  // TXT0
  const txtBuf = new Uint8Array(spec.texts.length * XCF_TXT0_RECORD_BYTES);
  const txtDv = new DataView(txtBuf.buffer);
  const [fontOff, fontLen] = spec.texts.length > 0 ? pushStr('NotoSansSC-xCAD') : [0, 0];
  spec.texts.forEach((tx, i) => {
    const [tOff, tLen] = pushStr(tx.text);
    const base = i * XCF_TXT0_RECORD_BYTES;
    txtDv.setFloat32(base, tx.anchor[0], true);
    txtDv.setFloat32(base + 4, tx.anchor[1], true);
    txtDv.setFloat32(base + 8, 5, true);
    txtDv.setFloat32(base + 12, 0, true);
    txtDv.setFloat32(base + 16, 0, true);
    txtDv.setFloat32(base + 20, 5, true);
    txtBuf[base + 24] = 255;
    txtBuf[base + 25] = 255;
    txtBuf[base + 26] = 255;
    txtBuf[base + 27] = 255;
    txtDv.setUint16(base + 28, tx.layerId, true);
    txtBuf[base + 30] = tx.viewportId;
    txtBuf[base + 31] = 0;
    txtDv.setUint32(base + 32, tx.drawOrder & XCF_MAX_DRAW_ORDER, true);
    txtDv.setUint32(base + 36, tOff, true);
    txtDv.setUint32(base + 40, tLen, true);
    txtDv.setUint32(base + 44, fontOff, true);
    txtDv.setUint32(base + 48, fontLen, true);
    txtDv.setUint32(base + 52, i, true);
  });

  // Merge STR0 pool
  const strPool = new Uint8Array(strLen);
  let strCursor = 0;
  for (const part of strParts) {
    strPool.set(part, strCursor);
    strCursor += part.byteLength;
  }

  if (strPool.byteLength > 0) pushChunk(chunks, 'STR0', strPool);
  if (lyrBuf.byteLength > 0) pushChunk(chunks, 'LYR0', lyrBuf);
  if (vptBuf.byteLength > 0) pushChunk(chunks, 'VPT0', vptBuf);
  if (vpcBuf.byteLength > 0) pushChunk(chunks, 'VPC0', vpcBuf);
  if (linBuf.byteLength > 0) pushChunk(chunks, 'LIN0', linBuf);
  if (triBuf.byteLength > 0) pushChunk(chunks, 'TRI0', triBuf);
  if (txtBuf.byteLength > 0) pushChunk(chunks, 'TXT0', txtBuf);

  const rawByteLen = chunks.reduce((acc, c) => acc + c.byteLength, 0);
  const rawChunks = new Uint8Array(rawByteLen);
  let cursor = 0;
  for (const c of chunks) {
    rawChunks.set(c, cursor);
    cursor += c.byteLength;
  }

  const compCode = compression === 'deflate' ? 1 : 0;
  const header = new Uint8Array(XCF_HEADER_BYTES);
  header[0] = 'X'.charCodeAt(0);
  header[1] = 'C'.charCodeAt(0);
  header[2] = 'F'.charCodeAt(0);
  header[3] = '1'.charCodeAt(0);
  const hdv = new DataView(header.buffer);
  hdv.setUint16(4, 1, true);
  hdv.setUint16(6, compCode << 4, true);
  hdv.setUint32(8, chunks.length, true);
  hdv.setUint32(12, rawByteLen, true);

  const [lo, hi] = await computeXcfRawChecksumParts(header, rawChunks);
  hdv.setUint32(16, lo, true);
  hdv.setUint32(20, hi, true);

  const body = compression === 'deflate' ? new Uint8Array(deflateSync(rawChunks)) : rawChunks;
  const frame = new Uint8Array(XCF_HEADER_BYTES + body.byteLength);
  frame.set(header, 0);
  frame.set(body, XCF_HEADER_BYTES);
  return frame.buffer;
}

describe('xcad-wasm-worker', () => {
  it('loads real xcad-core WASM and returns XCF1:v1 handshake', async () => {
    const handshake = await getCoreHandshake();
    expect(handshake).toBe('XCF1:v1');
  });

  it('streams Raw(0) XCF ArrayBuffer with zero-copy JS ownership handoff and parses ranges', async () => {
    const frameBuf = await encodeSyntheticXcf({
      layers: [
        { id: 0, name: '0', rgba: [255, 255, 255, 255], aci7: true },
        { id: 1, name: 'AXIS', rgba: [255, 0, 0, 255] },
      ],
      lines: [
        { p0: [0, 0], p1: [10, 0], layerId: 0, viewportId: 0, drawOrder: 1, flags: LINE_FLAG_ACI7 },
        { p0: [10, 0], p1: [10, 10], layerId: 0, viewportId: 0, drawOrder: 2, flags: 0 },
        { p0: [0, 10], p1: [10, 10], layerId: 1, viewportId: 1, drawOrder: 3, flags: 0 },
      ],
      tris: [
        { v0: [0, 0], v1: [5, 0], v2: [0, 5], layerId: 1, viewportId: 1, drawOrder: 4, flags: TRI_FLAG_TRANSLUCENT },
      ],
      texts: [
        { anchor: [2, 2], text: '平面图', layerId: 1, viewportId: 0, drawOrder: 5 },
      ],
      viewports: [
        {
          viewportId: 1,
          clipVerts: [
            [0, 0],
            [10, 0],
            [5, 10],
          ],
        },
      ],
    });

    const bridge = new XcfWorkerBridge({ chunkSize: 256 });
    const indexed = await bridge.indexXcfBuffer(frameBuf);

    // Same JS ArrayBuffer reference returned in same-process fallback, never WebAssembly.Memory.buffer.
    expect(indexed.buffer).toBe(frameBuf);
    expect(indexed.buffer).not.toBe(getWasmMemoryBuffer());
    expect(indexed.wasDecompressed).toBe(false);
    expect(indexed.layers.map((l) => l.name)).toEqual(['0', 'AXIS']);
    expect(indexed.counts).toEqual({
      lines: 3,
      tris: 1,
      texts: 1,
      entities: 0,
      clipVerts: 3,
    });
    expect(indexed.ranges.lineLayerRanges).toEqual([
      { key: 0, start: 0, count: 2 },
      { key: 1, start: 2, count: 1 },
    ]);
    expect(indexed.ranges.lineViewportRanges).toEqual([
      { key: 0, start: 0, count: 2 },
      { key: 1, start: 2, count: 1 },
    ]);
    expect(indexed.viewports.length).toBe(1);
    expect(indexed.viewports[0]?.clipVertCount).toBe(3);

    // Refuses to transfer WebAssembly.Memory.buffer directly.
    const memBuf = getWasmMemoryBuffer();
    expect(memBuf).not.toBeNull();
    await expect(bridge.indexXcfBuffer(memBuf!)).rejects.toThrow(/WebAssembly\.Memory/);

    bridge.destroy();
    expect(bridge.isDisposed()).toBe(true);
    await expect(bridge.indexXcfBuffer(frameBuf)).rejects.toThrow(/disposed/);
  });

  it('decompresses Deflate(1) XCF frames into a compact standalone JS ArrayBuffer', async () => {
    const deflatedBuf = await encodeSyntheticXcf(
      {
        layers: [{ id: 0, name: '0', rgba: [255, 255, 255, 255], aci7: true }],
        lines: [{ p0: [0, 0], p1: [50, 50], layerId: 0, viewportId: 0, drawOrder: 1, flags: 0 }],
        tris: [],
        texts: [],
      },
      'deflate',
    );

    const indexed = await validateAndIndexXcf(deflatedBuf);
    expect(indexed.wasDecompressed).toBe(true);
    expect(indexed.buffer).not.toBe(deflatedBuf);
    expect(indexed.buffer).not.toBe(getWasmMemoryBuffer());
    expect(indexed.counts.lines).toBe(1);
  });

  it('coalesces repeated non-singleton chunks (e.g. multiple LIN0 and LYR0 chunks)', async () => {
    const chunks: Uint8Array[] = [];
    const head = new Uint8Array(64);
    pushChunk(chunks, 'HEAD', head);
    pushChunk(chunks, 'STR0', new TextEncoder().encode('L0L1'));

    const mkLyr = (id: number, off: number) => {
      const b = new Uint8Array(XCF_LYR0_RECORD_BYTES);
      const dv = new DataView(b.buffer);
      dv.setUint32(0, off, true);
      dv.setUint32(4, 2, true);
      dv.setUint16(16, id, true);
      dv.setUint16(18, LAYER_FLAG_VISIBLE, true);
      return b;
    };
    pushChunk(chunks, 'LYR0', mkLyr(0, 0));
    pushChunk(chunks, 'LYR0', mkLyr(1, 2));

    const mkLine = (x1: number, layerId: number, order: number) => {
      const b = new Uint8Array(XCF_LIN0_RECORD_BYTES);
      const dv = new DataView(b.buffer);
      dv.setFloat32(8, x1, true);
      b[19] = 255;
      dv.setUint16(20, layerId, true);
      dv.setUint32(24, order & XCF_MAX_DRAW_ORDER, true);
      return b;
    };
    pushChunk(chunks, 'LIN0', mkLine(10, 0, 1));
    pushChunk(chunks, 'LIN0', mkLine(20, 1, 2));
    pushChunk(chunks, 'LIN0', mkLine(30, 1, 3));

    const rawLen = chunks.reduce((acc, c) => acc + c.byteLength, 0);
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
    const hdv = new DataView(hdr.buffer);
    hdv.setUint16(4, 1, true);
    hdv.setUint16(6, 0, true);
    hdv.setUint32(8, chunks.length, true);
    hdv.setUint32(12, rawLen, true);
    const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
    hdv.setUint32(16, lo, true);
    hdv.setUint32(20, hi, true);

    const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
    frame.set(hdr, 0);
    frame.set(raw, XCF_HEADER_BYTES);

    const indexed = await validateAndIndexXcf(frame.buffer);
    expect(indexed.chunksByTag.LIN0?.length).toBe(3);
    expect(indexed.chunksByTag.LYR0?.length).toBe(2);
    expect(indexed.layers.map((l) => l.name)).toEqual(['L0', 'L1']);
    expect(indexed.counts.lines).toBe(3);
    expect(indexed.ranges.lineLayerRanges).toEqual([
      { key: 0, start: 0, count: 1 },
      { key: 1, start: 1, count: 2 },
    ]);
  });

  it('property test (256 cases): valid/corrupted/truncated XCF streams and arbitrary bytes', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.record({
          lineCount: fc.integer({ min: 0, max: 12 }),
          triCount: fc.integer({ min: 0, max: 8 }),
          layerCount: fc.integer({ min: 1, max: 4 }),
          useDeflate: fc.boolean(),
          flipPos: fc.integer({ min: 0, max: 4096 }),
          flipBit: fc.integer({ min: 0, max: 7 }),
          truncRatio: fc.double({ min: 0.05, max: 0.95, noNaN: true }),
          chunkSize: fc.constantFrom(256, 512, 4096),
        }),
        async ({ lineCount, triCount, layerCount, useDeflate, flipPos, flipBit, truncRatio, chunkSize }) => {
          const layers = Array.from({ length: layerCount }, (_, id) => ({
            id,
            name: `L${id}`,
            rgba: [255, (id * 60) & 255, 128, 255] as [number, number, number, number],
            aci7: id === 0,
          }));
          const lines = Array.from({ length: lineCount }, (_, i) => ({
            p0: [i, -i] as [number, number],
            p1: [i + 10, i + 5] as [number, number],
            layerId: i % layerCount,
            viewportId: 0,
            drawOrder: i + 1,
            flags: i % 2 === 0 ? LINE_FLAG_ACI7 : 0,
          }));
          const tris = Array.from({ length: triCount }, (_, i) => ({
            v0: [0, 0] as [number, number],
            v1: [10, 0] as [number, number],
            v2: [0, 10] as [number, number],
            layerId: i % layerCount,
            viewportId: 0,
            drawOrder: lineCount + i + 1,
            flags: i % 2 === 0 ? TRI_FLAG_TRANSLUCENT : 0,
          }));

          const rawOnlyBuf = await encodeSyntheticXcf({ layers, lines, tris, texts: [] }, 'raw');
          const frameBuf = useDeflate
            ? await encodeSyntheticXcf({ layers, lines, tris, texts: [] }, 'deflate')
            : rawOnlyBuf;

          // 1. Valid frame succeeds and returns exact counts + non-WASM JS ArrayBuffer.
          const indexed = await validateAndIndexXcf(frameBuf, { chunkSize });
          expect(indexed.counts.lines).toBe(lineCount);
          expect(indexed.counts.tris).toBe(triCount);
          expect(indexed.layers.length).toBe(layerCount);
          expect(indexed.buffer).not.toBe(getWasmMemoryBuffer());
          if (!useDeflate) {
            expect(indexed.buffer).toBe(frameBuf);
          }

          // 2. Any single-bit flip in the Raw(0) header or chunk stream is deterministically rejected
          // (Deflate streams contain RFC 1951 unused bit-padding before Adler-32 not covered by checksum).
          const corrupted = new Uint8Array(rawOnlyBuf.slice(0));
          const idx = flipPos % corrupted.byteLength;
          corrupted[idx] = (corrupted[idx] ?? 0) ^ (1 << flipBit);
          await expect(validateAndIndexXcf(corrupted.buffer, { chunkSize })).rejects.toThrow();

          // 3. Truncated frame is deterministically rejected.
          const truncLen = Math.max(
            0,
            Math.min(frameBuf.byteLength - 1, Math.floor(frameBuf.byteLength * truncRatio)),
          );
          const truncated = frameBuf.slice(0, truncLen);
          await expect(validateAndIndexXcf(truncated, { chunkSize })).rejects.toThrow();
        },
      ),
      { numRuns: 256 },
    );
  });

  it('validates >64 KiB streaming STR0 pool with multi-byte UTF-8 across chunk boundary', async () => {
    // Pad STR0 past 64 KiB so a 3-byte CJK character straddles the exact 65536-byte streaming boundary.
    const filler = 'A'.repeat(65535);
    const boundaryText = `${filler}建筑图`;
    const buf = await encodeSyntheticXcf(
      {
        layers: [{ id: 0, name: '0', rgba: [255, 255, 255, 255], aci7: true }],
        lines: [],
        tris: [],
        texts: [{ anchor: [0, 0], text: boundaryText, layerId: 0, viewportId: 0, drawOrder: 1 }],
      },
      'raw',
    );
    const indexed = await validateAndIndexXcf(buf);
    expect(indexed.counts.texts).toBe(1);
    expect(indexed.chunkMap.STR0!.byteLength).toBeGreaterThan(65536);

    // Corrupt a TXT0 slice offset so it lands on a UTF-8 continuation byte and re-sign header checksum.
    const mutated = new Uint8Array(buf.slice(0));
    const txtOff = indexed.chunkMap.TXT0!.byteOffset;
    const dv = new DataView(mutated.buffer);
    const origStrOff = dv.getUint32(txtOff + 36, true);
    const origStrLen = dv.getUint32(txtOff + 40, true);
    // Shift start into the middle of the 3-byte CJK character at offset (origStrOff + 65536)
    dv.setUint32(txtOff + 36, origStrOff + 65536, true);
    dv.setUint32(txtOff + 40, origStrLen - 65536, true);
    const hdr = mutated.subarray(0, XCF_HEADER_BYTES);
    const payload = mutated.subarray(XCF_HEADER_BYTES);
    const [lo, hi] = await computeXcfRawChecksumParts(hdr, payload);
    dv.setUint32(16, lo, true);
    dv.setUint32(20, hi, true);
    await expect(validateAndIndexXcf(mutated.buffer)).rejects.toThrow(/UTF-8/);
  });

  it('property test (256 cases): arbitrary random byte buffers reject cleanly without crashing', async () => {
    await fc.assert(
      fc.asyncProperty(fc.uint8Array({ minLength: 0, maxLength: 256 }), async (bytes) => {
        const copy = new Uint8Array(bytes.byteLength);
        copy.set(bytes);
        await expect(validateAndIndexXcf(copy.buffer)).rejects.toThrow();
      }),
      { numRuns: 256 },
    );
  });

  it('decodes LAY0 LAYOUT_FLAG_UCSICON_OFF into per-layout ucsIconOff metadata', async () => {
    expect(LAYOUT_FLAG_UCSICON_OFF).toBe(1);
    const enc = new TextEncoder();
    const sModel = enc.encode('Model');
    const sSheet = enc.encode('Sheet1');
    const strPool = new Uint8Array(sModel.byteLength + sSheet.byteLength);
    strPool.set(sModel, 0);
    strPool.set(sSheet, sModel.byteLength);

    const head = new Uint8Array(64);
    const lay = new Uint8Array(XCF_LAY0_RECORD_BYTES * 2);
    const ldv = new DataView(lay.buffer);
    // Layout 0: Model, flags = 0 (UCSICON visible)
    ldv.setUint32(32, 0, true);
    ldv.setUint32(36, sModel.byteLength, true);
    ldv.setUint16(44, 0, true);
    lay[46] = 0;
    lay[47] = 0;
    // Layout 1: Sheet1 (Paper), flags = LAYOUT_FLAG_UCSICON_OFF (UCSICON hidden)
    const o1 = XCF_LAY0_RECORD_BYTES;
    ldv.setUint32(o1 + 32, sModel.byteLength, true);
    ldv.setUint32(o1 + 36, sSheet.byteLength, true);
    ldv.setUint16(o1 + 44, 1, true);
    lay[o1 + 46] = 1;
    lay[o1 + 47] = LAYOUT_FLAG_UCSICON_OFF;

    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', head);
    pushChunk(chunks, 'STR0', strPool);
    pushChunk(chunks, 'LAY0', lay);

    const rawByteLen = chunks.reduce((acc, c) => acc + c.byteLength, 0);
    const rawChunks = new Uint8Array(rawByteLen);
    let cursor = 0;
    for (const c of chunks) {
      rawChunks.set(c, cursor);
      cursor += c.byteLength;
    }
    const header = new Uint8Array(XCF_HEADER_BYTES);
    header[0] = 'X'.charCodeAt(0);
    header[1] = 'C'.charCodeAt(0);
    header[2] = 'F'.charCodeAt(0);
    header[3] = '1'.charCodeAt(0);
    const hdv = new DataView(header.buffer);
    hdv.setUint16(4, 1, true);
    hdv.setUint16(6, 0, true);
    hdv.setUint32(8, chunks.length, true);
    hdv.setUint32(12, rawByteLen, true);
    const [lo, hi] = await computeXcfRawChecksumParts(header, rawChunks);
    hdv.setUint32(16, lo, true);
    hdv.setUint32(20, hi, true);
    const frame = new Uint8Array(XCF_HEADER_BYTES + rawByteLen);
    frame.set(header, 0);
    frame.set(rawChunks, XCF_HEADER_BYTES);

    const indexed = await validateAndIndexXcf(frame.buffer);
    expect(indexed.layouts.length).toBe(2);
    expect(indexed.layouts[0]?.flags).toBe(0);
    expect(indexed.layouts[0]?.ucsIconOff).toBe(false);
    expect(indexed.layouts[1]?.isPaper).toBe(true);
    expect(indexed.layouts[1]?.flags).toBe(LAYOUT_FLAG_UCSICON_OFF);
    expect(indexed.layouts[1]?.ucsIconOff).toBe(true);
  });
});
