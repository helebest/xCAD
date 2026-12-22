import { deflateSync } from 'node:zlib';
import { describe, expect, it, vi } from 'vitest';
import {
  ENTITY_REF_NONE,
  LAYER_FLAG_VISIBLE,
  LAYOUT_FLAG_ACTIVE,
  RAS0_MIME_PNG,
  SUBFRAME_KIND_LOD0,
  SUBFRAME_KIND_SEARCH_INDEX,
  SUBFRAME_KIND_TILE,
  XCF_CHR0_RECORD_BYTES,
  XCF_HEADER_BYTES,
  XCF_IMG0_RECORD_BYTES,
  XCF_LAY0_RECORD_BYTES,
  XCF_LAYM_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_ARCHIVE,
  XCF_MODE_PROGRESSIVE_LOD0,
  XCF_MODE_PROGRESSIVE_TILE,
  XCF_MODE_SEARCH_INDEX,
  XCF_RAS0_HEADER_BYTES,
  XCF_SRH0_RECORD_BYTES,
  XCF_SUBF_RECORD_BYTES,
  XCF_TIL0_RECORD_BYTES,
  computeXcfRawChecksumParts,
} from 'xcad-wasm-worker';
import { XCadClient, XCadViewer, decodeInlineRasterSlice } from './index.js';

function align8(n: number): number {
  return (n + 7) & ~7;
}

function pushChunk(chunks: Uint8Array[], tag: string, payload: Uint8Array): void {
  const padded = align8(payload.byteLength);
  const b = new Uint8Array(8 + padded);
  for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
  new DataView(b.buffer).setUint32(4, payload.byteLength, true);
  b.set(payload, 8);
  chunks.push(b);
}

function makeHeadChunk(origin: [number, number] = [0, 0]): Uint8Array {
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

function makeLineChunk(p0: [number, number], p1: [number, number], order = 1): Uint8Array {
  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const dv = new DataView(lin.buffer);
  dv.setFloat32(0, p0[0], true);
  dv.setFloat32(4, p0[1], true);
  dv.setFloat32(8, p1[0], true);
  dv.setFloat32(12, p1[1], true);
  lin[16] = 255;
  lin[17] = 255;
  lin[18] = 255;
  lin[19] = 255;
  dv.setUint16(20, 0, true);
  lin[22] = 0;
  lin[23] = 25;
  dv.setUint32(24, order & XCF_MAX_DRAW_ORDER, true);
  dv.setUint32(28, 0, true);
  return lin;
}

async function finalizeFrame(
  mode: number,
  chunks: Uint8Array[],
  compression: 'raw' | 'deflate' = 'raw',
): Promise<{
  bytes: Uint8Array;
  buffer: ArrayBuffer;
  checksumHex: string;
  lo: number;
  hi: number;
  rawChecksumHex: string;
  rawLo: number;
  rawHi: number;
  rawLen: number;
}> {
  const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
  const raw = new Uint8Array(rawLen);
  let off = 0;
  for (const c of chunks) {
    raw.set(c, off);
    off += c.byteLength;
  }

  // Canonical Raw(0) header checksum (recorded in LOD0 TIL0 entries, mirroring xcad-vectorizer).
  const rawHdr = new Uint8Array(XCF_HEADER_BYTES);
  rawHdr[0] = 'X'.charCodeAt(0);
  rawHdr[1] = 'C'.charCodeAt(0);
  rawHdr[2] = 'F'.charCodeAt(0);
  rawHdr[3] = '1'.charCodeAt(0);
  const rawDv = new DataView(rawHdr.buffer);
  rawDv.setUint16(4, 1, true);
  rawDv.setUint16(6, mode & 0x0f, true);
  rawDv.setUint32(8, chunks.length, true);
  rawDv.setUint32(12, rawLen, true);
  const [rawLo, rawHi] = await computeXcfRawChecksumParts(rawHdr, raw);
  const rawChecksumHex = `${(rawHi >>> 0).toString(16).padStart(8, '0')}${(rawLo >>> 0).toString(16).padStart(8, '0')}`;

  const compCode = compression === 'deflate' ? 1 : 0;
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  hdr[0] = 'X'.charCodeAt(0);
  hdr[1] = 'C'.charCodeAt(0);
  hdr[2] = 'F'.charCodeAt(0);
  hdr[3] = '1'.charCodeAt(0);
  const dv = new DataView(hdr.buffer);
  dv.setUint16(4, 1, true);
  dv.setUint16(6, (mode & 0x0f) | (compCode << 4), true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);

  const body = compression === 'deflate' ? new Uint8Array(deflateSync(raw)) : raw;
  const frame = new Uint8Array(XCF_HEADER_BYTES + body.byteLength);
  frame.set(hdr, 0);
  frame.set(body, XCF_HEADER_BYTES);
  const checksumHex = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
  return {
    bytes: frame,
    buffer: frame.buffer,
    checksumHex,
    lo,
    hi,
    rawChecksumHex,
    rawLo,
    rawHi,
    rawLen,
  };
}

async function buildCompactScene(): Promise<ArrayBuffer> {
  const chunks: Uint8Array[] = [];
  pushChunk(chunks, 'HEAD', makeHeadChunk([10, 20]));
  pushChunk(chunks, 'STR0', new TextEncoder().encode('0'));
  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
  const ldv = new DataView(lyr.buffer);
  ldv.setUint32(0, 0, true);
  ldv.setUint32(4, 1, true);
  ldv.setUint16(16, 0, true);
  ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
  pushChunk(chunks, 'LYR0', lyr);
  pushChunk(chunks, 'LIN0', makeLineChunk([0, 0], [40, 0], 1));
  const res = await finalizeFrame(XCF_MODE_COMPACT, chunks, 'deflate');
  return res.buffer;
}

async function buildProgressiveArchiveFixture() {
  const origin: [number, number] = [0, 0];

  // Tile 0 (near origin) and Tile 1 (farther out)
  const tile0Chunks: Uint8Array[] = [];
  pushChunk(tile0Chunks, 'HEAD', makeHeadChunk(origin));
  pushChunk(tile0Chunks, 'LIN0', makeLineChunk([-10, -10], [10, 10], 2));
  const tile0 = await finalizeFrame(XCF_MODE_PROGRESSIVE_TILE, tile0Chunks, 'deflate');

  const tile1Chunks: Uint8Array[] = [];
  pushChunk(tile1Chunks, 'HEAD', makeHeadChunk(origin));
  pushChunk(tile1Chunks, 'LIN0', makeLineChunk([50, 50], [80, 80], 3));
  const tile1 = await finalizeFrame(XCF_MODE_PROGRESSIVE_TILE, tile1Chunks, 'deflate');

  // SearchIndex subframe
  const text = 'BEAM-A01';
  const strBytes = new TextEncoder().encode(text);
  const srh = new Uint8Array(XCF_SRH0_RECORD_BYTES);
  const sdv = new DataView(srh.buffer);
  sdv.setFloat32(0, 0, true);
  sdv.setFloat32(4, 0, true);
  sdv.setFloat32(8, 80, true);
  sdv.setFloat32(12, 10, true);
  sdv.setUint32(16, 0, true);
  sdv.setUint32(20, strBytes.byteLength, true);
  sdv.setUint32(24, 0, true);
  sdv.setUint32(28, text.length, true);
  sdv.setUint32(32, ENTITY_REF_NONE >>> 0, true);
  sdv.setUint16(36, 0, true);
  const chr = new Uint8Array(text.length * XCF_CHR0_RECORD_BYTES);
  const cdv = new DataView(chr.buffer);
  for (let i = 0; i < text.length; i += 1) {
    const o = i * XCF_CHR0_RECORD_BYTES;
    cdv.setFloat32(o, i * 10, true);
    cdv.setFloat32(o + 8, 10, true);
    cdv.setFloat32(o + 20, 10, true);
  }
  const searchChunks: Uint8Array[] = [];
  pushChunk(searchChunks, 'HEAD', makeHeadChunk(origin));
  pushChunk(searchChunks, 'STR0', strBytes);
  pushChunk(searchChunks, 'SRH0', srh);
  pushChunk(searchChunks, 'CHR0', chr);
  const searchFrame = await finalizeFrame(XCF_MODE_SEARCH_INDEX, searchChunks, 'deflate');

  // LOD0 subframe referencing TIL0 entries matching tile0 & tile1
  const lod0Chunks: Uint8Array[] = [];
  pushChunk(lod0Chunks, 'HEAD', makeHeadChunk(origin));
  pushChunk(lod0Chunks, 'STR0', new TextEncoder().encode('0'));
  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
  const ldv = new DataView(lyr.buffer);
  ldv.setUint32(0, 0, true);
  ldv.setUint32(4, 1, true);
  ldv.setUint16(16, 0, true);
  ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
  pushChunk(lod0Chunks, 'LYR0', lyr);
  pushChunk(lod0Chunks, 'LIN0', makeLineChunk([-100, 0], [100, 0], 1));

  const til = new Uint8Array(2 * XCF_TIL0_RECORD_BYTES);
  const tdv = new DataView(til.buffer);
  const writeTil = (
    idx: number,
    tileId: number,
    bbox: [number, number, number, number],
    hilbert: number,
    f: typeof tile0,
  ) => {
    const o = idx * XCF_TIL0_RECORD_BYTES;
    tdv.setFloat32(o, bbox[0], true);
    tdv.setFloat32(o + 4, bbox[1], true);
    tdv.setFloat32(o + 8, bbox[2], true);
    tdv.setFloat32(o + 12, bbox[3], true);
    tdv.setUint32(o + 16, hilbert, true);
    tdv.setUint32(o + 20, 1, true);
    tdv.setUint32(o + 24, f.rawLen, true);
    tdv.setUint32(o + 28, 1, true);
    tdv.setUint32(o + 32, f.rawLo, true);
    tdv.setUint32(o + 36, f.rawHi, true);
    tdv.setUint16(o + 40, tileId, true);
  };
  writeTil(0, 0, [-20, -20, 20, 20], 0, tile0);
  writeTil(1, 1, [40, 40, 90, 90], 1, tile1);
  pushChunk(lod0Chunks, 'TIL0', til);
  const lod0 = await finalizeFrame(XCF_MODE_PROGRESSIVE_LOD0, lod0Chunks, 'deflate');

  // Assemble outer ProgressiveArchive(4) Raw(0) container:
  // [32B header] + [8B SUBF hdr + 4*48B SUBF entries] + [8B BLOB hdr + concatenated subframes + align8 pad]
  const entryCount = 4;
  const subfPayloadLen = entryCount * XCF_SUBF_RECORD_BYTES;
  const subfChunkLen = 8 + align8(subfPayloadLen);
  const blobPayloadStart = XCF_HEADER_BYTES + subfChunkLen + 8;

  const lod0Offset = blobPayloadStart;
  const tile0Offset = lod0Offset + lod0.bytes.byteLength;
  const tile1Offset = tile0Offset + tile0.bytes.byteLength;
  const searchOffset = tile1Offset + tile1.bytes.byteLength;
  const blobPayloadLen =
    lod0.bytes.byteLength +
    tile0.bytes.byteLength +
    tile1.bytes.byteLength +
    searchFrame.bytes.byteLength;
  const blobChunkLen = 8 + align8(blobPayloadLen);
  const totalRawLen = subfChunkLen + blobChunkLen;

  const archive = new Uint8Array(XCF_HEADER_BYTES + totalRawLen);
  const adv = new DataView(archive.buffer);
  archive[0] = 'X'.charCodeAt(0);
  archive[1] = 'C'.charCodeAt(0);
  archive[2] = 'F'.charCodeAt(0);
  archive[3] = '1'.charCodeAt(0);
  adv.setUint16(4, 1, true);
  adv.setUint16(6, XCF_MODE_PROGRESSIVE_ARCHIVE, true);
  adv.setUint32(8, 2, true);
  adv.setUint32(12, totalRawLen, true);

  // SUBF chunk at offset 32
  archive[32] = 'S'.charCodeAt(0);
  archive[33] = 'U'.charCodeAt(0);
  archive[34] = 'B'.charCodeAt(0);
  archive[35] = 'F'.charCodeAt(0);
  adv.setUint32(36, subfPayloadLen, true);

  const subfEntries = [
    {
      offset: lod0Offset,
      frame: lod0,
      bbox: [-100, -100, 100, 100] as [number, number, number, number],
      hilbert: 0,
      tileId: 0,
      kind: SUBFRAME_KIND_LOD0,
    },
    {
      offset: tile0Offset,
      frame: tile0,
      bbox: [-20, -20, 20, 20] as [number, number, number, number],
      hilbert: 0,
      tileId: 0,
      kind: SUBFRAME_KIND_TILE,
    },
    {
      offset: tile1Offset,
      frame: tile1,
      bbox: [40, 40, 90, 90] as [number, number, number, number],
      hilbert: 1,
      tileId: 1,
      kind: SUBFRAME_KIND_TILE,
    },
    {
      offset: searchOffset,
      frame: searchFrame,
      bbox: [-100, -100, 100, 100] as [number, number, number, number],
      hilbert: 0,
      tileId: 0,
      kind: SUBFRAME_KIND_SEARCH_INDEX,
    },
  ];
  subfEntries.forEach((e, i) => {
    const o = 40 + i * XCF_SUBF_RECORD_BYTES;
    adv.setBigUint64(o, BigInt(e.offset), true);
    adv.setUint32(o + 8, e.frame.bytes.byteLength, true);
    adv.setUint32(o + 12, e.frame.rawLen, true);
    adv.setUint32(o + 16, e.frame.lo, true);
    adv.setUint32(o + 20, e.frame.hi, true);
    adv.setFloat32(o + 24, e.bbox[0], true);
    adv.setFloat32(o + 28, e.bbox[1], true);
    adv.setFloat32(o + 32, e.bbox[2], true);
    adv.setFloat32(o + 36, e.bbox[3], true);
    adv.setUint32(o + 40, e.hilbert, true);
    adv.setUint16(o + 44, e.tileId, true);
    archive[o + 46] = e.kind;
    archive[o + 47] = 0;
  });

  // BLOB chunk
  const blobChunkStart = XCF_HEADER_BYTES + subfChunkLen;
  archive[blobChunkStart] = 'B'.charCodeAt(0);
  archive[blobChunkStart + 1] = 'L'.charCodeAt(0);
  archive[blobChunkStart + 2] = 'O'.charCodeAt(0);
  archive[blobChunkStart + 3] = 'B'.charCodeAt(0);
  adv.setUint32(blobChunkStart + 4, blobPayloadLen, true);
  archive.set(lod0.bytes, lod0Offset);
  archive.set(tile0.bytes, tile0Offset);
  archive.set(tile1.bytes, tile1Offset);
  archive.set(searchFrame.bytes, searchOffset);

  const [outerLo, outerHi] = await computeXcfRawChecksumParts(
    archive.subarray(0, XCF_HEADER_BYTES),
    archive.subarray(XCF_HEADER_BYTES),
  );
  adv.setUint32(16, outerLo, true);
  adv.setUint32(20, outerHi, true);

  return {
    archiveBytes: archive,
    archiveBuffer: archive.buffer,
    lod0End: lod0Offset + lod0.bytes.byteLength,
    tile0Offset,
    tile0Len: tile0.bytes.byteLength,
    tile1Offset,
    tile1Len: tile1.bytes.byteLength,
    searchOffset,
    searchLen: searchFrame.bytes.byteLength,
  };
}

function createMockCanvasAndGl() {
  const live = {
    programs: 0,
    vaos: 0,
    buffers: 0,
    fbos: 0,
    renderbuffers: 0,
    textures: 0,
  };
  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    INVALID_INDEX: 0xffffffff,
    MAX_SAMPLES: 0x8d57,
    MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
    MAX_RENDERBUFFER_SIZE: 0x84e8,
    ARRAY_BUFFER: 0x8892,
    UNIFORM_BUFFER: 0x8a11,
    STATIC_DRAW: 0x88e4,
    DYNAMIC_DRAW: 0x88e8,
    FLOAT: 0x1406,
    UNSIGNED_BYTE: 0x1401,
    UNSIGNED_INT: 0x1405,
    FRAMEBUFFER: 0x8d40,
    READ_FRAMEBUFFER: 0x8ca8,
    DRAW_FRAMEBUFFER: 0x8ca9,
    RENDERBUFFER: 0x8d41,
    RGBA8: 0x8058,
    RGBA: 0x1908,
    DEPTH24_STENCIL8: 0x88f0,
    COLOR_ATTACHMENT0: 0x8ce0,
    DEPTH_STENCIL_ATTACHMENT: 0x821a,
    TEXTURE_2D: 0x0de1,
    TEXTURE_2D_ARRAY: 0x8c1a,
    TEXTURE0: 0x84c0,
    UNPACK_ALIGNMENT: 0x0cf5,
    UNPACK_FLIP_Y_WEBGL: 0x9240,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    NEAREST: 0x2600,
    CLAMP_TO_EDGE: 0x812f,
    R8: 0x8229,
    RED: 0x1903,
    SCISSOR_TEST: 0x0c11,
    STENCIL_TEST: 0x0b90,
    DEPTH_TEST: 0x0b71,
    BLEND: 0x0be2,
    LEQUAL: 0x0203,
    ALWAYS: 0x0207,
    EQUAL: 0x0202,
    KEEP: 0x1e00,
    INVERT: 0x150a,
    SRC_ALPHA: 0x0302,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    ONE: 1,
    POINTS: 0x0000,
    LINES: 0x0001,
    TRIANGLES: 0x0004,
    TRIANGLE_FAN: 0x0006,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    STENCIL_BUFFER_BIT: 0x0400,
    getParameter(p: number) {
      if (p === 0x8d57) return 4;
      if (p === 0x88ff) return 256;
      if (p === 0x84e8) return 4096;
      return 0;
    },
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => {
      live.programs += 1;
      return {};
    },
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {
      live.programs -= 1;
    },
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    getUniformLocation: () => ({}),
    createBuffer: () => {
      live.buffers += 1;
      return {};
    },
    deleteBuffer: () => {
      live.buffers -= 1;
    },
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {},
    bufferSubData: () => {},
    createVertexArray: () => {
      live.vaos += 1;
      return {};
    },
    deleteVertexArray: () => {
      live.vaos -= 1;
    },
    bindVertexArray: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    createFramebuffer: () => {
      live.fbos += 1;
      return {};
    },
    deleteFramebuffer: () => {
      live.fbos -= 1;
    },
    bindFramebuffer: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    createRenderbuffer: () => {
      live.renderbuffers += 1;
      return {};
    },
    deleteRenderbuffer: () => {
      live.renderbuffers -= 1;
    },
    bindRenderbuffer: () => {},
    renderbufferStorageMultisample: () => {},
    renderbufferStorage: () => {},
    createTexture: () => {
      live.textures += 1;
      return {};
    },
    deleteTexture: () => {
      live.textures -= 1;
    },
    activeTexture: () => {},
    bindTexture: () => {},
    pixelStorei: () => {},
    texParameteri: () => {},
    texImage2D: () => {},
    texSubImage2D: () => {},
    texImage3D: () => {},
    texSubImage3D: () => {},
    readPixels: () => {},
    viewport: () => {},
    scissor: () => {},
    enable: () => {},
    disable: () => {},
    colorMask: () => {},
    depthMask: () => {},
    depthFunc: () => {},
    stencilMask: () => {},
    stencilFunc: () => {},
    stencilOp: () => {},
    blendFunc: () => {},
    blendFuncSeparate: () => {},
    clearColor: () => {},
    clearDepth: () => {},
    clearStencil: () => {},
    clear: () => {},
    useProgram: () => {},
    uniform1i: () => {},
    uniform1ui: () => {},
    uniform1f: () => {},
    uniform2f: () => {},
    uniform3f: () => {},
    uniform4f: () => {},
    uniform4fv: () => {},
    uniformMatrix3fv: () => {},
    uniformMatrix4fv: () => {},
    drawArrays: () => {},
    drawArraysInstanced: () => {},
    blitFramebuffer: () => {},
    invalidateFramebuffer: () => {},
    checkFramebufferStatus: () => 0x8cd5,
    isContextLost: () => false,
    getExtension: () => null,
  } as unknown as WebGL2RenderingContext;

  const canvas = {
    width: 800,
    height: 600,
    clientWidth: 800,
    clientHeight: 600,
    getContext: (id: string) => (id === 'webgl2' ? gl : null),
    getBoundingClientRect: () => ({
      left: 0,
      top: 0,
      width: 800,
      height: 600,
      right: 800,
      bottom: 600,
    }),
    addEventListener: () => {},
    removeEventListener: () => {},
    setPointerCapture: () => {},
    releasePointerCapture: () => {},
  } as unknown as HTMLCanvasElement;

  return { canvas, gl, live };
}

async function waitUntil(pred: () => boolean, timeoutMs = 2000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!pred() && Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, 10));
  }
  expect(pred()).toBe(true);
}

describe('XCadViewer.loadStandaloneXcf (Compact / ProgressiveArchive / Range 206 / Stream 200)', () => {
  it('loads Compact ArrayBuffer with two-phase non-blocking paint and background SnapPack hydration (0 HTTP requests)', async () => {
    const fetchSpy = vi.fn();
    const { canvas, live } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });

    const compactBuf = await buildCompactScene();
    const summary = await viewer.loadStandaloneXcf(compactBuf, {
      fetchImpl: fetchSpy as unknown as typeof fetch,
    });

    expect(summary.mode).toBe(XCF_MODE_COMPACT);
    expect(summary.counts.lines).toBe(1);
    expect(fetchSpy).not.toHaveBeenCalled();

    // Wait for Phase-B background SnapPack hydration
    await viewer.waitForBackgroundHydration();
    expect(viewer.getActiveSnapSlotCount()).toBe(1);
    const snap = viewer.querySnapAtWorld(10, 20, { radiusWorld: 5 });
    expect(snap).not.toBeNull();
    expect(snap!.kind).toBe('endpoint');

    viewer.dispose();
    expect(viewer.getAllocatedResourceCount()).toBe(0);
    expect(live).toEqual({
      programs: 0,
      vaos: 0,
      buffers: 0,
      fbos: 0,
      renderbuffers: 0,
      textures: 0,
    });
  });

  it('loads ProgressiveArchive ArrayBuffer: mounts LOD0 immediately, streams tiles from memory, and searches SearchIndex', async () => {
    const fixture = await buildProgressiveArchiveFixture();
    const { canvas } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });

    const summary = await viewer.loadStandaloneXcf(fixture.archiveBuffer);
    expect(summary.mode).toBe(XCF_MODE_PROGRESSIVE_LOD0);
    expect(summary.tiles?.length).toBe(2);

    // Wait for TileStreamer to mount both visible tiles from in-memory archive
    await waitUntil(() => (viewer.getTileProgress()?.mountedTiles ?? 0) === 2);

    // SearchIndex sub-frame works via viewer.searchText()
    const hits = await viewer.searchText('beam-a01');
    expect(hits).toHaveLength(1);
    expect(hits[0]!.text).toBe('BEAM-A01');

    viewer.dispose();
    expect(viewer.getAllocatedResourceCount()).toBe(0);
  });

  it('loads ProgressiveArchive URL via HTTP 206 Range: probes prefix, fetches tiles on demand, and lazily Range-fetches SearchIndex', async () => {
    const fixture = await buildProgressiveArchiveFixture();
    const full = fixture.archiveBytes;
    const requestedRanges: string[] = [];
    const seenAuthHeaders: Array<string | null> = [];

    const mockFetch: typeof fetch = async (_input, init) => {
      const hdrs = new Headers(init?.headers);
      seenAuthHeaders.push(hdrs.get('X-Host-Token'));
      const range = hdrs.get('Range');
      expect(range).toBeTruthy();
      requestedRanges.push(range!);
      const match = /^bytes=(\d+)-(\d+)$/.exec(range!);
      expect(match).not.toBeNull();
      const start = Number(match![1]);
      const end = Math.min(full.byteLength - 1, Number(match![2]));
      const slice = full.slice(start, end + 1);
      return new Response(slice, {
        status: 206,
        headers: {
          'Content-Range': `bytes ${start}-${end}/${full.byteLength}`,
          'Accept-Ranges': 'bytes',
        },
      });
    };

    const { canvas } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });

    const summary = await viewer.loadStandaloneXcf('https://oss.example.local/floor1.xcf', {
      headers: { 'X-Host-Token': 'secret-123' },
      fetchImpl: mockFetch,
    });
    expect(summary.mode).toBe(XCF_MODE_PROGRESSIVE_LOD0);
    expect(requestedRanges[0]).toBe('bytes=0-65535');

    // Wait for visible tiles to be fetched via Range requests
    await waitUntil(() => (viewer.getTileProgress()?.mountedTiles ?? 0) === 2);

    // SearchIndex Range must NOT have been fetched yet before searchText() is called!
    const searchRangeHeader = `bytes=${fixture.searchOffset}-${fixture.searchOffset + fixture.searchLen - 1}`;
    expect(requestedRanges).not.toContain(searchRangeHeader);

    // Calling searchText() lazily Range-fetches the SearchIndex sub-frame
    const hits = await viewer.searchText('BEAM-A01');
    expect(hits).toHaveLength(1);
    expect(requestedRanges).toContain(searchRangeHeader);

    // Every single Range request forwarded custom host headers
    expect(seenAuthHeaders.every((v) => v === 'secret-123')).toBe(true);

    viewer.dispose();
    expect(viewer.getAllocatedResourceCount()).toBe(0);
  });

  it('loads ProgressiveArchive URL via HTTP 200 ReadableStream: paints LOD0 immediately before remaining tiles finish downloading', async () => {
    const fixture = await buildProgressiveArchiveFixture();
    const full = fixture.archiveBytes;
    let releaseTail!: () => void;
    const tailGate = new Promise<void>((resolve) => {
      releaseTail = resolve;
    });

    const stream = new ReadableStream<Uint8Array>({
      async start(controller) {
        // Chunk 1: only header + SUBF + LOD0!
        controller.enqueue(full.slice(0, fixture.lod0End));
        // Hold Chunk 2 (Tile 0 + Tile 1 + SearchIndex) until after loadStandaloneXcf resolves!
        await tailGate;
        controller.enqueue(full.slice(fixture.lod0End));
        controller.close();
      },
    });

    const mockFetch: typeof fetch = async () =>
      new Response(stream, {
        status: 200,
        headers: { 'Content-Type': 'application/octet-stream' },
      });

    const { canvas } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });

    // MUST resolve immediately once Chunk 1 (LOD0) arrives, WITHOUT waiting for tailGate!
    const summary = await viewer.loadStandaloneXcf('https://cdn.example.local/floor1.xcf', {
      fetchImpl: mockFetch,
    });
    expect(summary.mode).toBe(XCF_MODE_PROGRESSIVE_LOD0);
    expect(viewer.getTileProgress()?.mountedTiles).toBe(0);

    // Release Chunk 2 -> background stream hydrates tiles and search index!
    releaseTail();
    await waitUntil(() => (viewer.getTileProgress()?.mountedTiles ?? 0) === 2);

    const hits = await viewer.searchText('BEAM-A01');
    expect(hits).toHaveLength(1);

    viewer.dispose();
    expect(viewer.getAllocatedResourceCount()).toBe(0);
  });

  it('decodes Compact inline RAS0 bitmaps (createImageBitmap + Image fallback) and inline SRH0/CHR0 with 0 HTTP requests', async () => {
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
    const [layOff, layLen] = pushStr('Model');
    const [layGlobalOff, layGlobalLen] = pushStr('*Model_Space');
    const [imgNameOff, imgNameLen] = pushStr('stamp.png');
    const searchText = 'STAMP-REF-42';
    const [srhOff, srhLen] = pushStr(searchText);

    const strPool = new Uint8Array(strLen);
    let sp = 0;
    for (const part of strParts) {
      strPool.set(part, sp);
      sp += part.byteLength;
    }

    const lay0 = new Uint8Array(XCF_LAY0_RECORD_BYTES);
    const layDv = new DataView(lay0.buffer);
    layDv.setUint32(32, layOff, true);
    layDv.setUint32(36, layLen, true);
    layDv.setUint32(40, 1, true);
    layDv.setUint16(44, 0, true);
    lay0[47] = LAYOUT_FLAG_ACTIVE;

    const laym = new Uint8Array(XCF_LAYM_RECORD_BYTES);
    const laymDv = new DataView(laym.buffer);
    laymDv.setBigUint64(0, 0x1fn, true);
    laymDv.setUint32(8, layGlobalOff, true);
    laymDv.setUint32(12, layGlobalLen, true);

    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const lyrDv = new DataView(lyr.buffer);
    lyrDv.setUint32(0, lyrOff, true);
    lyrDv.setUint32(4, lyrLen, true);
    lyrDv.setUint16(16, 0, true);
    lyrDv.setUint16(18, LAYER_FLAG_VISIBLE, true);

    const img0 = new Uint8Array(XCF_IMG0_RECORD_BYTES);
    const imgDv = new DataView(img0.buffer);
    imgDv.setFloat32(0, 0, true);
    imgDv.setFloat32(4, 0, true);
    imgDv.setFloat32(8, 50, true);
    imgDv.setFloat32(20, 50, true);
    imgDv.setUint32(24, 0x89abcdef, true);
    imgDv.setUint32(28, 0x01234567, true);
    imgDv.setUint32(40, 2 & XCF_MAX_DRAW_ORDER, true);
    imgDv.setUint32(48, imgNameOff, true);
    imgDv.setUint32(52, imgNameLen, true);
    imgDv.setUint16(56, 32, true);
    imgDv.setUint16(58, 32, true);
    img0[63] = 255;

    const pngStub = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    const ras0 = new Uint8Array(align8(XCF_RAS0_HEADER_BYTES + pngStub.byteLength));
    const rasDv = new DataView(ras0.buffer);
    rasDv.setUint32(0, 0x89abcdef, true);
    rasDv.setUint32(4, 0x01234567, true);
    rasDv.setUint32(8, pngStub.byteLength, true);
    ras0[12] = RAS0_MIME_PNG;
    ras0.set(pngStub, XCF_RAS0_HEADER_BYTES);

    const srh = new Uint8Array(XCF_SRH0_RECORD_BYTES);
    const srhDv = new DataView(srh.buffer);
    srhDv.setFloat32(0, 0, true);
    srhDv.setFloat32(4, 0, true);
    srhDv.setFloat32(8, 120, true);
    srhDv.setFloat32(12, 10, true);
    srhDv.setUint32(16, srhOff, true);
    srhDv.setUint32(20, srhLen, true);
    srhDv.setUint32(24, 0, true);
    srhDv.setUint32(28, searchText.length, true);
    srhDv.setUint32(32, ENTITY_REF_NONE >>> 0, true);
    const chr = new Uint8Array(searchText.length * XCF_CHR0_RECORD_BYTES);
    const chrDv = new DataView(chr.buffer);
    for (let i = 0; i < searchText.length; i += 1) {
      const o = i * XCF_CHR0_RECORD_BYTES;
      chrDv.setFloat32(o, i * 10, true);
      chrDv.setFloat32(o + 8, 10, true);
      chrDv.setFloat32(o + 20, 10, true);
    }

    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', makeHeadChunk([0, 0]));
    pushChunk(chunks, 'STR0', strPool);
    pushChunk(chunks, 'LAY0', lay0);
    pushChunk(chunks, 'LAYM', laym);
    pushChunk(chunks, 'LYR0', lyr);
    pushChunk(chunks, 'LIN0', makeLineChunk([0, 0], [100, 0], 1));
    pushChunk(chunks, 'IMG0', img0);
    pushChunk(chunks, 'RAS0', ras0);
    pushChunk(chunks, 'SRH0', srh);
    pushChunk(chunks, 'CHR0', chr);
    const compact = await finalizeFrame(XCF_MODE_COMPACT, chunks, 'deflate');

    let bitmapClosed = false;
    const origCreateImageBitmap = globalThis.createImageBitmap;
    const createBitmapSpy = vi.fn(async () => ({
      width: 32,
      height: 32,
      close: () => {
        bitmapClosed = true;
      },
    }));
    (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap = createBitmapSpy;

    const fetchSpy = vi.fn();
    const { canvas, live } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });
    try {
      const summary = await viewer.loadStandaloneXcf(compact.buffer, {
        fetchImpl: fetchSpy as unknown as typeof fetch,
      });
      expect(summary.layouts[0]).toMatchObject({
        name: 'Model',
        globalName: '*Model_Space',
        handleHex: '1F',
        isActive: true,
      });

      await viewer.waitForBackgroundHydration();

      expect(fetchSpy).not.toHaveBeenCalled();
      expect(createBitmapSpy).toHaveBeenCalledTimes(1);
      expect(bitmapClosed).toBe(true);
      const resident = viewer.getRenderer().getOrCreateScene(viewer.getActiveSceneKey());
      expect(resident.imageTextures.has('0123456789abcdef')).toBe(true);

      const hits = await viewer.searchText('stamp-ref-42');
      expect(hits).toHaveLength(1);
      expect(hits[0]!.text).toBe('STAMP-REF-42');

      // Test Image fallback when createImageBitmap is unavailable
      (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap = undefined;
      const origImage = (globalThis as unknown as { Image?: unknown }).Image;
      const origCreateUrl = URL.createObjectURL;
      const origRevokeUrl = URL.revokeObjectURL;
      const revoked: string[] = [];
      (URL as unknown as { createObjectURL: () => string }).createObjectURL = () => 'blob:mock-ras0';
      (URL as unknown as { revokeObjectURL: (u: string) => void }).revokeObjectURL = (u: string) => {
        revoked.push(u);
      };
      class MockImage {
        naturalWidth = 16;
        naturalHeight = 16;
        width = 16;
        height = 16;
        onload: (() => void) | null = null;
        onerror: (() => void) | null = null;
        set src(_v: string) {
          queueMicrotask(() => this.onload?.());
        }
      }
      (globalThis as unknown as { Image: unknown }).Image = MockImage;
      try {
        const decoded = await decodeInlineRasterSlice({
          assetHashHex: '0123456789abcdef',
          mimeType: 'image/png',
          mimeKind: RAS0_MIME_PNG,
          flags: 0,
          byteOffset: 0,
          byteLength: pngStub.byteLength,
          bytes: pngStub,
        });
        expect(decoded).not.toBeNull();
        expect((decoded!.source as { width: number }).width).toBe(16);
        expect(revoked).toEqual(['blob:mock-ras0']);
      } finally {
        (globalThis as unknown as { Image?: unknown }).Image = origImage;
        URL.createObjectURL = origCreateUrl;
        URL.revokeObjectURL = origRevokeUrl;
      }
    } finally {
      (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap =
        origCreateImageBitmap;
      viewer.dispose();
    }

    expect(viewer.getAllocatedResourceCount()).toBe(0);
    expect(live).toEqual({
      programs: 0,
      vaos: 0,
      buffers: 0,
      fbos: 0,
      renderbuffers: 0,
      textures: 0,
    });
  });

  it('cancels open HTTP 200 ReadableStream cleanly on dispose() and respects defaultViewport=false', async () => {
    const fixture = await buildProgressiveArchiveFixture();
    const full = fixture.archiveBytes;
    let streamCancelled = false;

    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(full.slice(0, fixture.lod0End));
      },
      cancel() {
        streamCancelled = true;
      },
    });

    const { canvas, live } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });

    await viewer.loadStandaloneXcf('https://cdn.example.local/streaming.xcf', {
      fetchImpl: async () => new Response(stream, { status: 200 }),
    });

    // Pan/zoom camera and reload with defaultViewport: false -> camera preserved
    viewer.getCamera().centerX = 42;
    viewer.getCamera().centerY = -17;
    const compactBuf = await buildCompactScene();
    await viewer.loadStandaloneXcf(compactBuf, { defaultViewport: false });
    expect(streamCancelled).toBe(true);
    expect(viewer.getCamera().centerX).toBe(42);
    expect(viewer.getCamera().centerY).toBe(-17);

    viewer.dispose();
    expect(viewer.getAllocatedResourceCount()).toBe(0);
    expect(live).toEqual({
      programs: 0,
      vaos: 0,
      buffers: 0,
      fbos: 0,
      renderbuffers: 0,
      textures: 0,
    });
  });

  it('loads hosted Stage-2 companion rasters when IMG0 has unbound hash (asset_hash64 == 0) mapped via rasterBindings', async () => {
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
    const [imgNameOff, imgNameLen] = pushStr('companion.png');
    const strPool = new Uint8Array(strLen);
    let sp = 0;
    for (const part of strParts) {
      strPool.set(part, sp);
      sp += part.byteLength;
    }

    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const lyrDv = new DataView(lyr.buffer);
    lyrDv.setUint32(0, lyrOff, true);
    lyrDv.setUint32(4, lyrLen, true);
    lyrDv.setUint16(16, 0, true);
    lyrDv.setUint16(18, LAYER_FLAG_VISIBLE, true);

    // Unbound IMG0 (asset_hash64 == 0) resolved via hosted options.rasterBindings
    const img0 = new Uint8Array(XCF_IMG0_RECORD_BYTES);
    const imgDv = new DataView(img0.buffer);
    imgDv.setFloat32(0, 0, true);
    imgDv.setFloat32(4, 0, true);
    imgDv.setFloat32(8, 50, true);
    imgDv.setFloat32(20, 50, true);
    imgDv.setUint32(24, 0, true);
    imgDv.setUint32(28, 0, true);
    imgDv.setUint32(40, 2 & XCF_MAX_DRAW_ORDER, true);
    imgDv.setUint32(48, imgNameOff, true);
    imgDv.setUint32(52, imgNameLen, true);
    imgDv.setUint16(56, 16, true);
    imgDv.setUint16(58, 16, true);
    img0[63] = 255;

    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', makeHeadChunk([0, 0]));
    pushChunk(chunks, 'STR0', strPool);
    pushChunk(chunks, 'LYR0', lyr);
    pushChunk(chunks, 'LIN0', makeLineChunk([0, 0], [50, 0], 1));
    pushChunk(chunks, 'IMG0', img0);
    const frame = await finalizeFrame(XCF_MODE_COMPACT, chunks, 'raw');

    const fetchedHashes: string[] = [];
    const mockClient = {
      fetchRasterImageBlob: vi.fn(async (_docId: string, hashHex: string) => {
        fetchedHashes.push(hashHex);
        return new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: 'image/png' });
      }),
    };

    const origCreateImageBitmap = globalThis.createImageBitmap;
    (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap = vi.fn(async () => ({
      width: 16,
      height: 16,
      close: () => {},
    }));

    const { canvas } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });
    try {
      await viewer.loadSceneBuffer('hosted:0', frame.buffer, {
        docId: 'doc-stage2',
        layoutId: 'lay-0',
        client: mockClient as unknown as import('./index.js').XCadClient,
        rasterBindings: { 'companion.png': 'fedcba9876543210' },
      });

      await waitUntil(() => fetchedHashes.includes('fedcba9876543210'));
      const resident = viewer.getRenderer().getOrCreateScene('hosted:0');
      expect(resident.imageTextures.has('fedcba9876543210')).toBe(true);
    } finally {
      (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap =
        origCreateImageBitmap;
      viewer.dispose();
    }
  });

  it('prevents slow loadStandaloneXcf URL from overwriting a faster subsequent load and cancels superseded stream', async () => {
    const fixture = await buildProgressiveArchiveFixture();
    const compactBuf = await buildCompactScene();

    let releaseSlowProbe!: () => void;
    const slowProbeGate = new Promise<void>((resolve) => {
      releaseSlowProbe = resolve;
    });
    let slowStreamCancelled = false;

    const slowStream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(fixture.archiveBytes.slice(0, fixture.lod0End));
      },
      cancel() {
        slowStreamCancelled = true;
      },
    });

    const { canvas } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });

    // Start slow URL load first
    const slowLoad = viewer.loadStandaloneXcf('https://slow.example.local/old.xcf', {
      fetchImpl: async () => {
        await slowProbeGate;
        return new Response(slowStream, { status: 200 });
      },
    });

    // Faster subsequent Compact load completes first
    const fastSummary = await viewer.loadStandaloneXcf(compactBuf);
    expect(viewer.getSceneSummary()?.mode).toBe(XCF_MODE_COMPACT);

    // Now release the slow initial URL load -> must NOT overwrite the newer Compact scene!
    releaseSlowProbe();
    await slowLoad.catch(() => {});

    expect(viewer.getSceneSummary()).toBe(fastSummary);
    expect(viewer.getSceneSummary()?.mode).toBe(XCF_MODE_COMPACT);
    expect(slowStreamCancelled).toBe(true);

    viewer.dispose();
  });

  it('aborts in-flight 206 Range search requests on dispose(), verifies Lod0/SearchIndex wire checksums, and avoids unhandled rejections on immediate destroy()', async () => {
    const fixture = await buildProgressiveArchiveFixture();
    const full = fixture.archiveBytes;

    // 1. Corrupted Lod0 wire checksum in ProgressiveArchive must be rejected
    const corruptedLod0Archive = full.slice();
    const lod0FileOffset = Number(new DataView(corruptedLod0Archive.buffer).getBigUint64(40, true));
    // Flip a byte inside Lod0 header checksum_xxh3 (offset + 16)
    corruptedLod0Archive[lod0FileOffset + 16] = corruptedLod0Archive[lod0FileOffset + 16]! ^ 0xff;
    const { canvas: c1 } = createMockCanvasAndGl();
    const v1 = new XCadViewer(c1, { disableWorker: true });
    await expect(v1.loadStandaloneXcf(corruptedLod0Archive.buffer)).rejects.toThrow(
      /SUBF wire checksum mismatch/i,
    );
    v1.dispose();

    // 2. Corrupted SearchIndex wire checksum in ProgressiveArchive must be rejected
    const corruptedSearchArchive = full.slice();
    corruptedSearchArchive[fixture.searchOffset + 16] =
      corruptedSearchArchive[fixture.searchOffset + 16]! ^ 0xff;
    const { canvas: c2 } = createMockCanvasAndGl();
    const v2 = new XCadViewer(c2, { disableWorker: true });
    await v2.loadStandaloneXcf(corruptedSearchArchive.buffer);
    await expect(v2.searchText('BEAM-A01')).rejects.toThrow(/SUBF wire checksum mismatch/i);
    v2.dispose();

    // 3. In-flight 206 Range SearchIndex request is aborted when viewer.dispose() is called
    let searchAborted = false;
    let searchRequestStarted!: () => void;
    const searchStartedPromise = new Promise<void>((resolve) => {
      searchRequestStarted = resolve;
    });
    const mockRangeFetch: typeof fetch = async (_input, init) => {
      const hdrs = new Headers(init?.headers);
      const range = hdrs.get('Range')!;
      const match = /^bytes=(\d+)-(\d+)$/.exec(range)!;
      const start = Number(match[1]);
      const end = Math.min(full.byteLength - 1, Number(match[2]));
      if (start === fixture.searchOffset) {
        searchRequestStarted();
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener(
            'abort',
            () => {
              searchAborted = true;
              const err = new Error('Aborted');
              err.name = 'AbortError';
              reject(err);
            },
            { once: true },
          );
        });
      }
      return new Response(full.slice(start, end + 1), {
        status: 206,
        headers: {
          'Content-Range': `bytes ${start}-${end}/${full.byteLength}`,
        },
      });
    };

    const { canvas: c3 } = createMockCanvasAndGl();
    const v3 = new XCadViewer(c3, { disableWorker: true });
    await v3.loadStandaloneXcf('https://oss.example.local/abort-test.xcf', {
      fetchImpl: mockRangeFetch,
    });
    const pendingSearch = v3.searchText('BEAM-A01');
    await searchStartedPromise;
    v3.dispose();
    await expect(pendingSearch).rejects.toThrow();
    expect(searchAborted).toBe(true);

    // 4. Immediate destroy() right after Phase A must NOT emit unhandledRejection
    const unhandled: unknown[] = [];
    const onUnhandled = (reason: unknown) => {
      unhandled.push(reason);
    };
    process.on('unhandledRejection', onUnhandled);
    try {
      const { canvas: c4 } = createMockCanvasAndGl();
      const v4 = new XCadViewer(c4, { disableWorker: true });
      const compactBuf = await buildCompactScene();
      await v4.loadStandaloneXcf(compactBuf);
      // Destroy immediately before Phase-B microtask completes
      v4.dispose();
      await new Promise((r) => setTimeout(r, 30));
      expect(unhandled).toEqual([]);
    } finally {
      process.off('unhandledRejection', onUnhandled);
    }
  });

  it('waitForSceneRasters waits for external companion IMG0 textures before resolving and rejects with AbortError on cancellation', async () => {
    const enc = new TextEncoder();
    const imgNameBytes = enc.encode('companion-site.png');
    const strPool = new Uint8Array(align8(imgNameBytes.byteLength));
    strPool.set(imgNameBytes, 0);

    const img0 = new Uint8Array(XCF_IMG0_RECORD_BYTES);
    const imgDv = new DataView(img0.buffer);
    imgDv.setFloat32(0, 0, true);
    imgDv.setFloat32(4, 0, true);
    imgDv.setFloat32(8, 100, true);
    imgDv.setFloat32(20, 80, true);
    imgDv.setUint32(24, 0x89abcdef, true);
    imgDv.setUint32(28, 0x01234567, true);
    imgDv.setUint32(40, 1 & XCF_MAX_DRAW_ORDER, true);
    imgDv.setUint32(48, 0, true);
    imgDv.setUint32(52, imgNameBytes.byteLength, true);
    imgDv.setUint16(56, 64, true);
    imgDv.setUint16(58, 64, true);
    img0[63] = 255;

    const chunks: Uint8Array[] = [];
    pushChunk(chunks, 'HEAD', makeHeadChunk([0, 0]));
    pushChunk(chunks, 'STR0', strPool);
    pushChunk(chunks, 'LIN0', makeLineChunk([0, 0], [100, 80], 1));
    pushChunk(chunks, 'IMG0', img0);
    const xcf = await finalizeFrame(XCF_MODE_COMPACT, chunks, 'none');

    const origCreateImageBitmap = globalThis.createImageBitmap;
    (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap = vi.fn(
      async () => ({
        width: 64,
        height: 64,
        close: () => {},
      }),
    );

    let resolveRasterFetch!: (res: Response) => void;
    const client = new XCadClient({
      baseUrl: 'https://cad.example.com',
      fetchImpl: async () =>
        new Promise<Response>((res) => {
          resolveRasterFetch = res;
        }),
    });

    const { canvas } = createMockCanvasAndGl();
    const viewer = new XCadViewer(canvas, { disableWorker: true });
    try {
      await viewer.loadSceneBuffer('__thumb_test_1__', xcf.buffer, {
        docId: 'doc-raster-thumb',
        layoutId: 'lay-0',
        client,
        activate: false,
      });

      const resident = viewer.getRenderer().getOrCreateScene('__thumb_test_1__');
      expect(resident.imageTextures.has('0123456789abcdef')).toBe(false);

      // 1. Aborted caller signal rejects immediately with AbortError without marking ready
      const acCancel = new AbortController();
      const canceledWait = viewer.waitForSceneRasters('__thumb_test_1__', acCancel.signal);
      acCancel.abort();
      await expect(canceledWait).rejects.toMatchObject({ name: 'AbortError' });
      expect(resident.imageTextures.has('0123456789abcdef')).toBe(false);

      // 2. Non-aborted wait resolves only AFTER companion image texture finishes uploading to GPU
      let settled = false;
      const readyWait = viewer.waitForSceneRasters('__thumb_test_1__').then(() => {
        settled = true;
      });
      await new Promise((r) => setTimeout(r, 10));
      expect(settled).toBe(false);

      resolveRasterFetch(
        new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { 'Content-Type': 'image/png' },
        }),
      );
      await readyWait;
      expect(settled).toBe(true);
      expect(resident.imageTextures.has('0123456789abcdef')).toBe(true);
    } finally {
      (globalThis as unknown as { createImageBitmap: unknown }).createImageBitmap =
        origCreateImageBitmap;
      viewer.closeScene('__thumb_test_1__');
      viewer.dispose();
      client.dispose();
    }
  });
});
