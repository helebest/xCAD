export const ATLAS_SIZE = 2048;
export const GLYPH_PADDING_PX = 2;
export const INITIAL_ATLAS_LAYERS = 4;
export const MAX_ATLAS_LAYERS = 8;
export const QUANTIZED_FONT_BUCKETS = [32, 64, 128] as const;
export type QuantizedFontBucket = (typeof QUANTIZED_FONT_BUCKETS)[number];

/** Subpixel cull threshold in CSS pixels: text shorter than 2.0 px is skipped. */
export const SUBPIXEL_TEXT_CULL_PX = 2.0;

export interface GlyphMetrics {
  /** Normalized UV rectangle `[u0, v0, u1, v1]` inside a 2048×2048 R8 atlas page. */
  u0: number;
  v0: number;
  u1: number;
  v1: number;
  /** Zero-based layer index inside the WebGL2 `TEXTURE_2D_ARRAY` (`0..7`). */
  atlasPage: number;
  /** Advance width normalized to `1.0` em (`bucketPx`). */
  advanceNorm: number;
  /** Glyph bitmap width normalized to `1.0` em. */
  widthNorm: number;
  /** Glyph bitmap height normalized to `1.0` em. */
  heightNorm: number;
  /** Horizontal bearing offset normalized to `1.0` em. */
  offsetXNorm: number;
  /** Vertical baseline offset (bottom edge relative to baseline) normalized to `1.0` em. */
  offsetYNorm: number;
}

/**
 * Picks the smallest quantized glyph bucket (`32 / 64 / 128 px`) that preserves crispness
 * for the requested physical screen height in pixels.
 */
export function selectQuantizedFontBucket(physicalHeightPx: number): QuantizedFontBucket {
  if (physicalHeightPx <= 36) return 32;
  if (physicalHeightPx <= 76) return 64;
  return 128;
}

export type GlyphLookupResult =
  | { status: 'ok'; metrics: GlyphMetrics }
  | { status: 'atlas-full' }
  | { status: 'unavailable' };

/** Default font fallback stack combining the embedded open CJK subset with OS CJK sans-serif fonts. */
export const DEFAULT_GLYPH_FONT_FAMILY =
  "'NotoSansSC-xCAD', 'PingFang SC', 'Microsoft YaHei', 'Hiragino Sans GB', 'Noto Sans CJK SC', sans-serif";

/** Primary lazy-sliced SIL OFL CJK font family name. */
const PRIMARY_CJK_FONT_FAMILY = 'NotoSansSC-xCAD';

interface AtlasPageState {
  shelfX: number;
  shelfY: number;
  shelfHeight: number;
  lastUsedFrame: number;
  keys: Set<string>;
}

function createEmptyPage(frame: number): AtlasPageState {
  return {
    shelfX: GLYPH_PADDING_PX,
    shelfY: GLYPH_PADDING_PX,
    shelfHeight: 0,
    lastUsedFrame: frame,
    keys: new Set<string>(),
  };
}

/**
 * WebGL2 `TEXTURE_2D_ARRAY` multi-page LRU `GlyphAtlas` (`2048×2048×N` `R8`, `2 px` anti-bleed padding).
 *
 * - Starts with `4` layers (`16 MiB R8`); when all `4` layers fill, reallocates a fresh `8`-layer
 *   (`32 MiB R8`) array texture, deletes the old texture, and increments `generation += 1`.
 * - When all `8` layers fill, evicts the least-recently-used page by `lastUsedFrame` and increments
 *   `generation += 1` so `textCacheKey` automatically rebuilds with valid page indices.
 * - Tracks lazy `unicode-range` `@font-face` (`NotoSansSC-xCAD`) provisional glyphs and evicts
 *   them selectively on `document.fonts` `loadingdone`.
 */
export class GlyphAtlas {
  private readonly gl: WebGL2RenderingContext;
  private texture: WebGLTexture | null;
  private readonly fontFamily: string;
  private readonly cache = new Map<string, GlyphMetrics>();
  private readonly provisionalFallbackKeys = new Set<string>();
  private readonly pendingFontLoads = new Set<string>();
  private readonly scratchCanvas: HTMLCanvasElement | null;
  private readonly scratchCtx: CanvasRenderingContext2D | null;
  private onProvisionalEvicted: (() => void) | null;
  private readonly onBytesChanged: ((bytes: number) => void) | null;
  private readonly onFontLoadingDoneBound: () => void;
  private readonly useArrayTexture: boolean;
  private readonly maxLayers: number;
  private layerCount: number;
  private pages: AtlasPageState[] = [];
  private currentFrame = 1;
  private generation = 0;
  private disposed = false;

  constructor(
    gl: WebGL2RenderingContext,
    fontFamily = DEFAULT_GLYPH_FONT_FAMILY,
    onProvisionalEvicted?: () => void,
    onBytesChanged?: (bytes: number) => void,
  ) {
    this.gl = gl;
    this.fontFamily = fontFamily;
    this.onProvisionalEvicted = onProvisionalEvicted ?? null;
    this.onBytesChanged = onBytesChanged ?? null;

    const rawMaxArrayLayers = Number(
      gl.getParameter(gl.MAX_ARRAY_TEXTURE_LAYERS ?? 0x88ff) ?? 0,
    );
    this.useArrayTexture = typeof gl.texImage3D === 'function';
    const queriedMax =
      Number.isFinite(rawMaxArrayLayers) && rawMaxArrayLayers >= 1
        ? rawMaxArrayLayers
        : MAX_ATLAS_LAYERS;
    this.maxLayers = Math.max(1, Math.min(MAX_ATLAS_LAYERS, queriedMax));
    this.layerCount = Math.min(INITIAL_ATLAS_LAYERS, this.maxLayers);

    this.texture = null;
    this.allocateAtlasTexture(this.layerCount);
    this.initPages(this.layerCount);

    if (typeof document !== 'undefined') {
      const canvas = document.createElement('canvas');
      canvas.width = 256;
      canvas.height = 256;
      this.scratchCanvas = canvas;
      this.scratchCtx = canvas.getContext('2d', { willReadFrequently: true });
    } else {
      this.scratchCanvas = null;
      this.scratchCtx = null;
    }

    this.onFontLoadingDoneBound = () => {
      this.evictProvisionalFallbacks();
    };
    if (
      typeof document !== 'undefined' &&
      document.fonts &&
      typeof document.fonts.addEventListener === 'function'
    ) {
      document.fonts.addEventListener('loadingdone', this.onFontLoadingDoneBound);
    }
  }

  private getTextureTarget(): number {
    return this.useArrayTexture
      ? (this.gl.TEXTURE_2D_ARRAY ?? 0x8c1a)
      : this.gl.TEXTURE_2D;
  }

  private allocateAtlasTexture(layers: number): void {
    const gl = this.gl;
    if (this.texture) {
      gl.deleteTexture(this.texture);
      this.texture = null;
    }
    const tex = gl.createTexture();
    this.texture = tex;
    this.layerCount = layers;

    if (tex) {
      const target = this.getTextureTarget();
      gl.bindTexture(target, tex);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
      gl.texParameteri(target, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(target, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(target, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(target, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      if (this.useArrayTexture) {
        gl.texImage3D(
          target,
          0,
          gl.R8,
          ATLAS_SIZE,
          ATLAS_SIZE,
          layers,
          0,
          gl.RED,
          gl.UNSIGNED_BYTE,
          null,
        );
      } else {
        gl.texImage2D(
          gl.TEXTURE_2D,
          0,
          gl.R8,
          ATLAS_SIZE,
          ATLAS_SIZE,
          0,
          gl.RED,
          gl.UNSIGNED_BYTE,
          null,
        );
      }
      gl.bindTexture(target, null);
    }

    this.onBytesChanged?.(this.getAllocatedBytes());
  }

  private initPages(layers: number): void {
    this.pages = Array.from({ length: layers }, () => createEmptyPage(this.currentFrame));
  }

  setOnProvisionalEvicted(cb: (() => void) | null): void {
    this.onProvisionalEvicted = cb;
  }

  setCurrentFrame(frame: number): void {
    this.currentFrame = frame;
  }

  getTexture(): WebGLTexture | null {
    return this.texture;
  }

  isArrayTexture(): boolean {
    return this.useArrayTexture;
  }

  getLayerCount(): number {
    return this.layerCount;
  }

  getMaxLayers(): number {
    return this.maxLayers;
  }

  getAllocatedBytes(): number {
    if (!this.texture) return 0;
    return ATLAS_SIZE * ATLAS_SIZE * this.layerCount;
  }

  getPageLastUsedFrame(pageIdx: number): number {
    return this.pages[pageIdx]?.lastUsedFrame ?? 0;
  }

  getGlyphCount(): number {
    return this.cache.size;
  }

  getProvisionalFallbackCount(): number {
    return this.provisionalFallbackKeys.size;
  }

  /** Monotonic generation counter incremented whenever the atlas expands, evicts a page, or invalidates provisional keys. */
  getGeneration(): number {
    return this.generation;
  }

  /**
   * Evicts provisional fallback glyphs whose lazy `unicode-range` `@font-face` slice is now
   * reported loaded by `document.fonts.check(...)`, bumps `generation`, and notifies listeners.
   */
  evictProvisionalFallbacks(): number {
    if (this.disposed || this.provisionalFallbackKeys.size === 0) return 0;
    const canCheck =
      typeof document !== 'undefined' &&
      Boolean(document.fonts) &&
      typeof document.fonts.check === 'function';

    const readyKeys: string[] = [];
    for (const key of this.provisionalFallbackKeys) {
      if (!canCheck) {
        readyKeys.push(key);
        continue;
      }
      const sep = key.indexOf(':');
      if (sep <= 0) {
        readyKeys.push(key);
        continue;
      }
      const bucket = key.slice(0, sep);
      const ch = key.slice(sep + 1);
      const fontSpec = `400 ${bucket}px ${PRIMARY_CJK_FONT_FAMILY}`;
      let loaded = true;
      try {
        loaded = document.fonts.check(fontSpec, ch);
      } catch {
        loaded = true;
      }
      if (loaded) {
        readyKeys.push(key);
      }
    }

    if (readyKeys.length === 0) return 0;
    for (const key of readyKeys) {
      this.provisionalFallbackKeys.delete(key);
      const existing = this.cache.get(key);
      if (existing) {
        this.pages[existing.atlasPage]?.keys.delete(key);
      }
      this.cache.delete(key);
    }
    this.generation += 1;
    this.onProvisionalEvicted?.();
    return readyKeys.length;
  }

  /** Clears cached glyphs and resets all page shelf packers. */
  reset(): void {
    if (this.disposed || !this.texture) return;
    this.cache.clear();
    this.provisionalFallbackKeys.clear();
    this.pendingFontLoads.clear();
    this.initPages(this.layerCount);
    this.generation += 1;
    const gl = this.gl;
    const target = this.getTextureTarget();
    gl.bindTexture(target, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    if (this.useArrayTexture) {
      gl.texImage3D(
        target,
        0,
        gl.R8,
        ATLAS_SIZE,
        ATLAS_SIZE,
        this.layerCount,
        0,
        gl.RED,
        gl.UNSIGNED_BYTE,
        null,
      );
    } else {
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.R8,
        ATLAS_SIZE,
        ATLAS_SIZE,
        0,
        gl.RED,
        gl.UNSIGNED_BYTE,
        null,
      );
    }
    gl.bindTexture(target, null);
  }

  private checkLazyFontSlice(char: string, bucket: QuantizedFontBucket, key: string): void {
    if (char.trim().length === 0 || !this.fontFamily.includes(PRIMARY_CJK_FONT_FAMILY)) {
      return;
    }
    if (typeof document === 'undefined' || !document.fonts) {
      return;
    }
    const fontSpec = `400 ${bucket}px ${PRIMARY_CJK_FONT_FAMILY}`;
    let isLoaded = true;
    try {
      if (typeof document.fonts.check === 'function') {
        isLoaded = document.fonts.check(fontSpec, char);
      }
    } catch {
      isLoaded = true;
    }
    if (!isLoaded) {
      this.provisionalFallbackKeys.add(key);
      if (!this.pendingFontLoads.has(char) && typeof document.fonts.load === 'function') {
        this.pendingFontLoads.add(char);
        void Promise.resolve(document.fonts.load(fontSpec, char)).then(
          () => {
            this.pendingFontLoads.delete(char);
          },
          () => {
            this.pendingFontLoads.delete(char);
          },
        );
      }
    }
  }

  /**
   * Retrieves or rasterizes a glyph across the `TEXTURE_2D_ARRAY` pages.
   * Automatically expands `4 -> 8` layers when initial capacity fills, and evicts the LRU page
   * when all `8` layers fill, incrementing `generation` on both transitions.
   */
  lookupOrRasterize(char: string, bucket: QuantizedFontBucket): GlyphLookupResult {
    if (this.disposed || !this.texture) return { status: 'unavailable' };
    const key = `${bucket}:${char}`;
    const existing = this.cache.get(key);
    if (existing) {
      const page = this.pages[existing.atlasPage];
      if (page) {
        page.lastUsedFrame = this.currentFrame;
      }
      return { status: 'ok', metrics: existing };
    }

    this.checkLazyFontSlice(char, bucket, key);
    const result = this.rasterizeGlyph(char, bucket, key);
    if (result.status === 'ok') {
      this.cache.set(key, result.metrics);
      const page = this.pages[result.metrics.atlasPage];
      if (page) {
        page.keys.add(key);
        page.lastUsedFrame = this.currentFrame;
      }
    } else {
      this.provisionalFallbackKeys.delete(key);
    }
    return result;
  }

  /** Convenience wrapper returning `GlyphMetrics | null`. */
  getOrRasterize(char: string, bucket: QuantizedFontBucket): GlyphMetrics | null {
    const res = this.lookupOrRasterize(char, bucket);
    return res.status === 'ok' ? res.metrics : null;
  }

  private tryAllocateInPage(pageIdx: number, w: number, h: number): [number, number] | null {
    const page = this.pages[pageIdx];
    if (!page) return null;
    const paddedW = w + GLYPH_PADDING_PX * 2;
    const paddedH = h + GLYPH_PADDING_PX * 2;
    if (paddedW > ATLAS_SIZE || paddedH > ATLAS_SIZE) return null;

    if (page.shelfX + paddedW > ATLAS_SIZE) {
      page.shelfX = GLYPH_PADDING_PX;
      page.shelfY += page.shelfHeight + GLYPH_PADDING_PX;
      page.shelfHeight = 0;
    }
    if (page.shelfY + paddedH > ATLAS_SIZE) {
      return null;
    }
    const x = page.shelfX;
    const y = page.shelfY;
    page.shelfX += paddedW;
    if (paddedH > page.shelfHeight) {
      page.shelfHeight = paddedH;
    }
    page.lastUsedFrame = this.currentFrame;
    return [x, y];
  }

  private allocateCellAcrossPages(w: number, h: number): { page: number; x: number; y: number } | null {
    const paddedW = w + GLYPH_PADDING_PX * 2;
    const paddedH = h + GLYPH_PADDING_PX * 2;
    if (paddedW > ATLAS_SIZE || paddedH > ATLAS_SIZE) return null;

    // 1. Try existing pages in order.
    for (let p = 0; p < this.pages.length; p += 1) {
      const pos = this.tryAllocateInPage(p, w, h);
      if (pos) {
        return { page: p, x: pos[0], y: pos[1] };
      }
    }

    // 2. All current pages full: expand 4 -> 8 layers by allocating a new TEXTURE_2D_ARRAY,
    //    deleting the old texture, clearing cached entries, and incrementing generation.
    if (this.useArrayTexture && this.layerCount < this.maxLayers) {
      this.cache.clear();
      this.provisionalFallbackKeys.clear();
      this.allocateAtlasTexture(this.maxLayers);
      this.initPages(this.maxLayers);
      this.generation += 1;
      const pos = this.tryAllocateInPage(0, w, h);
      if (pos) {
        return { page: 0, x: pos[0], y: pos[1] };
      }
      return null;
    }

    // 3. All maxLayers (8) pages full: evict least-recently-used page by lastUsedFrame
    //    and increment generation so textCacheKey invalidates and rebuilds cleanly.
    let lruPage = 0;
    let oldestFrame = this.pages[0]?.lastUsedFrame ?? Number.POSITIVE_INFINITY;
    for (let p = 1; p < this.pages.length; p += 1) {
      const f = this.pages[p]!.lastUsedFrame;
      if (f < oldestFrame) {
        oldestFrame = f;
        lruPage = p;
      }
    }

    const evicted = this.pages[lruPage]!;
    for (const evictedKey of evicted.keys) {
      this.cache.delete(evictedKey);
      this.provisionalFallbackKeys.delete(evictedKey);
    }
    this.pages[lruPage] = createEmptyPage(this.currentFrame);
    this.generation += 1;

    const pos = this.tryAllocateInPage(lruPage, w, h);
    if (pos) {
      return { page: lruPage, x: pos[0], y: pos[1] };
    }
    return null;
  }

  private rasterizeGlyph(
    char: string,
    bucket: QuantizedFontBucket,
    _key: string,
  ): GlyphLookupResult {
    const ctx = this.scratchCtx;
    const canvas = this.scratchCanvas;
    if (!ctx || !canvas || !this.texture) {
      // Headless / mock WebGL2 fallback metrics (zero DOM dependency in unit tests).
      return {
        status: 'ok',
        metrics: {
          u0: 0,
          v0: 0,
          u1: 0,
          v1: 0,
          atlasPage: 0,
          advanceNorm: char.charCodeAt(0) > 0x7f ? 1.0 : 0.62,
          widthNorm: 0.7,
          heightNorm: 1.0,
          offsetXNorm: 0,
          offsetYNorm: 0,
        },
      };
    }

    const pad = GLYPH_PADDING_PX;
    const cellW = Math.min(canvas.width, Math.ceil(bucket * 1.45) + pad * 2);
    const cellH = Math.min(canvas.height, Math.ceil(bucket * 1.45) + pad * 2);
    const baselineY = Math.round(bucket * 1.08) + pad;
    const drawX = Math.round(bucket * 0.15) + pad;

    ctx.clearRect(0, 0, cellW, cellH);
    ctx.font = `400 ${bucket}px ${this.fontFamily}`;
    ctx.textBaseline = 'alphabetic';
    ctx.textAlign = 'left';
    ctx.fillStyle = '#ffffff';

    const measured = ctx.measureText(char);
    const advancePx = Math.max(bucket * 0.25, measured.width || bucket * 0.65);

    if (char.trim().length === 0) {
      return {
        status: 'ok',
        metrics: {
          u0: 0,
          v0: 0,
          u1: 0,
          v1: 0,
          atlasPage: 0,
          advanceNorm: advancePx / bucket,
          widthNorm: 0,
          heightNorm: 0,
          offsetXNorm: 0,
          offsetYNorm: 0,
        },
      };
    }

    ctx.fillText(char, drawX, baselineY);
    const img = ctx.getImageData(0, 0, cellW, cellH);
    const data = img.data;

    // Tightly crop non-zero alpha bounding box so glyphs pack efficiently.
    let minX = cellW;
    let minY = cellH;
    let maxX = -1;
    let maxY = -1;
    for (let y = 0; y < cellH; y += 1) {
      for (let x = 0; x < cellW; x += 1) {
        const a = data[(y * cellW + x) * 4 + 3] ?? 0;
        if (a > 0) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }

    if (maxX < minX || maxY < minY) {
      return {
        status: 'ok',
        metrics: {
          u0: 0,
          v0: 0,
          u1: 0,
          v1: 0,
          atlasPage: 0,
          advanceNorm: advancePx / bucket,
          widthNorm: 0,
          heightNorm: 0,
          offsetXNorm: 0,
          offsetYNorm: 0,
        },
      };
    }

    const gw = maxX - minX + 1;
    const gh = maxY - minY + 1;
    const slot = this.allocateCellAcrossPages(gw, gh);
    if (!slot) return { status: 'atlas-full' };
    const { page: atlasPage, x: atlasX, y: atlasY } = slot;

    // Upload glyph bitmap surrounded by 2px zeroed anti-bleed border.
    const uploadW = gw + pad * 2;
    const uploadH = gh + pad * 2;
    const alphaBytes = new Uint8Array(uploadW * uploadH);
    for (let y = 0; y < gh; y += 1) {
      for (let x = 0; x < gw; x += 1) {
        const srcIdx = ((minY + y) * cellW + (minX + x)) * 4 + 3;
        alphaBytes[(y + pad) * uploadW + (x + pad)] = data[srcIdx] ?? 0;
      }
    }

    const gl = this.gl;
    const target = this.getTextureTarget();
    gl.bindTexture(target, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    if (this.useArrayTexture && typeof gl.texSubImage3D === 'function') {
      gl.texSubImage3D(
        target,
        0,
        atlasX,
        atlasY,
        atlasPage,
        uploadW,
        uploadH,
        1,
        gl.RED,
        gl.UNSIGNED_BYTE,
        alphaBytes,
      );
    } else {
      gl.texSubImage2D(
        gl.TEXTURE_2D,
        0,
        atlasX,
        atlasY,
        uploadW,
        uploadH,
        gl.RED,
        gl.UNSIGNED_BYTE,
        alphaBytes,
      );
    }
    gl.bindTexture(target, null);

    const u0 = (atlasX + pad) / ATLAS_SIZE;
    const v0 = (atlasY + pad) / ATLAS_SIZE;
    const u1 = (atlasX + pad + gw) / ATLAS_SIZE;
    const v1 = (atlasY + pad + gh) / ATLAS_SIZE;

    return {
      status: 'ok',
      metrics: {
        u0,
        v0,
        u1,
        v1,
        atlasPage,
        advanceNorm: advancePx / bucket,
        widthNorm: gw / bucket,
        heightNorm: gh / bucket,
        offsetXNorm: (minX - drawX) / bucket,
        // Positive upward offset from baseline to bottom edge of glyph box.
        offsetYNorm: (baselineY - (maxY + 1)) / bucket,
      },
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.onProvisionalEvicted = null;
    if (
      typeof document !== 'undefined' &&
      document.fonts &&
      typeof document.fonts.removeEventListener === 'function'
    ) {
      document.fonts.removeEventListener('loadingdone', this.onFontLoadingDoneBound);
    }
    this.cache.clear();
    this.provisionalFallbackKeys.clear();
    this.pendingFontLoads.clear();
    this.pages = [];
    if (this.texture) {
      this.gl.deleteTexture(this.texture);
      this.texture = null;
    }
    this.onBytesChanged?.(0);
  }
}
