import { describe, expect, it } from 'vitest';
import {
  LAYER_FLAG_VISIBLE,
  LINE_FLAG_GLYPH_STROKE,
  TEXT_DECOR_BOLD,
  TEXT_DECOR_ITALIC,
  XCF_HEADER_BYTES,
  XCF_LIN0_RECORD_BYTES,
  XCF_LYR0_RECORD_BYTES,
  XCF_MODE_COMPACT,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TXT0_RECORD_BYTES,
  computeXcfRawChecksumParts,
  validateAndIndexXcf,
} from 'xcad-wasm-worker';
import {
  CadCamera,
  GlyphAtlas,
  TEXT_VERTEX_STRIDE,
  XCadClient,
  XCadViewer,
  XCadWebGL2Renderer,
  computeCadCharAdvanceNorm,
  isCadCjkChar,
  makeGlyphFontKey,
  normalizeCanonicalFontFamily,
  resolveGlyphFontStack,
  type DrawingDetailDto,
  type GlyphFontStyle,
} from './index.js';

function createMockGl() {
  let nextTexId = 1;
  const subUploads: Array<{ z: number; w: number; h: number }> = [];
  const gl = {
    TEXTURE_2D: 0x0de1,
    TEXTURE_2D_ARRAY: 0x8c1a,
    MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
    UNPACK_ALIGNMENT: 0x0cf5,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    CLAMP_TO_EDGE: 0x812f,
    R8: 0x8229,
    RED: 0x1903,
    UNSIGNED_BYTE: 0x1401,
    getParameter: (p: number) => (p === 0x88ff ? 64 : 0),
    createTexture: () => ({ id: nextTexId++ }) as unknown as WebGLTexture,
    deleteTexture: () => {},
    bindTexture: () => {},
    pixelStorei: () => {},
    texParameteri: () => {},
    texImage3D: () => {},
    texSubImage3D: (
      _target: number,
      _level: number,
      _x: number,
      _y: number,
      z: number,
      w: number,
      h: number,
    ) => {
      subUploads.push({ z, w, h });
    },
  } as unknown as WebGL2RenderingContext;
  return { gl, subUploads };
}

describe('GlyphAtlas CJK font stacks, style cache keys, WebFont eviction, and U+25CB guard', () => {
  it('resolves cross-platform CJK font stacks without YaHei ahead of SimSun/SimHei/FangSong/KaiTi and caches by fontKey:bucket:char', () => {
    const simSun = resolveGlyphFontStack('SimSun');
    const simHei = resolveGlyphFontStack('SimHei');
    const fangSong = resolveGlyphFontStack('FangSong');
    const kaiTi = resolveGlyphFontStack('KaiTi');

    expect(simSun).toContain("'SimSun'");
    expect(simSun).toContain("'NotoSansSC-xCAD'");
    expect(simSun).not.toContain('Microsoft YaHei');

    expect(simHei).toContain("'SimHei'");
    expect(simHei).toContain("'NotoSansSC-xCAD'");
    expect(simHei).not.toContain('Microsoft YaHei');

    expect(fangSong).toContain("'FangSong'");
    expect(fangSong).toContain("'NotoSansSC-xCAD'");
    expect(fangSong).not.toContain('Microsoft YaHei');

    expect(kaiTi).toContain("'KaiTi'");
    expect(kaiTi).toContain("'NotoSansSC-xCAD'");
    expect(kaiTi).not.toContain('Microsoft YaHei');

    expect(makeGlyphFontKey()).toBe('default');
    expect(makeGlyphFontKey({ fontFamily: 'SimSun' })).toBe('SimSun');
    expect(makeGlyphFontKey({ fontFamily: 'SimHei', bold: true, italic: true })).toBe('SimHei|bi');

    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    const recordedFonts: string[] = [];
    const fakeCtx = {
      font: '',
      textBaseline: '',
      textAlign: '',
      fillStyle: '',
      clearRect: () => {},
      measureText: () => ({ width: 64 }),
      fillText: () => {
        recordedFonts.push(fakeCtx.font);
      },
      getImageData: (_x: number, _y: number, w: number, h: number) => {
        const out = new Uint8ClampedArray(w * h * 4);
        for (let y = 10; y < 60; y += 1) {
          for (let x = 10; x < 60; x += 1) {
            out[(y * w + x) * 4 + 3] = 255;
          }
        }
        return { data: out, width: w, height: h };
      },
    };
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
    };

    try {
      const mock = createMockGl();
      const atlas = new GlyphAtlas(mock.gl);

      const styleSimSun: GlyphFontStyle = { fontFamily: 'SimSun' };
      const styleSimHei: GlyphFontStyle = { fontFamily: 'SimHei' };
      const styleSimHeiBI: GlyphFontStyle = { fontFamily: 'SimHei', bold: true, italic: true };

      const r1 = atlas.lookupOrRasterize('建', 64, styleSimSun);
      const r2 = atlas.lookupOrRasterize('建', 64, styleSimHei);
      const r3 = atlas.lookupOrRasterize('建', 64, styleSimHeiBI);
      const r4 = atlas.lookupOrRasterize('建', 64, styleSimSun); // cache hit

      expect(r1.status).toBe('ok');
      expect(r2.status).toBe('ok');
      expect(r3.status).toBe('ok');
      expect(r4.status).toBe('ok');
      expect(atlas.getGlyphCount()).toBe(3);
      expect(recordedFonts.length).toBe(3);
      expect(recordedFonts[0]).toBe(`400 64px ${simSun}`);
      expect(recordedFonts[1]).toBe(`400 64px ${simHei}`);
      expect(recordedFonts[2]).toBe(`italic 700 64px ${simHei}`);

      atlas.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('supports registerWebFontFamily and selectively evicts provisional glyphs per family on document.fonts loadingdone', () => {
    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    const recordedFonts: string[] = [];
    const loadedSpecs: string[] = [];
    const listeners = new Map<string, Set<() => void>>();
    const readyFamilies = new Set<string>(['NotoSansSC-xCAD']);

    const fakeCtx = {
      font: '',
      textBaseline: '',
      textAlign: '',
      fillStyle: '',
      clearRect: () => {},
      measureText: () => ({ width: 64 }),
      fillText: () => {
        recordedFonts.push(fakeCtx.font);
      },
      getImageData: (_x: number, _y: number, w: number, h: number) => {
        const out = new Uint8ClampedArray(w * h * 4);
        for (let y = 10; y < 58; y += 1) {
          for (let x = 10; x < 58; x += 1) {
            out[(y * w + x) * 4 + 3] = 255;
          }
        }
        return { data: out, width: w, height: h };
      },
    };
    const fakeFonts = {
      check: (fontSpec: string, _text?: string) => {
        for (const fam of readyFamilies) {
          if (fontSpec.includes(fam)) return true;
        }
        return false;
      },
      load: (fontSpec: string) => {
        loadedSpecs.push(fontSpec);
        return Promise.resolve([]);
      },
      addEventListener: (ev: string, fn: () => void) => {
        const set = listeners.get(ev) ?? new Set<() => void>();
        set.add(fn);
        listeners.set(ev, set);
      },
      removeEventListener: (ev: string, fn: () => void) => {
        listeners.get(ev)?.delete(fn);
      },
    };
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
      fonts: fakeFonts,
    };

    try {
      const mock = createMockGl();
      let evictedCallbacks = 0;
      const atlas = new GlyphAtlas(mock.gl, undefined, () => {
        evictedCallbacks += 1;
      });

      // Register a dynamic WebFont for FangSong before it finishes loading.
      atlas.registerWebFontFamily('FangSong', 'FangSong-Web');
      // Rasterize SimSun (already ready via NotoSansSC-xCAD) and FangSong (pending FangSong-Web).
      expect(atlas.lookupOrRasterize('中', 64, { fontFamily: 'SimSun' }).status).toBe('ok');
      expect(atlas.lookupOrRasterize(':', 64, { fontFamily: 'FangSong' }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('图', 64, { fontFamily: 'FangSong' }).status).toBe('ok');
      expect(atlas.getGlyphCount()).toBe(3);
      expect(atlas.getProvisionalFallbackCount()).toBe(2);
      expect(loadedSpecs.some((s) => s.includes('FangSong-Web'))).toBe(true);
      expect(recordedFonts[1]).toContain("'FangSong-Web'");

      // Fire loadingdone before FangSong-Web is ready -> 0 evicted.
      const genBefore = atlas.getGeneration();
      for (const fn of listeners.get('loadingdone') ?? []) fn();
      expect(atlas.getProvisionalFallbackCount()).toBe(2);
      expect(atlas.getGeneration()).toBe(genBefore);

      // Mark FangSong-Web ready and fire loadingdone -> ONLY the 2 FangSong provisional keys evict; SimSun stays cached!
      readyFamilies.add('FangSong-Web');
      for (const fn of listeners.get('loadingdone') ?? []) fn();
      expect(atlas.getProvisionalFallbackCount()).toBe(0);
      expect(atlas.getGlyphCount()).toBe(1);
      expect(atlas.getGeneration()).toBe(genBefore + 1);
      expect(evictedCallbacks).toBe(1);

      // Late registration on SimSun evicts previously cached SimSun glyphs and bumps generation.
      const genBeforeLate = atlas.getGeneration();
      atlas.registerWebFontFamily('SimSun', 'SimSun-Dynamic');
      expect(atlas.getGlyphCount()).toBe(0);
      expect(atlas.getGeneration()).toBe(genBeforeLate + 1);
      expect(evictedCallbacks).toBe(2);

      // Re-rasterizing SimSun now uses SimSun-Dynamic at the front of the stack.
      expect(atlas.lookupOrRasterize('中', 64, { fontFamily: 'SimSun' }).status).toBe('ok');
      expect(recordedFonts[recordedFonts.length - 1]).toContain("'SimSun-Dynamic'");

      atlas.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('draws a 0.82*bucket vector ring fallback for U+25CB when rasterized height < 0.72*bucket, and preserves tall native glyphs', () => {
    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    const W = 256;
    const H = 256;
    const buf = new Uint8ClampedArray(W * H * 4);
    let simulatedHeightRatio = 0.55;
    let simulatedAdvanceRatio = 0.62;
    let arcCalls = 0;
    let strokeCalls = 0;
    let pendingArc: { cx: number; cy: number; r: number } | null = null;

    const fakeCtx = {
      font: '',
      textBaseline: '',
      textAlign: '',
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      clearRect: (x: number, y: number, w: number, h: number) => {
        const x1 = Math.min(W, Math.ceil(x + w));
        const y1 = Math.min(H, Math.ceil(y + h));
        for (let py = Math.max(0, Math.floor(y)); py < y1; py += 1) {
          for (let px = Math.max(0, Math.floor(x)); px < x1; px += 1) {
            const off = (py * W + px) * 4;
            buf[off] = 0;
            buf[off + 1] = 0;
            buf[off + 2] = 0;
            buf[off + 3] = 0;
          }
        }
      },
      measureText: () => {
        const m = /(\d+)px/.exec(fakeCtx.font);
        const bucket = m ? Number(m[1]) : 64;
        return { width: bucket * simulatedAdvanceRatio };
      },
      fillText: (_ch: string, drawX: number, baselineY: number) => {
        const m = /(\d+)px/.exec(fakeCtx.font);
        const bucket = m ? Number(m[1]) : 64;
        const size = Math.round(bucket * simulatedHeightRatio);
        const y0 = Math.max(0, Math.round(baselineY - size));
        const x0 = Math.max(0, Math.round(drawX));
        for (let py = y0; py < Math.min(H, y0 + size); py += 1) {
          for (let px = x0; px < Math.min(W, x0 + size); px += 1) {
            buf[(py * W + px) * 4 + 3] = 255;
          }
        }
      },
      beginPath: () => {
        pendingArc = null;
      },
      arc: (cx: number, cy: number, r: number) => {
        arcCalls += 1;
        pendingArc = { cx, cy, r };
      },
      stroke: () => {
        strokeCalls += 1;
        if (!pendingArc) return;
        const { cx, cy, r } = pendingArc;
        const halfW = Math.max(0.5, fakeCtx.lineWidth * 0.5);
        const outerR = r + halfW;
        const innerR = Math.max(0, r - halfW);
        for (let py = Math.max(0, Math.floor(cy - outerR - 1)); py <= Math.min(H - 1, Math.ceil(cy + outerR + 1)); py += 1) {
          for (let px = Math.max(0, Math.floor(cx - outerR - 1)); px <= Math.min(W - 1, Math.ceil(cx + outerR + 1)); px += 1) {
            const d = Math.hypot(px + 0.5 - cx, py + 0.5 - cy);
            if (d >= innerR && d <= outerR) {
              buf[(py * W + px) * 4 + 3] = 255;
            }
          }
        }
      },
      getImageData: (_x: number, _y: number, w: number, h: number) => {
        const out = new Uint8ClampedArray(w * h * 4);
        for (let py = 0; py < h; py += 1) {
          const srcOff = py * W * 4;
          const dstOff = py * w * 4;
          out.set(buf.subarray(srcOff, srcOff + w * 4), dstOff);
        }
        return { data: out, width: w, height: h };
      },
    };
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({ width: W, height: H, getContext: () => fakeCtx }),
    };

    try {
      const mock = createMockGl();
      const atlas = new GlyphAtlas(mock.gl);

      // Case 1: Undersized font '○' (0.55 * bucket < 0.72 * bucket) triggers 0.82 * bucket vector ring.
      const smallRes = atlas.lookupOrRasterize('\u25cb', 64, { fontFamily: 'SimHei' });
      expect(smallRes.status).toBe('ok');
      if (smallRes.status === 'ok') {
        expect(smallRes.metrics.heightNorm).toBeGreaterThanOrEqual(0.8);
        expect(smallRes.metrics.heightNorm).toBeLessThanOrEqual(0.88);
        expect(smallRes.metrics.widthNorm).toBeGreaterThanOrEqual(0.8);
        expect(smallRes.metrics.advanceNorm).toBeGreaterThanOrEqual(1.0);
      }
      expect(arcCalls).toBe(1);
      expect(strokeCalls).toBe(1);

      // Case 2: Native tall '○' (0.82 * bucket >= 0.72 * bucket) bypasses vector fallback.
      simulatedHeightRatio = 0.82;
      simulatedAdvanceRatio = 1.0;
      const tallRes = atlas.lookupOrRasterize('\u25cb', 64, { fontFamily: 'SimSun' });
      expect(tallRes.status).toBe('ok');
      if (tallRes.status === 'ok') {
        expect(tallRes.metrics.heightNorm).toBeGreaterThanOrEqual(0.8);
      }
      expect(arcCalls).toBe(1);
      expect(strokeCalls).toBe(1);

      atlas.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('decodes TXT0 fontOff/fontLen and bold/italic decor_flags in XCadWebGL2Renderer and keeps LINE_FLAG_GLYPH_STROKE on hairline path at 3.0x lwtScale', async () => {
    const encoder = new TextEncoder();
    const sLayer = encoder.encode('0');
    const sText = encoder.encode('设计说明');
    const sSimSun = encoder.encode('SimSun');
    const sFangSong = encoder.encode('FangSong');

    const strParts = [sLayer, sText, sSimSun, sFangSong];
    let strTotal = 0;
    const strOffs: number[] = [];
    for (const p of strParts) {
      strOffs.push(strTotal);
      strTotal += p.byteLength;
    }
    const strBuf = new Uint8Array(strTotal);
    for (let i = 0; i < strParts.length; i += 1) {
      strBuf.set(strParts[i]!, strOffs[i]!);
    }

    const align8 = (n: number) => (n + 7) & ~7;
    const chunks: Uint8Array[] = [];
    const pushChunk = (tag: string, payload: Uint8Array) => {
      const b = new Uint8Array(8 + align8(payload.byteLength));
      for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
      new DataView(b.buffer).setUint32(4, payload.byteLength, true);
      b.set(payload, 8);
      chunks.push(b);
    };

    // HEAD (64B)
    const head = new Uint8Array(64);
    const hdv = new DataView(head.buffer);
    hdv.setFloat64(0, 0, true);
    hdv.setFloat64(8, 0, true);
    hdv.setFloat64(16, 1000, true);
    hdv.setFloat64(24, 1000, true);
    pushChunk('HEAD', head);
    pushChunk('STR0', strBuf);

    // LYR0 (24B)
    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const ldv = new DataView(lyr.buffer);
    ldv.setUint32(0, strOffs[0]!, true);
    ldv.setUint32(4, sLayer.byteLength, true);
    ldv.setUint32(8, 4, true);
    lyr[12] = 255;
    lyr[13] = 255;
    lyr[14] = 255;
    lyr[15] = 255;
    ldv.setUint16(16, 0, true);
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
    pushChunk('LYR0', lyr);

    // LIN0: 1 glyph stroke (even with lwt_01mm=50) + 1 normal heavy line (lwt_01mm=50)
    const lin = new Uint8Array(XCF_LIN0_RECORD_BYTES * 2);
    const linedv = new DataView(lin.buffer);
    // Record 0: LINE_FLAG_GLYPH_STROKE
    linedv.setFloat32(0, 0, true);
    linedv.setFloat32(4, 0, true);
    linedv.setFloat32(8, 100, true);
    linedv.setFloat32(12, 0, true);
    lin[16] = 255;
    lin[17] = 255;
    lin[18] = 255;
    lin[19] = 255;
    linedv.setUint16(20, 0, true);
    lin[22] = 0;
    lin[23] = 50;
    linedv.setUint32(24, (LINE_FLAG_GLYPH_STROKE << XCF_ORDER_FLAGS_SHIFT) | 1, true);
    // Record 1: regular heavy line
    const o1 = XCF_LIN0_RECORD_BYTES;
    linedv.setFloat32(o1, 0, true);
    linedv.setFloat32(o1 + 4, 200, true);
    linedv.setFloat32(o1 + 8, 100, true);
    linedv.setFloat32(o1 + 12, 200, true);
    lin[o1 + 16] = 255;
    lin[o1 + 17] = 255;
    lin[o1 + 18] = 255;
    lin[o1 + 19] = 255;
    linedv.setUint16(o1 + 20, 0, true);
    lin[o1 + 22] = 0;
    lin[o1 + 23] = 50;
    linedv.setUint32(o1 + 24, 2, true);
    pushChunk('LIN0', lin);

    // TXT0: 2 records with distinct fontOff/fontLen and bold/italic decorFlags
    const txt = new Uint8Array(XCF_TXT0_RECORD_BYTES * 2);
    const tdv = new DataView(txt.buffer);
    const writeTxt = (
      idx: number,
      y: number,
      decorFlags: number,
      drawOrder: number,
      fontOff: number,
      fontLen: number,
    ) => {
      const o = idx * XCF_TXT0_RECORD_BYTES;
      tdv.setFloat32(o, 100, true);
      tdv.setFloat32(o + 4, y, true);
      tdv.setFloat32(o + 8, 100, true);
      tdv.setFloat32(o + 12, 0, true);
      tdv.setFloat32(o + 16, 0, true);
      tdv.setFloat32(o + 20, 100, true);
      txt[o + 24] = 255;
      txt[o + 25] = 255;
      txt[o + 26] = 255;
      txt[o + 27] = 255;
      tdv.setUint16(o + 28, 0, true);
      txt[o + 30] = 0;
      txt[o + 31] = decorFlags;
      tdv.setUint32(o + 32, drawOrder, true);
      tdv.setUint32(o + 36, strOffs[1]!, true);
      tdv.setUint32(o + 40, sText.byteLength, true);
      tdv.setUint32(o + 44, fontOff, true);
      tdv.setUint32(o + 48, fontLen, true);
      tdv.setUint32(o + 52, idx, true);
    };
    writeTxt(0, 400, TEXT_DECOR_BOLD, 10, strOffs[2]!, sSimSun.byteLength);
    writeTxt(1, 600, TEXT_DECOR_ITALIC, 11, strOffs[3]!, sFangSong.byteLength);
    pushChunk('TXT0', txt);

    const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
    const raw = new Uint8Array(rawLen);
    let cursor = 0;
    for (const c of chunks) {
      raw.set(c, cursor);
      cursor += c.byteLength;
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

    const indexed = await validateAndIndexXcf(frame.buffer);

    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    const recordedFonts: string[] = [];
    const fakeCtx = {
      font: '',
      textBaseline: '',
      textAlign: '',
      fillStyle: '',
      clearRect: () => {},
      measureText: () => ({ width: 64 }),
      fillText: () => {
        recordedFonts.push(fakeCtx.font);
      },
      getImageData: (_x: number, _y: number, w: number, h: number) => {
        const out = new Uint8ClampedArray(w * h * 4);
        for (let y = 10; y < 58; y += 1) {
          for (let x = 10; x < 58; x += 1) {
            out[(y * w + x) * 4 + 3] = 255;
          }
        }
        return { data: out, width: w, height: h };
      },
    };
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
    };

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
      getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 64 : 0),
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
      getUniformBlockIndex: () => 0,
      uniformBlockBinding: () => {},
      getUniformLocation: (_p: unknown, name: string) => ({ name }),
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
      viewport: () => {},
      enable: () => {},
      disable: () => {},
      colorMask: () => {},
      depthMask: () => {},
      depthFunc: () => {},
      stencilMask: () => {},
      stencilFunc: () => {},
      stencilOp: () => {},
      clearColor: () => {},
      clearDepth: () => {},
      clearStencil: () => {},
      clear: () => {},
      scissor: () => {},
      blendFuncSeparate: () => {},
      useProgram: () => {},
      uniformMatrix3fv: () => {},
      uniform1i: () => {},
      uniform1ui: () => {},
      uniform1f: () => {},
      uniform2f: () => {},
      uniform4f: () => {},
      drawArrays: () => {},
      drawArraysInstanced: () => {},
      blitFramebuffer: () => {},
    } as unknown as WebGL2RenderingContext;

    try {
      const renderer = new XCadWebGL2Renderer(gl);
      renderer.uploadScene(indexed);
      renderer.setLineweightScale(3.0);
      renderer.commitLineweightScale();

      const slot = renderer.getActiveScene().baseSlot!;
      // LINE_FLAG_GLYPH_STROKE always stays in opaqueHairlineRanges even at 3.0x lwtScale!
      expect(slot.opaqueHairlineRanges.get(0)?.count).toBe(1);
      expect(slot.opaqueLineRanges.get(0)?.count).toBe(1);

      const cam = new CadCamera();
      cam.setViewport(800, 600, 1);
      cam.fitExtents([0, 0, 1000, 1000], 0.05);
      renderer.render(cam, 800, 600);

      expect(recordedFonts.some((f) => f.startsWith('700 ') && f.includes("'SimSun'"))).toBe(true);
      expect(
        recordedFonts.some((f) => f.startsWith('italic 400 ') && f.includes("'FangSong'")),
      ).toBe(true);
      expect(renderer.getSharedGpuContext().glyphAtlas.getGlyphCount()).toBe(8);

      // Dynamic WebFont registration hot-swaps FangSong without touching SimSun cache.
      recordedFonts.length = 0;
      renderer.registerWebFontFamily('FangSong', 'FangSong-ServerWeb');
      renderer.render(cam, 800, 600);
      expect(
        recordedFonts.some((f) => f.startsWith('italic 400 ') && f.includes("'FangSong-ServerWeb'")),
      ).toBe(true);
      expect(recordedFonts.some((f) => f.includes("'SimSun'"))).toBe(false);

      renderer.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('guards Object.prototype property names like constructor/toString/__proto__ in font alias & stack lookup', () => {
    expect(normalizeCanonicalFontFamily('constructor')).toBe('constructor');
    expect(normalizeCanonicalFontFamily('toString')).toBe('toString');
    expect(normalizeCanonicalFontFamily('__proto__')).toBe('__proto__');
    expect(makeGlyphFontKey({ fontFamily: 'constructor', bold: true })).toBe('constructor|b');
    expect(makeGlyphFontKey({ fontFamily: 'toString' })).toBe('toString');
    expect(resolveGlyphFontStack('constructor')).toContain("'constructor'");
    expect(resolveGlyphFontStack('__proto__')).toContain("'__proto__'");
    expect(resolveGlyphFontStack('valueOf')).toContain("'valueOf'");

    const mock = createMockGl();
    const atlas = new GlyphAtlas(mock.gl);
    expect(atlas.lookupOrRasterize('A', 64, { fontFamily: 'constructor' }).status).toBe('ok');
    expect(atlas.lookupOrRasterize('B', 64, { fontFamily: 'toString' }).status).toBe('ok');
    atlas.dispose();
  });

  it('tracks NotoSansSC-xCAD as provisional behind registered WebFont and bold OS stacks', () => {
    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    const loadedSpecs: string[] = [];
    const listeners = new Map<string, Set<() => void>>();
    const readyFamilies = new Set<string>(['FangSong-Web']); // Registered font ready, NotoSansSC-xCAD still loading!

    const fakeCtx = {
      font: '',
      textBaseline: '',
      textAlign: '',
      fillStyle: '',
      clearRect: () => {},
      measureText: () => ({ width: 64 }),
      fillText: () => {},
      getImageData: (_x: number, _y: number, w: number, h: number) => {
        const out = new Uint8ClampedArray(w * h * 4);
        for (let y = 10; y < 58; y += 1) {
          for (let x = 10; x < 58; x += 1) {
            out[(y * w + x) * 4 + 3] = 255;
          }
        }
        return { data: out, width: w, height: h };
      },
    };
    const fakeFonts = {
      check: (fontSpec: string) => {
        for (const fam of readyFamilies) {
          if (fontSpec.includes(fam)) return true;
        }
        return false;
      },
      load: (fontSpec: string) => {
        loadedSpecs.push(fontSpec);
        return Promise.resolve([]);
      },
      addEventListener: (ev: string, fn: () => void) => {
        const set = listeners.get(ev) ?? new Set<() => void>();
        set.add(fn);
        listeners.set(ev, set);
      },
      removeEventListener: (ev: string, fn: () => void) => {
        listeners.get(ev)?.delete(fn);
      },
    };
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
      fonts: fakeFonts,
    };

    try {
      const mock = createMockGl();
      const atlas = new GlyphAtlas(mock.gl);
      atlas.registerWebFontFamily('FangSong', 'FangSong-Web');

      // Both registered FangSong-Web (whose fallback is NotoSansSC-xCAD) and bold SimSun must
      // track NotoSansSC-xCAD as provisional while NotoSansSC-xCAD slice is still loading.
      expect(atlas.lookupOrRasterize('渝', 64, { fontFamily: 'FangSong' }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('渝', 64, { fontFamily: 'SimSun', bold: true }).status).toBe('ok');
      expect(atlas.getProvisionalFallbackCount()).toBe(2);
      expect(loadedSpecs).toContain('400 64px NotoSansSC-xCAD');

      readyFamilies.add('NotoSansSC-xCAD');
      const genBefore = atlas.getGeneration();
      for (const fn of listeners.get('loadingdone') ?? []) fn();
      expect(atlas.getProvisionalFallbackCount()).toBe(0);
      expect(atlas.getGlyphCount()).toBe(0);
      expect(atlas.getGeneration()).toBe(genBefore + 1);

      atlas.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('advances TXT0 glyphs using deterministic CAD family metrics independent of installed OS font widths', async () => {
    // 1. Direct CAD metric mirror invariants matching Rust `ttf_char_advance_for_family`.
    expect(computeCadCharAdvanceNorm('SimSun', 'W')).toBe(0.5);
    expect(computeCadCharAdvanceNorm('SimSun', 'i')).toBe(0.5);
    expect(computeCadCharAdvanceNorm('SimSun', '°')).toBe(1.0);
    expect(computeCadCharAdvanceNorm('SimHei', 'A')).toBe(0.5);
    expect(computeCadCharAdvanceNorm('FangSong', '0')).toBe(0.5);
    expect(computeCadCharAdvanceNorm('KaiTi', '9')).toBe(0.5);
    expect(computeCadCharAdvanceNorm('Courier New', 'i')).toBe(0.6);
    expect(computeCadCharAdvanceNorm('NotoSansSC-xCAD', 'i')).toBeCloseTo(0.245, 5);
    expect(computeCadCharAdvanceNorm('NotoSansSC-xCAD', 'W')).toBeCloseTo(0.842, 5);
    expect(computeCadCharAdvanceNorm('Arial', '°')).toBeCloseTo(0.336, 5);
    expect(computeCadCharAdvanceNorm('SimSun', '○')).toBe(1.0);
    expect(computeCadCharAdvanceNorm('SimSun', '℃')).toBe(1.0);
    expect(computeCadCharAdvanceNorm('SimSun', '建')).toBe(1.0);

    // 2. Render identical SimSun "Wi" TXT0 under two radically different OS font widths
    //    (Windows-like 0.5/0.5 vs Linux Noto-like 0.842/0.245) and prove vertex cell positions match.
    const encoder = new TextEncoder();
    const sLayer = encoder.encode('0');
    const sText = encoder.encode('Wi');
    const sSimSun = encoder.encode('SimSun');
    const strParts = [sLayer, sText, sSimSun];
    let strTotal = 0;
    const strOffs: number[] = [];
    for (const p of strParts) {
      strOffs.push(strTotal);
      strTotal += p.byteLength;
    }
    const strBuf = new Uint8Array(strTotal);
    for (let i = 0; i < strParts.length; i += 1) strBuf.set(strParts[i]!, strOffs[i]!);

    const align8 = (n: number) => (n + 7) & ~7;
    const chunks: Uint8Array[] = [];
    const pushChunk = (tag: string, payload: Uint8Array) => {
      const b = new Uint8Array(8 + align8(payload.byteLength));
      for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
      new DataView(b.buffer).setUint32(4, payload.byteLength, true);
      b.set(payload, 8);
      chunks.push(b);
    };
    const head = new Uint8Array(64);
    const hdv = new DataView(head.buffer);
    hdv.setFloat64(16, 1000, true);
    hdv.setFloat64(24, 1000, true);
    pushChunk('HEAD', head);
    pushChunk('STR0', strBuf);

    const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
    const ldv = new DataView(lyr.buffer);
    ldv.setUint32(0, strOffs[0]!, true);
    ldv.setUint32(4, sLayer.byteLength, true);
    ldv.setUint32(8, 1, true);
    lyr[12] = 255;
    lyr[13] = 255;
    lyr[14] = 255;
    lyr[15] = 255;
    ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
    pushChunk('LYR0', lyr);

    const txt = new Uint8Array(XCF_TXT0_RECORD_BYTES);
    const tdv = new DataView(txt.buffer);
    tdv.setFloat32(0, 100, true); // anchorX = 100
    tdv.setFloat32(4, 200, true); // anchorY = 200
    tdv.setFloat32(8, 100, true); // basisUx = 100 (1 em = 100 units)
    tdv.setFloat32(20, 100, true); // basisVy = 100
    txt[24] = 255;
    txt[25] = 255;
    txt[26] = 255;
    txt[27] = 255;
    tdv.setUint32(32, 1, true);
    tdv.setUint32(36, strOffs[1]!, true);
    tdv.setUint32(40, sText.byteLength, true);
    tdv.setUint32(44, strOffs[2]!, true);
    tdv.setUint32(48, sSimSun.byteLength, true);
    pushChunk('TXT0', txt);

    const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
    const raw = new Uint8Array(rawLen);
    let cursor = 0;
    for (const c of chunks) {
      raw.set(c, cursor);
      cursor += c.byteLength;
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
    const indexed = await validateAndIndexXcf(frame.buffer);

    const renderWithMockFontWidths = (widths: Record<string, number>) => {
      const prevDoc = (globalThis as Record<string, unknown>)['document'];
      let lastChar = 'W';
      let lastBucket = 64;
      let uploadedTextVerts: Uint8Array | null = null;
      const fakeCtx = {
        font: '',
        textBaseline: '',
        textAlign: '',
        fillStyle: '',
        clearRect: () => {},
        measureText: (ch: string) => {
          lastChar = ch;
          const m = /(\d+)px/.exec(fakeCtx.font);
          lastBucket = m ? Number(m[1]) : 64;
          return { width: (widths[ch] ?? 0.5) * lastBucket };
        },
        fillText: (ch: string) => {
          lastChar = ch;
        },
        getImageData: (_x: number, _y: number, w: number, h: number) => {
          const out = new Uint8ClampedArray(w * h * 4);
          const drawX = Math.round(lastBucket * 0.15) + 2;
          const gw = Math.max(4, Math.round((widths[lastChar] ?? 0.5) * lastBucket * 0.8));
          for (let y = 10; y < 50; y += 1) {
            for (let x = drawX; x < Math.min(w, drawX + gw); x += 1) {
              out[(y * w + x) * 4 + 3] = 255;
            }
          }
          return { data: out, width: w, height: h };
        },
      };
      (globalThis as Record<string, unknown>)['document'] = {
        createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
      };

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
        getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 64 : 0),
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
        getUniformBlockIndex: () => 0,
        uniformBlockBinding: () => {},
        getUniformLocation: (_p: unknown, name: string) => ({ name }),
        createBuffer: () => ({}),
        deleteBuffer: () => {},
        bindBuffer: () => {},
        bindBufferBase: () => {},
        bufferData: () => {},
        bufferSubData: (target: number, _offset: number, data: ArrayBufferView) => {
          if (target === 0x8892 && data.byteLength === 12 * TEXT_VERTEX_STRIDE) {
            uploadedTextVerts = new Uint8Array(
              data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
            );
          }
        },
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
        viewport: () => {},
        enable: () => {},
        disable: () => {},
        colorMask: () => {},
        depthMask: () => {},
        depthFunc: () => {},
        stencilMask: () => {},
        stencilFunc: () => {},
        stencilOp: () => {},
        clearColor: () => {},
        clearDepth: () => {},
        clearStencil: () => {},
        clear: () => {},
        scissor: () => {},
        blendFuncSeparate: () => {},
        useProgram: () => {},
        uniformMatrix3fv: () => {},
        uniform1i: () => {},
        uniform1ui: () => {},
        uniform1f: () => {},
        uniform2f: () => {},
        uniform4f: () => {},
        drawArrays: () => {},
        drawArraysInstanced: () => {},
        blitFramebuffer: () => {},
      } as unknown as WebGL2RenderingContext;

      try {
        const renderer = new XCadWebGL2Renderer(gl);
        renderer.uploadScene(indexed);
        const cam = new CadCamera();
        cam.setViewport(800, 600, 1);
        cam.fitExtents([0, 0, 1000, 1000], 0.05);
        renderer.render(cam, 800, 600);
        renderer.dispose();
        if (!uploadedTextVerts) throw new Error('Expected 12 text vertices for "Wi"');
        const dv = new DataView(uploadedTextVerts.buffer);
        // Quad 0 ('W'): vert 0 = blx, vert 1 = brx; Quad 1 ('i'): vert 6 = blx, vert 7 = brx
        return {
          wMinX: dv.getFloat32(0, true),
          wMaxX: dv.getFloat32(TEXT_VERTEX_STRIDE, true),
          iMinX: dv.getFloat32(6 * TEXT_VERTEX_STRIDE, true),
          iMaxX: dv.getFloat32(7 * TEXT_VERTEX_STRIDE, true),
        };
      } finally {
        if (prevDoc === undefined) {
          delete (globalThis as Record<string, unknown>)['document'];
        } else {
          (globalThis as Record<string, unknown>)['document'] = prevDoc;
        }
      }
    };

    const winSimSun = renderWithMockFontWidths({ W: 0.5, i: 0.5 });
    const linuxNotoFallback = renderWithMockFontWidths({ W: 0.842, i: 0.245 });

    // Both OS environments place 'W' strictly inside [100, 150] (first 0.5 em cell)
    // and 'i' strictly inside [150, 200] (second 0.5 em cell), never drifting to 184!
    expect(winSimSun.wMinX).toBeGreaterThanOrEqual(99);
    expect(winSimSun.wMaxX).toBeLessThanOrEqual(151);
    expect(winSimSun.iMinX).toBeGreaterThanOrEqual(149);
    expect(winSimSun.iMaxX).toBeLessThanOrEqual(201);

    expect(linuxNotoFallback.wMinX).toBeGreaterThanOrEqual(99);
    expect(linuxNotoFallback.wMaxX).toBeLessThanOrEqual(151);
    expect(linuxNotoFallback.iMinX).toBeGreaterThanOrEqual(149);
    expect(linuxNotoFallback.iMaxX).toBeLessThanOrEqual(201);
  });

  it('matches Rust unified advances for ±0.000é中 under SimHei/FangSong and honors halfwidth Katakana forms (0.5 em)', () => {
    // 1. Halfwidth Katakana & halfwidth forms must NEVER inflate to 1.0 em across any family.
    const halfwidthChars = ['\uff61', '\uff71', '\uff9d', '\uffe9']; // ｡, ｱ, ﾝ, ￩
    for (const ch of halfwidthChars) {
      expect(isCadCjkChar(ch)).toBe(false);
      for (const fam of ['SimSun', 'SimHei', 'FangSong', 'KaiTi', 'NotoSansSC-xCAD', 'Arial']) {
        expect(computeCadCharAdvanceNorm(fam, ch)).toBe(0.5);
      }
    }
    // Halfwidth Hangul (U+FFA1) stays 0.92 em, while fullwidth ASCII (U+FF21 'Ａ') stays 1.0 em.
    expect(isCadCjkChar('\uffa1')).toBe(false);
    expect(computeCadCharAdvanceNorm('SimHei', '\uffa1')).toBeCloseTo(0.92, 5);
    expect(isCadCjkChar('\uff21')).toBe(true);
    expect(computeCadCharAdvanceNorm('SimHei', '\uff21')).toBe(1.0);

    // 2. Unified non-ASCII advances for "±0.000é中" under gbcbig->FangSong and hztxt->SimHei.
    const sample = '±0.000é中';
    const expected = [1.0, 0.5, 0.5, 0.5, 0.5, 0.5, 1.0, 1.0];
    for (const fam of ['SimHei', 'FangSong']) {
      const actual = Array.from(sample).map((ch) => computeCadCharAdvanceNorm(fam, ch));
      expect(actual).toEqual(expected);
      const total = actual.reduce((a, b) => a + b, 0);
      expect(total).toBeCloseTo(5.5, 6);
    }
    // "±0.000中" sums to 4.5 em (1.0 + 5*0.5 + 1.0) matching Rust layout, SRH0, and XCLIP split.
    const elevTotal = Array.from('±0.000中')
      .map((ch) => computeCadCharAdvanceNorm('SimHei', ch))
      .reduce((a, b) => a + b, 0);
    expect(elevTotal).toBeCloseTo(4.5, 6);
  });

  it('normalizes Light/Narrow aliases, resolves isolated font stacks, and rasterizes Light families at font-weight 300', () => {
    // (a) Alias normalization for Microsoft YaHei Light/Regular, DengXian Light/Regular, Arial Narrow.
    for (const raw of ['msyhl', 'Microsoft YaHei Light', 'Microsoft YaHei UI Light', '微软雅黑 Light']) {
      expect(normalizeCanonicalFontFamily(raw)).toBe('Microsoft YaHei Light');
    }
    for (const raw of ['msyhbd', 'Microsoft YaHei Bold', 'Microsoft YaHei UI', 'Microsoft YaHei UI Bold']) {
      expect(normalizeCanonicalFontFamily(raw)).toBe('Microsoft YaHei');
    }
    for (const raw of ['dengl', 'DengXian Light', '等线 Light']) {
      expect(normalizeCanonicalFontFamily(raw)).toBe('DengXian Light');
    }
    for (const raw of ['deng', 'dengb', 'DengXian Bold']) {
      expect(normalizeCanonicalFontFamily(raw)).toBe('DengXian');
    }
    for (const raw of ['arialn', 'arialnb', 'arialni', 'arialnbi', 'Arial Narrow']) {
      expect(normalizeCanonicalFontFamily(raw)).toBe('Arial Narrow');
    }

    // (b) Stack resolution & strict isolation of SimSun/NSimSun/SimHei/FangSong/KaiTi from Microsoft YaHei.
    const yaHeiLightStack = resolveGlyphFontStack('Microsoft YaHei Light');
    const dengXianLightStack = resolveGlyphFontStack('DengXian Light');
    const arialNarrowStack = resolveGlyphFontStack('Arial Narrow');

    expect(yaHeiLightStack).toContain("'Microsoft YaHei Light'");
    expect(yaHeiLightStack).toContain("'Microsoft YaHei'");
    expect(yaHeiLightStack).toContain("'NotoSansSC-xCAD'");

    expect(dengXianLightStack).toContain("'DengXian Light'");
    expect(dengXianLightStack).toContain("'DengXian'");
    expect(dengXianLightStack).toContain("'NotoSansSC-xCAD'");

    expect(arialNarrowStack).toContain("'Arial Narrow'");
    expect(arialNarrowStack).toContain("'Arial'");
    expect(arialNarrowStack).toContain("'NotoSansSC-xCAD'");

    for (const fam of ['SimSun', 'NSimSun', 'SimHei', 'FangSong', 'KaiTi']) {
      expect(resolveGlyphFontStack(fam)).not.toContain('Microsoft YaHei');
    }

    // (c) Canvas 2D ctx.font uses weight '300' for Light families when !bold, '700' when bold,
    //     '400' for regular families, while keeping NotoSansSC-xCAD lazy slice checks at '400'.
    const prevDoc = (globalThis as Record<string, unknown>)['document'];
    const recordedFonts: string[] = [];
    const checkedSpecs: string[] = [];
    const loadedSpecs: string[] = [];
    const fakeCtx = {
      font: '',
      textBaseline: '',
      textAlign: '',
      fillStyle: '',
      clearRect: () => {},
      measureText: () => ({ width: 64 }),
      fillText: () => {
        recordedFonts.push(fakeCtx.font);
      },
      getImageData: (_x: number, _y: number, w: number, h: number) => {
        const out = new Uint8ClampedArray(w * h * 4);
        for (let y = 10; y < 58; y += 1) {
          for (let x = 10; x < 58; x += 1) {
            out[(y * w + x) * 4 + 3] = 255;
          }
        }
        return { data: out, width: w, height: h };
      },
    };
    const fakeFonts = {
      check: (fontSpec: string) => {
        checkedSpecs.push(fontSpec);
        return false;
      },
      load: (fontSpec: string) => {
        loadedSpecs.push(fontSpec);
        return Promise.resolve([]);
      },
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
      fonts: fakeFonts,
    };

    try {
      const mock = createMockGl();
      const atlas = new GlyphAtlas(mock.gl);
      atlas.registerWebFontFamily('Microsoft YaHei Light', 'YaHeiLight-Web');

      expect(atlas.lookupOrRasterize('酒', 64, { fontFamily: 'Microsoft YaHei Light' }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('酒', 64, { fontFamily: 'Microsoft YaHei Light', bold: true }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('酒', 64, { fontFamily: 'DengXian Light' }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('酒', 64, { fontFamily: 'DengXian Light', bold: true }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('酒', 64, { fontFamily: 'Microsoft YaHei' }).status).toBe('ok');
      expect(atlas.lookupOrRasterize('A', 64, { fontFamily: 'Arial Narrow' }).status).toBe('ok');

      expect(recordedFonts[0]).toBe(`300 64px 'YaHeiLight-Web', ${yaHeiLightStack}`);
      expect(recordedFonts[1]).toBe(`700 64px 'YaHeiLight-Web', ${yaHeiLightStack}`);
      expect(recordedFonts[2]).toBe(`300 64px ${dengXianLightStack}`);
      expect(recordedFonts[3]).toBe(`700 64px ${dengXianLightStack}`);
      expect(recordedFonts[4]).toBe(`400 64px ${resolveGlyphFontStack('Microsoft YaHei')}`);
      expect(recordedFonts[5]).toBe(`400 64px ${arialNarrowStack}`);

      // Registered Light WebFont checks at 300 (non-bold) / 700 (bold), while NotoSansSC-xCAD stays at 400.
      expect(checkedSpecs).toContain('300 64px YaHeiLight-Web');
      expect(checkedSpecs).toContain('700 64px YaHeiLight-Web');
      expect(checkedSpecs).toContain('400 64px NotoSansSC-xCAD');
      expect(checkedSpecs).not.toContain('300 64px NotoSansSC-xCAD');
      expect(loadedSpecs).toContain('300 64px YaHeiLight-Web');
      expect(loadedSpecs).toContain('400 64px NotoSansSC-xCAD');

      atlas.dispose();
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = prevDoc;
      }
    }
  });

  it('mirrors all 95 printable ASCII (0x20..=0x7E) and CJK advances 1:1 with Rust Tier-2 tables for YaHei/DengXian/Arial Narrow', () => {
    const EXPECTED_TABLES: ReadonlyArray<readonly [string, readonly string[], readonly number[]]> = [
      [
        'Microsoft YaHei',
        ['Microsoft YaHei', 'msyh', 'msyhbd', 'Microsoft YaHei UI', '微软雅黑'],
        [
          296, 313, 436, 638, 586, 890, 870, 256, 334, 334, 455, 742, 241, 433, 241, 427, 586,
          586, 586, 586, 586, 586, 586, 586, 586, 586, 241, 241, 742, 742, 742, 483, 1031, 704,
          627, 669, 762, 550, 531, 744, 773, 294, 396, 635, 513, 977, 813, 815, 612, 815, 653,
          577, 573, 747, 676, 1018, 645, 604, 620, 334, 416, 334, 742, 448, 295, 553, 639, 501,
          640, 567, 347, 640, 616, 266, 267, 544, 266, 937, 616, 636, 639, 640, 382, 463, 373,
          616, 525, 790, 507, 529, 492, 334, 269, 334, 742,
        ],
      ],
      [
        'Microsoft YaHei Light',
        ['Microsoft YaHei Light', 'msyhl', 'Microsoft YaHei UI Light', '微软雅黑 Light'],
        [
          296, 307, 362, 652, 556, 847, 752, 231, 305, 305, 438, 702, 240, 430, 240, 396, 556,
          385, 556, 556, 573, 556, 556, 539, 556, 556, 240, 240, 702, 702, 702, 464, 1020, 679,
          587, 671, 728, 540, 502, 721, 731, 246, 350, 569, 495, 899, 766, 822, 587, 814, 600,
          537, 552, 700, 652, 967, 608, 583, 615, 305, 396, 305, 702, 448, 268, 534, 605, 479,
          605, 545, 298, 605, 578, 222, 222, 479, 222, 888, 578, 606, 605, 605, 356, 419, 321,
          578, 489, 731, 455, 489, 501, 305, 244, 305, 702,
        ],
      ],
      [
        'DengXian',
        ['DengXian', 'deng', 'dengb', 'DengXian Bold', '等线'],
        [
          274, 284, 363, 597, 527, 500, 749, 222, 292, 292, 411, 667, 219, 500, 219, 378, 527,
          527, 527, 527, 527, 527, 527, 527, 527, 527, 219, 219, 667, 667, 667, 439, 949, 636,
          559, 620, 688, 503, 477, 677, 693, 247, 340, 553, 464, 865, 729, 757, 552, 757, 577,
          514, 518, 667, 612, 915, 576, 546, 570, 292, 373, 292, 667, 415, 258, 501, 574, 453,
          574, 514, 294, 574, 550, 224, 224, 470, 224, 841, 550, 573, 574, 574, 339, 406, 318,
          551, 466, 700, 440, 468, 458, 292, 232, 292, 667,
        ],
      ],
      [
        'DengXian Light',
        ['DengXian Light', 'dengl', '等线 Light'],
        [
          274, 284, 335, 604, 515, 500, 697, 214, 282, 282, 406, 650, 222, 500, 222, 366, 515,
          515, 515, 515, 515, 515, 515, 515, 515, 515, 222, 222, 650, 650, 650, 430, 944, 629,
          544, 621, 674, 500, 465, 668, 677, 226, 324, 527, 458, 833, 709, 761, 544, 754, 555,
          497, 511, 648, 604, 895, 563, 540, 570, 282, 366, 282, 650, 415, 248, 494, 560, 444,
          560, 505, 276, 560, 535, 205, 205, 444, 205, 822, 535, 561, 560, 560, 330, 388, 297,
          535, 453, 677, 421, 453, 464, 282, 226, 282, 650,
        ],
      ],
      [
        'Arial Narrow',
        ['Arial Narrow', 'arialn', 'arialnb', 'arialni', 'arialnbi'],
        [
          228, 228, 291, 456, 456, 729, 547, 157, 273, 273, 319, 479, 228, 273, 228, 228, 456,
          456, 456, 456, 456, 456, 456, 456, 456, 456, 228, 228, 479, 479, 479, 456, 832, 547,
          547, 592, 592, 547, 501, 638, 592, 228, 410, 547, 456, 683, 592, 638, 547, 638, 592,
          547, 501, 592, 547, 774, 547, 547, 501, 228, 228, 228, 385, 456, 273, 456, 456, 410,
          456, 456, 228, 456, 456, 182, 182, 410, 182, 683, 456, 456, 456, 456, 273, 410, 228,
          456, 410, 592, 410, 410, 410, 274, 213, 274, 479,
        ],
      ],
    ];

    for (const [canonical, aliases, perMilleTable] of EXPECTED_TABLES) {
      expect(perMilleTable).toHaveLength(95);
      // Exhaustive 95-character printable ASCII (0x20..=0x7E) exact parity check.
      for (let i = 0; i < 95; i += 1) {
        const ch = String.fromCharCode(0x20 + i);
        expect(computeCadCharAdvanceNorm(canonical, ch)).toBe(perMilleTable[i]! / 1000);
      }
      // Every alias resolves identically on representative ASCII + fullwidth CJK characters.
      for (const alias of aliases) {
        expect(computeCadCharAdvanceNorm(alias, '6')).toBe(perMilleTable['6'.charCodeAt(0) - 0x20]! / 1000);
        expect(computeCadCharAdvanceNorm(alias, 'F')).toBe(perMilleTable['F'.charCodeAt(0) - 0x20]! / 1000);
        expect(computeCadCharAdvanceNorm(alias, '(')).toBe(perMilleTable['('.charCodeAt(0) - 0x20]! / 1000);
        expect(computeCadCharAdvanceNorm(alias, 'A')).toBe(perMilleTable['A'.charCodeAt(0) - 0x20]! / 1000);
        expect(computeCadCharAdvanceNorm(alias, ')')).toBe(perMilleTable[')'.charCodeAt(0) - 0x20]! / 1000);
        expect(computeCadCharAdvanceNorm(alias, '酒')).toBe(1.0);
        expect(computeCadCharAdvanceNorm(alias, '店')).toBe(1.0);
        expect(computeCadCharAdvanceNorm(alias, '○')).toBe(1.0);
        expect(computeCadCharAdvanceNorm(alias, '℃')).toBe(1.0);
      }
    }
  });

  it('gates Tier-2 per-family ASCII advances on encoderVersion === 0 || encoderVersion >= 13 in computeCadCharAdvanceNorm and renderer text paths', async () => {
    // 1. Direct unit checks: v13 standalone and v0 hosted both use per-family ASCII tables;
    //    pre-v13 standalone (1..12) preserves legacy Noto Sans SC ASCII advances.
    expect(computeCadCharAdvanceNorm('Microsoft YaHei Light', 'A', 13)).toBe(0.679);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei Light', 'A', 0)).toBe(0.679);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei Light', 'A')).toBe(0.679);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei Light', 'A', 12)).toBe(0.574);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei Light', '(', 12)).toBe(0.299);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei', 'M', 13)).toBe(0.977);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei', 'M', 0)).toBe(0.977);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei', 'M', 12)).toBe(0.77);
    expect(computeCadCharAdvanceNorm('DengXian', 'A', 13)).toBe(0.636);
    expect(computeCadCharAdvanceNorm('DengXian', 'A', 1)).toBe(0.574);
    expect(computeCadCharAdvanceNorm('Arial Narrow', 'W', 13)).toBe(0.774);
    expect(computeCadCharAdvanceNorm('Arial Narrow', 'W', 11)).toBe(0.842);
    // Fixed-halfwidth CJK, Courier New, and CJK fullwidth remain invariant across versions.
    expect(computeCadCharAdvanceNorm('SimSun', 'A', 12)).toBe(0.5);
    expect(computeCadCharAdvanceNorm('Courier New', 'i', 12)).toBe(0.6);
    expect(computeCadCharAdvanceNorm('Microsoft YaHei Light', '酒', 12)).toBe(1.0);

    // 2. End-to-end XCadWebGL2Renderer check for HEAD.encoderVersion = 12 vs 13 vs 0 (hosted)
    //    exercising BOTH the cached text path and drawTextBatchStreaming.
    const buildTextXcf = async (encoderVersion: number) => {
      const enc = new TextEncoder();
      const sLayer = enc.encode('0');
      const sText = enc.encode('A(');
      const sFont = enc.encode('Microsoft YaHei Light');
      const parts = [sLayer, sText, sFont];
      let total = 0;
      const offs: number[] = [];
      for (const p of parts) {
        offs.push(total);
        total += p.byteLength;
      }
      const strBuf = new Uint8Array(total);
      parts.forEach((p, i) => strBuf.set(p, offs[i]!));

      const align8 = (n: number) => (n + 7) & ~7;
      const chunks: Uint8Array[] = [];
      const pushChunk = (tag: string, payload: Uint8Array) => {
        const b = new Uint8Array(8 + align8(payload.byteLength));
        for (let i = 0; i < 4; i += 1) b[i] = tag.charCodeAt(i);
        new DataView(b.buffer).setUint32(4, payload.byteLength, true);
        b.set(payload, 8);
        chunks.push(b);
      };

      const head = new Uint8Array(64);
      const hdv = new DataView(head.buffer);
      hdv.setFloat64(16, 1000, true);
      hdv.setFloat64(24, 1000, true);
      hdv.setUint16(58, encoderVersion, true);
      pushChunk('HEAD', head);
      pushChunk('STR0', strBuf);

      const lyr = new Uint8Array(XCF_LYR0_RECORD_BYTES);
      const ldv = new DataView(lyr.buffer);
      ldv.setUint32(0, offs[0]!, true);
      ldv.setUint32(4, sLayer.byteLength, true);
      ldv.setUint32(8, 1, true);
      lyr.set([255, 255, 255, 255], 12);
      ldv.setUint16(18, LAYER_FLAG_VISIBLE, true);
      pushChunk('LYR0', lyr);

      const txt = new Uint8Array(XCF_TXT0_RECORD_BYTES);
      const tdv = new DataView(txt.buffer);
      tdv.setFloat32(0, 100, true); // anchorX = 100
      tdv.setFloat32(4, 200, true); // anchorY = 200
      tdv.setFloat32(8, 100, true); // basisUx = 100 (1 em = 100 units)
      tdv.setFloat32(20, 100, true); // basisVy = 100
      txt.set([255, 255, 255, 255], 24);
      tdv.setUint32(32, 1, true);
      tdv.setUint32(36, offs[1]!, true);
      tdv.setUint32(40, sText.byteLength, true);
      tdv.setUint32(44, offs[2]!, true);
      tdv.setUint32(48, sFont.byteLength, true);
      pushChunk('TXT0', txt);

      const rawLen = chunks.reduce((s, c) => s + c.byteLength, 0);
      const raw = new Uint8Array(rawLen);
      let cursor = 0;
      for (const c of chunks) {
        raw.set(c, cursor);
        cursor += c.byteLength;
      }
      const hdr = new Uint8Array(XCF_HEADER_BYTES);
      hdr.set([88, 67, 70, 49], 0);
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
      return validateAndIndexXcf(frame.buffer);
    };

    const measureSecondGlyphLeftX = async (encoderVersion: number, streaming: boolean) => {
      const indexed = await buildTextXcf(encoderVersion);
      const prevDoc = (globalThis as Record<string, unknown>)['document'];
      let uploadedTextVerts: Uint8Array | null = null;
      const fakeCtx = {
        font: '',
        textBaseline: '',
        textAlign: '',
        fillStyle: '',
        clearRect: () => {},
        measureText: () => ({ width: 32 }),
        fillText: () => {},
        getImageData: (_x: number, _y: number, w: number, h: number) => {
          const out = new Uint8ClampedArray(w * h * 4);
          const drawX = Math.round(64 * 0.15) + 2;
          for (let y = 10; y < 50; y += 1) {
            for (let x = drawX; x < drawX + 16; x += 1) {
              out[(y * w + x) * 4 + 3] = 255;
            }
          }
          return { data: out, width: w, height: h };
        },
      };
      (globalThis as Record<string, unknown>)['document'] = {
        createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
      };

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
        getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 64 : 0),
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
        getUniformBlockIndex: () => 0,
        uniformBlockBinding: () => {},
        getUniformLocation: (_p: unknown, name: string) => ({ name }),
        createBuffer: () => ({}),
        deleteBuffer: () => {},
        bindBuffer: () => {},
        bindBufferBase: () => {},
        bufferData: () => {},
        bufferSubData: (target: number, _offset: number, data: ArrayBufferView) => {
          if (target === 0x8892 && data.byteLength === 12 * TEXT_VERTEX_STRIDE) {
            uploadedTextVerts = new Uint8Array(
              data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
            );
          }
        },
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
        viewport: () => {},
        enable: () => {},
        disable: () => {},
        colorMask: () => {},
        depthMask: () => {},
        depthFunc: () => {},
        stencilMask: () => {},
        stencilFunc: () => {},
        stencilOp: () => {},
        clearColor: () => {},
        clearDepth: () => {},
        clearStencil: () => {},
        clear: () => {},
        scissor: () => {},
        blendFuncSeparate: () => {},
        useProgram: () => {},
        uniformMatrix3fv: () => {},
        uniform1i: () => {},
        uniform1ui: () => {},
        uniform1f: () => {},
        uniform2f: () => {},
        uniform4f: () => {},
        drawArrays: () => {},
        drawArraysInstanced: () => {},
        blitFramebuffer: () => {},
      } as unknown as WebGL2RenderingContext;

      try {
        const renderer = new XCadWebGL2Renderer(gl);
        renderer.uploadScene(indexed);
        const cam = new CadCamera();
        cam.setViewport(800, 600, 1);
        cam.fitExtents([0, 0, 1000, 1000], 0.05);
        if (streaming) {
          const scene = renderer.getActiveScene();
          const runs = scene.baseSlot!.textRuns;
          (
            renderer as unknown as {
              drawTextBatchStreaming: (
                s: typeof scene,
                r: typeof runs,
                mat: Float32Array,
                bg: readonly [number, number, number, number],
                lightBg: number,
                enforceContrast: number,
                camera: CadCamera,
              ) => void;
            }
          ).drawTextBatchStreaming(scene, runs, new Float32Array(9), [0, 0, 0, 1], 0, 0, cam);
        } else {
          renderer.render(cam, 800, 600);
        }
        renderer.dispose();
        if (!uploadedTextVerts) throw new Error('Expected 12 text vertices for "A("');
        const dv = new DataView(uploadedTextVerts.buffer);
        // Quad 1 ('(') left edge blx at vertex 6
        return dv.getFloat32(6 * TEXT_VERTEX_STRIDE, true);
      } finally {
        if (prevDoc === undefined) {
          delete (globalThis as Record<string, unknown>)['document'];
        } else {
          (globalThis as Record<string, unknown>)['document'] = prevDoc;
        }
      }
    };

    // Cached path: v12 uses Noto 'A' (0.574 em -> x=157.4), while v13 & v0 hosted use YaHei Light 'A' (0.679 em -> x=167.9).
    const cachedV12 = await measureSecondGlyphLeftX(12, false);
    const cachedV13 = await measureSecondGlyphLeftX(13, false);
    const cachedV0 = await measureSecondGlyphLeftX(0, false);
    expect(cachedV12).toBeCloseTo(157.4, 1);
    expect(cachedV13).toBeCloseTo(167.9, 1);
    expect(cachedV0).toBeCloseTo(167.9, 1);

    // Streaming path matches identically.
    const streamV12 = await measureSecondGlyphLeftX(12, true);
    const streamV13 = await measureSecondGlyphLeftX(13, true);
    const streamV0 = await measureSecondGlyphLeftX(0, true);
    expect(streamV12).toBeCloseTo(157.4, 1);
    expect(streamV13).toBeCloseTo(167.9, 1);
    expect(streamV0).toBeCloseTo(167.9, 1);

    // 3. Hosted stale v12 slice (HEAD.encoderVersion === 0, hostEncoderVersion === 12) uses
    //    legacy v12 Noto advances on both cached & streaming paths, whereas a mid-fetch upgraded
    //    v13 buffer (HEAD.encoderVersion === 13, stale hostEncoderVersion === 12) uses v13 advances.
    const measureHostedLeftX = async (
      headEncoderVersion: number,
      hostEncoderVersion: number,
      streaming: boolean,
    ) => {
      const indexed = await buildTextXcf(headEncoderVersion);
      const prevDoc = (globalThis as Record<string, unknown>)['document'];
      let uploadedTextVerts: Uint8Array | null = null;
      const fakeCtx = {
        font: '',
        textBaseline: '',
        textAlign: '',
        fillStyle: '',
        clearRect: () => {},
        measureText: () => ({ width: 32 }),
        fillText: () => {},
        getImageData: (_x: number, _y: number, w: number, h: number) => {
          const out = new Uint8ClampedArray(w * h * 4);
          const drawX = Math.round(64 * 0.15) + 2;
          for (let y = 10; y < 50; y += 1) {
            for (let x = drawX; x < drawX + 16; x += 1) {
              out[(y * w + x) * 4 + 3] = 255;
            }
          }
          return { data: out, width: w, height: h };
        },
      };
      (globalThis as Record<string, unknown>)['document'] = {
        createElement: () => ({ width: 256, height: 256, getContext: () => fakeCtx }),
      };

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
        getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 64 : 0),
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
        getUniformBlockIndex: () => 0,
        uniformBlockBinding: () => {},
        getUniformLocation: (_p: unknown, name: string) => ({ name }),
        createBuffer: () => ({}),
        deleteBuffer: () => {},
        bindBuffer: () => {},
        bindBufferBase: () => {},
        bufferData: () => {},
        bufferSubData: (target: number, _offset: number, data: ArrayBufferView) => {
          if (target === 0x8892 && data.byteLength === 12 * TEXT_VERTEX_STRIDE) {
            uploadedTextVerts = new Uint8Array(
              data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength),
            );
          }
        },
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
        viewport: () => {},
        enable: () => {},
        disable: () => {},
        colorMask: () => {},
        depthMask: () => {},
        depthFunc: () => {},
        stencilMask: () => {},
        stencilFunc: () => {},
        stencilOp: () => {},
        clearColor: () => {},
        clearDepth: () => {},
        clearStencil: () => {},
        clear: () => {},
        scissor: () => {},
        blendFuncSeparate: () => {},
        useProgram: () => {},
        uniformMatrix3fv: () => {},
        uniform1i: () => {},
        uniform1ui: () => {},
        uniform1f: () => {},
        uniform2f: () => {},
        uniform4f: () => {},
        drawArrays: () => {},
        drawArraysInstanced: () => {},
        blitFramebuffer: () => {},
      } as unknown as WebGL2RenderingContext;

      try {
        const renderer = new XCadWebGL2Renderer(gl);
        (
          renderer as unknown as {
            uploadScene: (p: typeof indexed, k?: string, a?: boolean, hostEnc?: number) => void;
          }
        ).uploadScene(indexed, undefined, true, hostEncoderVersion);
        const cam = new CadCamera();
        cam.setViewport(800, 600, 1);
        cam.fitExtents([0, 0, 1000, 1000], 0.05);
        if (streaming) {
          const scene = renderer.getActiveScene();
          const runs = scene.baseSlot!.textRuns;
          (
            renderer as unknown as {
              drawTextBatchStreaming: (
                s: typeof scene,
                r: typeof runs,
                mat: Float32Array,
                bg: readonly [number, number, number, number],
                lightBg: number,
                enforceContrast: number,
                camera: CadCamera,
              ) => void;
            }
          ).drawTextBatchStreaming(scene, runs, new Float32Array(9), [0, 0, 0, 1], 0, 0, cam);
        } else {
          renderer.render(cam, 800, 600);
        }
        renderer.dispose();
        if (!uploadedTextVerts) throw new Error('Expected 12 text vertices for "A("');
        const dv = new DataView(uploadedTextVerts.buffer);
        return dv.getFloat32(6 * TEXT_VERTEX_STRIDE, true);
      } finally {
        if (prevDoc === undefined) {
          delete (globalThis as Record<string, unknown>)['document'];
        } else {
          (globalThis as Record<string, unknown>)['document'] = prevDoc;
        }
      }
    };

    // Legacy hosted slice (HEAD=0) obeys hostEncoderVersion (12 -> Noto 157.4, 13 -> YaHei Light 167.9).
    expect(await measureHostedLeftX(0, 12, false)).toBeCloseTo(157.4, 1);
    expect(await measureHostedLeftX(0, 12, true)).toBeCloseTo(157.4, 1);
    expect(await measureHostedLeftX(0, 13, false)).toBeCloseTo(167.9, 1);
    expect(await measureHostedLeftX(0, 13, true)).toBeCloseTo(167.9, 1);
    // Mid-fetch upgraded v13 buffer (HEAD=13) always wins over stale pre-fetch hostEncoderVersion=12!
    expect(await measureHostedLeftX(13, 12, false)).toBeCloseTo(167.9, 1);
    expect(await measureHostedLeftX(13, 12, true)).toBeCloseTo(167.9, 1);

    // 4. XCadViewer propagates hosted options.encoderVersion = 12 to SceneGpuResident and
    //    auto-polls + reloads Compact hosted scenes when encoderVersion advances 12 -> 13.
    const hostedCompact = await buildTextXcf(0);
    let pollCount = 0;
    let xcfFetches = 0;
    const refreshedVersions: number[] = [];
    const makeDetail = (encVer: number): DrawingDetailDto => ({
      docId: 'doc-v12-upgrade',
      title: 'upgrade.dxf',
      revId: 'rev-1',
      revNo: 1,
      sourceSha256: 'sha-upgrade',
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
          xcfRawLen: hostedCompact.buffer.byteLength,
          xcfStoredLen: hostedCompact.buffer.byteLength,
          etag: 'etag-v13',
          layoutGeneration: 1,
          encoderVersion: encVer,
          xcfUrl: '/api/v1/drawings/doc-v12-upgrade/layouts/lay-1/xcf',
        },
      ],
    });
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.includes('/api/v1/drawings/doc-v12-upgrade')) {
          if (url.endsWith('/xcf')) {
            xcfFetches += 1;
            return new Response(hostedCompact.buffer.slice(0), { status: 200 });
          }
          pollCount += 1;
          return new Response(JSON.stringify(makeDetail(13)), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });
    const mockCanvas = {
      width: 800,
      height: 600,
      clientWidth: 800,
      clientHeight: 600,
      style: {},
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600 }),
      addEventListener: () => {},
      removeEventListener: () => {},
      setPointerCapture: () => {},
      releasePointerCapture: () => {},
      getContext: () => ({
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
        getParameter: (p: number) => (p === 0x8d57 ? 4 : p === 0x88ff ? 64 : 0),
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
        getUniformBlockIndex: () => 0,
        uniformBlockBinding: () => {},
        getUniformLocation: (_p: unknown, name: string) => ({ name }),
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
        viewport: () => {},
        enable: () => {},
        disable: () => {},
        colorMask: () => {},
        depthMask: () => {},
        depthFunc: () => {},
        stencilMask: () => {},
        stencilFunc: () => {},
        stencilOp: () => {},
        clearColor: () => {},
        clearDepth: () => {},
        clearStencil: () => {},
        clear: () => {},
        scissor: () => {},
        blendFuncSeparate: () => {},
        useProgram: () => {},
        uniformMatrix3fv: () => {},
        uniform1i: () => {},
        uniform1ui: () => {},
        uniform1f: () => {},
        uniform2f: () => {},
        uniform4f: () => {},
        drawArrays: () => {},
        drawArraysInstanced: () => {},
        blitFramebuffer: () => {},
      }),
    } as unknown as HTMLCanvasElement;

    const viewer = new XCadViewer(mockCanvas, {
      client,
      disableWorker: true,
      onLayoutMetadataRefreshed: (_detail, layout) => {
        if (layout.encoderVersion !== undefined) refreshedVersions.push(layout.encoderVersion);
      },
    });
    await viewer.loadSceneBuffer('doc-v12-upgrade:lay-1', hostedCompact.buffer.slice(0), {
      docId: 'doc-v12-upgrade',
      revId: 'rev-1',
      layoutId: 'lay-1',
      encoderVersion: 12,
      client,
    });
    expect(viewer.getRenderer().getActiveScene()._hostEncoderVersion).toBe(12);

    await new Promise((r) => setTimeout(r, 360));
    expect(pollCount).toBe(1);
    expect(xcfFetches).toBe(1);
    expect(refreshedVersions).toEqual([13]);
    expect(viewer.getRenderer().getActiveScene()._hostEncoderVersion).toBe(13);

    // 5. Mid-fetch upgraded Compact buffer (HEAD.encoderVersion === 13) arriving with stale
    //    pre-fetch options.encoderVersion === 12 skips redundant upgrade polling.
    const upgradedCompact = await buildTextXcf(13);
    pollCount = 0;
    xcfFetches = 0;
    await viewer.loadSceneBuffer('doc-v12-upgrade:lay-2', upgradedCompact.buffer.slice(0), {
      docId: 'doc-v12-upgrade',
      revId: 'rev-1',
      layoutId: 'lay-1',
      encoderVersion: 12,
      client,
    });
    await new Promise((r) => setTimeout(r, 320));
    expect(pollCount).toBe(0);
    expect(xcfFetches).toBe(0);

    viewer.dispose();
    client.dispose();
  });
});
