import fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import {
  ENTITY_REF_NONE,
  IMG_FLAG_CLIP_INVERTED,
  IMG_FLAG_TRANSPARENT,
  LAYER_FLAG_VISIBLE,
  SharedXcfWorkerBridge,
  XCF_CHR0_RECORD_BYTES,
  XCF_HEADER_BYTES,
  XCF_IMG0_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  XCF_MODE_PROGRESSIVE_TILE,
  XCF_MODE_SEARCH_INDEX,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_SRH0_RECORD_BYTES,
  XCF_TIL0_RECORD_BYTES,
  XCF_VPC0_RECORD_BYTES,
  computeXcfRawChecksumParts,
  makeSceneKey,
  simpleCaseFoldString,
  validateAndIndexXcf,
} from './index.js';

function align8(n: number): number {
  return (n + 7) & ~7;
}

function pushChunk(chunks: Uint8Array[], tag: string, payload: Uint8Array): void {
  const paddedLen = align8(payload.byteLength);
  const block = new Uint8Array(8 + paddedLen);
  for (let i = 0; i < 4; i += 1) {
    block[i] = tag.charCodeAt(i);
  }
  new DataView(block.buffer).setUint32(4, payload.byteLength, true);
  block.set(payload, 8);
  chunks.push(block);
}

async function finalizeFrame(mode: number, chunks: Uint8Array[]): Promise<{
  buffer: ArrayBuffer;
  checksumHex: string;
  lo: number;
  hi: number;
  rawByteLen: number;
}> {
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
  hdv.setUint16(6, mode & 0x0f, true);
  hdv.setUint32(8, chunks.length, true);
  hdv.setUint32(12, rawByteLen, true);

  const [lo, hi] = await computeXcfRawChecksumParts(header, rawChunks);
  hdv.setUint32(16, lo, true);
  hdv.setUint32(20, hi, true);

  const frame = new Uint8Array(XCF_HEADER_BYTES + rawByteLen);
  frame.set(header, 0);
  frame.set(rawChunks, XCF_HEADER_BYTES);
  const checksumHex = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
  return { buffer: frame.buffer, checksumHex, lo, hi, rawByteLen };
}

function makeHeadChunk(origin: [number, number]): Uint8Array {
  const head = new Uint8Array(64);
  const dv = new DataView(head.buffer);
  dv.setFloat64(0, origin[0] - 100, true);
  dv.setFloat64(8, origin[1] - 100, true);
  dv.setFloat64(16, origin[0] + 100, true);
  dv.setFloat64(24, origin[1] + 100, true);
  dv.setFloat64(32, origin[0], true);
  dv.setFloat64(40, origin[1], true);
  dv.setFloat32(48, 1.0, true);
  dv.setUint16(52, 4, true);
  dv.setUint8(54, 1);
  return head;
}

async function encodeTileFrame(origin: [number, number], lineX1: number): Promise<{
  buffer: ArrayBuffer;
  checksumHex: string;
  lo: number;
  hi: number;
  rawByteLen: number;
}> {
  const chunks: Uint8Array[] = [];
  pushChunk(chunks, 'HEAD', makeHeadChunk(origin));

  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const dv = new DataView(lin.buffer);
  dv.setFloat32(0, 0, true);
  dv.setFloat32(4, 0, true);
  dv.setFloat32(8, lineX1, true);
  dv.setFloat32(12, 10, true);
  lin[16] = 255;
  lin[17] = 255;
  lin[18] = 255;
  lin[19] = 255;
  dv.setUint16(20, 0, true);
  lin[22] = 0;
  lin[23] = 25;
  dv.setUint32(24, 10 & XCF_MAX_DRAW_ORDER, true);
  dv.setUint32(28, 0, true);
  pushChunk(chunks, 'LIN0', lin);

  return finalizeFrame(XCF_MODE_PROGRESSIVE_TILE, chunks);
}

async function encodeLod0WithImageAndTile(
  origin: [number, number],
  tileInfo: { tileId: number; lo: number; hi: number; rawByteLen: number },
): Promise<ArrayBuffer> {
  const encoder = new TextEncoder();
  const strParts: Uint8Array[] = [];
  let strLen = 0;
  const pushStr = (s: string): [number, number] => {
    const b = encoder.encode(s);
    const off = strLen;
    strParts.push(b);
    strLen += b.byteLength;
    return [off, b.byteLength];
  };

  const [lyrOff, lyrLen] = pushStr('0');
  const [imgOff, imgLen] = pushStr('Site_Plan.PNG');

  const chunks: Uint8Array[] = [];
  pushChunk(chunks, 'HEAD', makeHeadChunk(origin));

  const strPool = new Uint8Array(strLen);
  let p = 0;
  for (const part of strParts) {
    strPool.set(part, p);
    p += part.byteLength;
  }
  pushChunk(chunks, 'STR0', strPool);

  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
  const ldv = new DataView(lyr.buffer);
  ldv.setUint32(0, lyrOff, true);
  ldv.setUint32(4, lyrLen, true);
  ldv.setUint16(16, 0, true);
  ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
  pushChunk(chunks, 'LYR0', lyr);

  // VPC0: 3 clip verts for IMG0
  const vpc = new Uint8Array(3 * XCF_VPC0_RECORD_BYTES);
  const vdv = new DataView(vpc.buffer);
  vdv.setFloat32(0, 0, true);
  vdv.setFloat32(4, 0, true);
  vdv.setFloat32(8, 100, true);
  vdv.setFloat32(12, 0, true);
  vdv.setFloat32(16, 50, true);
  vdv.setFloat32(20, 80, true);
  pushChunk(chunks, 'VPC0', vpc);

  // IMG0 (64B)
  const img = new Uint8Array(XCF_IMG0_RECORD_BYTES);
  const idv = new DataView(img.buffer);
  idv.setFloat32(0, 10, true);
  idv.setFloat32(4, 20, true);
  idv.setFloat32(8, 500, true);
  idv.setFloat32(12, 0, true);
  idv.setFloat32(16, 0, true);
  idv.setFloat32(20, 300, true);
  // asset_hash64 = 0x0123456789abcdef
  idv.setUint32(24, 0x89abcdef, true);
  idv.setUint32(28, 0x01234567, true);
  idv.setUint32(32, 0, true); // clip_vert_start
  idv.setUint32(36, 3, true); // clip_vert_count
  const imgFlags = IMG_FLAG_TRANSPARENT | IMG_FLAG_CLIP_INVERTED;
  idv.setUint32(40, ((5 & XCF_MAX_DRAW_ORDER) | (imgFlags << XCF_ORDER_FLAGS_SHIFT)) >>> 0, true);
  idv.setUint32(44, 7, true);
  idv.setUint32(48, imgOff, true);
  idv.setUint32(52, imgLen, true);
  idv.setUint16(56, 1024, true);
  idv.setUint16(58, 768, true);
  idv.setUint16(60, 0, true);
  img[62] = 0; // viewport_id
  img[63] = 200; // alpha
  pushChunk(chunks, 'IMG0', img);

  // TIL0 (48B)
  const til = new Uint8Array(XCF_TIL0_RECORD_BYTES);
  const tdv = new DataView(til.buffer);
  tdv.setFloat32(0, -50, true);
  tdv.setFloat32(4, -50, true);
  tdv.setFloat32(8, 50, true);
  tdv.setFloat32(12, 50, true);
  tdv.setUint32(16, 3, true); // hilbert_code
  tdv.setUint32(20, 1, true); // prim_count
  tdv.setUint32(24, tileInfo.rawByteLen, true);
  tdv.setUint32(28, 1, true); // entity_count
  tdv.setUint32(32, tileInfo.lo, true);
  tdv.setUint32(36, tileInfo.hi, true);
  tdv.setUint16(40, tileInfo.tileId, true);
  til[42] = 1; // grid_x
  til[43] = 2; // grid_y
  til[44] = 2; // grid_order
  til[45] = 0; // flags
  pushChunk(chunks, 'TIL0', til);

  const res = await finalizeFrame(XCF_MODE_PROGRESSIVE_LOD0, chunks);
  return res.buffer;
}

async function encodeSearchIndexFrame(
  origin: [number, number],
  runs: Array<{
    text: string;
    bboxRte: [number, number, number, number];
    entityRef: number;
    layerId: number;
    viewportId: number;
    charBoxes: Array<{
      originRte: [number, number];
      advU: [number, number];
      heightV: [number, number];
    }>;
  }>,
): Promise<ArrayBuffer> {
  const encoder = new TextEncoder();
  const strParts: Uint8Array[] = [];
  let strLen = 0;
  const pushStr = (s: string): [number, number] => {
    const b = encoder.encode(s);
    const off = strLen;
    strParts.push(b);
    strLen += b.byteLength;
    return [off, b.byteLength];
  };

  let totalBoxes = 0;
  for (const r of runs) totalBoxes += r.charBoxes.length;

  const srhBuf = new Uint8Array(runs.length * XCF_SRH0_RECORD_BYTES);
  const sdv = new DataView(srhBuf.buffer);
  const chrBuf = new Uint8Array(totalBoxes * XCF_CHR0_RECORD_BYTES);
  const cdv = new DataView(chrBuf.buffer);

  let chrCursor = 0;
  for (let i = 0; i < runs.length; i += 1) {
    const r = runs[i]!;
    const [off, len] = pushStr(r.text);
    const so = i * XCF_SRH0_RECORD_BYTES;
    sdv.setFloat32(so, r.bboxRte[0], true);
    sdv.setFloat32(so + 4, r.bboxRte[1], true);
    sdv.setFloat32(so + 8, r.bboxRte[2], true);
    sdv.setFloat32(so + 12, r.bboxRte[3], true);
    sdv.setUint32(so + 16, off, true);
    sdv.setUint32(so + 20, len, true);
    sdv.setUint32(so + 24, chrCursor, true);
    sdv.setUint32(so + 28, r.charBoxes.length, true);
    sdv.setUint32(so + 32, r.entityRef >>> 0, true);
    sdv.setUint16(so + 36, r.layerId, true);
    srhBuf[so + 38] = r.viewportId;
    srhBuf[so + 39] = 0;

    for (const cb of r.charBoxes) {
      const co = chrCursor * XCF_CHR0_RECORD_BYTES;
      cdv.setFloat32(co, cb.originRte[0], true);
      cdv.setFloat32(co + 4, cb.originRte[1], true);
      cdv.setFloat32(co + 8, cb.advU[0], true);
      cdv.setFloat32(co + 12, cb.advU[1], true);
      cdv.setFloat32(co + 16, cb.heightV[0], true);
      cdv.setFloat32(co + 20, cb.heightV[1], true);
      chrCursor += 1;
    }
  }

  const strPool = new Uint8Array(strLen);
  let p = 0;
  for (const part of strParts) {
    strPool.set(part, p);
    p += part.byteLength;
  }

  const chunks: Uint8Array[] = [];
  pushChunk(chunks, 'HEAD', makeHeadChunk(origin));
  if (strPool.byteLength > 0) pushChunk(chunks, 'STR0', strPool);
  if (srhBuf.byteLength > 0) pushChunk(chunks, 'SRH0', srhBuf);
  if (chrBuf.byteLength > 0) pushChunk(chunks, 'CHR0', chrBuf);

  const res = await finalizeFrame(XCF_MODE_SEARCH_INDEX, chunks);
  return res.buffer;
}

describe('M2d xcad-wasm-worker progressive tiles, IMG0, and 1:1 scalar search', () => {
  it('parses TIL0 and IMG0 chunks and enforces strict bit-identical origin_f64 + checksum_xxh3 tile lock', async () => {
    const origin: [number, number] = [500000.25, 4200000.5];
    const goodTile = await encodeTileFrame(origin, 42);
    const lod0Buf = await encodeLod0WithImageAndTile(origin, {
      tileId: 3,
      lo: goodTile.lo,
      hi: goodTile.hi,
      rawByteLen: goodTile.rawByteLen,
    });

    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const sceneKey = makeSceneKey('doc-1', 'lay-0');
    const lod0 = await bridge.mountScene(sceneKey, lod0Buf);

    expect(lod0.mode).toBe(XCF_MODE_PROGRESSIVE_LOD0);
    expect(lod0.tiles.length).toBe(1);
    expect(lod0.tiles[0]).toMatchObject({
      tileId: 3,
      hilbertCode: 3,
      gridX: 1,
      gridY: 2,
      gridOrder: 2,
      etagXxh3Hex: goodTile.checksumHex,
    });
    expect(lod0.images.length).toBe(1);
    expect(lod0.images[0]).toMatchObject({
      name: 'Site_Plan.PNG',
      assetHash64Hex: '0123456789abcdef',
      clipVertStart: 0,
      clipVertCount: 3,
      drawOrder: 5,
      alpha: 200,
      flags: IMG_FLAG_TRANSPARENT | IMG_FLAG_CLIP_INVERTED,
    });

    // Valid tile mounts cleanly
    const mountedTile = await bridge.mountTile(sceneKey, 3, goodTile.buffer.slice(0));
    expect(mountedTile.mode).toBe(XCF_MODE_PROGRESSIVE_TILE);
    expect(mountedTile.counts.lines).toBe(1);
    expect(mountedTile.checksumXxh3Hex).toBe(goodTile.checksumHex);

    // 1. Checksum mismatch must be rejected deterministically
    const wrongChecksumTile = await encodeTileFrame(origin, 99);
    await expect(
      bridge.mountTile(sceneKey, 3, wrongChecksumTile.buffer),
    ).rejects.toThrow(/checksum_xxh3/i);

    // 2. origin_f64 mismatch (even tiny drift) must be rejected deterministically
    const driftedTile = await encodeTileFrame([500000.250001, 4200000.5], 42);
    await expect(
      bridge.mountTile(sceneKey, 3, driftedTile.buffer, driftedTile.checksumHex),
    ).rejects.toThrow(/origin_f64/i);

    // 3. Bit-level -0.0 vs +0.0 origin difference must also be rejected
    const zeroSceneKey = makeSceneKey('doc-zero', 'lay-0');
    const posZeroTile = await encodeTileFrame([0.0, 0.0], 10);
    const posZeroLod0 = await encodeLod0WithImageAndTile([0.0, 0.0], {
      tileId: 0,
      lo: posZeroTile.lo,
      hi: posZeroTile.hi,
      rawByteLen: posZeroTile.rawByteLen,
    });
    await bridge.mountScene(zeroSceneKey, posZeroLod0);
    const negZeroTile = await encodeTileFrame([-0.0, 0.0], 10);
    await expect(
      bridge.mountTile(zeroSceneKey, 0, negZeroTile.buffer, negZeroTile.checksumHex),
    ).rejects.toThrow(/origin_f64/i);

    expect(bridge.getCachedSceneKeys().sort()).toEqual([sceneKey, zeroSceneKey].sort());
    bridge.evictScene(sceneKey);
    expect(bridge.getCachedSceneKeys()).toEqual([zeroSceneKey]);

    bridge.dispose();
    expect(bridge.isDisposed()).toBe(true);
  });

  it('maintains 1:1 Unicode scalar alignment for expanding lowercase (U+0130) and surrogate pairs', async () => {
    // 'İ' (U+0130) expands to 'i\u0307' in JS toLowerCase(); '𠀀' (U+20000) is a 2-unit surrogate pair.
    const text = 'Aİ𠀀平面图Plan';
    const scalars = Array.from(text);
    expect(scalars.length).toBe(10);
    expect(Array.from(simpleCaseFoldString(text)).length).toBe(scalars.length);

    const charBoxes = scalars.map((_, idx) => ({
      originRte: [idx * 10, idx * 2] as [number, number],
      advU: [8, 1] as [number, number],
      heightV: [-1, 12] as [number, number],
    }));

    const searchBuf = await encodeSearchIndexFrame([0, 0], [
      {
        text,
        bboxRte: [0, 0, 100, 30],
        entityRef: (1 << 24) | 42,
        layerId: 7,
        viewportId: 2,
        charBoxes,
      },
    ]);

    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const sceneKey = makeSceneKey('doc-search', 'lay-0');
    const summary = await bridge.mountSearchIndex(sceneKey, searchBuf);
    expect(summary).toEqual({ runCount: 1, charBoxCount: 10, totalChars: 10 });

    const hits = await bridge.searchText(sceneKey, '平面图plan', { caseSensitive: false });
    expect(hits.length).toBe(1);
    const hit = hits[0]!;
    expect(hit.runIndex).toBe(0);
    expect(hit.matchStartChar).toBe(3);
    expect(hit.matchCharCount).toBe(7);
    expect(hit.viewportId).toBe(2);
    expect(hit.layerId).toBe(7);
    expect(hit.entityRef).toBe((1 << 24) | 42);
    expect(hit.charBoxes.length).toBe(7);
    expect(hit.charBoxes[0]!.originRte).toEqual([30, 6]);
    expect(hit.charBoxes[6]!.originRte).toEqual([90, 18]);

    // Case-sensitive search must respect case
    const csMiss = await bridge.searchText(sceneKey, '平面图plan', { caseSensitive: true });
    expect(csMiss.length).toBe(0);
    const csHit = await bridge.searchText(sceneKey, '平面图Plan', { caseSensitive: true });
    expect(csHit.length).toBe(1);
    expect(csHit[0]!.matchStartChar).toBe(3);

    bridge.dispose();
  });

  it('P-10 property test (256 cases): 1:1 scalar case-folded CHR0 alignment with zero drift', async () => {
    const alphabet = [
      'A',
      'b',
      'Z',
      'İ',
      'ß',
      'Σ',
      '轴',
      '墙',
      '柱',
      '𠀀',
      '🚀',
      '1',
      '-',
      ' ',
    ];
    const tokenArb = fc
      .array(fc.constantFrom(...alphabet), { minLength: 1, maxLength: 8 })
      .map((arr) => arr.join(''));

    await fc.assert(
      fc.asyncProperty(
        tokenArb,
        tokenArb,
        tokenArb,
        fc.double({ min: -Math.PI, max: Math.PI, noNaN: true }),
        fc.double({ min: -0.4, max: 0.4, noNaN: true }),
        async (prefix, needle, suffix, angle, oblique) => {
          const full = `${prefix}${needle}${suffix}`;
          const scalars = Array.from(full);
          const prefixScalars = Array.from(prefix).length;
          const needleScalars = Array.from(needle).length;
          const cosA = Math.cos(angle);
          const sinA = Math.sin(angle);
          const advU: [number, number] = [Math.fround(cosA * 10), Math.fround(sinA * 10)];
          const heightV: [number, number] = [
            Math.fround((-sinA + cosA * Math.tan(oblique)) * 12),
            Math.fround((cosA + sinA * Math.tan(oblique)) * 12),
          ];

          const charBoxes = scalars.map((_, idx) => ({
            originRte: [Math.fround(idx * advU[0]), Math.fround(idx * advU[1])] as [number, number],
            advU,
            heightV,
          }));

          const buf = await encodeSearchIndexFrame([0, 0], [
            {
              text: full,
              bboxRte: [0, 0, 100, 100],
              entityRef: ENTITY_REF_NONE,
              layerId: 0,
              viewportId: 0,
              charBoxes,
            },
          ]);

          const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
          await bridge.mountSearchIndex('p10:0', buf);
          const query = simpleCaseFoldString(needle);
          const hits = await bridge.searchText('p10:0', query, { caseSensitive: false });
          expect(hits.length).toBeGreaterThanOrEqual(1);
          const matchedAtPrefix = hits.find(
            (h) => h.matchStartChar === prefixScalars && h.matchCharCount === needleScalars,
          );
          expect(matchedAtPrefix).toBeDefined();
          expect(matchedAtPrefix!.charBoxes.length).toBe(needleScalars);
          for (let k = 0; k < needleScalars; k += 1) {
            expect(matchedAtPrefix!.charBoxes[k]!.originRte).toEqual(
              charBoxes[prefixScalars + k]!.originRte,
            );
          }
          bridge.dispose();
        },
      ),
      { numRuns: 256 },
    );
  });

  it('meets P95 < 16 ms performance gate on 1,000,000-character search index', async () => {
    // 10,000 runs x 100 chars = 1,000,000 chars total
    const runCount = 10_000;
    const baseText = '轴网编号A-01建筑结构平面布置图标准层剪力墙配筋详图尺寸标注说明文字'.padEnd(96, 'X');
    const targetText = '轴网编号A-01建筑结构平面布置图目标检索词TARGET_KEY_999标准层说明文字'.padEnd(96, 'Y');
    const runs: Array<{
      text: string;
      bboxRte: [number, number, number, number];
      entityRef: number;
      layerId: number;
      viewportId: number;
      charBoxes: Array<{
        originRte: [number, number];
        advU: [number, number];
        heightV: [number, number];
      }>;
    }> = new Array(runCount);

    const sharedBoxesBase = Array.from(baseText).map((_, idx) => ({
      originRte: [idx * 2, 0] as [number, number],
      advU: [2, 0] as [number, number],
      heightV: [0, 3] as [number, number],
    }));
    const sharedBoxesTarget = Array.from(targetText).map((_, idx) => ({
      originRte: [idx * 2, 10] as [number, number],
      advU: [2, 0] as [number, number],
      heightV: [0, 3] as [number, number],
    }));

    // Ensure total >= 1,000,000 chars (10,000 x 100)
    const base100 = baseText.padEnd(100, '0');
    const target100 = targetText.padEnd(100, '1');
    while (sharedBoxesBase.length < 100) {
      sharedBoxesBase.push({ originRte: [0, 0], advU: [2, 0], heightV: [0, 3] });
    }
    while (sharedBoxesTarget.length < 100) {
      sharedBoxesTarget.push({ originRte: [0, 10], advU: [2, 0], heightV: [0, 3] });
    }

    for (let i = 0; i < runCount; i += 1) {
      const isHit = i % 2000 === 1234;
      runs[i] = {
        text: isHit ? target100 : base100,
        bboxRte: [0, i, 200, i + 3],
        entityRef: i,
        layerId: 0,
        viewportId: 0,
        charBoxes: isHit ? sharedBoxesTarget : sharedBoxesBase,
      };
    }

    const searchBuf = await encodeSearchIndexFrame([0, 0], runs);
    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const summary = await bridge.mountSearchIndex('perf:0', searchBuf);
    expect(summary.totalChars).toBe(1_000_000);

    // Warmup
    const warm = await bridge.searchText('perf:0', 'target_key_999', { caseSensitive: false });
    expect(warm.length).toBe(5);

    const samples: number[] = [];
    for (let iter = 0; iter < 20; iter += 1) {
      const t0 = performance.now();
      const res = await bridge.searchText('perf:0', 'target_key_999', { caseSensitive: false });
      const dt = performance.now() - t0;
      expect(res.length).toBe(5);
      samples.push(dt);
    }
    samples.sort((a, b) => a - b);
    const p95 = samples[Math.floor(samples.length * 0.95)]!;
    expect(p95).toBeLessThan(16);

    bridge.dispose();
  });

  it('keeps validateAndIndexXcf backward compatible on Compact(0) frames', async () => {
    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', makeHeadChunk([10, 20]));
    const frame = await finalizeFrame(XCF_MODE_COMPACT, chunks);
    const indexed = await validateAndIndexXcf(frame.buffer);
    expect(indexed.mode).toBe(XCF_MODE_COMPACT);
    expect(indexed.checksumXxh3Hex).toBe(frame.checksumHex);
    expect(indexed.tiles).toEqual([]);
    expect(indexed.images).toEqual([]);
  });

  it('finds overlapping search occurrences ("AAAA"/"AA"), folds CAD units, invalidates stale searchIndex on mountScene, and enforces strict TIL0 directory lock', async () => {
    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });

    // 1. Overlapping matches ("AAAA" for "AA" -> offsets 0, 1, 2) + CAD unit simple case folding.
    const overlapBoxes = Array.from('AAAA').map((_, idx) => ({
      originRte: [idx * 5, 0] as [number, number],
      advU: [5, 0] as [number, number],
      heightV: [0, 10] as [number, number],
    }));
    const cadUnits = '10\u00b5m 5\u2126 300\u212a 2\u212b \u1e9e \u03d1\u03d5\u03d6\u03f0\u03f1\u03f5';
    const unitBoxes = Array.from(cadUnits).map((_, idx) => ({
      originRte: [idx * 4, 20] as [number, number],
      advU: [4, 0] as [number, number],
      heightV: [0, 8] as [number, number],
    }));
    const searchBuf = await encodeSearchIndexFrame([0, 0], [
      {
        text: 'AAAA',
        bboxRte: [0, 0, 20, 10],
        entityRef: 1,
        layerId: 0,
        viewportId: 0,
        charBoxes: overlapBoxes,
      },
      {
        text: cadUnits,
        bboxRte: [0, 20, 100, 28],
        entityRef: 2,
        layerId: 0,
        viewportId: 0,
        charBoxes: unitBoxes,
      },
    ]);

    const lodChunks: Uint8Array[] = [];
    pushChunk(lodChunks, 'HEAD', makeHeadChunk([0, 0]));
    const lodA = await finalizeFrame(XCF_MODE_COMPACT, lodChunks);
    await bridge.mountScene('rebind:0', lodA.buffer);
    await bridge.mountSearchIndex('rebind:0', searchBuf);
    expect(bridge.hasSearchIndex('rebind:0')).toBe(true);

    const overlapHits = await bridge.searchText('rebind:0', 'AA', { caseSensitive: false });
    expect(overlapHits.map((h) => h.matchStartChar)).toEqual([0, 1, 2]);

    // CAD unit equivalents match 1:1
    expect((await bridge.searchText('rebind:0', '10\u03bcm')).length).toBe(1);
    expect((await bridge.searchText('rebind:0', '5\u03c9')).length).toBe(1);
    expect((await bridge.searchText('rebind:0', '300k')).length).toBe(1);
    expect((await bridge.searchText('rebind:0', '2\u00e5')).length).toBe(1);
    expect((await bridge.searchText('rebind:0', '\u00df')).length).toBe(1);
    expect((await bridge.searchText('rebind:0', '\u03b8\u03c6\u03c0\u03ba\u03c1\u03b5')).length).toBe(1);

    // 2. Reloading mountScene on same sceneKey & same origin_f64 MUST invalidate old searchIndex!
    const lodB = await finalizeFrame(XCF_MODE_COMPACT, [
      (() => {
        const c: Uint8Array[] = [];
        pushChunk(c, 'HEAD', makeHeadChunk([0, 0]));
        return c[0]!;
      })(),
    ]);
    await bridge.mountScene('rebind:0', lodB.buffer);
    expect(bridge.hasSearchIndex('rebind:0')).toBe(false);
    expect(await bridge.searchText('rebind:0', 'AA')).toEqual([]);

    // 3. Strict TIL0 lock: caller-supplied expectedEtagXxh3 cannot bypass missing/mismatched TIL0 entry!
    const rogueTileChunks: Uint8Array[] = [];
    pushChunk(rogueTileChunks, 'HEAD', makeHeadChunk([0, 0]));
    const rogueTile = await finalizeFrame(XCF_MODE_PROGRESSIVE_TILE, rogueTileChunks);
    await expect(
      bridge.mountTile('rebind:0', 99, rogueTile.buffer, rogueTile.checksumHex),
    ).rejects.toThrow(/TIL0/);

    bridge.dispose();
  });
});
