import { describe, expect, it, vi } from 'vitest';
import { XCadClient } from './index.js';
import {
  LAYER_FLAG_PLOTTABLE,
  LAYER_FLAG_VISIBLE,
  XCF_HEADER_BYTES,
  XCF_IMG0_RECORD_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MODE_COMPACT,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TRI0_RECORD_BYTES,
  TRI_FLAG_WIPEOUT,
  computeXcfRawChecksumParts,
  validateAndIndexXcf,
} from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import { composeCapturedImage, finalizeCaptureCanvas, resolveCaptureDimensions } from './capture.js';
import { SharedGpuContext } from './gpu-context.js';
import { XCadWebGL2Renderer } from './renderer.js';
import { IMAGE_FRAG_SRC } from './shaders.js';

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

async function buildSceneWithWipeoutAndImage() {
  const chunks: Uint8Array[] = [];
  const head = new Uint8Array(64);
  const hdv = new DataView(head.buffer);
  hdv.setFloat64(0, 0, true);
  hdv.setFloat64(8, 0, true);
  hdv.setFloat64(16, 100, true);
  hdv.setFloat64(24, 100, true);
  hdv.setFloat64(32, 0, true);
  hdv.setFloat64(40, 0, true);
  hdv.setFloat32(48, 1.0, true);
  hdv.setUint16(52, 4, true);
  pushChunk(chunks, 'HEAD', head);

  // STR0 pool with layer names + image basename
  const strParts = ['0', 'DEFPOINTS', 'site.png'];
  const enc = new TextEncoder();
  const strBufs = strParts.map((s) => enc.encode(s));
  const offsets: number[] = [];
  let totalStr = 0;
  for (const b of strBufs) {
    offsets.push(totalStr);
    totalStr += b.byteLength;
  }
  const strPool = new Uint8Array(totalStr);
  strBufs.forEach((b, i) => strPool.set(b, offsets[i]!));
  pushChunk(chunks, 'STR0', strPool);

  // Two layers: layer 0 (plottable + visible), layer 1 (non-plottable + visible)
  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES * 2);
  const ldv = new DataView(lyr.buffer);
  ldv.setUint32(0, offsets[0]!, true);
  ldv.setUint32(4, strBufs[0]!.byteLength, true);
  ldv.setUint32(12, 0xff0000ff, true);
  ldv.setUint16(16, 0, true);
  ldv.setUint16(18, LAYER_FLAG_VISIBLE | LAYER_FLAG_PLOTTABLE, true);

  const off1 = XCF_LYR0_RECORD_BYTES;
  ldv.setUint32(off1 + 0, offsets[1]!, true);
  ldv.setUint32(off1 + 4, strBufs[1]!.byteLength, true);
  ldv.setUint32(off1 + 12, 0x00ff00ff, true);
  ldv.setUint16(off1 + 16, 1, true);
  ldv.setUint16(off1 + 18, LAYER_FLAG_VISIBLE, true); // NOT plottable
  pushChunk(chunks, 'LYR0', lyr);

  // One colored line on layer 0
  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const lindv = new DataView(lin.buffer);
  lindv.setFloat32(0, 0, true);
  lindv.setFloat32(4, 0, true);
  lindv.setFloat32(8, 100, true);
  lindv.setFloat32(12, 50, true);
  lindv.setUint32(16, 0xff0000ff, true);
  lindv.setUint32(20, 0, true); // layer 0
  lindv.setUint32(24, 1, true); // drawOrder 1
  pushChunk(chunks, 'LIN0', lin);

  // One WIPEOUT triangle on layer 0
  const tri = new Uint8Array(XCF_TRI0_RECORD_BYTES);
  const tridv = new DataView(tri.buffer);
  tridv.setFloat32(0, 10, true);
  tridv.setFloat32(4, 10, true);
  tridv.setFloat32(8, 40, true);
  tridv.setFloat32(12, 10, true);
  tridv.setFloat32(16, 25, true);
  tridv.setFloat32(20, 40, true);
  tridv.setUint32(24, 0xffffffff, true);
  tridv.setUint32(28, 0, true);
  tridv.setUint32(32, 2 | (TRI_FLAG_WIPEOUT << XCF_ORDER_FLAGS_SHIFT), true);
  pushChunk(chunks, 'TRI0', tri);

  // One IMG0 raster on layer 0
  const img = new Uint8Array(XCF_IMG0_RECORD_BYTES);
  const idv = new DataView(img.buffer);
  idv.setFloat32(0, 50, true);
  idv.setFloat32(4, 10, true);
  idv.setFloat32(8, 30, true);
  idv.setFloat32(12, 0, true);
  idv.setFloat32(16, 0, true);
  idv.setFloat32(20, 30, true);
  idv.setUint32(24, 0x11223344, true); // asset hash lo
  idv.setUint32(28, 0x55667788, true); // asset hash hi
  idv.setUint32(32, 0, true); // clip_vert_start
  idv.setUint32(36, 0, true); // clip_vert_count
  idv.setUint32(40, 3, true); // order_and_flags (drawOrder=3)
  idv.setUint32(48, offsets[2]!, true); // name_str_off
  idv.setUint32(52, strBufs[2]!.byteLength, true); // name_str_len
  idv.setUint16(56, 32, true); // pixel_w
  idv.setUint16(58, 32, true); // pixel_h
  idv.setUint16(60, 0, true); // layer_id = 0
  img[62] = 0; // viewport_id = 0
  img[63] = 255; // alpha = 255 (opaque Pass 1)
  pushChunk(chunks, 'IMG0', img);

  const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
  const raw = new Uint8Array(rawLen);
  let pos = 0;
  for (const c of chunks) {
    raw.set(c, pos);
    pos += c.byteLength;
  }
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  hdr[0] = 'X'.charCodeAt(0);
  hdr[1] = 'C'.charCodeAt(0);
  hdr[2] = 'F'.charCodeAt(0);
  hdr[3] = '1'.charCodeAt(0);
  const dv = new DataView(hdr.buffer);
  dv.setUint16(4, 1, true);
  dv.setUint16(6, XCF_MODE_COMPACT, true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);
  const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  frame.set(hdr, 0);
  frame.set(raw, XCF_HEADER_BYTES);
  return validateAndIndexXcf(frame.buffer);
}

function createCaptureMockWebGL2(maxRenderbufferSize = 4096, maxSamples = 4) {
  let boundReadFbo: unknown = null;
  let boundDrawFbo: unknown = null;
  let boundFbo: unknown = null;
  const msaaSamplesUsed: number[] = [];
  const blitCalls: Array<{ src: unknown; dst: unknown; w: number; h: number }> = [];
  const readPixelSources: unknown[] = [];
  const uniformCalls = new Map<string, unknown[]>();
  const clearColors: Array<[number, number, number, number]> = [];
  const uboUploads: Uint32Array[] = [];

  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    INVALID_INDEX: 0xffffffff,
    MAX_SAMPLES: 0x8d57,
    MAX_RENDERBUFFER_SIZE: 0x84e8,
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
    TEXTURE1: 0x84c1,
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
    FUNC_ADD: 0x8006,
    MAX: 0x8008,
    POINTS: 0x0000,
    LINES: 0x0001,
    TRIANGLES: 0x0004,
    TRIANGLE_FAN: 0x0006,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    STENCIL_BUFFER_BIT: 0x0400,

    getParameter(p: number) {
      if (p === 0x8d57) return maxSamples;
      if (p === 0x84e8) return maxRenderbufferSize;
      if (p === 0x88ff) return 256;
      return 0;
    },
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => ({ id: Math.random() }),
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {},
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    getUniformLocation: (_prog: unknown, name: string) => ({ name }),
    createFramebuffer: () => ({ kind: 'fbo', id: Math.random() }),
    deleteFramebuffer: () => {},
    createRenderbuffer: () => ({ kind: 'rb', id: Math.random() }),
    deleteRenderbuffer: () => {},
    createTexture: () => ({ kind: 'tex', id: Math.random() }),
    deleteTexture: () => {},
    createVertexArray: () => ({ kind: 'vao', id: Math.random() }),
    deleteVertexArray: () => {},
    createBuffer: () => ({ kind: 'buf', id: Math.random() }),
    deleteBuffer: () => {},
    bindFramebuffer(target: number, fbo: unknown) {
      if (target === 0x8ca8) {
        boundReadFbo = fbo;
      } else if (target === 0x8ca9) {
        boundDrawFbo = fbo;
      } else {
        boundFbo = fbo;
        boundReadFbo = fbo;
        boundDrawFbo = fbo;
      }
    },
    bindRenderbuffer: () => {},
    renderbufferStorageMultisample(_t: number, samples: number) {
      msaaSamplesUsed.push(samples);
    },
    renderbufferStorage: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    blitFramebuffer(_sx0: number, _sy0: number, sx1: number, sy1: number) {
      blitCalls.push({ src: boundReadFbo, dst: boundDrawFbo, w: sx1, h: sy1 });
    },
    readPixels(_x: number, _y: number, w: number, h: number, _fmt: number, _t: number, out: Uint8Array) {
      readPixelSources.push(boundReadFbo);
      // Fill recognizable pure-white top row vs blue bottom row for Y-flip verification.
      for (let i = 0; i < w * h * 4; i += 4) {
        out[i] = 255;
        out[i + 1] = 255;
        out[i + 2] = 255;
        out[i + 3] = 255;
      }
    },
    bindTexture: () => {},
    activeTexture: () => {},
    texParameteri: () => {},
    texImage2D: () => {},
    texStorage3D: () => {},
    texSubImage3D: () => {},
    pixelStorei: () => {},
    bindVertexArray: () => {},
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData(_target: number, data: ArrayBufferView | number) {
      if (data instanceof Uint32Array) {
        uboUploads.push(new Uint32Array(data));
      }
    },
    bufferSubData(_target: number, _offset: number, data: ArrayBufferView) {
      if (data instanceof Uint32Array) {
        uboUploads.push(new Uint32Array(data));
      }
    },
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    useProgram: () => {},
    uniformMatrix3fv: () => {},
    uniform1i(loc: { name: string } | null, v: number) {
      if (!loc) return;
      const arr = uniformCalls.get(loc.name) ?? [];
      arr.push(v);
      uniformCalls.set(loc.name, arr);
    },
    uniform1ui: () => {},
    uniform1f: () => {},
    uniform2f: () => {},
    uniform4f(loc: { name: string } | null, r: number, g: number, b: number, a: number) {
      if (!loc) return;
      const arr = uniformCalls.get(loc.name) ?? [];
      arr.push([r, g, b, a]);
      uniformCalls.set(loc.name, arr);
    },
    viewport: () => {},
    scissor: () => {},
    enable: () => {},
    disable: () => {},
    depthFunc: () => {},
    depthMask: () => {},
    colorMask: () => {},
    stencilFunc: () => {},
    stencilOp: () => {},
    stencilMask: () => {},
    blendEquation: () => {},
    blendFuncSeparate: () => {},
    clearColor(r: number, g: number, b: number, a: number) {
      clearColors.push([r, g, b, a]);
    },
    clearDepth: () => {},
    clearStencil: () => {},
    clear: () => {},
    drawArrays: () => {},
    drawArraysInstanced: () => {},
  };

  return {
    gl: gl as unknown as WebGL2RenderingContext,
    msaaSamplesUsed,
    blitCalls,
    readPixelSources,
    uniformCalls,
    clearColors,
    uboUploads,
    getBoundFbo: () => boundFbo,
  };
}

describe('O-02 / O-04 transient capture FBO, monochrome print shaders, and composite capture', () => {
  it('withTransientCaptureFbo clamps size, selects adaptive MSAA, blits before readPixels, and leaks ZERO handles', () => {
    const mock = createCaptureMockWebGL2(4096, 4);
    const sharedBytesSpy = vi.fn();
    const ctx = new SharedGpuContext(mock.gl, { onSharedBytesChanged: sharedBytesSpy });
    ctx.ensureFramebuffers(800, 600);
    sharedBytesSpy.mockClear();

    const beforeCount = ctx.getAllocatedResourceCount();
    const beforeMainSize = ctx.getFramebufferSize();

    // 1. Regular size (1024x768) uses 4x MSAA, blits into resolve FBO, reads from resolve FBO.
    let seenFbo: WebGLFramebuffer | null = null;
    const cap1 = ctx.withTransientCaptureFbo(1024, 768, undefined, (fbo, w, h) => {
      seenFbo = fbo;
      expect(w).toBe(1024);
      expect(h).toBe(768);
    });
    expect(cap1.width).toBe(1024);
    expect(cap1.height).toBe(768);
    expect(cap1.samples).toBe(4);
    expect(mock.blitCalls).toHaveLength(1);
    expect(mock.blitCalls[0]!.src).toBe(seenFbo);
    expect(mock.readPixelSources[0]).toBe(mock.blitCalls[0]!.dst);
    expect(mock.readPixelSources[0]).not.toBe(seenFbo);
    expect(ctx.getAllocatedResourceCount()).toBe(beforeCount);
    expect(ctx.getFramebufferSize()).toEqual(beforeMainSize);
    expect(sharedBytesSpy).not.toHaveBeenCalled();

    // 2. High-res (> 2048*2048, e.g. 6000x3000) clamps to <= 4096 preserving aspect and drops to 2x MSAA!
    const cap2 = ctx.withTransientCaptureFbo(6000, 3000, undefined, (_fbo, w, h) => {
      expect(w).toBe(4096);
      expect(h).toBe(2048);
    });
    expect(cap2.samples).toBe(2);
    expect(ctx.getAllocatedResourceCount()).toBe(beforeCount);

    // 3. Even when drawFn throws, transient handles are freed in `finally` with zero leaks!
    expect(() =>
      ctx.withTransientCaptureFbo(512, 512, 4, () => {
        throw new Error('simulated draw error');
      }),
    ).toThrow('simulated draw error');
    expect(ctx.getAllocatedResourceCount()).toBe(beforeCount);
    expect(sharedBytesSpy).not.toHaveBeenCalled();

    ctx.dispose();
  });

  it('IMAGE_FRAG_SRC computes perceptual luminance grayscale when u_monochrome != 0', () => {
    expect(IMAGE_FRAG_SRC).toContain('uniform int u_monochrome');
    expect(IMAGE_FRAG_SRC).toContain('0.2126');
    expect(IMAGE_FRAG_SRC).toContain('0.7152');
    expect(IMAGE_FRAG_SRC).toContain('0.0722');
  });

  it('monochrome capture from dark theme sets pure white paper + black vector override + IMG0 monochrome + plottable filter', async () => {
    const mock = createCaptureMockWebGL2(4096, 4);
    const ctx = new SharedGpuContext(mock.gl);
    const renderer = new XCadWebGL2Renderer(mock.gl, { sharedContext: ctx, theme: 'dark' });
    const indexed = await buildSceneWithWipeoutAndImage();
    renderer.uploadScene(indexed, 'doc1:model');
    // Bind a mock image texture so imageProg draw path executes.
    renderer.uploadImageTexture(
      '5566778811223344',
      { width: 2, height: 2, data: new Uint8Array(16).fill(200) },
      'doc1:model',
    );

    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 100]);

    const beforeHandles = ctx.getAllocatedResourceCount();
    const res = renderer.captureToRgba(cam, 640, 480, {
      plotStyle: 'monochrome',
      plottableOnly: true,
    });
    expect(res.width).toBe(640);
    expect(res.height).toBe(480);
    expect(ctx.getAllocatedResourceCount()).toBe(beforeHandles);

    // Pure white paper background + lightBg=1 + enforceContrast=0 so WIPEOUT erases to pure white!
    const lastClear = mock.clearColors[mock.clearColors.length - 1];
    expect(lastClear).toEqual([1, 1, 1, 1]);
    expect(mock.uniformCalls.get('u_lightBg')).toContain(1);
    expect(mock.uniformCalls.get('u_enforceContrast')).toContain(0);
    expect(mock.uniformCalls.get('u_bgColor')).toContainEqual([1, 1, 1, 1]);
    expect(mock.uniformCalls.get('u_colorOverride')).toContainEqual([0, 0, 0, 1]);
    expect(mock.uniformCalls.get('u_monochrome')).toContain(1);

    // Layer 1 (non-plottable) was temporarily masked out (bit 1 = 0) during capture, then restored (bit 1 = 1)!
    expect(mock.uboUploads.length).toBeGreaterThanOrEqual(2);
    const maskedWord = mock.uboUploads[mock.uboUploads.length - 2]![0]!;
    const restoredWord = mock.uboUploads[mock.uboUploads.length - 1]![0]!;
    expect(maskedWord & 0b11).toBe(0b01);
    expect(restoredWord & 0b11).toBe(0b11);

    renderer.dispose();
    ctx.dispose();
  });

  it('composeCapturedImage layers overlays and enforces B-17 watermark when locked even with includeWatermark=false', () => {
    expect(resolveCaptureDimensions(8000, 4000, 4096)).toEqual({ width: 4096, height: 2048 });

    const ops: string[] = [];
    const mockCtx2d = {
      putImageData: vi.fn(() => ops.push('putImageData')),
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      rotate: vi.fn(),
      fillText: vi.fn(() => ops.push('watermark')),
      fillStyle: '',
      font: '',
      textAlign: 'center',
      textBaseline: 'middle',
    } as unknown as CanvasRenderingContext2D;

    const pixels = new Uint8ClampedArray(64 * 64 * 4).fill(255);
    const res = composeCapturedImage(
      mockCtx2d,
      { width: 64, height: 64, pixels },
      {
        includeWatermark: false,
        watermarkEnforced: true,
        watermarkConfig: { enabled: false, user: '审图员A', docTitle: 'A-01' },
        drawMarkups: () => ops.push('markups'),
        drawMeasurements: () => ops.push('measurements'),
      },
    );
    expect(res.watermarkApplied).toBe(true);
    expect(ops[0]).toBe('putImageData');
    expect(ops).toContain('markups');
    expect(ops).toContain('measurements');
    expect(ops[ops.length - 1]).toBe('watermark');
  });

  it('XCadClient.setAuthToken injects Authorization header in memory and getEmbedConfig queries pre-auth endpoint', async () => {
    const authHeaders: Array<string | null> = [];
    const urls: string[] = [];
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        urls.push(String(input));
        const headers = new Headers(init?.headers);
        authHeaders.push(headers.get('Authorization'));
        if (String(input).endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: true,
              embedAllowedOrigins: ['https://host.example.com'],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response(
          JSON.stringify({
            authMode: 'bearer',
            user: {
              sub: 'u-1',
              displayName: 'Host',
              roleLabel: '校审',
              capabilities: ['drawing:read', 'drawing:export'],
            },
            watermarkEnforced: true,
            docScope: 'doc-scoped-99',
            embedAllowedOrigins: ['https://host.example.com'],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      },
    });

    const embedCfg = await client.getEmbedConfig();
    expect(embedCfg.authMode).toBe('bearer');
    expect(embedCfg.watermarkEnforced).toBe(true);
    expect(embedCfg.embedAllowedOrigins).toEqual(['https://host.example.com']);
    expect(authHeaders[0]).toBeNull();

    client.setAuthToken('v2.secret-token-xyz');
    const session = await client.getSession();
    expect(session.userName).toBe('Host');
    expect(session.watermarkEnforced).toBe(true);
    expect(session.docScope).toBe('doc-scoped-99');
    expect(authHeaders[1]).toBe('Bearer v2.secret-token-xyz');
    expect(urls).toEqual([
      'http://127.0.0.1:8090/api/v1/embed/config',
      'http://127.0.0.1:8090/api/v1/session',
    ]);
  });

  it('withTransientCaptureFbo checks framebuffer completeness and leaks zero handles on partial allocation or incomplete FBO', () => {
    const mock = createCaptureMockWebGL2(4096, 4);
    const gl = mock.gl as unknown as WebGL2RenderingContext & {
      FRAMEBUFFER_COMPLETE: number;
      checkFramebufferStatus: () => number;
    };
    gl.FRAMEBUFFER_COMPLETE = 0x8cd5;
    gl.checkFramebufferStatus = () => 0x8cd6; // FRAMEBUFFER_INCOMPLETE_ATTACHMENT

    const ctx = new SharedGpuContext(gl);
    const beforeHandles = ctx.getAllocatedResourceCount();
    expect(() =>
      ctx.withTransientCaptureFbo(256, 256, 4, () => {
        // should never draw on incomplete FBO
      }),
    ).toThrow(/incomplete/i);
    expect(ctx.getAllocatedResourceCount()).toBe(beforeHandles);

    // Partial allocation failure: 2nd createRenderbuffer returns null -> already-allocated FBO + 1st RBO are freed with 0 leaks!
    gl.checkFramebufferStatus = () => 0x8cd5;
    let rbCalls = 0;
    const origCreateRb = gl.createRenderbuffer;
    gl.createRenderbuffer = () => {
      rbCalls += 1;
      if (rbCalls === 2) return null;
      return origCreateRb.call(gl);
    };
    expect(() =>
      ctx.withTransientCaptureFbo(256, 256, 4, () => {
        // should never draw on partial allocation failure
      }),
    ).toThrow(/Renderbuffer/i);
    expect(ctx.getAllocatedResourceCount()).toBe(beforeHandles);
    gl.createRenderbuffer = origCreateRb;
    ctx.dispose();
  });

  it('finalizeCaptureCanvas rejects instead of leaking unmarked fallbackPixels when watermark is enforced and 2D readback fails', async () => {
    const mockCanvas = {
      width: 16,
      height: 16,
      getContext: () => ({
        getImageData: () => {
          throw new Error('tainted canvas');
        },
      }),
      toDataURL: () => '',
    } as unknown as HTMLCanvasElement;

    const rawPixels = new Uint8ClampedArray(16 * 16 * 4).fill(200);
    await expect(
      finalizeCaptureCanvas(mockCanvas, rawPixels, true, 'image/png', undefined, true),
    ).rejects.toThrow(/watermarked/i);
  });
});
