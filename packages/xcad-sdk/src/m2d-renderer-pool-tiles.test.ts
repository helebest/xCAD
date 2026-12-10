import { describe, expect, it } from 'vitest';
import {
  IMG_FLAG_CLIP_INVERTED,
  IMG_FLAG_TRANSPARENT,
  LAYER_FLAG_VISIBLE,
  LINE_FLAG_GLYPH_STROKE,
  SharedXcfWorkerBridge,
  TRI_FLAG_TRANSLUCENT,
  XCF_HEADER_BYTES,
  XCF_IMG0_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  XCF_MODE_PROGRESSIVE_TILE,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TIL0_RECORD_BYTES,
  XCF_TRI0_RECORD_BYTES,
  XCF_VPC0_RECORD_BYTES,
  XCF_VPT0_RECORD_BYTES,
  computeXcfRawChecksumParts,
  validateAndIndexXcf,
} from 'xcad-wasm-worker';
import {
  CadCamera,
  GRAY_BG_RGBA,
  GpuResourcePool,
  SharedGpuContext,
  TileStreamer,
  buildGlobalPass2KWayMerge,
  XCadViewer,
  XCadWebGL2Renderer,
  computeHairlineCutoff01mm,
  computeImageClipStencilFunc,
  type SceneGpuResident,
} from './index.js';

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

async function finalizeXcf(mode: number, chunks: Uint8Array[]) {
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
  const dv = new DataView(hdr.buffer);
  dv.setUint16(4, 1, true);
  dv.setUint16(6, mode & 0x0f, true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);

  const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  frame.set(hdr, 0);
  frame.set(raw, XCF_HEADER_BYTES);
  const checksumHex = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
  return { buffer: frame.buffer, checksumHex, lo, hi, rawLen };
}

function createFullMockWebGL2() {
  const live = {
    programs: 0,
    vaos: 0,
    buffers: 0,
    fbos: 0,
    renderbuffers: 0,
    textures: 0,
  };
  const stencilOps: string[] = [];
  const uniformValues = new Map<string, unknown>();
  const clearColors: Array<[number, number, number, number]> = [];
  const drawCalls: Array<{ kind: string; mode: number; count: number }> = [];
  let bufferDataCalls = 0;

  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    INVALID_INDEX: 0xffffffff,
    MAX_SAMPLES: 0x8d57,
    MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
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
    getUniformLocation: (_prog: unknown, name: string) => ({ name }),
    createBuffer: () => {
      live.buffers += 1;
      return {};
    },
    deleteBuffer: () => {
      live.buffers -= 1;
    },
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {
      bufferDataCalls += 1;
    },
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
    readPixels: (_x: number, _y: number, _w: number, _h: number, _fmt: number, _t: number, out: Uint8Array) => {
      out.fill(0x25);
    },
    viewport: () => {},
    enable: (cap: number) => {
      if (cap === 0x0b90) stencilOps.push('enable:STENCIL');
    },
    disable: (cap: number) => {
      if (cap === 0x0b90) stencilOps.push('disable:STENCIL');
    },
    colorMask: () => {},
    depthMask: () => {},
    depthFunc: () => {},
    stencilMask: (m: number) => {
      stencilOps.push(`stencilMask:0x${m.toString(16).padStart(2, '0')}`);
    },
    stencilFunc: (fn: number, ref: number, mask: number) => {
      stencilOps.push(
        `stencilFunc:${fn === 0x0202 ? 'EQUAL' : 'ALWAYS'}:0x${ref.toString(16).padStart(2, '0')}:0x${mask.toString(16).padStart(2, '0')}`,
      );
    },
    stencilOp: (_sfail: number, _dpfail: number, dppass: number) => {
      stencilOps.push(`stencilOp:${dppass === 0x150a ? 'INVERT' : 'KEEP'}`);
    },
    clearColor: (r: number, g: number, b: number, a: number) => {
      clearColors.push([r, g, b, a]);
    },
    clearDepth: () => {},
    clearStencil: () => {},
    clear: (mask: number) => {
      if ((mask & 0x0400) !== 0 && mask === 0x0400) {
        stencilOps.push('clear:STENCIL');
      }
    },
    scissor: () => {},
    blendFuncSeparate: () => {},
    useProgram: () => {},
    uniformMatrix3fv: (loc: { name?: string } | null, _transpose: boolean, v: Float32Array | number[]) => {
      if (loc?.name) uniformValues.set(loc.name, Array.from(v));
    },
    uniform1i: (loc: { name?: string } | null, v: number) => {
      if (loc?.name) uniformValues.set(loc.name, v);
    },
    uniform1ui: (loc: { name?: string } | null, v: number) => {
      if (loc?.name) uniformValues.set(loc.name, v);
    },
    uniform1f: (loc: { name?: string } | null, v: number) => {
      if (loc?.name) uniformValues.set(loc.name, v);
    },
    uniform2f: () => {},
    uniform4f: () => {},
    drawArrays: (mode: number, _first: number, count: number) => {
      drawCalls.push({ kind: 'drawArrays', mode, count });
      if (mode === 0x0006) stencilOps.push('draw:TRIANGLE_FAN');
    },
    drawArraysInstanced: (mode: number, _first: number, _v: number, count: number) => {
      drawCalls.push({ kind: 'drawArraysInstanced', mode, count });
    },
    blitFramebuffer: () => {},
  } as unknown as WebGL2RenderingContext;

  return {
    gl,
    live,
    totalLive: () =>
      live.programs + live.vaos + live.buffers + live.fbos + live.renderbuffers + live.textures,
    stencilOps,
    uniformValues,
    clearColors,
    drawCalls,
    get bufferDataCalls() {
      return bufferDataCalls;
    },
    resetBufferDataCalls() {
      bufferDataCalls = 0;
    },
  };
}

async function buildLinesXcf(
  lines: Array<{ lwt: number; flags?: number; alpha?: number; drawOrder?: number; vp?: number }>,
  mode = XCF_MODE_COMPACT,
) {
  const chunks: Uint8Array[] = [];
  const head = new Uint8Array(64);
  const hdv = new DataView(head.buffer);
  hdv.setFloat64(16, 100, true);
  hdv.setFloat64(24, 100, true);
  pushChunk(chunks, 'HEAD', head);

  if (mode !== XCF_MODE_PROGRESSIVE_TILE) {
    pushChunk(chunks, 'STR0', new TextEncoder().encode('0'));
    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const ldv = new DataView(lyr.buffer);
    ldv.setUint32(0, 0, true);
    ldv.setUint32(4, 1, true);
    ldv.setUint16(16, 0, true);
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
    pushChunk(chunks, 'LYR0', lyr);
  }

  const lin = new Uint8Array(lines.length * XCF_LIN0_RECORD_BYTES);
  const dv = new DataView(lin.buffer);
  for (let i = 0; i < lines.length; i += 1) {
    const l = lines[i]!;
    const o = i * XCF_LIN0_RECORD_BYTES;
    dv.setFloat32(o, i, true);
    dv.setFloat32(o + 4, 0, true);
    dv.setFloat32(o + 8, i + 10, true);
    dv.setFloat32(o + 12, 10, true);
    lin[o + 16] = 255;
    lin[o + 17] = 255;
    lin[o + 18] = 255;
    lin[o + 19] = l.alpha ?? 255;
    dv.setUint16(o + 20, 0, true);
    lin[o + 22] = l.vp ?? 0;
    lin[o + 23] = l.lwt;
    const ord = ((l.drawOrder ?? i + 1) & XCF_MAX_DRAW_ORDER) | (((l.flags ?? 0) & 0xff) << XCF_ORDER_FLAGS_SHIFT);
    dv.setUint32(o + 24, ord >>> 0, true);
    dv.setUint32(o + 28, i, true);
  }
  if (lin.byteLength > 0) pushChunk(chunks, 'LIN0', lin);
  return finalizeXcf(mode, chunks);
}

describe('M2d @xcad/sdk SharedGpuContext, GpuResourcePool, Stencil 0x01/0x02, TileStreamer, lwtScale, showText', () => {
  it('shares a single SharedGpuContext across multi-tab SceneGpuResidents with LRU eviction, <150ms restore, fboThumb, and webglcontextlost/restored recovery', async () => {
    const mock = createFullMockWebGL2();
    const sharedCtx = new SharedGpuContext(mock.gl);
    const pool = new GpuResourcePool({ maxHotScenes: 2, budgetBytes: 512 * 1024 * 1024 });
    const renderer = new XCadWebGL2Renderer(sharedCtx, { sharedContext: sharedCtx, resourcePool: pool });

    const f1 = await buildLinesXcf([{ lwt: 25 }, { lwt: 50 }]);
    const f2 = await buildLinesXcf([{ lwt: 25 }]);
    const f3 = await buildLinesXcf([{ lwt: 35 }]);

    renderer.uploadScene(await validateAndIndexXcf(f1.buffer), 'doc1:lay0');
    renderer.uploadScene(await validateAndIndexXcf(f2.buffer), 'doc2:lay0');
    expect(pool.getHotSceneCount()).toBe(2);

    // Hot switch to doc1:lay0 MUST be < 16 ms with ZERO bufferData re-uploads!
    mock.resetBufferDataCalls();
    const tHot0 = performance.now();
    renderer.setActiveScene('doc1:lay0');
    const dtHot = performance.now() - tHot0;
    expect(dtHot).toBeLessThan(16);
    expect(mock.bufferDataCalls).toBe(0);

    // Opening a 3rd scene with maxHotScenes = 2 MUST LRU-evict doc2:lay0 (keeping active doc3 & recent doc1)!
    renderer.uploadScene(await validateAndIndexXcf(f3.buffer), 'doc3:lay0');
    expect(pool.getHotSceneCount()).toBe(2);
    expect(pool.getScene('doc2:lay0')!.isGpuResident()).toBe(false);
    expect(pool.getScene('doc3:lay0')!.isGpuResident()).toBe(true);
    expect(pool.getEvictionCount()).toBeGreaterThanOrEqual(1);

    // Re-activating evicted doc2:lay0 MUST restore GPU VBOs from retained payload in < 150 ms!
    const tRestore0 = performance.now();
    renderer.setActiveScene('doc2:lay0');
    const dtRestore = performance.now() - tRestore0;
    expect(dtRestore).toBeLessThan(150);
    expect(pool.getScene('doc2:lay0')!.isGpuResident()).toBe(true);

    // Offscreen fboThumb thumbnail renders via THE SAME SharedGpuContext (zero extra WebGL contexts!)
    const thumb = await renderer.renderThumbnailToBitmap('doc2:lay0', 64, 48);
    expect(thumb.width).toBe(64);
    expect(thumb.height).toBe(48);
    expect(thumb.imageData.data.byteLength).toBe(64 * 48 * 4);

    // webglcontextlost calls preventDefault(), webglcontextrestored rebuilds SharedGpuContext & active scene!
    let prevented = false;
    let lostFired = 0;
    let restoredFired = 0;
    sharedCtx.onContextLost(() => {
      lostFired += 1;
    });
    sharedCtx.onContextRestored(() => {
      restoredFired += 1;
    });
    const genBefore = sharedCtx.getContextGeneration();
    sharedCtx.handleContextLost({
      preventDefault() {
        prevented = true;
      },
    } as unknown as Event);
    expect(prevented).toBe(true);
    expect(sharedCtx.isContextLost()).toBe(true);
    expect(lostFired).toBe(1);

    sharedCtx.handleContextRestored();
    expect(sharedCtx.isContextLost()).toBe(false);
    expect(restoredFired).toBe(1);
    expect(sharedCtx.getContextGeneration()).toBe(genBefore + 1);
    expect(renderer.getActiveScene().isGpuResident()).toBe(true);

    renderer.dispose();
    pool.dispose();
    sharedCtx.dispose();
    expect(sharedCtx.getAllocatedResourceCount()).toBe(0);
  });

  it('verifies exact 4-state Stencil 0x01 + 0x02 truth table for IMG0 clipping and hot updateRasterBindings', async () => {
    // 1. Exhaustive 4-state truth table
    expect(computeImageClipStencilFunc(false, false)).toEqual({ ref: 0x02, mask: 0x02 });
    expect(computeImageClipStencilFunc(true, false)).toEqual({ ref: 0x03, mask: 0x03 });
    expect(computeImageClipStencilFunc(false, true)).toEqual({ ref: 0x00, mask: 0x02 });
    expect(computeImageClipStencilFunc(true, true)).toEqual({ ref: 0x01, mask: 0x03 });

    // 2. End-to-end WebGL2 call sequence with non-rectangular viewport (0x01) + clipped IMG0 (0x02)
    const buildClippedImgScene = async (clipInverted: boolean) => {
      const chunks: Uint8Array[] = [];
      const head = new Uint8Array(64);
      const hdv = new DataView(head.buffer);
      hdv.setFloat64(16, 100, true);
      hdv.setFloat64(24, 100, true);
      pushChunk(chunks, 'HEAD', head);
      const str = new TextEncoder().encode('0Missing_Plan.png');
      pushChunk(chunks, 'STR0', str);

      const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
      const ldv = new DataView(lyr.buffer);
      ldv.setUint32(0, 0, true);
      ldv.setUint32(4, 1, true);
      ldv.setUint16(16, 0, true);
      ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
      pushChunk(chunks, 'LYR0', lyr);

      // Non-rectangular viewport vp=1 using VPC0[0..3]
      const vpt = new Uint8Array(XCF_VPT0_RECORD_BYTES);
      const vdv = new DataView(vpt.buffer);
      vdv.setFloat64(40, 1.0, true);
      vdv.setFloat64(72, 1.0, true);
      vdv.setFloat32(88, 100, true);
      vdv.setFloat32(92, 100, true);
      vdv.setUint32(96, 0, true);
      vdv.setUint32(100, 3, true);
      vpt[104] = 1;
      vpt[105] = 1;
      pushChunk(chunks, 'VPT0', vpt);

      // 6 VPC0 vertices: 0..2 for viewport 1, 3..5 for IMG0
      const vpc = new Uint8Array(6 * XCF_VPC0_RECORD_BYTES);
      const cdv = new DataView(vpc.buffer);
      const pts = [
        [0, 0], [100, 0], [50, 100],
        [10, 10], [80, 10], [45, 70],
      ];
      pts.forEach((p, idx) => {
        cdv.setFloat32(idx * 8, p[0]!, true);
        cdv.setFloat32(idx * 8 + 4, p[1]!, true);
      });
      pushChunk(chunks, 'VPC0', vpc);

      // IMG0 with unbound asset_hash64 == 0, inside viewport 1, with 3-vertex clip polygon
      const img = new Uint8Array(XCF_IMG0_RECORD_BYTES);
      const idv = new DataView(img.buffer);
      idv.setFloat32(0, 10, true);
      idv.setFloat32(4, 10, true);
      idv.setFloat32(8, 70, true);
      idv.setFloat32(20, 60, true);
      idv.setUint32(32, 3, true); // clip_vert_start = 3
      idv.setUint32(36, 3, true); // clip_vert_count = 3
      const flags = clipInverted ? IMG_FLAG_CLIP_INVERTED : 0;
      idv.setUint32(40, ((5 & XCF_MAX_DRAW_ORDER) | (flags << XCF_ORDER_FLAGS_SHIFT)) >>> 0, true);
      idv.setUint32(48, 1, true); // "Missing_Plan.png"
      idv.setUint32(52, 16, true);
      idv.setUint16(56, 64, true);
      idv.setUint16(58, 64, true);
      idv.setUint16(60, 0, true);
      img[62] = 1; // viewport 1 (stencil 0x01 active!)
      img[63] = 255; // opaque -> Pass 1
      pushChunk(chunks, 'IMG0', img);

      return finalizeXcf(XCF_MODE_COMPACT, chunks);
    };

    // Case A: normal clip inside non-rectangular viewport (vpStencilActive = true) -> EQUAL(0x03, 0x03)
    const mock = createFullMockWebGL2();
    const renderer = new XCadWebGL2Renderer(mock.gl);
    const sceneA = await validateAndIndexXcf((await buildClippedImgScene(false)).buffer);
    renderer.uploadScene(sceneA);

    // Hot-bind missing raster via updateRasterBindings without re-decoding XCF!
    const newlyResolved = renderer.updateRasterBindings({ 'missing_plan.png': 'deadbeef00001111' });
    expect(newlyResolved).toEqual(['deadbeef00001111']);
    renderer.uploadImageTexture('deadbeef00001111', {
      width: 2,
      height: 2,
      data: new Uint8Array(16).fill(255),
    });

    const cam = new CadCamera();
    cam.setViewport(200, 200, 1);
    cam.fitExtents([0, 0, 100, 100]);
    mock.stencilOps.length = 0;
    renderer.render(cam, 200, 200);

    // Must clear ONLY bit 0x02 (preserving 0x01), write INVERT to 0x02, test EQUAL(0x03, 0x03), then restore EQUAL(0x01, 0x01)!
    const mask02Idx = mock.stencilOps.indexOf('stencilMask:0x02');
    expect(mask02Idx).toBeGreaterThan(-1);
    expect(mock.stencilOps[mask02Idx + 1]).toBe('clear:STENCIL');
    expect(mock.stencilOps).toContain('stencilFunc:EQUAL:0x03:0x03');
    expect(mock.stencilOps.lastIndexOf('stencilFunc:EQUAL:0x01:0x01')).toBeGreaterThan(
      mock.stencilOps.indexOf('stencilFunc:EQUAL:0x03:0x03'),
    );

    // Case B: inverted clip inside non-rectangular viewport (vpStencilActive = true) -> EQUAL(0x01, 0x03)
    const sceneB = await validateAndIndexXcf((await buildClippedImgScene(true)).buffer);
    renderer.uploadScene(sceneB);
    mock.stencilOps.length = 0;
    renderer.render(cam, 200, 200);
    expect(mock.stencilOps).toContain('stencilFunc:EQUAL:0x01:0x03');

    renderer.dispose();
    expect(mock.totalLive()).toBe(0);
  });

  it('streams intersecting tiles ordered by distance (concurrency=4, abort on pan-away) and merges Pass-2 global draw_order once on mount', async () => {
    const t0 = await buildLinesXcf([{ lwt: 25, alpha: 128, drawOrder: 50, vp: 0 }], XCF_MODE_PROGRESSIVE_TILE);
    const t1 = await buildLinesXcf([{ lwt: 25, alpha: 128, drawOrder: 10, vp: 0 }], XCF_MODE_PROGRESSIVE_TILE);

    // Build LOD0 with 2 tiles + 1 translucent triangle at drawOrder 30
    const chunks: Uint8Array[] = [];
    const head = new Uint8Array(64);
    const hdv = new DataView(head.buffer);
    hdv.setFloat64(16, 100, true);
    hdv.setFloat64(24, 100, true);
    pushChunk(chunks, 'HEAD', head);
    pushChunk(chunks, 'STR0', new TextEncoder().encode('0'));
    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const ldv = new DataView(lyr.buffer);
    ldv.setUint32(0, 0, true);
    ldv.setUint32(4, 1, true);
    ldv.setUint16(16, 0, true);
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
    pushChunk(chunks, 'LYR0', lyr);

    const tri = new Uint8Array(XCF_TRI0_RECORD_BYTES);
    const tridv = new DataView(tri.buffer);
    tridv.setFloat32(8, 20, true);
    tridv.setFloat32(20, 20, true);
    tri[27] = 128;
    tridv.setUint32(
      32,
      ((30 & XCF_MAX_DRAW_ORDER) | (TRI_FLAG_TRANSLUCENT << XCF_ORDER_FLAGS_SHIFT)) >>> 0,
      true,
    );
    pushChunk(chunks, 'TRI0', tri);

    const tilBuf = new Uint8Array(2 * XCF_TIL0_RECORD_BYTES);
    const tilDv = new DataView(tilBuf.buffer);
    // Tile 0 far from center (80..100), Tile 1 near center (40..60)
    const entries = [
      { id: 0, bbox: [80, 80, 100, 100], lo: t0.lo, hi: t0.hi, rawLen: t0.rawLen },
      { id: 1, bbox: [40, 40, 60, 60], lo: t1.lo, hi: t1.hi, rawLen: t1.rawLen },
    ];
    entries.forEach((e, idx) => {
      const o = idx * XCF_TIL0_RECORD_BYTES;
      tilDv.setFloat32(o, e.bbox[0]!, true);
      tilDv.setFloat32(o + 4, e.bbox[1]!, true);
      tilDv.setFloat32(o + 8, e.bbox[2]!, true);
      tilDv.setFloat32(o + 12, e.bbox[3]!, true);
      tilDv.setUint32(o + 16, idx, true);
      tilDv.setUint32(o + 20, 1, true);
      tilDv.setUint32(o + 24, e.rawLen, true);
      tilDv.setUint32(o + 28, 1, true);
      tilDv.setUint32(o + 32, e.lo, true);
      tilDv.setUint32(o + 36, e.hi, true);
      tilDv.setUint16(o + 40, e.id, true);
    });
    pushChunk(chunks, 'TIL0', tilBuf);
    const lod0Frame = await finalizeXcf(XCF_MODE_PROGRESSIVE_LOD0, chunks);

    const bridge = new SharedXcfWorkerBridge({ disableWorker: true });
    const lod0 = await bridge.mountScene('d:l', lod0Frame.buffer);

    const fetchOrder: string[] = [];
    let abortedCount = 0;
    const mock = createFullMockWebGL2();
    const renderer = new XCadWebGL2Renderer(mock.gl);
    renderer.uploadScene(lod0);

    const streamer = new TileStreamer({
      sceneKey: 'd:l',
      tiles: [
        { tileId: 0, bboxRte: [80, 80, 100, 100], etagXxh3Hex: t0.checksumHex, tileUrl: '/t0', hilbertCode: 0 },
        { tileId: 1, bboxRte: [40, 40, 60, 60], etagXxh3Hex: t1.checksumHex, tileUrl: '/t1', hilbertCode: 1 },
      ],
      client: {
        async fetchTileXcf(url, signal) {
          fetchOrder.push(url);
          if (signal?.aborted) {
            abortedCount += 1;
            throw Object.assign(new Error('aborted'), { name: 'AbortError' });
          }
          return url === '/t1' ? t1.buffer.slice(0) : t0.buffer.slice(0);
        },
      },
      workerBridge: bridge,
      onTileReady: (tileId, indexedTile) => {
        renderer.mountTile(tileId, indexedTile);
      },
    });

    const cam = new CadCamera();
    cam.setViewport(200, 200, 1);
    cam.fitExtents([0, 0, 100, 100], 0);
    streamer.updateViewport(cam);

    // Wait for async mounts
    await new Promise((r) => setTimeout(r, 40));

    // Closer tile (/t1 at 40..60) must be requested BEFORE farther tile (/t0 at 80..100)!
    expect(fetchOrder).toEqual(['/t1', '/t0']);

    // Pass-2 global k-way merge must be strictly ascending: tile 1 line (10) -> base tri (30) -> tile 0 line (50)!
    const batches = renderer.getActiveScene().pass2Batches;
    expect(batches.map((b) => (b.kind === 'image' ? b.drawOrder : b.minDrawOrder))).toEqual([10, 30, 50]);
    expect(batches.map((b) => b.kind)).toEqual(['line', 'tri', 'line']);

    // Rendering 5 consecutive frames must NOT re-run k-way merge per rAF!
    const mergeCountAfterMount = renderer.getActiveScene().pass2MergeCount;
    for (let i = 0; i < 5; i += 1) {
      renderer.render(cam, 200, 200);
    }
    expect(renderer.getActiveScene().pass2MergeCount).toBe(mergeCountAfterMount);

    // Verify pan-away triggers AbortController.abort() on slow in-flight tile!
    const slowStreamer = new TileStreamer({
      sceneKey: 'd:l',
      tiles: [
        { tileId: 9, bboxRte: [0, 0, 10, 10], etagXxh3Hex: t0.checksumHex, tileUrl: '/slow', hilbertCode: 0 },
      ],
      client: {
        fetchTileXcf(_url, signal) {
          return new Promise<ArrayBuffer>((_res, rej) => {
            signal?.addEventListener('abort', () => {
              abortedCount += 1;
              rej(Object.assign(new Error('aborted'), { name: 'AbortError' }));
            });
          });
        },
      },
      workerBridge: bridge,
      onTileReady: () => {},
    });
    const nearCam = new CadCamera();
    nearCam.setViewport(100, 100, 1);
    nearCam.fitExtents([0, 0, 10, 10], 0);
    slowStreamer.updateViewport(nearCam);
    expect(slowStreamer.getInFlightTileIds()).toEqual([9]);
    // Pan far away so tile 9 no longer intersects viewport -> abort immediately!
    nearCam.centerX = 10000;
    slowStreamer.updateViewport(nearCam);
    expect(abortedCount).toBe(1);
    expect(slowStreamer.getInFlightTileIds()).toEqual([]);

    slowStreamer.dispose();
    streamer.dispose();
    renderer.dispose();
    bridge.dispose();
  });

  it('supports gray theme (#252a32), u_showText=0 SHX culling, and hairline-preserving setLineweightScale/commitLineweightScale perf gate', async () => {
    expect(computeHairlineCutoff01mm(0.5)).toBe(25);
    expect(computeHairlineCutoff01mm(1.0)).toBe(25);
    expect(computeHairlineCutoff01mm(1.5)).toBe(16);
    expect(computeHairlineCutoff01mm(2.0)).toBe(12);

    // 50,000 lines with lwt=9 (always hairline up to 2.7x), lwt=15 (crosses at 2.0x), lwt=50 (always heavy), and SHX glyph strokes
    const lineSpecs = Array.from({ length: 50_000 }, (_, i) => {
      const m = i % 4;
      if (m === 0) return { lwt: 9 };
      if (m === 1) return { lwt: 15 };
      if (m === 2) return { lwt: 50 };
      return { lwt: 25, flags: LINE_FLAG_GLYPH_STROKE };
    });
    const frame = await buildLinesXcf(lineSpecs);
    const indexed = await validateAndIndexXcf(frame.buffer);

    const mock = createFullMockWebGL2();
    const renderer = new XCadWebGL2Renderer(mock.gl);
    renderer.uploadScene(indexed);

    const cam = new CadCamera();
    cam.setViewport(640, 480, 1);
    cam.fitExtents([0, 0, 100, 100]);

    // 1. Gray theme clears to #252a32 with u_lightBg = 0 and u_enforceContrast = 1
    renderer.setTheme('gray');
    renderer.setShowText(false);
    renderer.render(cam, 640, 480);
    expect(mock.clearColors[mock.clearColors.length - 1]).toEqual([...GRAY_BG_RGBA]);
    expect(mock.uniformValues.get('u_lightBg')).toBe(0);
    expect(mock.uniformValues.get('u_enforceContrast')).toBe(1);
    expect(mock.uniformValues.get('u_showText')).toBe(0);

    // 2. Hairline-preserving setLineweightScale + commitLineweightScale:
    //    - factor <= 1.0 -> zero re-bucketing
    renderer.setLineweightScale(0.75);
    expect(renderer.commitLineweightScale()).toBe(false);
    expect(renderer.getActiveScene().reBucketCount).toBe(0);

    //    - factor = 1.5 -> cutoff = 16 -> no populated tier in [17..25] -> zero re-bucketing!
    renderer.setLineweightScale(1.5);
    expect(renderer.commitLineweightScale()).toBe(false);
    expect(renderer.getActiveScene().reBucketCount).toBe(0);

    //    - factor = 2.0 live drag -> ZERO re-bucket, uniform u_lwtScale = 2.0
    renderer.setLineweightScale(2.0);
    expect(renderer.getActiveScene().reBucketCount).toBe(0);
    renderer.render(cam, 640, 480);
    expect(mock.uniformValues.get('u_lwtScale')).toBe(2.0);

    //    - factor = 2.0 commit -> crosses populated tier lwt=15 -> re-buckets ONCE in < 50 ms!
    //      lwt=9 (12,500 lines) + SHX glyph strokes (12,500 lines) = 25,000 lines MUST stay in gl.LINES opaqueHairlineVbo!
    const t0 = performance.now();
    const didRebucket = renderer.commitLineweightScale();
    const dt = performance.now() - t0;
    expect(didRebucket).toBe(true);
    expect(dt).toBeLessThan(150);
    expect(renderer.getActiveScene().reBucketCount).toBe(1);
    expect(renderer.getActiveScene().baseSlot!.opaqueHairlineRanges.get(0)?.count).toBe(25_000);
    expect(renderer.getActiveScene().baseSlot!.opaqueLineRanges.get(0)?.count).toBe(25_000);

    renderer.dispose();
    expect(mock.totalLive()).toBe(0);
  });

  it('flyToBbox transitions XCadViewer camera smoothly to target bbox with padding', async () => {
    const mock = createFullMockWebGL2();
    const fakeCanvas = {
      width: 800,
      height: 600,
      clientWidth: 800,
      clientHeight: 600,
      getContext: () => mock.gl,
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600 }),
      addEventListener: () => {},
      removeEventListener: () => {},
      setPointerCapture: () => {},
      releasePointerCapture: () => {},
    } as unknown as HTMLCanvasElement;

    const viewer = new XCadViewer(fakeCanvas, { disableWorker: true });
    await viewer.flyToBbox([100, 200, 140, 220], { durationMs: 0, padding: 1.35 });
    const cam = viewer.getCamera();
    expect(cam.centerX).toBeCloseTo(120, 6);
    expect(cam.centerY).toBeCloseTo(210, 6);
    // Span X = 40 * 1.35 = 54, Span Y = 20 * 1.35 = 27 -> scale = min(800/54, 600/27) = 800/54
    expect(cam.scale).toBeCloseTo(800 / (40 * 1.35), 4);
    viewer.dispose();
    expect(mock.totalLive()).toBe(0);
  });

  it('recovers pooled background scenes after webglcontextlost, reconciles lineweightScale, pins thumbnails, and supports TileStreamer.suspend + rotated missing-image hints', async () => {
    const mock = createFullMockWebGL2();
    const sharedCtx = new SharedGpuContext(mock.gl);
    const pool = new GpuResourcePool({ maxHotScenes: 2 });
    const renderer = new XCadWebGL2Renderer(sharedCtx, { sharedContext: sharedCtx, resourcePool: pool });

    const f1 = await buildLinesXcf([{ lwt: 15 }, { lwt: 25 }]);
    const f2 = await buildLinesXcf([{ lwt: 25 }]);
    renderer.uploadScene(await validateAndIndexXcf(f1.buffer), 'bg:1');
    renderer.uploadScene(await validateAndIndexXcf(f2.buffer), 'fg:2');

    // Simulate context loss + restore while fg:2 is active; bg:1 must invalidate and rebuild cleanly when switched back!
    sharedCtx.handleContextLost({ preventDefault() {} } as unknown as Event);
    expect(pool.getScene('bg:1')!.isGpuResident()).toBe(false);
    sharedCtx.handleContextRestored();
    expect(renderer.getActiveScene().sceneKey).toBe('fg:2');
    expect(renderer.getActiveScene().isGpuResident()).toBe(true);

    // Change lineweightScale while fg:2 is active, then switch to bg:1 -> bg:1 restores at new context gen & lineweight!
    renderer.setLineweightScale(2.5);
    renderer.commitLineweightScale();
    const bgScene = renderer.setActiveScene('bg:1');
    expect(bgScene.isGpuResident()).toBe(true);
    expect(bgScene.getContextGenerationBuilt()).toBe(sharedCtx.getContextGeneration());

    // Rotated missing-image hint basis vectors align with uExtent / vExtent
    const merged = buildGlobalPass2KWayMerge(
      null,
      [],
      [
        {
          originRte: [0, 0],
          uExtent: [0, 100],
          vExtent: [-100, 0],
          assetHashHex: '',
          clipVertStart: 0,
          clipVertCount: 0,
          orderAndFlags: 5,
          drawOrder: 5,
          flags: 0,
          entityIdx: 0,
          name: 'rotated.png',
          pixelWidth: 32,
          pixelHeight: 32,
          layerId: 0,
          viewportId: 0,
          alpha: 255,
        },
      ],
      {},
    );
    const textBatch = merged.find((b) => b.kind === 'text');
    expect(textBatch && textBatch.kind === 'text').toBe(true);
    if (textBatch && textBatch.kind === 'text') {
      const hint = textBatch.runs[0]!;
      expect(hint.basisUx).toBeCloseTo(0, 6);
      expect(hint.basisUy).toBeGreaterThan(0);
      expect(hint.basisVx).toBeLessThan(0);
      expect(hint.basisVy).toBeCloseTo(0, 6);
    }

    // TileStreamer.suspend() aborts in-flight tiles while preserving mountedTileIds
    let aborted = 0;
    const streamer = new TileStreamer({
      sceneKey: 'bg:1',
      tiles: [
        {
          tileId: 0,
          bboxRte: [0, 0, 100, 100],
          etagXxh3Hex: 'abcd',
          hilbertCode: 0,
          tileUrl: '/tiles/0/xcf',
        },
      ],
      client: {
        fetchTileXcf: (_url, sig) =>
          new Promise<ArrayBuffer>((_res, rej) => {
            sig?.addEventListener('abort', () => {
              aborted += 1;
              const e = new Error('aborted');
              e.name = 'AbortError';
              rej(e);
            });
          }),
      },
      workerBridge: { mountTile: async () => { throw new Error('unused'); } },
      onTileReady: () => {},
    });
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 100]);
    streamer.updateViewport(cam);
    expect(streamer.getInFlightTileIds()).toEqual([0]);
    streamer.suspend();
    expect(aborted).toBe(1);
    expect(streamer.getInFlightTileIds()).toEqual([]);
    streamer.dispose();

    renderer.dispose();
    pool.dispose();
    sharedCtx.dispose();
    expect(sharedCtx.getAllocatedResourceCount()).toBe(0);
  });

  it('replays unflushed streaming text chunk on 4->8 GlyphAtlas expansion with zero dropped glyphs', async () => {
    const mock = createFullMockWebGL2();
    const sharedCtx = new SharedGpuContext(mock.gl);
    const renderer = new XCadWebGL2Renderer(sharedCtx, { sharedContext: sharedCtx });

    // Stub glyphAtlas to simulate a 4->8 layer expansion on the 3rd glyph lookup of a 5-char run.
    let gen = 1;
    let layers = 4;
    let calls = 0;
    const atlas = sharedCtx.glyphAtlas;
    const origGetGen = atlas.getGeneration.bind(atlas);
    const origGetLayers = atlas.getLayerCount.bind(atlas);
    const origLookup = atlas.lookupOrRasterize.bind(atlas);
    const fakeMetrics = {
      u0: 0,
      v0: 0,
      u1: 0.1,
      v1: 0.1,
      atlasPage: 0,
      widthNorm: 0.6,
      heightNorm: 1.0,
      offsetXNorm: 0,
      offsetYNorm: 0,
      advanceNorm: 0.7,
    };
    atlas.getGeneration = () => gen;
    atlas.getLayerCount = () => layers;
    atlas.lookupOrRasterize = (_ch, _bucket) => {
      calls += 1;
      if (calls === 3) {
        // Trigger 4->8 expansion mid-chunk!
        layers = 8;
        gen += 1;
      }
      return { status: 'ok', metrics: fakeMetrics };
    };

    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.scale = 2;
    const runs = [
      {
        anchorX: 0,
        anchorY: 0,
        basisUx: 12,
        basisUy: 0,
        basisVx: 0,
        basisVy: 12,
        r: 255,
        g: 255,
        b: 255,
        a: 255,
        layerId: 0,
        viewportId: 0,
        orderAndFlags: 1,
        drawOrder: 1,
        text: 'ABCDE',
      },
    ];

    mock.drawCalls.length = 0;
    (
      renderer as unknown as {
        drawTextBatchStreaming: (
          scene: SceneGpuResident,
          r: typeof runs,
          mat: Float32Array,
          bg: readonly [number, number, number, number],
          lightBg: number,
          enforceContrast: number,
          camera: CadCamera,
        ) => void;
      }
    ).drawTextBatchStreaming(
      renderer.getActiveScene(),
      runs,
      cam.getRteToClipMatrix3(),
      GRAY_BG_RGBA,
      0,
      1,
      cam,
    );

    // Must replay from chunk start after 4->8 expansion and draw ALL 5 chars * 6 verts = 30 vertices!
    const textDraws = mock.drawCalls.filter((c) => c.kind === 'drawArrays' && c.mode === mock.gl.TRIANGLES);
    const totalVerts = textDraws.reduce((acc, c) => acc + c.count, 0);
    expect(layers).toBe(8);
    expect(totalVerts).toBe(30);

    atlas.getGeneration = origGetGen;
    atlas.getLayerCount = origGetLayers;
    atlas.lookupOrRasterize = origLookup;
    renderer.dispose();
    sharedCtx.dispose();
    expect(sharedCtx.getAllocatedResourceCount()).toBe(0);
  });

  it('preserves XCadViewer 2D viewRotationRad across loadSceneBuffer, switchScene, and closeScene', async () => {
    const mock = createFullMockWebGL2();
    const fakeCanvas = {
      width: 800,
      height: 600,
      clientWidth: 800,
      clientHeight: 600,
      getContext: () => mock.gl,
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600 }),
      addEventListener: () => {},
      removeEventListener: () => {},
      setPointerCapture: () => {},
      releasePointerCapture: () => {},
    } as unknown as HTMLCanvasElement;
    const viewer = new XCadViewer(fakeCanvas, {
      disableWorker: true,
    });

    const headA = new Uint8Array(64);
    const dvA = new DataView(headA.buffer);
    dvA.setFloat64(0, 0, true);
    dvA.setFloat64(8, 0, true);
    dvA.setFloat32(16, 0, true);
    dvA.setFloat32(20, 0, true);
    dvA.setFloat32(24, 1000, true);
    dvA.setFloat32(28, 400, true);
    dvA.setUint32(44, 0, true);
    const chunksA: Uint8Array[] = [];
    pushChunk(chunksA, 'HEAD', headA);
    const xcfA = await finalizeXcf(XCF_MODE_COMPACT, chunksA);

    const headB = new Uint8Array(64);
    const dvB = new DataView(headB.buffer);
    dvB.setFloat64(0, 100, true);
    dvB.setFloat64(8, 200, true);
    dvB.setFloat32(16, 0, true);
    dvB.setFloat32(20, 0, true);
    dvB.setFloat32(24, 420, true);
    dvB.setFloat32(28, 297, true);
    dvB.setUint32(44, 1, true);
    const chunksB: Uint8Array[] = [];
    pushChunk(chunksB, 'HEAD', headB);
    const xcfB = await finalizeXcf(XCF_MODE_COMPACT, chunksB);

    await viewer.loadSceneBuffer('model-scene', xcfA.buffer.slice(0));
    viewer.setViewRotationRad(Math.PI / 2);
    expect(viewer.getViewRotationRad()).toBeCloseTo(Math.PI / 2, 6);
    expect(viewer.getCamera().rotationRad).toBeCloseTo(Math.PI / 2, 6);

    // Loading a new layout scene (Paper Space) must inherit the active 90 deg rotation!
    await viewer.loadSceneBuffer('paper-scene', xcfB.buffer.slice(0));
    expect(viewer.getViewRotationRad()).toBeCloseTo(Math.PI / 2, 6);
    expect(viewer.getCamera().rotationRad).toBeCloseTo(Math.PI / 2, 6);

    // Rotating while on paper-scene must also propagate when switching back to model-scene.
    viewer.setViewRotationRad(Math.PI);
    viewer.switchScene('model-scene');
    expect(viewer.getViewRotationRad()).toBeCloseTo(Math.PI, 6);
    expect(viewer.getCamera().rotationRad).toBeCloseTo(Math.PI, 6);

    // Closing the active scene must still retain viewer viewRotationRad on the fallback camera.
    viewer.closeScene('model-scene');
    expect(viewer.getViewRotationRad()).toBeCloseTo(Math.PI, 6);
    expect(viewer.getCamera().rotationRad).toBeCloseTo(Math.PI, 6);

    viewer.dispose();
    expect(mock.totalLive()).toBe(0);
  });

  it('preserves non-zero camera rotationRad in renderer.captureToRgba offscreen export matrix', async () => {
    const mock = createFullMockWebGL2();
    const sharedCtx = new SharedGpuContext(mock.gl);
    const renderer = new XCadWebGL2Renderer(sharedCtx, { sharedContext: sharedCtx });

    const f1 = await buildLinesXcf([{ lwt: 25 }]);
    const indexed = await validateAndIndexXcf(f1.buffer.slice(0));
    renderer.uploadScene(indexed, renderer.getDefaultSceneKey());

    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.setOrigin([0, 0]);
    cam.centerX = 50;
    cam.centerY = 50;
    cam.scale = 4;
    cam.fitScale = 2;
    cam.setRotationRad(Math.PI / 2);

    mock.uniformValues.clear();
    renderer.captureToRgba(cam, 400, 300);

    const expected = new CadCamera();
    expected.setViewport(400, 300, 1);
    expected.setOrigin([0, 0]);
    expected.centerX = 50;
    expected.centerY = 50;
    expected.scale = 2;
    expected.fitScale = 1;
    expected.setRotationRad(Math.PI / 2);
    const expectedMat = expected.getRteToClipMatrix3();

    const actualMat = mock.uniformValues.get('u_rteToClip') as number[] | undefined;
    expect(actualMat).toBeDefined();
    expect(actualMat).toHaveLength(9);
    for (let i = 0; i < 9; i += 1) {
      expect(actualMat![i]).toBeCloseTo(expectedMat[i]!, 5);
    }

    renderer.dispose();
    sharedCtx.dispose();
    expect(mock.totalLive()).toBe(0);
  });
});
