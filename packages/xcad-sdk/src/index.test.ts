import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  LINE_FLAG_DOT_POINT,
  LINE_FLAG_GLYPH_STROKE,
  XCF_HEADER_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MAX_DRAW_ORDER,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TRI0_RECORD_BYTES,
  computeXcfRawChecksumParts,
  validateAndIndexXcf,
} from 'xcad-wasm-worker';
import {
  CadCamera,
  DEFAULT_GLYPH_FONT_FAMILY,
  GlyphAtlas,
  LAYER_UBO_BYTE_LENGTH,
  SDK_VERSION,
  XCadClient,
  XCadWebGL2Renderer,
  selectQuantizedFontBucket,
} from './index.js';
import { TEXT_FRAG_SRC } from './shaders.js';

interface MockGlTracker {
  gl: WebGL2RenderingContext;
  liveCounts: {
    programs: number;
    vaos: number;
    buffers: number;
    fbos: number;
    renderbuffers: number;
    textures: number;
  };
  totalLive(): number;
  calls: string[];
  uboUpdates: Array<{ offset: number; byteLength: number }>;
  arrayBufferSubDataCount: number;
  renderbufferFormats: number[];
}

function createMockWebGL2Context(): MockGlTracker {
  const liveCounts = {
    programs: 0,
    vaos: 0,
    buffers: 0,
    fbos: 0,
    renderbuffers: 0,
    textures: 0,
  };
  const calls: string[] = [];
  const uboUpdates: Array<{ offset: number; byteLength: number }> = [];
  let arrayBufferSubDataCount = 0;
  const renderbufferFormats: number[] = [];

  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    INVALID_INDEX: 0xffffffff,
    MAX_SAMPLES: 0x8d57,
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
    DEPTH24_STENCIL8: 0x88f0,
    COLOR_ATTACHMENT0: 0x8ce0,
    DEPTH_STENCIL_ATTACHMENT: 0x821a,
    TEXTURE_2D: 0x0de1,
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
    TRIANGLES: 0x0004,
    TRIANGLE_FAN: 0x0006,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    STENCIL_BUFFER_BIT: 0x0400,

    getParameter(p: number) {
      if (p === 0x8d57) return 4;
      return 0;
    },
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => {
      liveCounts.programs += 1;
      return {};
    },
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {
      liveCounts.programs -= 1;
    },
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    getUniformLocation: () => ({}),
    createBuffer: () => {
      liveCounts.buffers += 1;
      return {};
    },
    deleteBuffer: () => {
      liveCounts.buffers -= 1;
    },
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {},
    bufferSubData: (target: number, offset: number, data: ArrayBufferView) => {
      if (target === 0x8a11) {
        uboUpdates.push({ offset, byteLength: data.byteLength });
      } else if (target === 0x8892) {
        arrayBufferSubDataCount += 1;
      }
    },
    createVertexArray: () => {
      liveCounts.vaos += 1;
      return {};
    },
    deleteVertexArray: () => {
      liveCounts.vaos -= 1;
    },
    bindVertexArray: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    createFramebuffer: () => {
      liveCounts.fbos += 1;
      return {};
    },
    deleteFramebuffer: () => {
      liveCounts.fbos -= 1;
    },
    bindFramebuffer: () => {},
    framebufferRenderbuffer: () => {},
    createRenderbuffer: () => {
      liveCounts.renderbuffers += 1;
      return {};
    },
    deleteRenderbuffer: () => {
      liveCounts.renderbuffers -= 1;
    },
    bindRenderbuffer: () => {},
    renderbufferStorageMultisample: (_t: number, _s: number, format: number) => {
      renderbufferFormats.push(format);
    },
    renderbufferStorage: (_t: number, format: number) => {
      renderbufferFormats.push(format);
    },
    createTexture: () => {
      liveCounts.textures += 1;
      return {};
    },
    deleteTexture: () => {
      liveCounts.textures -= 1;
    },
    activeTexture: () => {},
    bindTexture: () => {},
    pixelStorei: () => {},
    texParameteri: () => {},
    texImage2D: () => {},
    texSubImage2D: () => {},
    viewport: () => {},
    enable: (cap: number) => calls.push(`enable:${cap}`),
    disable: (cap: number) => calls.push(`disable:${cap}`),
    colorMask: () => {},
    depthMask: () => {},
    depthFunc: () => {},
    stencilMask: () => {},
    stencilFunc: () => {},
    stencilOp: () => {},
    clearColor: () => {},
    clearDepth: () => {},
    clearStencil: () => {},
    clear: (mask: number) => calls.push(`clear:${mask}`),
    scissor: () => calls.push('scissor'),
    blendFuncSeparate: () => {},
    useProgram: (p: unknown) => calls.push(`useProgram:${p === null ? 'null' : 'obj'}`),
    uniformMatrix3fv: () => {},
    uniform1i: () => {},
    uniform1ui: () => {},
    uniform1f: () => {},
    uniform2f: () => {},
    uniform4f: () => {},
    drawArrays: () => calls.push('drawArrays'),
    drawArraysInstanced: () => calls.push('drawArraysInstanced'),
    blitFramebuffer: () => calls.push('blitFramebuffer'),
  } as unknown as WebGL2RenderingContext;

  return {
    gl,
    liveCounts,
    totalLive: () =>
      liveCounts.programs +
      liveCounts.vaos +
      liveCounts.buffers +
      liveCounts.fbos +
      liveCounts.renderbuffers +
      liveCounts.textures,
    calls,
    uboUpdates,
    get arrayBufferSubDataCount() {
      return arrayBufferSubDataCount;
    },
    renderbufferFormats,
  };
}

async function buildMinimalRawXcf(): Promise<ArrayBuffer> {
  const chunks: Uint8Array[] = [];
  const push = (tag: string, payload: Uint8Array) => {
    const padded = (payload.byteLength + 7) & ~7;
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
  push('HEAD', head);

  push('STR0', new TextEncoder().encode('0'));

  const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
  const ldv = new DataView(lyr.buffer);
  ldv.setUint32(0, 0, true);
  ldv.setUint32(4, 1, true);
  ldv.setUint16(16, 0, true);
  ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
  push('LYR0', lyr);

  const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES);
  const linedv = new DataView(lin.buffer);
  linedv.setFloat32(8, 100, true);
  linedv.setFloat32(12, 100, true);
  linedv.setUint32(24, 1 & XCF_MAX_DRAW_ORDER, true);
  push('LIN0', lin);

  const tri = new Uint8Array(XCF_TRI0_RECORD_BYTES);
  const tridv = new DataView(tri.buffer);
  tridv.setFloat32(8, 50, true);
  tridv.setFloat32(20, 50, true);
  tri[27] = 255;
  tridv.setUint32(32, 2 & XCF_MAX_DRAW_ORDER, true);
  push('TRI0', tri);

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
  dv.setUint16(6, 0, true);
  dv.setUint32(8, chunks.length, true);
  dv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  dv.setUint32(16, lo, true);
  dv.setUint32(20, hi, true);

  const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  frame.set(hdr, 0);
  frame.set(raw, XCF_HEADER_BYTES);
  return frame.buffer;
}

describe('@xcad/sdk', () => {
  it('enforces zero framework dependencies in package.json and src/', () => {
    const pkgDir = path.resolve(import.meta.dirname, '..');
    const pkg = JSON.parse(fs.readFileSync(path.join(pkgDir, 'package.json'), 'utf8')) as {
      dependencies?: Record<string, string>;
      peerDependencies?: Record<string, string>;
    };
    const deps = Object.keys({ ...pkg.dependencies, ...pkg.peerDependencies });
    for (const forbidden of ['vue', 'react', 'react-dom', 'svelte', 'angular']) {
      expect(deps).not.toContain(forbidden);
    }

    const srcDir = path.join(pkgDir, 'src');
    for (const file of fs.readdirSync(srcDir)) {
      if (!file.endsWith('.ts') || file.endsWith('.test.ts')) continue;
      const content = fs.readFileSync(path.join(srcDir, file), 'utf8');
      expect(content).not.toMatch(/from\s+['"](vue|react|svelte)['"]/);
    }
  });

  it('returns real WASM handshake from xcad-core and exposes dispose()/destroy() alias', async () => {
    const pkgDir = path.resolve(import.meta.dirname, '..');
    const pkgJson = JSON.parse(fs.readFileSync(path.join(pkgDir, 'package.json'), 'utf8')) as {
      version: string;
    };
    const client = new XCadClient();
    expect(SDK_VERSION).toBe(pkgJson.version);
    expect(client.isDisposed()).toBe(false);
    await expect(client.getCoreHandshake()).resolves.toBe('XCF1:v1');
    client.destroy();
    expect(client.isDisposed()).toBe(true);
    await expect(client.getCoreHandshake()).rejects.toThrow(/disposed/);
  });

  it('checks server health and throws on HTTP error or invalid payload', async () => {
    const okClient = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090/',
      fetchImpl: async (input) => {
        expect(String(input)).toBe('http://127.0.0.1:8090/api/v1/health');
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      },
    });
    await expect(okClient.checkServerHealth()).resolves.toEqual({
      status: 'ok',
      engine: 'xcad',
      xcfVersion: 1,
    });
    okClient.dispose();

    const failClient = new XCadClient({
      fetchImpl: async () => new Response('Not Found', { status: 404 }),
    });
    await expect(failClient.checkServerHealth()).rejects.toThrow(/404/);
    failClient.dispose();
  });

  it('attaches Authorization Bearer token ONLY on same-origin fetchLayoutXcf requests', async () => {
    const seenHeaders: Array<{ url: string; auth: string | null }> = [];
    const client = new XCadClient({
      baseUrl: 'https://cad.example.com:8443',
      authToken: 'secret-token-123',
      fetchImpl: async (input, init) => {
        const hdrs = new Headers(init?.headers);
        seenHeaders.push({ url: String(input), auth: hdrs.get('Authorization') });
        return new Response(new Uint8Array([1, 2, 3, 4]), { status: 200 });
      },
    });

    await client.fetchLayoutXcf('/api/v1/drawings/d1/layouts/l1/xcf');
    await client.fetchLayoutXcf('https://cad.example.com:8443/api/v1/drawings/d1/layouts/l2/xcf');
    await client.fetchLayoutXcf('https://evil.example.net/steal/xcf');
    await client.fetchLayoutXcf('//evil.example.net/steal/xcf');

    expect(seenHeaders).toEqual([
      {
        url: 'https://cad.example.com:8443/api/v1/drawings/d1/layouts/l1/xcf',
        auth: 'Bearer secret-token-123',
      },
      {
        url: 'https://cad.example.com:8443/api/v1/drawings/d1/layouts/l2/xcf',
        auth: 'Bearer secret-token-123',
      },
      {
        url: 'https://evil.example.net/steal/xcf',
        auth: null,
      },
      {
        url: '//evil.example.net/steal/xcf',
        auth: null,
      },
    ]);
    client.dispose();
  });

  it('maintains Float64 precision for geodetic coordinates and cursor-centered zoom', () => {
    const cam = new CadCamera();
    cam.setViewport(1000, 800, 2);
    cam.setOrigin([50000000, 40000000]);
    cam.fitExtents([50000000, 40000000, 50000100, 40000100], 0.0);

    // Cursor-centered zoom keeps the exact Float64 world point stationary under cursor.
    const cursorX = 320;
    const cursorY = 210;
    const before = cam.screenToWorld(cursorX, cursorY);
    cam.zoomAtScreenPoint(2.5, cursorX, cursorY);
    const after = cam.screenToWorld(cursorX, cursorY);
    expect(Math.abs(after.x - before.x)).toBeLessThan(1e-9);
    expect(Math.abs(after.y - before.y)).toBeLessThan(1e-9);

    // Roundtrip world <-> screen preserves Float64 coordinates accurately.
    const [sx, sy] = cam.worldToScreen(50000042.125, 40000073.5);
    const rt = cam.screenToWorld(sx, sy);
    expect(Math.abs(rt.x - 50000042.125)).toBeLessThan(1e-9);
    expect(Math.abs(rt.y - 40000073.5)).toBeLessThan(1e-9);
  });

  it('quantizes GlyphAtlas font buckets strictly to 32 / 64 / 128 px and includes OS CJK fallbacks', () => {
    expect(selectQuantizedFontBucket(12)).toBe(32);
    expect(selectQuantizedFontBucket(36)).toBe(32);
    expect(selectQuantizedFontBucket(48)).toBe(64);
    expect(selectQuantizedFontBucket(120)).toBe(128);
    expect(DEFAULT_GLYPH_FONT_FAMILY).toContain('NotoSansSC-xCAD');
    expect(DEFAULT_GLYPH_FONT_FAMILY).toContain('PingFang SC');
    expect(DEFAULT_GLYPH_FONT_FAMILY).toContain('Microsoft YaHei');
    expect(DEFAULT_GLYPH_FONT_FAMILY).toContain('Hiragino Sans GB');
    expect(DEFAULT_GLYPH_FONT_FAMILY).toContain('Noto Sans CJK SC');
    expect(DEFAULT_GLYPH_FONT_FAMILY).toContain('sans-serif');
    // TEXT_FRAG_SRC uses 4-tap dFdx/dFdy supersampling clamped strictly inside the 2px glyph padding.
    expect(TEXT_FRAG_SRC).toContain('dFdx(v_uv)');
    expect(TEXT_FRAG_SRC).toContain('dFdy(v_uv)');
    expect(TEXT_FRAG_SRC).toContain('1.25 / 2048.0');
  });

  it('allocates DEPTH24_STENCIL8, toggles 8 KiB Layer UBO in O(1), disables scissor/stencil before clear/blit, and frees 100% of GL handles on destroy()', async () => {
    const mock = createMockWebGL2Context();
    const renderer = new XCadWebGL2Renderer(mock.gl);
    expect(LAYER_UBO_BYTE_LENGTH).toBe(8192);
    expect(renderer.getAllocatedResourceCount()).toBeGreaterThan(0);
    expect(mock.totalLive()).toBe(renderer.getAllocatedResourceCount());

    const rawFrame = await buildMinimalRawXcf();
    const indexed = await validateAndIndexXcf(rawFrame);
    renderer.uploadScene(indexed);

    // O(1) layer toggle updates exactly 4 bytes inside the 8 KiB UBO.
    mock.uboUpdates.length = 0;
    renderer.setLayerVisibility(0, false);
    expect(mock.uboUpdates).toEqual([{ offset: 0, byteLength: 4 }]);
    renderer.setLayerVisibility(65535, false);
    expect(mock.uboUpdates[1]).toEqual({ offset: 8188, byteLength: 4 });

    const cam = new CadCamera();
    cam.setViewport(640, 480, 1);
    cam.fitExtents([0, 0, 100, 100]);
    renderer.render(cam, 640, 480);

    // Verify DEPTH24_STENCIL8 renderbuffer was allocated on fboMsaa.
    expect(mock.renderbufferFormats).toContain(mock.gl.DEPTH24_STENCIL8);
    expect(mock.renderbufferFormats).toContain(mock.gl.RGBA8);

    // Verify SCISSOR_TEST & STENCIL_TEST were explicitly disabled before clear and blitFramebuffer.
    const clearIdx = mock.calls.findIndex((c) => c.startsWith('clear:'));
    expect(clearIdx).toBeGreaterThanOrEqual(2);
    expect(mock.calls.slice(clearIdx - 2, clearIdx)).toEqual([
      `disable:${mock.gl.SCISSOR_TEST}`,
      `disable:${mock.gl.STENCIL_TEST}`,
    ]);
    const blitIdx = mock.calls.indexOf('blitFramebuffer');
    expect(blitIdx).toBeGreaterThanOrEqual(2);
    expect(mock.calls.slice(blitIdx - 2, blitIdx)).toEqual([
      `disable:${mock.gl.SCISSOR_TEST}`,
      `disable:${mock.gl.STENCIL_TEST}`,
    ]);

    // destroy() alias unbinds active GL program and returns GL handle count strictly to 0.
    renderer.destroy();
    expect(mock.calls).toContain('useProgram:null');
    expect(renderer.isDisposed()).toBe(true);
    expect(renderer.getAllocatedResourceCount()).toBe(0);
    expect(mock.totalLive()).toBe(0);
  });

  it('caches Pass-2 text VBO across setLayerVisibility toggles with zero ARRAY_BUFFER re-upload', async () => {
    const chunks: Uint8Array[] = [];
    const push = (tag: string, payload: Uint8Array) => {
      const padded = (payload.byteLength + 7) & ~7;
      const b = new Uint8Array(8 + padded);
      for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
      new DataView(b.buffer).setUint32(4, payload.byteLength, true);
      b.set(payload, 8);
      chunks.push(b);
    };

    const head = new Uint8Array(64);
    const hdv = new DataView(head.buffer);
    hdv.setFloat64(16, 100, true);
    hdv.setFloat64(24, 100, true);
    push('HEAD', head);
    push('STR0', new TextEncoder().encode('0AB'));

    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const ldv = new DataView(lyr.buffer);
    ldv.setUint32(0, 0, true);
    ldv.setUint32(4, 1, true);
    ldv.setUint16(16, 0, true);
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
    push('LYR0', lyr);

    const txt = new Uint8Array(56);
    const tdv = new DataView(txt.buffer);
    tdv.setFloat32(8, 10, true); // basis_u = (10, 0)
    tdv.setFloat32(20, 10, true); // basis_v = (0, 10)
    txt[24] = 255;
    txt[25] = 255;
    txt[26] = 255;
    txt[27] = 255;
    tdv.setUint32(32, 1, true);
    tdv.setUint32(36, 1, true); // "AB"
    tdv.setUint32(40, 2, true);
    tdv.setUint32(44, 0, true);
    tdv.setUint32(48, 1, true);
    push('TXT0', txt);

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
    dv.setUint16(6, 0, true);
    dv.setUint32(8, chunks.length, true);
    dv.setUint32(12, rawLen, true);
    const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
    dv.setUint32(16, lo, true);
    dv.setUint32(20, hi, true);
    const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
    frame.set(hdr, 0);
    frame.set(raw, XCF_HEADER_BYTES);

    const mock = createMockWebGL2Context();
    const renderer = new XCadWebGL2Renderer(mock.gl);
    const indexed = await validateAndIndexXcf(frame.buffer);
    renderer.uploadScene(indexed);

    const cam = new CadCamera();
    cam.setViewport(640, 480, 1);
    cam.fitExtents([0, 0, 100, 100]);

    renderer.render(cam, 640, 480);
    const uploadsAfterFirstRender = mock.arrayBufferSubDataCount;
    expect(uploadsAfterFirstRender).toBe(1);

    // Toggling layer visibility must reuse cached textVbo with ZERO ARRAY_BUFFER re-uploads!
    renderer.setLayerVisibility(0, false);
    renderer.render(cam, 640, 480);
    expect(mock.arrayBufferSubDataCount).toBe(uploadsAfterFirstRender);

    renderer.dispose();
    expect(mock.totalLive()).toBe(0);
  });

  it('partitions opaque hairlines/SHX glyphs (gl.LINES), zero-length & DOT_POINT (gl.POINTS), heavy lineweights, and shrinks empty VBOs on replacement', async () => {
    const buildFrame = async (includeLines: boolean): Promise<ArrayBuffer> => {
      const chunks: Uint8Array[] = [];
      const push = (tag: string, payload: Uint8Array) => {
        const padded = (payload.byteLength + 7) & ~7;
        const b = new Uint8Array(8 + padded);
        for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
        new DataView(b.buffer).setUint32(4, payload.byteLength, true);
        b.set(payload, 8);
        chunks.push(b);
      };

      const head = new Uint8Array(64);
      const hdv = new DataView(head.buffer);
      hdv.setFloat64(16, 100, true);
      hdv.setFloat64(24, 100, true);
      push('HEAD', head);
      push('STR0', new TextEncoder().encode('0'));

      const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
      const ldv = new DataView(lyr.buffer);
      ldv.setUint32(0, 0, true);
      ldv.setUint32(4, 1, true);
      ldv.setUint16(16, 0, true);
      ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
      push('LYR0', lyr);

      if (includeLines) {
        // 5 LIN0 records: (0) thin hairline lwt=25, (1) SHX glyph stroke with lwt=100 (hairline),
        // (2) DOT_POINT, (3) zero-length projected line p0==p1 without DOT_POINT flag (must route to gl.POINTS!),
        // (4) heavy explicit lineweight lwt=50 (instanced quad).
        const lin = new Uint8Array(5 * XCF_LIN0_RECORD_BYTES);
        const linedv = new DataView(lin.buffer);
        const writeLin = (idx: number, x0: number, y0: number, x1: number, y1: number, lwt: number, flags: number, order: number) => {
          const o = idx * XCF_LIN0_RECORD_BYTES;
          linedv.setFloat32(o, x0, true);
          linedv.setFloat32(o + 4, y0, true);
          linedv.setFloat32(o + 8, x1, true);
          linedv.setFloat32(o + 12, y1, true);
          lin[o + 16] = 255;
          lin[o + 17] = 255;
          lin[o + 18] = 255;
          lin[o + 19] = 255;
          lin[o + 23] = lwt;
          linedv.setUint32(o + 24, ((order & XCF_MAX_DRAW_ORDER) | (flags << XCF_ORDER_FLAGS_SHIFT)) >>> 0, true);
        };
        writeLin(0, 0, 0, 50, 0, 25, 0, 1);
        writeLin(1, 0, 10, 50, 10, 100, LINE_FLAG_GLYPH_STROKE, 2);
        writeLin(2, 10, 10, 10, 10, 25, LINE_FLAG_DOT_POINT, 3);
        writeLin(3, 25, 25, 25, 25, 25, 0, 4);
        writeLin(4, 0, 20, 50, 20, 50, 0, 5);
        push('LIN0', lin);
      }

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
      dv.setUint16(6, 0, true);
      dv.setUint32(8, chunks.length, true);
      dv.setUint32(12, rawLen, true);
      const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
      dv.setUint32(16, lo, true);
      dv.setUint32(20, hi, true);
      const frame = new Uint8Array(XCF_HEADER_BYTES + rawLen);
      frame.set(hdr, 0);
      frame.set(raw, XCF_HEADER_BYTES);
      return frame.buffer;
    };

    const mock = createMockWebGL2Context();
    const drawModes: Array<{ mode: number; count: number; instanced: boolean }> = [];
    const bufferSizes = new Map<unknown, number>();
    let boundArrayBuffer: unknown = null;
    const glAny = mock.gl as unknown as Record<string, unknown>;
    glAny['LINES'] = 0x0001;
    glAny['POINTS'] = 0x0000;
    glAny['bindBuffer'] = (target: number, buf: unknown) => {
      if (target === 0x8892) boundArrayBuffer = buf;
    };
    glAny['bufferData'] = (target: number, data: number | ArrayBufferView | null) => {
      if (target === 0x8892 && boundArrayBuffer) {
        const size = typeof data === 'number' ? data : data ? data.byteLength : 0;
        bufferSizes.set(boundArrayBuffer, size);
      }
    };
    glAny['drawArrays'] = (mode: number, _first: number, count: number) => {
      drawModes.push({ mode, count, instanced: false });
      mock.calls.push('drawArrays');
    };
    glAny['drawArraysInstanced'] = (mode: number, _first: number, _count: number, primCount: number) => {
      drawModes.push({ mode, count: primCount, instanced: true });
      mock.calls.push('drawArraysInstanced');
    };

    const renderer = new XCadWebGL2Renderer(mock.gl);
    const fullScene = await validateAndIndexXcf(await buildFrame(true));
    renderer.uploadScene(fullScene);

    const cam = new CadCamera();
    cam.setViewport(640, 480, 1);
    cam.fitExtents([0, 0, 100, 100]);
    renderer.render(cam, 640, 480);

    // 2 hairline segments -> 4 vertices in gl.LINES; 2 dots (DOT_POINT + zero-length) -> 2 vertices in gl.POINTS; 1 heavy -> 1 instanced quad.
    expect(drawModes).toContainEqual({ mode: 0x0001, count: 4, instanced: false });
    expect(drawModes).toContainEqual({ mode: 0x0000, count: 2, instanced: false });
    expect(drawModes).toContainEqual({ mode: 0x0004, count: 1, instanced: true });
    expect([...bufferSizes.values()].some((s) => s > 0)).toBe(true);

    // Replacing with an empty scene must shrink all scene VBOs back to 0 bytes (no stale GPU memory!).
    const emptyScene = await validateAndIndexXcf(await buildFrame(false));
    renderer.uploadScene(emptyScene);
    for (const sz of bufferSizes.values()) {
      expect(sz).toBe(0);
    }

    renderer.destroy();
    expect(renderer.getAllocatedResourceCount()).toBe(0);
    expect(mock.totalLive()).toBe(0);
  });

  it('tracks provisional fallback glyphs for lazy CJK slices, evicts on loadingdone, increments generation, and cleans up listener on dispose', () => {
    const mock = createMockWebGL2Context();
    const listeners = new Map<string, Set<EventListener>>();
    const loadCalls: Array<{ font: string; text?: string }> = [];
    let sliceLoaded = false;

    const fakeFonts = {
      check(_font: string, text?: string): boolean {
        if (text === '渝') return sliceLoaded;
        return true;
      },
      load(font: string, text?: string): Promise<FontFace[]> {
        loadCalls.push({ font, text });
        return Promise.resolve([]);
      },
      addEventListener(type: string, fn: EventListener): void {
        let set = listeners.get(type);
        if (!set) {
          set = new Set();
          listeners.set(type, set);
        }
        set.add(fn);
      },
      removeEventListener(type: string, fn: EventListener): void {
        listeners.get(type)?.delete(fn);
      },
    };

    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    (globalThis as Record<string, unknown>)['document'] = {
      fonts: fakeFonts,
      createElement: () => ({
        width: 256,
        height: 256,
        getContext: () => null,
      }),
    };

    try {
      let invalidationCount = 0;
      const atlas = new GlyphAtlas(mock.gl, DEFAULT_GLYPH_FONT_FAMILY, () => {
        invalidationCount += 1;
      });
      expect(listeners.get('loadingdone')?.size).toBe(1);
      const gen0 = atlas.getGeneration();

      // 1. Before slice finishes loading: rasterizes provisionally and triggers document.fonts.load.
      const r1 = atlas.lookupOrRasterize('渝', 32);
      expect(r1.status).toBe('ok');
      expect(atlas.getGlyphCount()).toBe(1);
      expect(atlas.getProvisionalFallbackCount()).toBe(1);
      expect(loadCalls).toEqual([{ font: '400 32px NotoSansSC-xCAD', text: '渝' }]);

      // 2. When loadingdone fires, provisional fallback keys are evicted, generation increments, and callback fires.
      sliceLoaded = true;
      for (const fn of listeners.get('loadingdone') ?? []) {
        fn({} as Event);
      }
      expect(atlas.getProvisionalFallbackCount()).toBe(0);
      expect(atlas.getGlyphCount()).toBe(0);
      expect(atlas.getGeneration()).toBe(gen0 + 1);
      expect(invalidationCount).toBe(1);

      // 3. Re-rasterizing now that slice is loaded does NOT mark provisional or trigger another load.
      const r2 = atlas.lookupOrRasterize('渝', 32);
      expect(r2.status).toBe('ok');
      expect(atlas.getProvisionalFallbackCount()).toBe(0);
      expect(loadCalls.length).toBe(1);

      // 4. dispose() removes the loadingdone event listener cleanly.
      atlas.dispose();
      expect(listeners.get('loadingdone')?.size).toBe(0);
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('evicts only provisional glyphs whose font slice is ready and polls HTTP 202 in fetchLayoutXcf', async () => {
    // 1. Selective provisional eviction per character on loadingdone.
    const mock = createMockWebGL2Context();
    const listeners = new Map<string, Set<EventListener>>();
    const loadedChars = new Set<string>();
    const fakeFonts = {
      check(_font: string, text?: string): boolean {
        if (text === '渝' || text === '师') return loadedChars.has(text);
        return true;
      },
      load(): Promise<FontFace[]> {
        return Promise.resolve([]);
      },
      addEventListener(type: string, fn: EventListener): void {
        let set = listeners.get(type);
        if (!set) {
          set = new Set();
          listeners.set(type, set);
        }
        set.add(fn);
      },
      removeEventListener(type: string, fn: EventListener): void {
        listeners.get(type)?.delete(fn);
      },
    };
    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    (globalThis as Record<string, unknown>)['document'] = {
      fonts: fakeFonts,
      createElement: () => ({ width: 256, height: 256, getContext: () => null }),
    };
    try {
      const atlas = new GlyphAtlas(mock.gl, DEFAULT_GLYPH_FONT_FAMILY);
      atlas.lookupOrRasterize('渝', 32);
      atlas.lookupOrRasterize('师', 32);
      expect(atlas.getProvisionalFallbackCount()).toBe(2);
      expect(atlas.getGlyphCount()).toBe(2);

      // Only '渝' finishes loading; '师' must stay cached and provisional.
      loadedChars.add('渝');
      for (const fn of listeners.get('loadingdone') ?? []) {
        fn({} as Event);
      }
      expect(atlas.getProvisionalFallbackCount()).toBe(1);
      expect(atlas.getGlyphCount()).toBe(1);

      // When '师' finishes loading, the remaining provisional key evicts.
      loadedChars.add('师');
      for (const fn of listeners.get('loadingdone') ?? []) {
        fn({} as Event);
      }
      expect(atlas.getProvisionalFallbackCount()).toBe(0);
      expect(atlas.getGlyphCount()).toBe(0);
      atlas.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }

    // 2. XCadClient.fetchLayoutXcf polls HTTP 202 (honoring Retry-After) until 200 OK.
    let callCount = 0;
    const xcfBytes = new Uint8Array([0x58, 0x43, 0x46, 0x31]);
    const mockFetch: typeof fetch = async () => {
      callCount += 1;
      if (callCount < 3) {
        return new Response(JSON.stringify({ status: 'building' }), {
          status: 202,
          headers: { 'Retry-After': '0.01', 'Cache-Control': 'no-store' },
        });
      }
      return new Response(xcfBytes, {
        status: 200,
        headers: { 'Content-Type': 'application/octet-stream' },
      });
    };
    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });
    const buf = await client.fetchLayoutXcf('/api/v1/drawings/d1/layouts/l1/xcf');
    expect(callCount).toBe(3);
    expect(new Uint8Array(buf)).toEqual(xcfBytes);
    client.dispose();
  });
});
