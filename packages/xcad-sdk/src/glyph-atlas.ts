export const ATLAS_SIZE = 2048;
export const GLYPH_PADDING_PX = 2;
export const QUANTIZED_FONT_BUCKETS = [32, 64, 128] as const;
export type QuantizedFontBucket = (typeof QUANTIZED_FONT_BUCKETS)[number];

/** Subpixel cull threshold in CSS pixels: text shorter than 2.0 px is skipped. */
export const SUBPIXEL_TEXT_CULL_PX = 2.0;

export interface GlyphMetrics {
  /** Normalized UV rectangle `[u0, v0, u1, v1]` inside the 2048×2048 R8 atlas. */
  u0: number;
  v0: number;
  u1: number;
  v1: number;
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

/**
 * Single-page `2048×2048` `R8` quantized `GlyphAtlas` with `2 px` anti-bleed padding.
 * Rasterizes characters on demand using the same-origin SIL OFL CJK `@font-face`
 * (`NotoSansSC-xCAD`) with automatic fallback to system CJK/sans-serif fonts and
 * `document.fonts` lazy slice invalidation so glyphs auto-upgrade on `loadingdone`.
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
  private readonly onFontLoadingDoneBound: () => void;
  private shelfX = GLYPH_PADDING_PX;
  private shelfY = GLYPH_PADDING_PX;
  private shelfHeight = 0;
  private generation = 0;
  private disposed = false;

  constructor(
    gl: WebGL2RenderingContext,
    fontFamily = DEFAULT_GLYPH_FONT_FAMILY,
    onProvisionalEvicted?: () => void,
  ) {
    this.gl = gl;
    this.fontFamily = fontFamily;
    this.onProvisionalEvicted = onProvisionalEvicted ?? null;
    this.texture = gl.createTexture();

    if (this.texture) {
      gl.bindTexture(gl.TEXTURE_2D, this.texture);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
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
      gl.bindTexture(gl.TEXTURE_2D, null);
    }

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

  setOnProvisionalEvicted(cb: (() => void) | null): void {
    this.onProvisionalEvicted = cb;
  }

  getTexture(): WebGLTexture | null {
    return this.texture;
  }

  getGlyphCount(): number {
    return this.cache.size;
  }

  getProvisionalFallbackCount(): number {
    return this.provisionalFallbackKeys.size;
  }

  /** Monotonic generation counter incremented whenever the atlas texture or provisional cache invalidates. */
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
      this.cache.delete(key);
    }
    this.generation += 1;
    this.onProvisionalEvicted?.();
    return readyKeys.length;
  }

  /** Clears cached glyphs and resets shelf packing (e.g. after `@font-face` finishes loading or batch flush). */
  reset(): void {
    if (this.disposed || !this.texture) return;
    this.cache.clear();
    this.provisionalFallbackKeys.clear();
    this.pendingFontLoads.clear();
    this.shelfX = GLYPH_PADDING_PX;
    this.shelfY = GLYPH_PADDING_PX;
    this.shelfHeight = 0;
    this.generation += 1;
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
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
    gl.bindTexture(gl.TEXTURE_2D, null);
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
   * Retrieves or rasterizes a glyph without silently wiping the atlas mid-batch.
   * Returns `{ status: 'atlas-full' }` when the caller must flush queued glyph vertices
   * before invoking `reset()` and retrying.
   */
  lookupOrRasterize(char: string, bucket: QuantizedFontBucket): GlyphLookupResult {
    if (this.disposed || !this.texture) return { status: 'unavailable' };
    const key = `${bucket}:${char}`;
    const existing = this.cache.get(key);
    if (existing) return { status: 'ok', metrics: existing };

    this.checkLazyFontSlice(char, bucket, key);
    const result = this.rasterizeGlyph(char, bucket);
    if (result.status === 'ok') {
      this.cache.set(key, result.metrics);
    } else {
      this.provisionalFallbackKeys.delete(key);
    }
    return result;
  }

  /** Convenience wrapper returning `GlyphMetrics | null` when atlas-full flushing is not needed. */
  getOrRasterize(char: string, bucket: QuantizedFontBucket): GlyphMetrics | null {
    const res = this.lookupOrRasterize(char, bucket);
    return res.status === 'ok' ? res.metrics : null;
  }

  private allocateCell(w: number, h: number): [number, number] | null {
    const paddedW = w + GLYPH_PADDING_PX * 2;
    const paddedH = h + GLYPH_PADDING_PX * 2;
    if (paddedW > ATLAS_SIZE || paddedH > ATLAS_SIZE) return null;

    if (this.shelfX + paddedW > ATLAS_SIZE) {
      this.shelfX = GLYPH_PADDING_PX;
      this.shelfY += this.shelfHeight + GLYPH_PADDING_PX;
      this.shelfHeight = 0;
    }
    if (this.shelfY + paddedH > ATLAS_SIZE) {
      // Never wipe atlas silently while queued vertices still reference existing UVs.
      return null;
    }
    const x = this.shelfX;
    const y = this.shelfY;
    this.shelfX += paddedW;
    if (paddedH > this.shelfHeight) {
      this.shelfHeight = paddedH;
    }
    return [x, y];
  }

  private rasterizeGlyph(char: string, bucket: QuantizedFontBucket): GlyphLookupResult {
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
    const pos = this.allocateCell(gw, gh);
    if (!pos) return { status: 'atlas-full' };
    const [atlasX, atlasY] = pos;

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
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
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
    gl.bindTexture(gl.TEXTURE_2D, null);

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
    if (this.texture) {
      this.gl.deleteTexture(this.texture);
      this.texture = null;
    }
  }
}
