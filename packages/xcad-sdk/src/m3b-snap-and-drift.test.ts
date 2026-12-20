import { describe, expect, it } from 'vitest';
import {
  ARC_FLAG_FULL_CIRCLE,
  LAYER_FLAG_VISIBLE,
  XCF_HEADER_BYTES,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  XCF_MODE_PROGRESSIVE_TILE,
  computeXcfRawChecksumParts,
} from 'xcad-wasm-worker';
import {
  GpuResourcePool,
  SNAP_MASK_ALL,
  SNAP_MASK_CENTER,
  SNAP_MASK_ENDPOINT,
  XCadClient,
  XCadViewer,
  type DrawingDetailDto,
  type LayoutDto,
} from './index.js';

function align8(n: number): number {
  return (n + 7) & ~7;
}

async function buildXcf(
  mode: number,
  chunks: Array<{ tag: string; payload: Uint8Array }>,
): Promise<{ buffer: ArrayBuffer; etagHex: string }> {
  let rawLen = 0;
  for (const c of chunks) rawLen += 8 + align8(c.payload.byteLength);
  const raw = new Uint8Array(rawLen);
  const rdv = new DataView(raw.buffer);
  let off = 0;
  for (const c of chunks) {
    for (let i = 0; i < 4; i += 1) raw[off + i] = c.tag.charCodeAt(i);
    rdv.setUint32(off + 4, c.payload.byteLength, true);
    raw.set(c.payload, off + 8);
    off += 8 + align8(c.payload.byteLength);
  }
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  const hdv = new DataView(hdr.buffer);
  hdr.set([0x58, 0x43, 0x46, 0x31], 0);
  hdv.setUint16(4, 1, true);
  hdv.setUint16(6, mode & 0x0f, true);
  hdv.setUint32(8, chunks.length, true);
  hdv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  hdv.setUint32(16, lo, true);
  hdv.setUint32(20, hi, true);
  const etagHex = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
  const out = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  out.set(hdr, 0);
  out.set(raw, XCF_HEADER_BYTES);
  return { buffer: out.buffer, etagHex };
}

function makeHead(originX = 0, originY = 0): Uint8Array {
  const buf = new Uint8Array(64);
  const dv = new DataView(buf.buffer);
  dv.setFloat64(0, originX, true);
  dv.setFloat64(8, originY, true);
  dv.setFloat64(16, originX + 100, true);
  dv.setFloat64(24, originY + 100, true);
  dv.setFloat64(32, originX, true);
  dv.setFloat64(40, originY, true);
  dv.setFloat32(48, 1, true);
  dv.setUint16(52, 4, true);
  buf[54] = 1;
  return buf;
}

function makeMockCanvas(): HTMLCanvasElement {
  const glMock: Record<string, unknown> = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    ARRAY_BUFFER: 0x8892,
    STATIC_DRAW: 0x88e4,
    DYNAMIC_DRAW: 0x88e8,
    UNIFORM_BUFFER: 0x8a11,
    FRAMEBUFFER: 0x8d40,
    READ_FRAMEBUFFER: 0x8ca8,
    DRAW_FRAMEBUFFER: 0x8ca9,
    RENDERBUFFER: 0x8d41,
    COLOR_ATTACHMENT0: 0x8ce0,
    DEPTH_STENCIL_ATTACHMENT: 0x821a,
    DEPTH24_STENCIL8: 0x88f0,
    RGBA8: 0x8058,
    RGBA: 0x1908,
    UNSIGNED_BYTE: 0x1401,
    FLOAT: 0x1406,
    UNSIGNED_INT: 0x1405,
    TEXTURE_2D: 0x0de1,
    TEXTURE_2D_ARRAY: 0x8c1a,
    TEXTURE0: 0x84c0,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    NEAREST: 0x2600,
    CLAMP_TO_EDGE: 0x812f,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    STENCIL_BUFFER_BIT: 0x0400,
    DEPTH_TEST: 0x0b71,
    STENCIL_TEST: 0x0b90,
    BLEND: 0x0be2,
    SCISSOR_TEST: 0x0c11,
    LEQUAL: 0x0203,
    ALWAYS: 0x0207,
    EQUAL: 0x0202,
    NOTEQUAL: 0x0205,
    KEEP: 0x1e00,
    REPLACE: 0x1e01,
    INVERT: 0x150a,
    SRC_ALPHA: 0x0302,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    TRIANGLES: 0x0004,
    LINES: 0x0001,
    MAX_SAMPLES: 0x8d57,
    UNPACK_ALIGNMENT: 0x0cf5,
    getParameter: (p: number) => (p === 0x8d57 ? 0 : 4096),
    getExtension: () => null,
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => ({}),
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {},
    useProgram: () => {},
    getUniformLocation: () => ({}),
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    uniform1i: () => {},
    uniform1f: () => {},
    uniform2f: () => {},
    uniform3f: () => {},
    uniform4f: () => {},
    uniformMatrix3fv: () => {},
    createBuffer: () => ({}),
    deleteBuffer: () => {},
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {},
    bufferSubData: () => {},
    createVertexArray: () => ({}),
    deleteVertexArray: () => {},
    bindVertexArray: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    createFramebuffer: () => ({}),
    deleteFramebuffer: () => {},
    bindFramebuffer: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    blitFramebuffer: () => {},
    createRenderbuffer: () => ({}),
    deleteRenderbuffer: () => {},
    bindRenderbuffer: () => {},
    renderbufferStorageMultisample: () => {},
    renderbufferStorage: () => {},
    createTexture: () => ({}),
    deleteTexture: () => {},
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
    clearColor: () => {},
    clearDepth: () => {},
    clearStencil: () => {},
    clear: () => {},
    drawArrays: () => {},
    drawArraysInstanced: () => {},
    isContextLost: () => false,
  };

  const listeners = new Map<string, Set<EventListener>>();
  const canvas = {
    width: 640,
    height: 480,
    clientWidth: 640,
    clientHeight: 480,
    getContext: (type: string) => (type === 'webgl2' ? glMock : null),
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 640, height: 480 }),
    addEventListener: (ev: string, fn: EventListener) => {
      let s = listeners.get(ev);
      if (!s) {
        s = new Set();
        listeners.set(ev, s);
      }
      s.add(fn);
    },
    removeEventListener: (ev: string, fn: EventListener) => {
      listeners.get(ev)?.delete(fn);
    },
    setPointerCapture: () => {},
    releasePointerCapture: () => {},
  };
  return canvas as unknown as HTMLCanvasElement;
}

describe('M3b XCadViewer WasmSnapScene lifecycle & TileStreamer drift auto-reload', () => {
  it('supports 7-level OSnap, F3 toggle, independent pickPrimitive, layer filtering, and pool eviction/.free()', async () => {
    const strBytes = new TextEncoder().encode('0WALL');
    const lyr0 = new Uint8Array(48);
    const lyrdv = new DataView(lyr0.buffer);
    // layer 0 ("0")
    lyrdv.setUint32(0, 0, true);
    lyrdv.setUint32(4, 1, true);
    lyrdv.setUint16(16, 0, true);
    lyrdv.setUint16(18, LAYER_FLAG_VISIBLE, true);
    // layer 1 ("WALL")
    lyrdv.setUint32(24, 1, true);
    lyrdv.setUint32(28, 4, true);
    lyrdv.setUint16(40, 1, true);
    lyrdv.setUint16(42, LAYER_FLAG_VISIBLE, true);

    const seg0 = new Uint8Array(24);
    const sdv = new DataView(seg0.buffer);
    sdv.setFloat32(0, 0, true);
    sdv.setFloat32(4, 0, true);
    sdv.setFloat32(8, 20, true);
    sdv.setFloat32(12, 0, true);
    sdv.setUint32(16, 1, true);
    sdv.setUint16(20, 0, true); // layer 0

    const arc0 = new Uint8Array(48);
    const adv = new DataView(arc0.buffer);
    adv.setFloat64(0, 50, true);
    adv.setFloat64(8, 50, true);
    adv.setFloat64(16, 10, true);
    adv.setFloat64(24, 0, true);
    adv.setFloat64(32, Math.PI * 2, true);
    adv.setUint32(40, 2, true);
    adv.setUint16(44, 1, true); // layer 1
    arc0[47] = ARC_FLAG_FULL_CIRCLE;

    const { buffer } = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead(1000, 2000) },
      { tag: 'STR0', payload: strBytes },
      { tag: 'LYR0', payload: lyr0 },
      { tag: 'SEG0', payload: seg0 },
      { tag: 'ARC0', payload: arc0 },
    ]);

    const pool = new GpuResourcePool({ maxHotScenes: 2 });
    const viewer = new XCadViewer(makeMockCanvas(), { disableWorker: true, resourcePool: pool });
    try {
      await viewer.loadSceneBuffer('doc1:lay1', buffer);
      expect(viewer.getActiveSnapSlotCount('doc1:lay1')).toBe(1);

      // Endpoint snap at world (1000, 2000) (RTE (0, 0)).
      const ep = viewer.querySnapAtWorld(1000.2, 2000.1, { radiusWorld: 2, maskOverride: SNAP_MASK_ENDPOINT });
      expect(ep).not.toBeNull();
      expect(ep!.kind).toBe('endpoint');
      expect(ep!.x).toBeCloseTo(1000, 6);
      expect(ep!.y).toBeCloseTo(2000, 6);

      // Center snap on layer 1 circle at world (1050, 2050), R=10.
      const ctr = viewer.querySnapAtWorld(1060.1, 2050, { radiusWorld: 2, maskOverride: SNAP_MASK_CENTER });
      expect(ctr).not.toBeNull();
      expect(ctr!.kind).toBe('center');
      expect(ctr!.x).toBeCloseTo(1050, 6);
      expect(ctr!.y).toBeCloseTo(2050, 6);

      // Hide layer 1 -> center snap disappears!
      viewer.setLayerVisibility(1, false);
      expect(viewer.querySnapAtWorld(1060.1, 2050, { radiusWorld: 2, maskOverride: SNAP_MASK_ALL })).toBeNull();
      viewer.setLayerVisibility(1, true);

      // F3 disabled -> querySnapAtWorld returns null, BUT queryPickPrimitiveAtWorld STILL works!
      viewer.setSnapEnabled(false);
      expect(viewer.querySnapAtWorld(1000.1, 2000, { radiusWorld: 2 })).toBeNull();
      const picked = viewer.queryPickPrimitiveAtWorld(1060.1, 2050, { radiusWorld: 2 });
      expect(picked).not.toBeNull();
      expect(picked!.kind).toBe('arc');
      if (picked!.kind === 'arc') {
        expect(picked!.radius).toBeCloseTo(10, 6);
      }

      // Pool eviction frees WasmSnapScene; switchScene lazily restores from retained snapPacks!
      expect(pool.evictScene('doc1:lay1')).toBe(true);
      expect(viewer.getActiveSnapSlotCount('doc1:lay1')).toBe(0);
      viewer.switchScene('doc1:lay1');
      expect(viewer.getActiveSnapSlotCount('doc1:lay1')).toBe(1);
    } finally {
      viewer.dispose();
    }
  });

  it('auto-reloads with preserveCamera:true on TileStreamer checksum drift', async () => {
    // Build a ProgressiveLod0 v1 frame pointing to tile 0 with etag A, while server serves tile 0 with etag B (drift!),
    // then getDrawing returns v2 Compact layout with ARC0.
    const tile0V1 = await buildXcf(XCF_MODE_PROGRESSIVE_TILE, [{ tag: 'HEAD', payload: makeHead(0, 0) }]);
    // Build tile0V2 with a different checksum so mountTile throws checksum_xxh3 mismatch!
    const segDiff = new Uint8Array(24);
    new DataView(segDiff.buffer).setFloat32(8, 5, true);
    const tile0Drifted = await buildXcf(XCF_MODE_PROGRESSIVE_TILE, [
      { tag: 'HEAD', payload: makeHead(0, 0) },
      { tag: 'SEG0', payload: segDiff },
    ]);
    expect(tile0Drifted.etagHex).not.toBe(tile0V1.etagHex);

    // TIL0 entry in LOD0 referencing tile0V1.etagHex
    const til0 = new Uint8Array(48);
    const tdv = new DataView(til0.buffer);
    tdv.setFloat32(0, 0, true);
    tdv.setFloat32(4, 0, true);
    tdv.setFloat32(8, 100, true);
    tdv.setFloat32(12, 100, true);
    // Write etag_xxh3 u64 from tile0V1 header bytes 16..24
    til0.set(new Uint8Array(tile0V1.buffer, 16, 8), 32);

    const lod0V1 = await buildXcf(XCF_MODE_PROGRESSIVE_LOD0, [
      { tag: 'HEAD', payload: makeHead(0, 0) },
      { tag: 'TIL0', payload: til0 },
    ]);

    // Upgraded v2 Compact frame returned after getDrawing() refresh!
    const v2Frame = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead(0, 0) },
      { tag: 'SEG0', payload: segDiff },
    ]);

    let getDrawingCalls = 0;
    let reloadedMeta: { detail: DrawingDetailDto; layout: LayoutDto } | null = null;
    const mockFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url.endsWith('/tiles/0/xcf')) {
        return new Response(tile0Drifted.buffer.slice(0), { status: 200 });
      }
      if (url.endsWith('/api/v1/drawings/d-drift')) {
        getDrawingCalls += 1;
        return new Response(
          JSON.stringify({
            docId: 'd-drift',
            title: 'drift.dxf',
            revId: 'r-drift',
            revNo: 1,
            sourceSha256: 'abc',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1,
            layouts: [
              {
                layoutId: 'l-drift',
                layoutIndex: 0,
                name: 'Model',
                isPaper: false,
                primCount: 1,
                xcfRawLen: v2Frame.buffer.byteLength,
                xcfStoredLen: v2Frame.buffer.byteLength,
                etag: v2Frame.etagHex,
                xcfUrl: '/api/v1/drawings/d-drift/layouts/l-drift/xcf',
                xcfMode: 0,
                tileCount: 0,
                conversionState: 'ready',
                layoutGeneration: 2,
                encoderVersion: 2,
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/layouts/l-drift/xcf')) {
        return new Response(v2Frame.buffer.slice(0), { status: 200 });
      }
      return new Response('not found', { status: 404 });
    };

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });
    const viewer = new XCadViewer(makeMockCanvas(), {
      disableWorker: true,
      client,
      onLayoutMetadataRefreshed: (detail, layout) => {
        reloadedMeta = { detail, layout };
      },
    });

    try {
      await viewer.loadSceneBuffer('d-drift:l-drift', lod0V1.buffer, {
        docId: 'd-drift',
        layoutId: 'l-drift',
        client,
      });

      // Move camera to a custom pan/zoom BEFORE drift auto-reload completes!
      viewer.getCamera().centerX = 42.5;
      viewer.getCamera().centerY = 67.25;
      viewer.getCamera().scale = 3.5;

      // Wait for async tile drift -> getDrawing -> loadSceneBuffer({ preserveCamera: true })
      for (let i = 0; i < 40 && !reloadedMeta; i += 1) {
        await new Promise((r) => setTimeout(r, 15));
      }

      expect(getDrawingCalls).toBe(1);
      expect(reloadedMeta).not.toBeNull();
      expect(reloadedMeta!.layout.encoderVersion).toBe(2);
      // Camera MUST be preserved across the seamless v1->v2 hot reload!
      expect(viewer.getCamera().centerX).toBeCloseTo(42.5, 6);
      expect(viewer.getCamera().centerY).toBeCloseTo(67.25, 6);
      expect(viewer.getCamera().scale).toBeCloseTo(3.5, 6);
      // Upgraded v2 SEG0 (0,0)->(5,0) is now snappable!
      const hit = viewer.querySnapAtWorld(5.1, 0, { radiusWorld: 1, maskOverride: SNAP_MASK_ENDPOINT });
      expect(hit).not.toBeNull();
      expect(hit!.x).toBeCloseTo(5, 5);
    } finally {
      viewer.dispose();
    }
  });

  it('auto-upgrades Compact encoderVersion=1 layout via bounded backoff with preserveCamera:true', async () => {
    const v1Compact = await buildXcf(XCF_MODE_COMPACT, [{ tag: 'HEAD', payload: makeHead(0, 0) }]);
    const segV2 = new Uint8Array(24);
    const sdv = new DataView(segV2.buffer);
    sdv.setFloat32(0, 12, true);
    sdv.setFloat32(4, 34, true);
    sdv.setFloat32(8, 56, true);
    sdv.setFloat32(12, 34, true);
    const v2Compact = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead(0, 0) },
      { tag: 'SEG0', payload: segV2 },
    ]);

    let polls = 0;
    let upgraded = false;
    const mockFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url.endsWith('/api/v1/drawings/d-compact')) {
        polls += 1;
        return new Response(
          JSON.stringify({
            docId: 'd-compact',
            title: 'compact.dxf',
            revId: 'r-compact',
            revNo: 1,
            sourceSha256: 'def',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1,
            layouts: [
              {
                layoutId: 'l-compact',
                layoutIndex: 0,
                name: 'Model',
                isPaper: false,
                primCount: 1,
                xcfRawLen: v2Compact.buffer.byteLength,
                xcfStoredLen: v2Compact.buffer.byteLength,
                etag: v2Compact.etagHex,
                xcfUrl: '/api/v1/drawings/d-compact/layouts/l-compact/xcf',
                xcfMode: 0,
                tileCount: 0,
                conversionState: 'ready',
                layoutGeneration: 2,
                encoderVersion: 2,
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/layouts/l-compact/xcf')) {
        return new Response(v2Compact.buffer.slice(0), { status: 200 });
      }
      return new Response('not found', { status: 404 });
    };

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });
    const viewer = new XCadViewer(makeMockCanvas(), {
      disableWorker: true,
      client,
      onLayoutMetadataRefreshed: (_detail, layout) => {
        if (layout.encoderVersion === 2) upgraded = true;
      },
    });
    try {
      await viewer.loadSceneBuffer('d-compact:l-compact', v1Compact.buffer, {
        docId: 'd-compact',
        layoutId: 'l-compact',
        client,
        encoderVersion: 1,
      });
      viewer.getCamera().centerX = 11.5;
      viewer.getCamera().centerY = 22.5;
      viewer.getCamera().scale = 4.25;

      for (let i = 0; i < 60 && !upgraded; i += 1) {
        await new Promise((r) => setTimeout(r, 20));
      }
      expect(upgraded).toBe(true);
      expect(polls).toBe(1);
      expect(viewer.getCamera().centerX).toBeCloseTo(11.5, 6);
      expect(viewer.getCamera().centerY).toBeCloseTo(22.5, 6);
      expect(viewer.getCamera().scale).toBeCloseTo(4.25, 6);
      const hit = viewer.querySnapAtWorld(12.1, 34.0, {
        radiusWorld: 1,
        maskOverride: SNAP_MASK_ENDPOINT,
      });
      expect(hit).not.toBeNull();
      expect(hit!.x).toBeCloseTo(12, 5);
      expect(hit!.y).toBeCloseTo(34, 5);
    } finally {
      viewer.dispose();
    }
  });

  it('enforces Paper Space unified sheet anchoring (viewportId = 0) while preserving entity handle OSnap across viewports', async () => {
    const head = makeHead(0, 0);
    head[55] = 1; // layoutKind = 1 (Paper Space)

    // Layer 0 visible
    const strBytes = new TextEncoder().encode('0');
    const lyr0 = new Uint8Array(24);
    const ldv = new DataView(lyr0.buffer);
    ldv.setUint32(0, 0, true);
    ldv.setUint32(4, 1, true);
    ldv.setUint16(16, 0, true);
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);

    // SEG0: segment from (10, 20) to (60, 20), entityIdx = 0, layer = 0
    const seg0 = new Uint8Array(24);
    const sdv = new DataView(seg0.buffer);
    sdv.setFloat32(0, 10, true);
    sdv.setFloat32(4, 20, true);
    sdv.setFloat32(8, 60, true);
    sdv.setFloat32(12, 20, true);
    sdv.setUint32(16, 0, true); // entityIdx = 0
    sdv.setUint16(20, 0, true); // layer 0

    // ENT0: 32-byte record with non-zero handle 0x000000000000abcd and viewportId = 2
    const ent0 = new Uint8Array(32);
    const edv = new DataView(ent0.buffer);
    edv.setBigUint64(0, 0xabcdn, true);
    edv.setFloat32(8, 10, true);
    edv.setFloat32(12, 20, true);
    edv.setFloat32(16, 60, true);
    edv.setFloat32(20, 20, true);
    edv.setUint32(24, 0x12345678, true);
    edv.setUint16(28, 0, true);
    edv.setUint8(30, 1);
    edv.setUint8(31, 2); // model-through-viewport id = 2

    const { buffer } = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: head },
      { tag: 'STR0', payload: strBytes },
      { tag: 'LYR0', payload: lyr0 },
      { tag: 'SEG0', payload: seg0 },
      { tag: 'ENT0', payload: ent0 },
    ]);

    const viewer = new XCadViewer(makeMockCanvas(), { disableWorker: true });
    try {
      await viewer.loadSceneBuffer('doc-paper:lay-paper', buffer);
      const anchor = viewer.resolveMarkupAnchorAtWorld(10.2, 20.1, { radiusWorld: 2 });
      expect(anchor.mode).toBe('entity');
      expect(anchor.entityHandleHex).toBe('000000000000abcd');
      expect(anchor.viewportId).toBe(0);
      expect(anchor.anchorWcs[0]).toBeCloseTo(10, 5);
      expect(anchor.anchorWcs[1]).toBeCloseTo(20, 5);
    } finally {
      viewer.dispose();
    }
  });
});
