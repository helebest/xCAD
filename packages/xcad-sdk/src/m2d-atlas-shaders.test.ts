import { describe, expect, it } from 'vitest';
import {
  ATLAS_SIZE,
  DELTA_L_MIN,
  GlyphAtlas,
  INITIAL_ATLAS_LAYERS,
  MAX_ATLAS_LAYERS,
  TEXT_VERTEX_STRIDE,
  packLayerAndAtlasPage,
} from './index.js';
import {
  DOT_VERT_SRC,
  FLAT_VERT_SRC,
  IMAGE_FRAG_SRC,
  IMAGE_VERT_SRC,
  LINE_VERT_SRC,
  TEXT_FRAG_SRC,
  TEXT_VERT_SRC,
} from './shaders.js';

function createArrayTextureMockGl(maxArrayLayers = 256) {
  let nextTexId = 1;
  const liveTextures = new Set<number>();
  const texImage3DCalls: Array<{
    target: number;
    width: number;
    height: number;
    depth: number;
  }> = [];
  const texSubImage3DCalls: Array<{
    target: number;
    x: number;
    y: number;
    z: number;
    w: number;
    h: number;
  }> = [];
  let deletedTextureCount = 0;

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
    getParameter(p: number) {
      if (p === 0x88ff) return maxArrayLayers;
      return 0;
    },
    createTexture() {
      const id = nextTexId++;
      liveTextures.add(id);
      return { id } as unknown as WebGLTexture;
    },
    deleteTexture(tex: WebGLTexture | null) {
      if (!tex) return;
      const id = (tex as unknown as { id: number }).id;
      if (liveTextures.delete(id)) {
        deletedTextureCount += 1;
      }
    },
    bindTexture: () => {},
    pixelStorei: () => {},
    texParameteri: () => {},
    texImage3D(
      target: number,
      _level: number,
      _internalformat: number,
      width: number,
      height: number,
      depth: number,
    ) {
      texImage3DCalls.push({ target, width, height, depth });
    },
    texSubImage3D(
      target: number,
      _level: number,
      x: number,
      y: number,
      z: number,
      w: number,
      h: number,
    ) {
      texSubImage3DCalls.push({ target, x, y, z, w, h });
    },
  } as unknown as WebGL2RenderingContext;

  return {
    gl,
    liveTextures,
    texImage3DCalls,
    texSubImage3DCalls,
    get deletedTextureCount() {
      return deletedTextureCount;
    },
  };
}

function withFakeGlyphCanvas<T>(glyphPx: number, fn: () => T): T {
  const prevDoc = (globalThis as Record<string, unknown>)['document'];
  // Build a reusable ImageData-like pixel buffer with a filled glyphPx x glyphPx opaque box.
  const cellW = 1024;
  const cellH = 1024;
  const rgba = new Uint8ClampedArray(cellW * cellH * 4);
  for (let y = 0; y < glyphPx; y += 1) {
    for (let x = 0; x < glyphPx; x += 1) {
      rgba[(y * cellW + x) * 4 + 3] = 255;
    }
  }
  const fakeCtx = {
    font: '',
    textBaseline: '',
    textAlign: '',
    fillStyle: '',
    clearRect: () => {},
    measureText: () => ({ width: glyphPx }),
    fillText: () => {},
    getImageData: (_x: number, _y: number, w: number, h: number) => {
      const out = new Uint8ClampedArray(w * h * 4);
      const boxW = Math.min(w, glyphPx);
      const boxH = Math.min(h, glyphPx);
      for (let y = 0; y < boxH; y += 1) {
        for (let x = 0; x < boxW; x += 1) {
          out[(y * w + x) * 4 + 3] = 255;
        }
      }
      return { data: out, width: w, height: h };
    },
  };
  (globalThis as Record<string, unknown>)['document'] = {
    createElement: () => ({
      width: cellW,
      height: cellH,
      getContext: () => fakeCtx,
    }),
  };
  try {
    return fn();
  } finally {
    if (prevDoc === undefined) {
      delete (globalThis as Record<string, unknown>)['document'];
    } else {
      (globalThis as Record<string, unknown>)['document'] = prevDoc;
    }
  }
}

describe('M2d shaders & TEXTURE_2D_ARRAY multi-page LRU GlyphAtlas', () => {
  it('pins DELTA_L_MIN = 0.08, u_showText, u_lwtScale, TEXT_VERTEX_STRIDE = 28, sampler2DArray, and IMG0 shaders', () => {
    expect(DELTA_L_MIN).toBe(0.08);
    expect(TEXT_VERTEX_STRIDE).toBe(28);
    expect(packLayerAndAtlasPage(0x1234, 5)).toBe(((5 & 0xff) << 16) | 0x1234);

    // Gray-theme perceptual contrast guard constant pinned in shaders
    expect(FLAT_VERT_SRC).toContain('DELTA_L_MIN = 0.08');
    expect(LINE_VERT_SRC).toContain('DELTA_L_MIN = 0.08');
    expect(TEXT_VERT_SRC).toContain('DELTA_L_MIN = 0.08');

    // u_showText in FLAT, DOT, LINE shaders for 0.00 ms SHX glyph-stroke culling
    expect(FLAT_VERT_SRC).toContain('uniform int u_showText;');
    expect(DOT_VERT_SRC).toContain('uniform int u_showText;');
    expect(LINE_VERT_SRC).toContain('uniform int u_showText;');

    // u_lwtScale in LINE & DOT shaders
    expect(LINE_VERT_SRC).toContain('uniform float u_lwtScale;');
    expect(DOT_VERT_SRC).toContain('uniform float u_lwtScale;');

    // TEXTURE_2D_ARRAY text shaders preserve 4-tap dFdx/dFdy supersampling & 28B packed stride
    expect(TEXT_VERT_SRC).toContain('a_layerPage');
    expect(TEXT_VERT_SRC).toContain('v_atlasPage');
    expect(TEXT_FRAG_SRC).toContain('sampler2DArray u_atlas');
    expect(TEXT_FRAG_SRC).toContain('vec3(v_uv + o0, v_atlasPage)');
    expect(TEXT_FRAG_SRC).toContain('dFdx(v_uv)');
    expect(TEXT_FRAG_SRC).toContain('dFdy(v_uv)');
    expect(TEXT_FRAG_SRC).toContain('1.25 / 2048.0');

    // IMG0 shaders
    expect(IMAGE_VERT_SRC).toContain('isLayerVisible');
    expect(IMAGE_FRAG_SRC).toContain('u_imageTex');
  });

  it('allocates 4-layer TEXTURE_2D_ARRAY, expands 4->8 layers deleting old texture + bumping generation, and evicts LRU page on 8-page fill', () => {
    // With bucket=128, cellW/cellH=190px -> padded=194px -> 10x10 = 100 glyphs per 2048x2048 page.
    // 4 pages = 400 glyphs -> 401st glyph triggers 4->8 expansion (32 MiB R8)!
    // 8 pages = 800 glyphs -> 801st glyph triggers LRU page eviction + generation bump!
    withFakeGlyphCanvas(190, () => {
      const mock = createArrayTextureMockGl(256);
      let trackedBytes = 0;
      const atlas = new GlyphAtlas(mock.gl, undefined, undefined, (bytes) => {
        trackedBytes = bytes;
      });

      expect(INITIAL_ATLAS_LAYERS).toBe(4);
      expect(MAX_ATLAS_LAYERS).toBe(8);
      expect(atlas.getLayerCount()).toBe(4);
      expect(atlas.getAllocatedBytes()).toBe(ATLAS_SIZE * ATLAS_SIZE * 4);
      expect(trackedBytes).toBe(16 * 1024 * 1024);
      expect(mock.texImage3DCalls).toEqual([
        { target: 0x8c1a, width: 2048, height: 2048, depth: 4 },
      ]);
      expect(mock.liveTextures.size).toBe(1);

      const gen0 = atlas.getGeneration();
      // Fill all 4 initial pages (100 glyphs per page = 400 glyphs)
      atlas.setCurrentFrame(1);
      let code = 0x4e00;
      let countUntilExpand = 0;
      while (atlas.getLayerCount() === 4 && countUntilExpand < 600) {
        const res = atlas.lookupOrRasterize(String.fromCodePoint(code++), 128);
        expect(res.status).toBe('ok');
        countUntilExpand += 1;
      }

      // Expansion 4 -> 8 layers happened: old texture deleted, new 8-layer 32 MiB texture created, generation bumped!
      expect(atlas.getLayerCount()).toBe(8);
      expect(countUntilExpand).toBeGreaterThan(100);
      expect(atlas.getAllocatedBytes()).toBe(32 * 1024 * 1024);
      expect(trackedBytes).toBe(32 * 1024 * 1024);
      expect(mock.deletedTextureCount).toBe(1);
      expect(mock.liveTextures.size).toBe(1);
      expect(atlas.getGeneration()).toBe(gen0 + 1);
      expect(mock.texImage3DCalls[1]).toEqual({
        target: 0x8c1a,
        width: 2048,
        height: 2048,
        depth: 8,
      });

      // Now fill all 8 pages, stamping page 3 with older frame 2 and all other pages with frame 10.
      const genAfterGrow = atlas.getGeneration();
      const page0SampleChar = String.fromCodePoint(code - 1);
      let filled = 1;
      while (atlas.getGeneration() === genAfterGrow && filled < 1200) {
        const ch = String.fromCodePoint(code++);
        // Assign frame 2 while filling page 3 (approx glyphs 300..399), frame 10 elsewhere.
        atlas.setCurrentFrame(filled >= 300 && filled < 400 ? 2 : 10);
        const res = atlas.lookupOrRasterize(ch, 128);
        expect(res.status).toBe('ok');
        if (res.status === 'ok' && res.metrics.atlasPage === 3) {
          // Ensure page 3 keeps lastUsedFrame = 2
          atlas.setCurrentFrame(2);
          atlas.lookupOrRasterize(ch, 128);
        }
        filled += 1;
        if (filled === 799) {
          // Touch page 0 at frame 10 so page 3 is strictly the oldest page before the 801st glyph overflows!
          atlas.setCurrentFrame(10);
          atlas.lookupOrRasterize(page0SampleChar, 128);
        }
      }

      // Overflowing all 8 pages MUST have evicted LRU page 3 and incremented generation!
      expect(atlas.getGeneration()).toBe(genAfterGrow + 1);
      expect(atlas.getLayerCount()).toBe(8);
      expect(mock.liveTextures.size).toBe(1);
      // The overflowing glyph was placed on evicted page 3!
      const lastUploaded = mock.texSubImage3DCalls[mock.texSubImage3DCalls.length - 1]!;
      expect(lastUploaded.z).toBe(3);

      atlas.dispose();
      expect(mock.liveTextures.size).toBe(0);
    });
  });
});
