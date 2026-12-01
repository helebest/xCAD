import { describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  XCF_HEADER_BYTES,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  computeXcfRawChecksumParts,
} from 'xcad-wasm-worker';
import {
  GpuResourcePool,
  SNAP_MASK_ALL,
  XCadClient,
  XCadViewer,
  type DrawingDetailDto,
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

function makeHead(): Uint8Array {
  const buf = new Uint8Array(64);
  const dv = new DataView(buf.buffer);
  dv.setFloat64(0, 0, true);
  dv.setFloat64(8, 0, true);
  dv.setFloat64(16, 100, true);
  dv.setFloat64(24, 100, true);
  dv.setFloat64(32, 0, true);
  dv.setFloat64(40, 0, true);
  dv.setFloat32(48, 1, true);
  dv.setUint16(52, 4, true);
  buf[54] = 1;
  return buf;
}

function makeSeg0(x0: number, y0: number, x1: number, y1: number, layerId = 0): Uint8Array {
  const buf = new Uint8Array(24);
  const dv = new DataView(buf.buffer);
  dv.setFloat32(0, x0, true);
  dv.setFloat32(4, y0, true);
  dv.setFloat32(8, x1, true);
  dv.setFloat32(12, y1, true);
  dv.setUint32(16, 1, true);
  dv.setUint16(20, layerId, true);
  buf[22] = 0;
  buf[23] = 0;
  return buf;
}

function makeLyr0(layerIds: number[]): Uint8Array {
  const buf = new Uint8Array(layerIds.length * 24);
  const dv = new DataView(buf.buffer);
  layerIds.forEach((id, idx) => {
    const off = idx * 24;
    dv.setUint32(off, 0, true);
    dv.setUint32(off + 4, 1, true);
    dv.setUint16(off + 16, id, true);
    dv.setUint16(off + 18, LAYER_FLAG_VISIBLE, true);
  });
  return buf;
}

function makeTil0Entry(tileId: number, etagHex: string): Uint8Array {
  const buf = new Uint8Array(48);
  const dv = new DataView(buf.buffer);
  dv.setFloat32(0, 0, true);
  dv.setFloat32(4, 0, true);
  dv.setFloat32(8, 100, true);
  dv.setFloat32(12, 100, true);
  dv.setUint16(16, tileId, true);
  dv.setUint32(20, 1, true);
  const hi = Number.parseInt(etagHex.slice(0, 8), 16) >>> 0;
  const lo = Number.parseInt(etagHex.slice(8, 16), 16) >>> 0;
  dv.setUint32(32, lo, true);
  dv.setUint32(36, hi, true);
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
    drawArrays: () => {},
    drawArraysInstanced: () => {},
    isContextLost: () => false,
    texSubImage2D: () => {},
    texImage3D: () => {},
    createTexture: () => ({}),
    deleteTexture: () => {},
    activeTexture: () => {},
    bindTexture: () => {},
    texParameteri: () => {},
    texStorage3D: () => {},
    texSubImage3D: () => {},
    texImage2D: () => {},
    pixelStorei: () => {},
    createFramebuffer: () => ({}),
    deleteFramebuffer: () => {},
    bindFramebuffer: () => {},
    createRenderbuffer: () => ({}),
    deleteRenderbuffer: () => {},
    bindRenderbuffer: () => {},
    renderbufferStorage: () => {},
    renderbufferStorageMultisample: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    blitFramebuffer: () => {},
    viewport: () => {},
    scissor: () => {},
    clearColor: () => {},
    clearDepth: () => {},
    clearStencil: () => {},
    clear: () => {},
    enable: () => {},
    disable: () => {},
    depthMask: () => {},
    depthFunc: () => {},
    stencilMask: () => {},
    stencilFunc: () => {},
    stencilOp: () => {},
    colorMask: () => {},
    blendFunc: () => {},
    readPixels: () => {},
  };
  return {
    width: 640,
    height: 480,
    clientWidth: 640,
    clientHeight: 480,
    getContext: () => glMock,
    getBoundingClientRect: () => ({
      left: 0,
      top: 0,
      width: 640,
      height: 480,
      right: 640,
      bottom: 480,
    }),
    addEventListener: () => {},
    removeEventListener: () => {},
    setPointerCapture: () => {},
    releasePointerCapture: () => {},
  } as unknown as HTMLCanvasElement;
}

describe('M3b Drift Reload Bounds, Layer Bitset Parity & Background Eviction Guards', () => {
  it('bounds drift reload when server etag/generation/encoderVersion are unchanged (zero infinite loop)', async () => {
    const lod0 = await buildXcf(XCF_MODE_PROGRESSIVE_LOD0, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'TIL0', payload: makeTil0Entry(0, 'deadbeef00000001') },
    ]);

    let xcfFetches = 0;
    let detailFetches = 0;
    const detail: DrawingDetailDto = {
      docId: 'doc-bound',
      title: 'bound.dxf',
      revId: 'rev-1',
      revNo: 1,
      sourceSha256: 'abc',
      sourceFormat: 'dxf',
      status: 'ready',
      createdAtMs: 1,
      layouts: [
        {
          layoutId: 'lay-1',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 1,
          xcfRawLen: lod0.buffer.byteLength,
          xcfStoredLen: lod0.buffer.byteLength,
          etag: lod0.etagHex,
          layoutGeneration: 1,
          encoderVersion: 2,
          xcfUrl: '/api/v1/drawings/doc-bound/layouts/lay-1/xcf',
        },
      ],
    };

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/drawings/doc-bound')) {
          detailFetches += 1;
          return new Response(JSON.stringify(detail), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/tiles/0')) {
          // Persistent 404 simulating stale tile without server advancing revision
          return new Response('Not Found', { status: 404 });
        }
        if (url.endsWith('/xcf')) {
          xcfFetches += 1;
          return new Response(lod0.buffer.slice(0), { status: 200 });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const viewer = new XCadViewer(makeMockCanvas(), { client, disableWorker: true });
    await viewer.loadSceneBuffer('doc-bound::lay-1', lod0.buffer.slice(0), {
      docId: 'doc-bound',
      layoutId: 'lay-1',
      etag: lod0.etagHex,
      layoutGeneration: 1,
      encoderVersion: 2,
      client,
    });

    await new Promise((r) => setTimeout(r, 120));
    expect(detailFetches).toBe(1);
    expect(xcfFetches).toBe(0);

    viewer.dispose();
    client.dispose();
  });

  it('unifies empty-layers setAllLayersVisibility(false) with snap bitset and preserves layer overrides across background refresh without hijacking active tab', async () => {
    const emptyLayerXcf = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'SEG0', payload: makeSeg0(10, 10, 30, 10, 0) },
    ]);
    const strBytes = new TextEncoder().encode('0');
    const sceneA = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'STR0', payload: strBytes },
      { tag: 'LYR0', payload: makeLyr0([0, 5]) },
      { tag: 'SEG0', payload: makeSeg0(0, 0, 20, 0, 5) },
    ]);
    const sceneB = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'STR0', payload: strBytes },
      { tag: 'LYR0', payload: makeLyr0([0]) },
      { tag: 'SEG0', payload: makeSeg0(50, 50, 70, 50, 0) },
    ]);

    const viewer = new XCadViewer(makeMockCanvas(), { disableWorker: true });

    // 1. Empty LYR0 + setAllLayersVisibility(false) MUST hide snaps!
    await viewer.loadSceneBuffer('empty-lyr', emptyLayerXcf.buffer.slice(0));
    expect(
      viewer.querySnapAtWorld(10.1, 10.1, { radiusWorld: 2, maskOverride: SNAP_MASK_ALL }),
    ).not.toBeNull();
    viewer.setAllLayersVisibility(false);
    expect(
      viewer.querySnapAtWorld(10.1, 10.1, { radiusWorld: 2, maskOverride: SNAP_MASK_ALL }),
    ).toBeNull();
    viewer.setAllLayersVisibility(true);
    expect(
      viewer.querySnapAtWorld(10.1, 10.1, { radiusWorld: 2, maskOverride: SNAP_MASK_ALL }),
    ).not.toBeNull();

    // 2. Hide layer 5 on sceneA, switch foreground to sceneB, run backgroundRefresh on sceneA:
    //    - Active scene MUST remain sceneB (no foreground tab hijack!)
    //    - Layer 5 override on sceneA MUST remain hidden!
    await viewer.loadSceneBuffer('sceneA', sceneA.buffer.slice(0));
    viewer.setLayerVisibility(5, false);
    expect(viewer.querySnapAtWorld(0.1, 0.1, { radiusWorld: 2 })).toBeNull();

    await viewer.loadSceneBuffer('sceneB', sceneB.buffer.slice(0));
    expect(viewer.getActiveSceneKey()).toBe('sceneB');

    await viewer.loadSceneBuffer('sceneA', sceneA.buffer.slice(0), {
      preserveCamera: true,
      backgroundRefresh: true,
    });
    expect(viewer.getActiveSceneKey()).toBe('sceneB');

    viewer.switchScene('sceneA');
    expect(viewer.getLayers().find((l) => l.layerId === 5)?.runtimeVisible).toBe(false);
    expect(viewer.querySnapAtWorld(0.1, 0.1, { radiusWorld: 2 })).toBeNull();

    viewer.dispose();
  });

  it('does not leak live WasmSnapScene when background load is immediately LRU-evicted', async () => {
    const xcf = await buildXcf(XCF_MODE_COMPACT, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'SEG0', payload: makeSeg0(0, 0, 10, 0, 0) },
    ]);
    // Tiny resource pool with maxHotScenes = 1 so loading a background scene while active stays resident evicts it
    const pool = new GpuResourcePool({ maxHotScenes: 1 });
    const viewer = new XCadViewer(makeMockCanvas(), {
      resourcePool: pool,
      disableWorker: true,
    });
    await viewer.loadSceneBuffer('active-tab', xcf.buffer.slice(0), { activate: true });
    await viewer.loadSceneBuffer('bg-tab', xcf.buffer.slice(0), { activate: false });

    expect(pool.isSceneResident('bg-tab')).toBe(false);
    expect(viewer.getActiveSnapSlotCount('bg-tab')).toBe(0);
    // Switching to bg-tab lazily mounts its snap scene from retained snapPacks
    viewer.switchScene('bg-tab');
    expect(viewer.getActiveSnapSlotCount('bg-tab')).toBe(1);

    viewer.dispose();
    pool.dispose();
  });
});
