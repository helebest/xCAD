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

export interface GlyphFontStyle {
  /** Canonical font family from `TXT0` `font_off`/`font_len` (empty uses atlas default stack). */
  fontFamily?: string;
  bold?: boolean;
  italic?: boolean;
}

const SERIF_CJK_TAIL = `'Songti SC', 'STSong', 'Noto Serif CJK SC', '${PRIMARY_CJK_FONT_FAMILY}', serif`;
const SANS_CJK_TAIL = `'PingFang SC', 'Noto Sans CJK SC', '${PRIMARY_CJK_FONT_FAMILY}', sans-serif`;
const YAHEI_STACK = `'Microsoft YaHei', 'PingFang SC', 'Hiragino Sans GB', 'Noto Sans CJK SC', '${PRIMARY_CJK_FONT_FAMILY}', sans-serif`;
const ARIAL_STACK = `'Arial', 'Helvetica Neue', 'Liberation Sans', '${PRIMARY_CJK_FONT_FAMILY}', sans-serif`;

const CANONICAL_FONT_STACKS: ReadonlyMap<string, string> = new Map<string, string>([
  ['simsun', `'SimSun', 'NSimSun', ${SERIF_CJK_TAIL}`],
  ['nsimsun', `'NSimSun', 'SimSun', ${SERIF_CJK_TAIL}`],
  ['simhei', `'SimHei', 'Heiti SC', 'STHeiti', ${SANS_CJK_TAIL}`],
  ['fangsong', `'FangSong', 'FangSong_GB2312', 'STFangsong', ${SERIF_CJK_TAIL}`],
  ['kaiti', `'KaiTi', 'KaiTi_GB2312', 'Kaiti SC', 'STKaiti', ${SERIF_CJK_TAIL}`],
  ['microsoft yahei', YAHEI_STACK],
  ['microsoft yahei light', `'Microsoft YaHei Light', ${YAHEI_STACK}`],
  ['dengxian', `'DengXian', ${SANS_CJK_TAIL}`],
  ['dengxian light', `'DengXian Light', 'DengXian', ${SANS_CJK_TAIL}`],
  ['arial', ARIAL_STACK],
  ['arial narrow', `'Arial Narrow', ${ARIAL_STACK}`],
  ['times new roman', `'Times New Roman', 'Times', 'Liberation Serif', '${PRIMARY_CJK_FONT_FAMILY}', serif`],
  ['courier new', `'Courier New', 'Courier', 'Liberation Mono', '${PRIMARY_CJK_FONT_FAMILY}', monospace`],
  ['tahoma', `'Tahoma', 'Geneva', '${PRIMARY_CJK_FONT_FAMILY}', sans-serif`],
  ['verdana', `'Verdana', 'Geneva', '${PRIMARY_CJK_FONT_FAMILY}', sans-serif`],
]);

const CANONICAL_FONT_ALIASES: ReadonlyMap<string, string> = (() => {
  const m = new Map<string, string>();
  const groups: ReadonlyArray<readonly [string, string]> = [
    ['SimSun', 'simsun|stsong|宋体'],
    ['NSimSun', 'nsimsun|新宋体'],
    ['SimHei', 'simhei|stheiti|黑体'],
    ['FangSong', 'fangsong|fangsong_gb2312|simfang|stfangsong|仿宋|仿宋_gb2312'],
    ['KaiTi', 'kaiti|kaiti_gb2312|simkai|stkaiti|楷体|楷体_gb2312'],
    ['Microsoft YaHei', 'microsoft yahei|msyh|msyhbd|microsoft yahei bold|microsoft yahei ui|microsoft yahei ui bold|微软雅黑'],
    ['Microsoft YaHei Light', 'microsoft yahei light|msyhl|microsoft yahei ui light|微软雅黑 light'],
    ['DengXian', 'dengxian|deng|dengb|dengxian bold|等线'],
    ['DengXian Light', 'dengxian light|dengl|等线 light'],
    ['Arial', 'arial'],
    ['Arial Narrow', 'arial narrow|arialn|arialnb|arialni|arialnbi'],
    ['Times New Roman', 'times new roman'],
    ['Courier New', 'courier new'],
    ['Tahoma', 'tahoma'],
    ['Verdana', 'verdana'],
    [PRIMARY_CJK_FONT_FAMILY, 'notosanssc-xcad|noto sans sc'],
  ];
  for (const [canon, aliases] of groups) {
    for (const alias of aliases.split('|')) m.set(alias, canon);
  }
  return m;
})();

/** Resolves the CSS font-weight (`'300'` for Light families, `'700'` for bold, `'400'` otherwise). */
export function resolveGlyphCssWeight(
  canonicalFamily: string,
  bold?: boolean,
): '300' | '400' | '700' {
  if (bold) return '700';
  if (canonicalFamily === 'Microsoft YaHei Light' || canonicalFamily === 'DengXian Light') {
    return '300';
  }
  return '400';
}

function sanitizeCssFamilyName(raw: string): string {
  return raw.replace(/['"\\\r\n;]/g, '').trim();
}

/** Normalizes a raw font family string to its canonical family key (or empty string for default). */
export function normalizeCanonicalFontFamily(raw?: string): string {
  if (!raw) return '';
  const trimmed = sanitizeCssFamilyName(raw);
  if (!trimmed) return '';
  return CANONICAL_FONT_ALIASES.get(trimmed.toLowerCase()) ?? trimmed;
}

/**
 * Builds the deterministic cache key segment (`fontKey`) for `${fontKey}:${bucket}:${char}`.
 */
export function makeGlyphFontKey(style?: GlyphFontStyle): string {
  const family = normalizeCanonicalFontFamily(style?.fontFamily).replace(/:/g, '_');
  const base = family.length > 0 ? family : 'default';
  const b = style?.bold ? 'b' : '';
  const i = style?.italic ? 'i' : '';
  return b || i ? `${base}|${b}${i}` : base;
}

/**
 * Resolves a canonical family name to a cross-platform OS CJK/Latin CSS font-family stack,
 * keeping `Microsoft YaHei` strictly behind or absent from `SimSun`/`SimHei`/`FangSong`/`KaiTi`
 * stacks and always terminating with `NotoSansSC-xCAD` + generic fallback.
 */
export function resolveGlyphFontStack(
  canonicalFamily?: string,
  defaultStack = DEFAULT_GLYPH_FONT_FAMILY,
  registeredWebFonts?: ReadonlyMap<string, string>,
): string {
  const canonical = normalizeCanonicalFontFamily(canonicalFamily);
  if (!canonical) {
    return defaultStack;
  }
  const lower = canonical.toLowerCase();
  const registered =
    registeredWebFonts?.get(lower) ??
    (canonicalFamily ? registeredWebFonts?.get(canonicalFamily.trim().toLowerCase()) : undefined);
  const baseStack =
    canonical === PRIMARY_CJK_FONT_FAMILY
      ? defaultStack
      : (CANONICAL_FONT_STACKS.get(lower) ?? `'${canonical}', ${defaultStack}`);
  if (registered) {
    const safeWeb = sanitizeCssFamilyName(registered);
    if (safeWeb.length > 0) {
      return `'${safeWeb}', ${baseStack}`;
    }
  }
  return baseStack;
}

interface AtlasPageState {
  _shelfX: number;
  _shelfY: number;
  _shelfHeight: number;
  _lastUsedFrame: number;
  _keys: Set<string>;
}

function createEmptyPage(frame: number): AtlasPageState {
  return {
    _shelfX: GLYPH_PADDING_PX,
    _shelfY: GLYPH_PADDING_PX,
    _shelfHeight: 0,
    _lastUsedFrame: frame,
    _keys: new Set<string>(),
  };
}

interface ProvisionalFallbackEntry {
  _fontSpecs: string[];
  _char: string;
}

/**
 * WebGL2 `TEXTURE_2D_ARRAY` multi-page LRU `GlyphAtlas` (`2048×2048×N` `R8`, `2 px` anti-bleed padding).
 *
 * - Starts with `4` layers (`16 MiB R8`); when all `4` layers fill, reallocates a fresh `8`-layer
 *   (`32 MiB R8`) array texture, deletes the old texture, and increments `generation += 1`.
 * - When all `8` layers fill, evicts the least-recently-used page by `lastUsedFrame` and increments
 *   `generation += 1` so `textCacheKey` automatically rebuilds with valid page indices.
 * - Tracks lazy `@font-face` (`NotoSansSC-xCAD` and any `registerWebFontFamily` target) provisional
 *   glyphs and evicts them selectively per family on `document.fonts` `loadingdone`.
 */
export class GlyphAtlas {
  private readonly _gl: WebGL2RenderingContext;
  private _texture: WebGLTexture | null;
  private readonly _fontFamily: string;
  private readonly _cache = new Map<string, GlyphMetrics>();
  private readonly _provisionalFallbackKeys = new Map<string, ProvisionalFallbackEntry>();
  private readonly _registeredWebFonts = new Map<string, string>();
  private readonly _pendingFontLoads = new Set<string>();
  private readonly _scratchCanvas: HTMLCanvasElement | null;
  private readonly _scratchCtx: CanvasRenderingContext2D | null;
  private _onProvisionalEvicted: (() => void) | null;
  private readonly _onBytesChanged: ((bytes: number) => void) | null;
  private readonly _onFontLoadingDoneBound: () => void;
  private readonly _useArrayTexture: boolean;
  private readonly _maxLayers: number;
  private _layerCount: number;
  private _pages: AtlasPageState[] = [];
  private _currentFrame = 1;
  private _generation = 0;
  private _disposed = false;

  constructor(
    gl: WebGL2RenderingContext,
    fontFamily = DEFAULT_GLYPH_FONT_FAMILY,
    onProvisionalEvicted?: () => void,
    onBytesChanged?: (bytes: number) => void,
  ) {
    this._gl = gl;
    this._fontFamily = fontFamily;
    this._onProvisionalEvicted = onProvisionalEvicted ?? null;
    this._onBytesChanged = onBytesChanged ?? null;

    const rawMaxArrayLayers = Number(
      gl.getParameter(gl.MAX_ARRAY_TEXTURE_LAYERS ?? 0x88ff) ?? 0,
    );
    this._useArrayTexture = typeof gl.texImage3D === 'function';
    const queriedMax =
      Number.isFinite(rawMaxArrayLayers) && rawMaxArrayLayers >= 1
        ? rawMaxArrayLayers
        : MAX_ATLAS_LAYERS;
    this._maxLayers = Math.max(1, Math.min(MAX_ATLAS_LAYERS, queriedMax));
    this._layerCount = Math.min(INITIAL_ATLAS_LAYERS, this._maxLayers);

    this._texture = null;
    this._allocateAtlasTexture(this._layerCount);
    this._initPages(this._layerCount);

    if (typeof document !== 'undefined') {
      const canvas = document.createElement('canvas');
      canvas.width = 256;
      canvas.height = 256;
      this._scratchCanvas = canvas;
      this._scratchCtx = canvas.getContext('2d', { willReadFrequently: true });
    } else {
      this._scratchCanvas = null;
      this._scratchCtx = null;
    }

    this._onFontLoadingDoneBound = () => {
      this.evictProvisionalFallbacks();
    };
    if (
      typeof document !== 'undefined' &&
      document.fonts &&
      typeof document.fonts.addEventListener === 'function'
    ) {
      document.fonts.addEventListener('loadingdone', this._onFontLoadingDoneBound);
    }
  }

  private _getTextureTarget(): number {
    return this._useArrayTexture
      ? (this._gl.TEXTURE_2D_ARRAY ?? 0x8c1a)
      : this._gl.TEXTURE_2D;
  }

  private _allocateAtlasTexture(layers: number): void {
    const gl = this._gl;
    if (this._texture) {
      gl.deleteTexture(this._texture);
      this._texture = null;
    }
    const tex = gl.createTexture();
    this._texture = tex;
    this._layerCount = layers;

    if (tex) {
      const target = this._getTextureTarget();
      gl.bindTexture(target, tex);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
      gl.texParameteri(target, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(target, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(target, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(target, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      if (this._useArrayTexture) {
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

    this._onBytesChanged?.(this.getAllocatedBytes());
  }

  private _initPages(layers: number): void {
    this._pages = Array.from({ length: layers }, () => createEmptyPage(this._currentFrame));
  }

  setOnProvisionalEvicted(cb: (() => void) | null): void {
    this._onProvisionalEvicted = cb;
  }

  setCurrentFrame(frame: number): void {
    this._currentFrame = frame;
  }

  getTexture(): WebGLTexture | null {
    return this._texture;
  }

  isArrayTexture(): boolean {
    return this._useArrayTexture;
  }

  getLayerCount(): number {
    return this._layerCount;
  }

  getMaxLayers(): number {
    return this._maxLayers;
  }

  getAllocatedBytes(): number {
    if (!this._texture) return 0;
    return ATLAS_SIZE * ATLAS_SIZE * this._layerCount;
  }

  getPageLastUsedFrame(pageIdx: number): number {
    return this._pages[pageIdx]?._lastUsedFrame ?? 0;
  }

  getGlyphCount(): number {
    return this._cache.size;
  }

  getProvisionalFallbackCount(): number {
    return this._provisionalFallbackKeys.size;
  }

  /** Monotonic generation counter incremented whenever the atlas expands, evicts a page, or invalidates provisional keys. */
  getGeneration(): number {
    return this._generation;
  }

  /**
   * Registers a dynamic WebFont (`@font-face` / `FontFace` CSS family) for a canonical CAD family
   * (e.g. `registerWebFontFamily('FangSong', 'FangSong-Web')`). Prepends `cssFamily` ahead of the
   * OS fallback stack, tracks lazy loading per family, and evicts any stale cached glyphs for
   * `canonicalName` so they re-rasterize cleanly.
   */
  registerWebFontFamily(canonicalName: string, cssFamily: string): void {
    const canonical = normalizeCanonicalFontFamily(canonicalName);
    const safeCss = sanitizeCssFamilyName(cssFamily);
    if (!canonical || !safeCss) return;
    const lower = canonical.toLowerCase();
    const prev = this._registeredWebFonts.get(lower);
    this._registeredWebFonts.set(lower, safeCss);

    if (this._disposed || prev === safeCss) return;
    const lowerKey = lower.replace(/:/g, '_');
    const toEvict: string[] = [];
    for (const key of this._cache.keys()) {
      const sep = key.indexOf(':');
      if (sep <= 0) continue;
      const fontKey = key.slice(0, sep);
      const famPart = fontKey.split('|')[0]!.toLowerCase();
      if (famPart === lowerKey) {
        toEvict.push(key);
      }
    }
    if (toEvict.length > 0) {
      for (const key of toEvict) {
        this._provisionalFallbackKeys.delete(key);
        const existing = this._cache.get(key);
        if (existing) {
          this._pages[existing.atlasPage]?._keys.delete(key);
        }
        this._cache.delete(key);
      }
      this._generation += 1;
      this._onProvisionalEvicted?.();
    }
  }

  /**
   * Evicts provisional fallback glyphs whose lazy `@font-face` (`NotoSansSC-xCAD` or registered
   * dynamic WebFont family) is now reported loaded by `document.fonts.check(...)`, bumps
   * `generation`, and notifies listeners.
   */
  evictProvisionalFallbacks(): number {
    if (this._disposed || this._provisionalFallbackKeys.size === 0) return 0;
    const canCheck =
      typeof document !== 'undefined' &&
      Boolean(document.fonts) &&
      typeof document.fonts.check === 'function';

    const readyKeys: string[] = [];
    for (const [key, entry] of this._provisionalFallbackKeys) {
      if (!canCheck) {
        readyKeys.push(key);
        continue;
      }
      let anyLoaded = false;
      for (const fontSpec of entry._fontSpecs) {
        let loaded = true;
        try {
          loaded = document.fonts.check(fontSpec, entry._char);
        } catch {
          loaded = true;
        }
        if (loaded) {
          anyLoaded = true;
          break;
        }
      }
      if (anyLoaded) {
        readyKeys.push(key);
      }
    }

    if (readyKeys.length === 0) return 0;
    for (const key of readyKeys) {
      this._provisionalFallbackKeys.delete(key);
      const existing = this._cache.get(key);
      if (existing) {
        this._pages[existing.atlasPage]?._keys.delete(key);
      }
      this._cache.delete(key);
    }
    this._generation += 1;
    this._onProvisionalEvicted?.();
    return readyKeys.length;
  }

  /** Clears cached glyphs and resets all page shelf packers. */
  reset(): void {
    if (this._disposed || !this._texture) return;
    this._cache.clear();
    this._provisionalFallbackKeys.clear();
    this._pendingFontLoads.clear();
    this._initPages(this._layerCount);
    this._generation += 1;
    const gl = this._gl;
    const target = this._getTextureTarget();
    gl.bindTexture(target, this._texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    if (this._useArrayTexture) {
      gl.texImage3D(
        target,
        0,
        gl.R8,
        ATLAS_SIZE,
        ATLAS_SIZE,
        this._layerCount,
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

  private _checkLazyFontSlice(
    char: string,
    bucket: QuantizedFontBucket,
    key: string,
    fontStyle?: GlyphFontStyle,
  ): void {
    if (char.trim().length === 0) {
      return;
    }
    if (typeof document === 'undefined' || !document.fonts) {
      return;
    }
    const canonical = normalizeCanonicalFontFamily(fontStyle?.fontFamily);
    const lower = canonical.toLowerCase();
    const registeredCss = lower ? this._registeredWebFonts.get(lower) : undefined;
    const resolvedStack = resolveGlyphFontStack(
      fontStyle?.fontFamily,
      this._fontFamily,
      this._registeredWebFonts,
    );

    const cssStyle = fontStyle?.italic ? 'italic ' : '';
    const cssWeight = resolveGlyphCssWeight(canonical, fontStyle?.bold);
    const formatCssFamilyToken = (family: string) =>
      /\s/.test(family) ? `"${family}"` : family;

    // Track BOTH any explicitly registered WebFont family AND the lazy unicode-range
    // `NotoSansSC-xCAD` fallback behind OS/registered stacks (using its declared `400` weight).
    const candidates: Array<{ fontSpec: string; loadKey: string }> = [];
    if (registeredCss && registeredCss !== PRIMARY_CJK_FONT_FAMILY) {
      const fontSpec = `${cssStyle}${cssWeight} ${bucket}px ${formatCssFamilyToken(registeredCss)}`;
      candidates.push({
        fontSpec,
        loadKey: `${registeredCss}:${cssStyle}${cssWeight}:${char}`,
      });
    }
    if (resolvedStack.includes(PRIMARY_CJK_FONT_FAMILY)) {
      const fontSpec = `400 ${bucket}px ${PRIMARY_CJK_FONT_FAMILY}`;
      candidates.push({
        fontSpec,
        loadKey: `${PRIMARY_CJK_FONT_FAMILY}:400:${char}`,
      });
    }
    if (candidates.length === 0) {
      return;
    }

    const unloadedSpecs: string[] = [];
    for (const candidate of candidates) {
      let isLoaded = true;
      try {
        if (typeof document.fonts.check === 'function') {
          isLoaded = document.fonts.check(candidate.fontSpec, char);
        }
      } catch {
        isLoaded = true;
      }
      if (!isLoaded) {
        unloadedSpecs.push(candidate.fontSpec);
        if (
          !this._pendingFontLoads.has(candidate.loadKey) &&
          typeof document.fonts.load === 'function'
        ) {
          this._pendingFontLoads.add(candidate.loadKey);
          void Promise.resolve(document.fonts.load(candidate.fontSpec, char)).then(
            () => {
              this._pendingFontLoads.delete(candidate.loadKey);
            },
            () => {
              this._pendingFontLoads.delete(candidate.loadKey);
            },
          );
        }
      }
    }
    if (unloadedSpecs.length > 0) {
      this._provisionalFallbackKeys.set(key, { _fontSpecs: unloadedSpecs, _char: char });
    }
  }

  /**
   * Retrieves or rasterizes a glyph across the `TEXTURE_2D_ARRAY` pages.
   * Automatically expands `4 -> 8` layers when initial capacity fills, and evicts the LRU page
   * when all `8` layers fill, incrementing `generation` on both transitions.
   */
  lookupOrRasterize(
    char: string,
    bucket: QuantizedFontBucket,
    fontStyle?: GlyphFontStyle,
  ): GlyphLookupResult {
    if (this._disposed || !this._texture) return { status: 'unavailable' };
    const fontKey = makeGlyphFontKey(fontStyle);
    const key = `${fontKey}:${bucket}:${char}`;
    const existing = this._cache.get(key);
    if (existing) {
      const page = this._pages[existing.atlasPage];
      if (page) {
        page._lastUsedFrame = this._currentFrame;
      }
      return { status: 'ok', metrics: existing };
    }

    this._checkLazyFontSlice(char, bucket, key, fontStyle);
    const result = this._rasterizeGlyph(char, bucket, key, fontStyle);
    if (result.status === 'ok') {
      this._cache.set(key, result.metrics);
      const page = this._pages[result.metrics.atlasPage];
      if (page) {
        page._keys.add(key);
        page._lastUsedFrame = this._currentFrame;
      }
    } else {
      this._provisionalFallbackKeys.delete(key);
    }
    return result;
  }

  /** Convenience wrapper returning `GlyphMetrics | null`. */
  getOrRasterize(
    char: string,
    bucket: QuantizedFontBucket,
    fontStyle?: GlyphFontStyle,
  ): GlyphMetrics | null {
    const res = this.lookupOrRasterize(char, bucket, fontStyle);
    return res.status === 'ok' ? res.metrics : null;
  }

  private _tryAllocateInPage(pageIdx: number, w: number, h: number): [number, number] | null {
    const page = this._pages[pageIdx];
    if (!page) return null;
    const paddedW = w + GLYPH_PADDING_PX * 2;
    const paddedH = h + GLYPH_PADDING_PX * 2;
    if (paddedW > ATLAS_SIZE || paddedH > ATLAS_SIZE) return null;

    if (page._shelfX + paddedW > ATLAS_SIZE) {
      page._shelfX = GLYPH_PADDING_PX;
      page._shelfY += page._shelfHeight + GLYPH_PADDING_PX;
      page._shelfHeight = 0;
    }
    if (page._shelfY + paddedH > ATLAS_SIZE) {
      return null;
    }
    const x = page._shelfX;
    const y = page._shelfY;
    page._shelfX += paddedW;
    if (paddedH > page._shelfHeight) {
      page._shelfHeight = paddedH;
    }
    page._lastUsedFrame = this._currentFrame;
    return [x, y];
  }

  private _allocateCellAcrossPages(w: number, h: number): { _page: number; _x: number; _y: number } | null {
    const paddedW = w + GLYPH_PADDING_PX * 2;
    const paddedH = h + GLYPH_PADDING_PX * 2;
    if (paddedW > ATLAS_SIZE || paddedH > ATLAS_SIZE) return null;

    // 1. Try existing pages in order.
    for (let p = 0; p < this._pages.length; p += 1) {
      const pos = this._tryAllocateInPage(p, w, h);
      if (pos) {
        return { _page: p, _x: pos[0], _y: pos[1] };
      }
    }

    // 2. All current pages full: expand 4 -> 8 layers by allocating a new TEXTURE_2D_ARRAY,
    //    deleting the old texture, clearing cached entries, and incrementing generation.
    if (this._useArrayTexture && this._layerCount < this._maxLayers) {
      this._cache.clear();
      this._provisionalFallbackKeys.clear();
      this._allocateAtlasTexture(this._maxLayers);
      this._initPages(this._maxLayers);
      this._generation += 1;
      const pos = this._tryAllocateInPage(0, w, h);
      if (pos) {
        return { _page: 0, _x: pos[0], _y: pos[1] };
      }
      return null;
    }

    // 3. All maxLayers (8) pages full: evict least-recently-used page by lastUsedFrame
    //    and increment generation so textCacheKey invalidates and rebuilds cleanly.
    let lruPage = 0;
    let oldestFrame = this._pages[0]?._lastUsedFrame ?? Number.POSITIVE_INFINITY;
    for (let p = 1; p < this._pages.length; p += 1) {
      const f = this._pages[p]!._lastUsedFrame;
      if (f < oldestFrame) {
        oldestFrame = f;
        lruPage = p;
      }
    }

    const evicted = this._pages[lruPage]!;
    for (const evictedKey of evicted._keys) {
      this._cache.delete(evictedKey);
      this._provisionalFallbackKeys.delete(evictedKey);
    }
    this._pages[lruPage] = createEmptyPage(this._currentFrame);
    this._generation += 1;

    const pos = this._tryAllocateInPage(lruPage, w, h);
    if (pos) {
      return { _page: lruPage, _x: pos[0], _y: pos[1] };
    }
    return null;
  }

  private _rasterizeGlyph(
    char: string,
    bucket: QuantizedFontBucket,
    _key: string,
    fontStyle?: GlyphFontStyle,
  ): GlyphLookupResult {
    const ctx = this._scratchCtx;
    const canvas = this._scratchCanvas;
    if (!ctx || !canvas || !this._texture) {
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

    const canonical = normalizeCanonicalFontFamily(fontStyle?.fontFamily);
    const fontStack = resolveGlyphFontStack(
      fontStyle?.fontFamily,
      this._fontFamily,
      this._registeredWebFonts,
    );
    const cssStyle = fontStyle?.italic ? 'italic ' : '';
    const cssWeight = resolveGlyphCssWeight(canonical, fontStyle?.bold);

    ctx.clearRect(0, 0, cellW, cellH);
    ctx.font = `${cssStyle}${cssWeight} ${bucket}px ${fontStack}`;
    ctx.textBaseline = 'alphabetic';
    ctx.textAlign = 'left';
    ctx.fillStyle = '#ffffff';

    const measured = ctx.measureText(char);
    let effectiveAdvancePx = Math.max(bucket * 0.25, measured.width || bucket * 0.65);

    if (char.trim().length === 0) {
      return {
        status: 'ok',
        metrics: {
          u0: 0,
          v0: 0,
          u1: 0,
          v1: 0,
          atlasPage: 0,
          advanceNorm: effectiveAdvancePx / bucket,
          widthNorm: 0,
          heightNorm: 0,
          offsetXNorm: 0,
          offsetYNorm: 0,
        },
      };
    }

    const scanAlphaBounds = (pixels: Uint8ClampedArray) => {
      let bMinX = cellW;
      let bMinY = cellH;
      let bMaxX = -1;
      let bMaxY = -1;
      for (let y = 0; y < cellH; y += 1) {
        for (let x = 0; x < cellW; x += 1) {
          const a = pixels[(y * cellW + x) * 4 + 3] ?? 0;
          if (a > 0) {
            if (x < bMinX) bMinX = x;
            if (x > bMaxX) bMaxX = x;
            if (y < bMinY) bMinY = y;
            if (y > bMaxY) bMaxY = y;
          }
        }
      }
      return { _minX: bMinX, _minY: bMinY, _maxX: bMaxX, _maxY: bMaxY };
    };

    ctx.fillText(char, drawX, baselineY);
    let img = ctx.getImageData(0, 0, cellW, cellH);
    let data = img.data;
    let bounds = scanAlphaBounds(data);

    // Guard U+25CB ('○'): some fonts draw a small geometric circle (< 0.72 * bucket) instead of
    // a fullwidth CJK-height ring. Synthesize a crisp 0.82 * bucket vector ring so dates like
    // "二○二六年" align uniformly with surrounding fullwidth CJK glyphs.
    const measuredH = bounds._maxY >= bounds._minY ? bounds._maxY - bounds._minY + 1 : 0;
    if (
      char === '\u25cb' &&
      measuredH < 0.72 * bucket &&
      typeof ctx.beginPath === 'function' &&
      typeof ctx.arc === 'function' &&
      typeof ctx.stroke === 'function'
    ) {
      effectiveAdvancePx = Math.max(effectiveAdvancePx, bucket);
      const outerDiam = 0.82 * bucket;
      const strokeW = Math.max(1.5, bucket * (fontStyle?.bold ? 0.115 : 0.085));
      const radius = Math.max(1, (outerDiam - strokeW) * 0.5);
      const cx = drawX + effectiveAdvancePx * 0.5;
      const cy = baselineY - bucket * 0.38;
      ctx.clearRect(0, 0, cellW, cellH);
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.strokeStyle = '#ffffff';
      ctx.lineWidth = strokeW;
      ctx.stroke();
      img = ctx.getImageData(0, 0, cellW, cellH);
      data = img.data;
      bounds = scanAlphaBounds(data);
    }

    const { _minX: minX, _minY: minY, _maxX: maxX, _maxY: maxY } = bounds;
    if (maxX < minX || maxY < minY) {
      return {
        status: 'ok',
        metrics: {
          u0: 0,
          v0: 0,
          u1: 0,
          v1: 0,
          atlasPage: 0,
          advanceNorm: effectiveAdvancePx / bucket,
          widthNorm: 0,
          heightNorm: 0,
          offsetXNorm: 0,
          offsetYNorm: 0,
        },
      };
    }

    const gw = maxX - minX + 1;
    const gh = maxY - minY + 1;
    const slot = this._allocateCellAcrossPages(gw, gh);
    if (!slot) return { status: 'atlas-full' };
    const { _page: atlasPage, _x: atlasX, _y: atlasY } = slot;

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

    const gl = this._gl;
    const target = this._getTextureTarget();
    gl.bindTexture(target, this._texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    if (this._useArrayTexture && typeof gl.texSubImage3D === 'function') {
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
        advanceNorm: effectiveAdvancePx / bucket,
        widthNorm: gw / bucket,
        heightNorm: gh / bucket,
        offsetXNorm: (minX - drawX) / bucket,
        // Positive upward offset from baseline to bottom edge of glyph box.
        offsetYNorm: (baselineY - (maxY + 1)) / bucket,
      },
    };
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this._onProvisionalEvicted = null;
    if (
      typeof document !== 'undefined' &&
      document.fonts &&
      typeof document.fonts.removeEventListener === 'function'
    ) {
      document.fonts.removeEventListener('loadingdone', this._onFontLoadingDoneBound);
    }
    this._cache.clear();
    this._provisionalFallbackKeys.clear();
    this._registeredWebFonts.clear();
    this._pendingFontLoads.clear();
    this._pages = [];
    if (this._texture) {
      this._gl.deleteTexture(this._texture);
      this._texture = null;
    }
    this._onBytesChanged?.(0);
  }
}
