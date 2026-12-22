import { GlyphAtlas, normalizeCanonicalFontFamily } from './glyph-atlas.js';
import {
  CLIP_FRAG_SRC,
  CLIP_VERT_SRC,
  DIFF_COMPOSITE_FRAG_SRC,
  DOT_FRAG_SRC,
  DOT_VERT_SRC,
  FLAT_VERT_SRC,
  FULLSCREEN_QUAD_VERT_SRC,
  HOTSPOT_REDUCE_FRAG_SRC,
  IMAGE_FRAG_SRC,
  IMAGE_VERT_SRC,
  LINE_FRAG_SRC,
  LINE_VERT_SRC,
  OVERLAY_COMPOSITE_FRAG_SRC,
  TEXT_FRAG_SRC,
  TEXT_VERT_SRC,
  TRI_FRAG_SRC,
  TRI_VERT_SRC,
} from './shaders.js';
import type { ThumbnailBitmapResult } from './types.js';

export interface CompareTextureBundle {
  width: number;
  height: number;
  texCompareA: WebGLTexture;
  texCompareB: WebGLTexture;
  fboCompareResolveA: WebGLFramebuffer;
  fboCompareResolveB: WebGLFramebuffer;
}

export interface HotspotFramebufferBundle {
  renderSize: number;
  gridSize: number;
  fboHotspot512: WebGLFramebuffer;
  texHotspotA: WebGLTexture;
  texHotspotB: WebGLTexture;
  texHotspotDiff512: WebGLTexture;
  depthStencilRb512: WebGLRenderbuffer;
  fboHotspot64: WebGLFramebuffer;
  texHotspot64: WebGLTexture;
  pboHotspot64: WebGLBuffer | null;
}

export interface CompareProgramBundle {
  diffCompositeProg: ProgramInfo;
  overlayCompositeProg: ProgramInfo;
  hotspotReduceProg: ProgramInfo;
  fullscreenVao: WebGLVertexArrayObject;
}

export interface ProgramInfo {
  program: WebGLProgram;
  uniforms: Record<string, WebGLUniformLocation | null>;
}

export interface SharedGpuContextOptions {
  preserveDrawingBuffer?: boolean;
  fontFamily?: string;
  /** When `true`, calls `WEBGL_lose_context.loseContext()` after freeing all GL handles on `dispose()`. */
  loseContextOnDispose?: boolean;
  onGlyphAtlasInvalidated?: () => void;
  onSharedBytesChanged?: (key: string, bytes: number) => void;
}

function compileShader(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) {
    throw new Error('Failed to allocate WebGL2 shader');
  }
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const info = gl.getShaderInfoLog(shader) ?? 'unknown compile error';
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile error: ${info}`);
  }
  return shader;
}

function createProgram(
  gl: WebGL2RenderingContext,
  vertSrc: string,
  fragSrc: string,
  uniformNames: readonly string[],
  bindLayerUbo: boolean,
): ProgramInfo {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc);
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    throw new Error('Failed to allocate WebGL2 program');
  }
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);

  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(program) ?? 'unknown link error';
    gl.deleteProgram(program);
    throw new Error(`WebGL2 program link error: ${info}`);
  }

  if (bindLayerUbo) {
    const blockIdx = gl.getUniformBlockIndex(program, 'LayerMaskBlock');
    if (blockIdx !== gl.INVALID_INDEX && blockIdx >= 0) {
      gl.uniformBlockBinding(program, blockIdx, 0);
    }
  }

  const uniforms: Record<string, WebGLUniformLocation | null> = {};
  for (const name of uniformNames) {
    uniforms[name] = gl.getUniformLocation(program, name);
  }
  return { program, uniforms };
}

/**
 * Single workbench-wide WebGL2 context owner:
 * - Holds THE single `WebGL2RenderingContext` (preventing Chromium's 16-context limit across tabs/grid/minimap)
 * - Compiles and shares all 7 shader programs across all open `SceneGpuResident` instances
 * - Owns the shared `TEXTURE_2D_ARRAY` `GlyphAtlas`, `fboMsaa`/`fboResolve`, and lazy offscreen `fboThumb`
 * - Handles `webglcontextlost` (`preventDefault()`) & `webglcontextrestored` with automatic rebuild!
 */
export class SharedGpuContext {
  readonly gl: WebGL2RenderingContext;
  readonly canvas: HTMLCanvasElement | null;
  private readonly _fontFamily: string | undefined;
  private readonly _loseContextOnDispose: boolean;
  private _disposed = false;
  private _contextLost = false;
  private _contextGeneration = 1;

  flatProg!: ProgramInfo;
  dotProg!: ProgramInfo;
  triProg!: ProgramInfo;
  lineProg!: ProgramInfo;
  textProg!: ProgramInfo;
  clipProg!: ProgramInfo;
  imageProg!: ProgramInfo;

  glyphAtlas!: GlyphAtlas;
  fboMsaa!: WebGLFramebuffer;
  colorMsaaRb!: WebGLRenderbuffer;
  depthStencilMsaaRb!: WebGLRenderbuffer;
  fboResolve!: WebGLFramebuffer;
  resolveColorRb!: WebGLRenderbuffer;

  // Lazy offscreen thumbnail FBO (`fboThumb`) — allocated only on first `renderThumbnailToBitmap` call.
  private _fboThumb: WebGLFramebuffer | null = null;
  private _thumbColorRb: WebGLRenderbuffer | null = null;
  private _thumbDepthStencilRb: WebGLRenderbuffer | null = null;
  private _thumbWidth = 0;
  private _thumbHeight = 0;

  private _maxSamples = 0;
  private _fbWidth = 0;
  private _fbHeight = 0;
  private _mainFboBytes = 0;

  // Lazy compare / multi-overlay resources (allocated on demand, released on exit).
  private _diffCompositeProg: ProgramInfo | null = null;
  private _overlayCompositeProg: ProgramInfo | null = null;
  private _hotspotReduceProg: ProgramInfo | null = null;
  private _fullscreenVao: WebGLVertexArrayObject | null = null;
  private _rectClipVao: WebGLVertexArrayObject | null = null;
  private _rectClipVbo: WebGLBuffer | null = null;

  private _texCompareA: WebGLTexture | null = null;
  private _texCompareB: WebGLTexture | null = null;
  private _fboCompareResolveA: WebGLFramebuffer | null = null;
  private _fboCompareResolveB: WebGLFramebuffer | null = null;
  private _compareWidth = 0;
  private _compareHeight = 0;

  // Lazy full-extent hotspot detection buffers (`512x512` -> `64x64` + async PBO + fenceSync).
  private _fboHotspot512: WebGLFramebuffer | null = null;
  private _texHotspotA: WebGLTexture | null = null;
  private _texHotspotB: WebGLTexture | null = null;
  private _texHotspotDiff512: WebGLTexture | null = null;
  private _hotspotDepthStencilRb: WebGLRenderbuffer | null = null;
  private _fboHotspot64: WebGLFramebuffer | null = null;
  private _texHotspot64: WebGLTexture | null = null;
  private _pboHotspot64: WebGLBuffer | null = null;
  private _pendingHotspotSync: WebGLSync | null = null;

  private readonly _livePrograms = new Set<WebGLProgram>();
  private readonly _liveFbos = new Set<WebGLFramebuffer>();
  private readonly _liveRenderbuffers = new Set<WebGLRenderbuffer>();
  private readonly _liveTextures = new Set<WebGLTexture>();
  private readonly _liveVaos = new Set<WebGLVertexArrayObject>();
  private readonly _liveBuffers = new Set<WebGLBuffer>();

  private readonly _contextLostListeners = new Set<() => void>();
  private readonly _contextRestoredListeners = new Set<() => void>();
  private readonly _atlasInvalidatedListeners = new Set<() => void>();
  private readonly _sharedBytesCallbacks = new Set<(key: string, bytes: number) => void>();
  private readonly _registeredWebFonts = new Map<string, string>();

  private readonly _onCanvasContextLostBound: (ev: Event) => void;
  private readonly _onCanvasContextRestoredBound: () => void;

  constructor(
    target: HTMLCanvasElement | WebGL2RenderingContext,
    options: SharedGpuContextOptions = {},
  ) {
    if (typeof (target as HTMLCanvasElement).getContext === 'function') {
      const canvas = target as HTMLCanvasElement;
      const gl = canvas.getContext('webgl2', {
        alpha: false,
        antialias: false,
        depth: true,
        stencil: true,
        premultipliedAlpha: false,
        preserveDrawingBuffer: options.preserveDrawingBuffer ?? false,
      });
      if (!gl) {
        throw new Error('WebGL2 context is unavailable on target canvas');
      }
      this.canvas = canvas;
      this.gl = gl;
    } else {
      const gl = target as WebGL2RenderingContext;
      this.gl = gl;
      this.canvas =
        gl.canvas && typeof (gl.canvas as HTMLCanvasElement).addEventListener === 'function'
          ? (gl.canvas as HTMLCanvasElement)
          : null;
    }

    this._fontFamily = options.fontFamily;
    this._loseContextOnDispose = Boolean(options.loseContextOnDispose);
    if (options.onGlyphAtlasInvalidated) {
      this._atlasInvalidatedListeners.add(options.onGlyphAtlasInvalidated);
    }
    if (options.onSharedBytesChanged) {
      this._sharedBytesCallbacks.add(options.onSharedBytesChanged);
    }

    this._initializeGpuObjects();

    this._onCanvasContextLostBound = (ev: Event) => {
      this.handleContextLost(ev);
    };
    this._onCanvasContextRestoredBound = () => {
      this.handleContextRestored();
    };

    if (this.canvas) {
      this.canvas.addEventListener('webglcontextlost', this._onCanvasContextLostBound);
      this.canvas.addEventListener('webglcontextrestored', this._onCanvasContextRestoredBound);
    }
  }

  private _emitSharedBytes(key: string, bytes: number): void {
    for (const cb of this._sharedBytesCallbacks) {
      cb(key, bytes);
    }
  }

  private _alloc<T>(handle: T | null, set: Set<T>, label: string): T {
    if (!handle) throw new Error(`Failed to create ${label}`);
    set.add(handle);
    return handle;
  }

  private _allocFbo(): WebGLFramebuffer {
    return this._alloc(this.gl.createFramebuffer(), this._liveFbos, 'WebGLFramebuffer');
  }

  private _allocRenderbuffer(): WebGLRenderbuffer {
    return this._alloc(this.gl.createRenderbuffer(), this._liveRenderbuffers, 'WebGLRenderbuffer');
  }

  private _allocTexture(): WebGLTexture {
    return this._alloc(this.gl.createTexture(), this._liveTextures, 'WebGLTexture');
  }

  private _allocVao(): WebGLVertexArrayObject {
    return this._alloc(this.gl.createVertexArray(), this._liveVaos, 'WebGLVertexArrayObject');
  }

  private _allocBuffer(): WebGLBuffer {
    return this._alloc(this.gl.createBuffer(), this._liveBuffers, 'WebGLBuffer');
  }

  private _freeFbo(f: WebGLFramebuffer | null): void {
    if (f && this._liveFbos.delete(f)) this.gl.deleteFramebuffer(f);
  }

  private _freeRenderbuffer(r: WebGLRenderbuffer | null): void {
    if (r && this._liveRenderbuffers.delete(r)) this.gl.deleteRenderbuffer(r);
  }

  private _freeTexture(t: WebGLTexture | null): void {
    if (t && this._liveTextures.delete(t)) this.gl.deleteTexture(t);
  }

  private _freeBuffer(b: WebGLBuffer | null): void {
    if (b && this._liveBuffers.delete(b)) this.gl.deleteBuffer(b);
  }

  private _makeProg(v: string, f: string, uniforms: readonly string[], ubo = true): ProgramInfo {
    const p = createProgram(this.gl, v, f, uniforms, ubo);
    this._livePrograms.add(p.program);
    return p;
  }

  private _initializeGpuObjects(): void {
    const gl = this.gl;
    const rawMaxSamples = Number(gl.getParameter(gl.MAX_SAMPLES) ?? 0);
    this._maxSamples = Number.isFinite(rawMaxSamples) ? Math.min(4, Math.max(0, rawMaxSamples)) : 0;
    this._fbWidth = this._fbHeight = this._mainFboBytes = this._thumbWidth = this._thumbHeight = this._compareWidth = this._compareHeight = 0;

    const baseU = ['u_rteToClip', 'u_lightBg', 'u_enforceContrast', 'u_bgColor', 'u_renderMode', 'u_colorOverride'];
    const vpU = [...baseU, 'u_activeViewportId', 'u_forceOpaque'];
    const lwtU = [...vpU, 'u_dpr', 'u_showLineweight', 'u_lwtScale', 'u_showText'];

    this.flatProg = this._makeProg(FLAT_VERT_SRC, TRI_FRAG_SRC, [...vpU, 'u_allowWipeout', 'u_showText', 'u_wipeoutEraseAlpha']);
    this.dotProg = this._makeProg(DOT_VERT_SRC, DOT_FRAG_SRC, lwtU);
    this.triProg = this._makeProg(TRI_VERT_SRC, TRI_FRAG_SRC, [...vpU, 'u_wipeoutEraseAlpha']);
    this.lineProg = this._makeProg(LINE_VERT_SRC, LINE_FRAG_SRC, [...lwtU, 'u_viewportPx']);
    this.textProg = this._makeProg(TEXT_VERT_SRC, TEXT_FRAG_SRC, [...baseU, 'u_atlas']);
    this.clipProg = this._makeProg(CLIP_VERT_SRC, CLIP_FRAG_SRC, ['u_rteToClip'], false);
    this.imageProg = this._makeProg(IMAGE_VERT_SRC, IMAGE_FRAG_SRC, [
      'u_rteToClip', 'u_layerId', 'u_orderAndFlags', 'u_imageTex', 'u_alpha', 'u_forceOpaque', 'u_renderMode', 'u_monochrome', 'u_colorOverride',
    ]);

    this.fboMsaa = this._allocFbo();
    this.colorMsaaRb = this._allocRenderbuffer();
    this.depthStencilMsaaRb = this._allocRenderbuffer();
    this.fboResolve = this._allocFbo();
    this.resolveColorRb = this._allocRenderbuffer();

    this.glyphAtlas = new GlyphAtlas(
      gl,
      this._fontFamily,
      () => {
        if (!this._disposed) {
          this.invalidateCompareCoverageCache();
          for (const cb of this._atlasInvalidatedListeners) {
            cb();
          }
        }
      },
      (bytes) => {
        this._emitSharedBytes('glyph-atlas', bytes);
      },
    );
    for (const [canonicalName, cssFamily] of this._registeredWebFonts) {
      this.glyphAtlas.registerWebFontFamily(canonicalName, cssFamily);
    }
  }

  /** Registers a dynamic WebFont family on the shared `GlyphAtlas` (preserved across WebGL context restore). */
  registerWebFontFamily(canonicalName: string, cssFamily: string): void {
    const canon = normalizeCanonicalFontFamily(canonicalName);
    const trimmedCss = cssFamily.trim();
    if (!canon || !trimmedCss) return;
    this._registeredWebFonts.set(canon.toLowerCase(), trimmedCss);
    if (!this._disposed) {
      this.glyphAtlas.registerWebFontFamily(canon, trimmedCss);
    }
  }

  /** Handles browser `webglcontextlost` event (`preventDefault()` enables automatic restore). */
  handleContextLost(ev?: Event): void {
    if (this._disposed) return;
    if (ev && typeof ev.preventDefault === 'function') {
      ev.preventDefault();
    }
    this._contextLost = true;
    this.invalidateCompareCoverageCache();
    for (const cb of this._contextLostListeners) {
      cb();
    }
  }

  private _resetLazyHandles(): void {
    this._fboThumb = null;
    this._thumbColorRb = null;
    this._thumbDepthStencilRb = null;
    this._diffCompositeProg = null;
    this._overlayCompositeProg = null;
    this._hotspotReduceProg = null;
    this._fullscreenVao = null;
    this._rectClipVao = null;
    this._rectClipVbo = null;
    this._texCompareA = null;
    this._texCompareB = null;
    this._fboCompareResolveA = null;
    this._fboCompareResolveB = null;
    this._fboHotspot512 = null;
    this._texHotspotA = null;
    this._texHotspotB = null;
    this._texHotspotDiff512 = null;
    this._hotspotDepthStencilRb = null;
    this._fboHotspot64 = null;
    this._texHotspot64 = null;
    this._pboHotspot64 = null;
  }

  /** Handles browser `webglcontextrestored`: rebuilds programs, FBOs, and `GlyphAtlas`, then notifies scenes. */
  handleContextRestored(): void {
    if (this._disposed) return;
    this._contextLost = false;
    this.invalidateCompareCoverageCache();

    // Prior GL handles were invalidated by the lost context; clear tracking sets and rebuild fresh handles.
    this.glyphAtlas.dispose();
    this._livePrograms.clear();
    this._liveFbos.clear();
    this._liveRenderbuffers.clear();
    this._liveTextures.clear();
    this._liveVaos.clear();
    this._liveBuffers.clear();
    this._resetLazyHandles();
    this._pendingHotspotSync = null;
    this._emitSharedBytes('compare-fbo', 0);
    this._emitSharedBytes('hotspot-fbo', 0);

    this._initializeGpuObjects();
    this._contextGeneration += 1;

    for (const cb of this._contextRestoredListeners) {
      cb();
    }
  }

  onContextLost(cb: () => void): () => void {
    this._contextLostListeners.add(cb);
    return () => this._contextLostListeners.delete(cb);
  }

  onContextRestored(cb: () => void): () => void {
    this._contextRestoredListeners.add(cb);
    return () => this._contextRestoredListeners.delete(cb);
  }

  onGlyphAtlasInvalidated(cb: () => void): () => void {
    this._atlasInvalidatedListeners.add(cb);
    return () => this._atlasInvalidatedListeners.delete(cb);
  }

  onSharedBytesChanged(cb: (key: string, bytes: number) => void): () => void {
    this._sharedBytesCallbacks.add(cb);
    cb('glyph-atlas', this.glyphAtlas.getAllocatedBytes());
    return () => this._sharedBytesCallbacks.delete(cb);
  }

  isContextLost(): boolean {
    return this._contextLost;
  }

  getContextGeneration(): number {
    return this._contextGeneration;
  }

  isDisposed(): boolean {
    return this._disposed;
  }

  getFramebufferSize(): [number, number] {
    return [this._fbWidth, this._fbHeight];
  }

  ensureFramebuffers(width: number, height: number): void {
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    if (w === this._fbWidth && h === this._fbHeight) return;

    this._fbWidth = w;
    this._fbHeight = h;
    const gl = this.gl;

    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboMsaa);

    gl.bindRenderbuffer(gl.RENDERBUFFER, this.colorMsaaRb);
    if (this._maxSamples > 0) {
      gl.renderbufferStorageMultisample(gl.RENDERBUFFER, this._maxSamples, gl.RGBA8, w, h);
    } else {
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
    }
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, this.colorMsaaRb);

    gl.bindRenderbuffer(gl.RENDERBUFFER, this.depthStencilMsaaRb);
    if (this._maxSamples > 0) {
      gl.renderbufferStorageMultisample(
        gl.RENDERBUFFER,
        this._maxSamples,
        gl.DEPTH24_STENCIL8,
        w,
        h,
      );
    } else {
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH24_STENCIL8, w, h);
    }
    gl.framebufferRenderbuffer(
      gl.FRAMEBUFFER,
      gl.DEPTH_STENCIL_ATTACHMENT,
      gl.RENDERBUFFER,
      this.depthStencilMsaaRb,
    );

    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboResolve);
    gl.bindRenderbuffer(gl.RENDERBUFFER, this.resolveColorRb);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
    gl.framebufferRenderbuffer(
      gl.FRAMEBUFFER,
      gl.COLOR_ATTACHMENT0,
      gl.RENDERBUFFER,
      this.resolveColorRb,
    );

    gl.bindRenderbuffer(gl.RENDERBUFFER, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);

    const msaaMult = Math.max(1, this._maxSamples);
    const fboBytes = w * h * 4 * (msaaMult * 2 + 1);
    this._mainFboBytes = fboBytes;
    this._emitSharedBytes('main-fbo', fboBytes);
  }

  getMainFboBytes(): number {
    return this._mainFboBytes;
  }

  getMaxSamples(): number {
    return this._maxSamples;
  }

  /** Lazily compiles compare/overlay/hotspot fullscreen programs and empty fullscreen VAO. */
  ensureComparePrograms(): CompareProgramBundle {
    if (this._disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const gl = this.gl;
    if (!this._diffCompositeProg) {
      this._diffCompositeProg = createProgram(
        gl,
        FULLSCREEN_QUAD_VERT_SRC,
        DIFF_COMPOSITE_FRAG_SRC,
        [
          'u_texA',
          'u_texB',
          'u_texSize',
          'u_dpr',
          'u_bgColor',
          'u_colorAdded',
          'u_colorRemoved',
          'u_colorUnchanged',
          'u_showAdded',
          'u_showRemoved',
          'u_showUnchanged',
          'u_curtainEnabled',
          'u_curtainX',
          'u_hotspotEncode',
        ],
        false,
      );
      this._livePrograms.add(this._diffCompositeProg.program);
    }
    if (!this._overlayCompositeProg) {
      this._overlayCompositeProg = createProgram(
        gl,
        FULLSCREEN_QUAD_VERT_SRC,
        OVERLAY_COMPOSITE_FRAG_SRC,
        ['u_sheetTex', 'u_opacityScale'],
        false,
      );
      this._livePrograms.add(this._overlayCompositeProg.program);
    }
    if (!this._hotspotReduceProg) {
      this._hotspotReduceProg = createProgram(
        gl,
        FULLSCREEN_QUAD_VERT_SRC,
        HOTSPOT_REDUCE_FRAG_SRC,
        ['u_sourceTex'],
        false,
      );
      this._livePrograms.add(this._hotspotReduceProg.program);
    }
    if (!this._fullscreenVao) {
      this._fullscreenVao = this._allocVao();
    }
    return {
      diffCompositeProg: this._diffCompositeProg,
      overlayCompositeProg: this._overlayCompositeProg,
      hotspotReduceProg: this._hotspotReduceProg,
      fullscreenVao: this._fullscreenVao,
    };
  }

  /** Lazily allocates a 4-vertex dynamic VAO/VBO for rotated Paper-Space rectangular viewport stencil clipping. */
  ensureRectClipResources(): { vao: WebGLVertexArrayObject; vbo: WebGLBuffer } {
    if (this._disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const gl = this.gl;
    if (!this._rectClipVao || !this._rectClipVbo) {
      this._rectClipVbo = this._allocBuffer();
      this._rectClipVao = this._allocVao();
      gl.bindVertexArray(this._rectClipVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this._rectClipVbo);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
      gl.bindVertexArray(null);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
    }
    return { vao: this._rectClipVao, vbo: this._rectClipVbo };
  }

  private _configureRgba8Texture(tex: WebGLTexture, w: number, h: number): void {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, null);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  private _compareCoverageCacheKey: string | null = null;
  private _compareCoverageCacheOwner: object | null = null;

  matchesCompareCoverageCache(owner: object, key: string): boolean {
    return this._compareCoverageCacheOwner === owner && this._compareCoverageCacheKey === key;
  }

  setCompareCoverageCache(owner: object, key: string): void {
    this._compareCoverageCacheOwner = owner;
    this._compareCoverageCacheKey = key;
  }

  invalidateCompareCoverageCache(): void {
    this._compareCoverageCacheOwner = null;
    this._compareCoverageCacheKey = null;
  }

  /**
   * Lazily allocates the two single-sample `RGBA8` textures (`texCompareA` / `texCompareB`) and
   * their resolve FBOs (`fboCompareResolveA` / `fboCompareResolveB`), reused by both Diff Mode and
   * Multi-Overlay Mode (`texSheetScratch` / `texOverlayAccum`).
   */
  ensureCompareTextures(width: number, height: number): CompareTextureBundle {
    if (this._disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    const gl = this.gl;

    if (!this._texCompareA || !this._texCompareB || !this._fboCompareResolveA || !this._fboCompareResolveB) {
      this._texCompareA = this._allocTexture();
      this._texCompareB = this._allocTexture();
      this._fboCompareResolveA = this._allocFbo();
      this._fboCompareResolveB = this._allocFbo();
      this._compareWidth = 0;
      this._compareHeight = 0;
      this.invalidateCompareCoverageCache();
    }

    if (w !== this._compareWidth || h !== this._compareHeight) {
      this._compareWidth = w;
      this._compareHeight = h;
      this.invalidateCompareCoverageCache();

      this._configureRgba8Texture(this._texCompareA, w, h);
      this._configureRgba8Texture(this._texCompareB, w, h);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this._fboCompareResolveA);
      gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this._texCompareA, 0);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this._fboCompareResolveB);
      gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this._texCompareB, 0);

      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      this._emitSharedBytes('compare-fbo', 2 * w * h * 4);
    }

    return {
      width: this._compareWidth,
      height: this._compareHeight,
      texCompareA: this._texCompareA,
      texCompareB: this._texCompareB,
      fboCompareResolveA: this._fboCompareResolveA,
      fboCompareResolveB: this._fboCompareResolveB,
    };
  }

  /** Releases compare/overlay textures & FBOs immediately on exiting compare/overlay mode. */
  releaseCompareTextures(): void {
    this.invalidateCompareCoverageCache();
    this._freeFbo(this._fboCompareResolveA);
    this._freeFbo(this._fboCompareResolveB);
    this._freeTexture(this._texCompareA);
    this._freeTexture(this._texCompareB);
    this._fboCompareResolveA = null;
    this._fboCompareResolveB = null;
    this._texCompareA = null;
    this._texCompareB = null;
    this._compareWidth = 0;
    this._compareHeight = 0;
    this._emitSharedBytes('compare-fbo', 0);
  }

  /**
   * Lazily allocates dedicated `512×512` (`RGBA8 + DEPTH24_STENCIL8`) and `64×64` Max-Reduction
   * hotspot buffers plus a `16 KiB` `PIXEL_PACK_BUFFER` for non-blocking async readback.
   */
  ensureHotspotFramebuffers(): HotspotFramebufferBundle {
    if (this._disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const gl = this.gl;
    const renderSize = 512;
    const gridSize = 64;

    if (
      !this._fboHotspot512 ||
      !this._texHotspotA ||
      !this._texHotspotB ||
      !this._texHotspotDiff512 ||
      !this._hotspotDepthStencilRb ||
      !this._fboHotspot64 ||
      !this._texHotspot64
    ) {
      this._fboHotspot512 = this._allocFbo();
      this._texHotspotA = this._allocTexture();
      this._texHotspotB = this._allocTexture();
      this._texHotspotDiff512 = this._allocTexture();
      this._hotspotDepthStencilRb = this._allocRenderbuffer();
      this._fboHotspot64 = this._allocFbo();
      this._texHotspot64 = this._allocTexture();

      this._configureRgba8Texture(this._texHotspotA, renderSize, renderSize);
      this._configureRgba8Texture(this._texHotspotB, renderSize, renderSize);
      this._configureRgba8Texture(this._texHotspotDiff512, renderSize, renderSize);
      this._configureRgba8Texture(this._texHotspot64, gridSize, gridSize);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this._fboHotspot512);
      gl.framebufferTexture2D?.(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.TEXTURE_2D,
        this._texHotspotA,
        0,
      );
      gl.bindRenderbuffer(gl.RENDERBUFFER, this._hotspotDepthStencilRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH24_STENCIL8, renderSize, renderSize);
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.DEPTH_STENCIL_ATTACHMENT,
        gl.RENDERBUFFER,
        this._hotspotDepthStencilRb,
      );
      gl.bindRenderbuffer(gl.RENDERBUFFER, null);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this._fboHotspot64);
      gl.framebufferTexture2D?.(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.TEXTURE_2D,
        this._texHotspot64,
        0,
      );
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);

      if (typeof gl.PIXEL_PACK_BUFFER === 'number') {
        this._pboHotspot64 = this._allocBuffer();
        gl.bindBuffer(gl.PIXEL_PACK_BUFFER, this._pboHotspot64);
        gl.bufferData(gl.PIXEL_PACK_BUFFER, gridSize * gridSize * 4, gl.STREAM_READ ?? 0x88e1);
        gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
      }

      // 3 x 512x512 RGBA8 (3 MiB) + 512x512 DEPTH24_STENCIL8 (1 MiB) + 64x64 RGBA8 (16 KiB) + 16 KiB PBO
      const hotspotBytes = renderSize * renderSize * 16 + gridSize * gridSize * 8;
      this._emitSharedBytes('hotspot-fbo', hotspotBytes);
    }

    return {
      renderSize,
      gridSize,
      fboHotspot512: this._fboHotspot512,
      texHotspotA: this._texHotspotA,
      texHotspotB: this._texHotspotB,
      texHotspotDiff512: this._texHotspotDiff512,
      depthStencilRb512: this._hotspotDepthStencilRb,
      fboHotspot64: this._fboHotspot64,
      texHotspot64: this._texHotspot64,
      pboHotspot64: this._pboHotspot64,
    };
  }

  setPendingHotspotSync(sync: WebGLSync | null): void {
    if (this._pendingHotspotSync && this._pendingHotspotSync !== sync) {
      this.gl.deleteSync?.(this._pendingHotspotSync);
    }
    this._pendingHotspotSync = sync;
  }

  getPendingHotspotSync(): WebGLSync | null {
    return this._pendingHotspotSync;
  }

  /** Releases dedicated hotspot FBOs, textures, PBO, and any in-flight GPU fence sync. */
  releaseHotspotFramebuffers(): void {
    this.setPendingHotspotSync(null);
    this._freeFbo(this._fboHotspot512);
    this._freeFbo(this._fboHotspot64);
    this._freeTexture(this._texHotspotA);
    this._freeTexture(this._texHotspotB);
    this._freeTexture(this._texHotspotDiff512);
    this._freeTexture(this._texHotspot64);
    this._freeRenderbuffer(this._hotspotDepthStencilRb);
    this._freeBuffer(this._pboHotspot64);
    this._fboHotspot512 = null;
    this._fboHotspot64 = null;
    this._texHotspotA = null;
    this._texHotspotB = null;
    this._texHotspotDiff512 = null;
    this._texHotspot64 = null;
    this._hotspotDepthStencilRb = null;
    this._pboHotspot64 = null;
    this._emitSharedBytes('hotspot-fbo', 0);
  }

  /** Ensures lazy offscreen `fboThumb` (`RGBA8` + `DEPTH24_STENCIL8`) for zero-extra-context thumbnails. */
  ensureThumbnailFramebuffer(width: number, height: number): WebGLFramebuffer {
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    const gl = this.gl;

    if (!this._fboThumb) {
      this._fboThumb = this._allocFbo();
      this._thumbColorRb = this._allocRenderbuffer();
      this._thumbDepthStencilRb = this._allocRenderbuffer();
    }

    if (w !== this._thumbWidth || h !== this._thumbHeight) {
      this._thumbWidth = w;
      this._thumbHeight = h;

      gl.bindFramebuffer(gl.FRAMEBUFFER, this._fboThumb);
      gl.bindRenderbuffer(gl.RENDERBUFFER, this._thumbColorRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.RENDERBUFFER,
        this._thumbColorRb,
      );

      gl.bindRenderbuffer(gl.RENDERBUFFER, this._thumbDepthStencilRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH24_STENCIL8, w, h);
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.DEPTH_STENCIL_ATTACHMENT,
        gl.RENDERBUFFER,
        this._thumbDepthStencilRb,
      );

      gl.bindRenderbuffer(gl.RENDERBUFFER, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      this._emitSharedBytes('thumb-fbo', w * h * 8);
    }

    return this._fboThumb;
  }

  /**
   * Renders via `drawToFbo` into the shared offscreen `fboThumb` and exports an `ImageBitmap`
   * (or `ImageData` fallback in headless environments) with ZERO additional WebGL2 contexts.
   */
  async renderThumbnailToBitmap(
    drawToFbo: (targetFbo: WebGLFramebuffer, width: number, height: number) => void,
    width: number,
    height: number,
  ): Promise<ThumbnailBitmapResult> {
    if (this._disposed || this._contextLost) {
      throw new Error('SharedGpuContext is unavailable for thumbnail rendering');
    }
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    const fbo = this.ensureThumbnailFramebuffer(w, h);
    const gl = this.gl;

    drawToFbo(fbo, w, h);

    const rawPixels = new Uint8Array(w * h * 4);
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, fbo);
    if (typeof gl.readPixels === 'function') {
      gl.readPixels(0, 0, w, h, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, rawPixels);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);

    // Flip Y from WebGL bottom-left origin to Canvas/ImageBitmap top-left origin.
    const flipped = new Uint8ClampedArray(w * h * 4);
    const rowBytes = w * 4;
    for (let y = 0; y < h; y += 1) {
      const srcRow = (h - 1 - y) * rowBytes;
      const dstRow = y * rowBytes;
      flipped.set(rawPixels.subarray(srcRow, srcRow + rowBytes), dstRow);
    }

    const imageData =
      typeof ImageData !== 'undefined'
        ? new ImageData(flipped, w, h)
        : { width: w, height: h, data: flipped };

    let bitmap: ImageBitmap | null = null;
    if (typeof createImageBitmap === 'function' && typeof ImageData !== 'undefined') {
      try {
        bitmap = await createImageBitmap(imageData as ImageData);
      } catch {
        bitmap = null;
      }
    }

    return { width: w, height: h, bitmap, imageData };
  }

  /** Returns the GPU hardware `GL_MAX_RENDERBUFFER_SIZE` (fallback `4096` if unavailable). */
  getMaxRenderbufferSize(): number {
    if (this._disposed || this._contextLost) return 4096;
    const raw = Number(this.gl.getParameter(this.gl.MAX_RENDERBUFFER_SIZE ?? 0x84e8) ?? 4096);
    return Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : 4096;
  }

  /**
   * Allocates an isolated transient offscreen capture FBO (with adaptive `2x/4x` MSAA +
   * single-sample resolve FBO), executes `drawFn(fboTarget, w, h)`, blits MSAA -> resolve,
   * reads back top-left-oriented RGBA pixels, and destroys all transient handles in `finally`.
   *
   * Strict invariants (`O-02 / O-04`):
   * - Never resizes `main-fbo` (`fboMsaa`) or emits `sharedBytes` (zero `GpuResourcePool` eviction).
   * - Clamps target dimensions proportionally within `min(gl.MAX_RENDERBUFFER_SIZE, 4096)`.
   * - Preserves `getAllocatedResourceCount()` identically before and after (even if `drawFn` throws).
   */
  withTransientCaptureFbo(
    requestedWidth: number,
    requestedHeight: number,
    requestedSamples: number | undefined,
    drawFn: (targetFbo: WebGLFramebuffer, width: number, height: number, samples: number) => void,
  ): { width: number; height: number; samples: number; pixels: Uint8ClampedArray } {
    if (this._disposed || this._contextLost) {
      throw new Error('SharedGpuContext is unavailable for offscreen capture');
    }
    const gl = this.gl;
    const maxDim = Math.min(this.getMaxRenderbufferSize(), 4096);

    let w = Math.max(1, Math.floor(requestedWidth));
    let h = Math.max(1, Math.floor(requestedHeight));
    if (w > maxDim || h > maxDim) {
      const scale = maxDim / Math.max(w, h);
      w = Math.max(1, Math.floor(w * scale));
      h = Math.max(1, Math.floor(h * scale));
    }

    const adaptiveSamples =
      w * h > 2048 * 2048 ? Math.min(2, this._maxSamples) : Math.min(4, this._maxSamples);
    const effSamples =
      requestedSamples !== undefined && Number.isFinite(requestedSamples) && requestedSamples >= 0
        ? Math.min(Math.floor(requestedSamples), this._maxSamples)
        : adaptiveSamples;

    let fboCapMsaa: WebGLFramebuffer | null = null;
    let capColorRb: WebGLRenderbuffer | null = null;
    let capDepthStencilRb: WebGLRenderbuffer | null = null;
    let fboCapResolve: WebGLFramebuffer | null = null;
    let capResolveColorRb: WebGLRenderbuffer | null = null;

    const assertFramebufferComplete = (label: string): void => {
      if (typeof gl.checkFramebufferStatus === 'function') {
        const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
        const complete = gl.FRAMEBUFFER_COMPLETE ?? 0x8cd5;
        if (status !== complete) {
          throw new Error(`Transient capture framebuffer '${label}' incomplete (status=0x${status.toString(16)})`);
        }
      }
    };

    try {
      fboCapMsaa = this._allocFbo();
      capColorRb = this._allocRenderbuffer();
      capDepthStencilRb = this._allocRenderbuffer();

      gl.bindFramebuffer(gl.FRAMEBUFFER, fboCapMsaa);
      gl.bindRenderbuffer(gl.RENDERBUFFER, capColorRb);
      if (effSamples > 0) {
        gl.renderbufferStorageMultisample(gl.RENDERBUFFER, effSamples, gl.RGBA8, w, h);
      } else {
        gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
      }
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.RENDERBUFFER,
        capColorRb,
      );

      gl.bindRenderbuffer(gl.RENDERBUFFER, capDepthStencilRb);
      if (effSamples > 0) {
        gl.renderbufferStorageMultisample(gl.RENDERBUFFER, effSamples, gl.DEPTH24_STENCIL8, w, h);
      } else {
        gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH24_STENCIL8, w, h);
      }
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.DEPTH_STENCIL_ATTACHMENT,
        gl.RENDERBUFFER,
        capDepthStencilRb,
      );
      assertFramebufferComplete('msaa');

      if (effSamples > 0) {
        fboCapResolve = this._allocFbo();
        capResolveColorRb = this._allocRenderbuffer();
        gl.bindFramebuffer(gl.FRAMEBUFFER, fboCapResolve);
        gl.bindRenderbuffer(gl.RENDERBUFFER, capResolveColorRb);
        gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
        gl.framebufferRenderbuffer(
          gl.FRAMEBUFFER,
          gl.COLOR_ATTACHMENT0,
          gl.RENDERBUFFER,
          capResolveColorRb,
        );
        assertFramebufferComplete('resolve');
      }

      gl.bindRenderbuffer(gl.RENDERBUFFER, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, fboCapMsaa);

      drawFn(fboCapMsaa, w, h, effSamples);

      const readSourceFbo = fboCapResolve ?? fboCapMsaa;
      if (fboCapResolve) {
        gl.disable(gl.SCISSOR_TEST);
        gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, fboCapMsaa);
        gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER ?? gl.FRAMEBUFFER, fboCapResolve);
        gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
      }

      const rawPixels = new Uint8Array(w * h * 4);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, readSourceFbo);
      if (typeof gl.readPixels === 'function') {
        gl.readPixels(0, 0, w, h, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, rawPixels);
      }

      // Flip Y from WebGL bottom-left origin to Canvas 2D top-left origin.
      const flipped = new Uint8ClampedArray(w * h * 4);
      const rowBytes = w * 4;
      for (let y = 0; y < h; y += 1) {
        const srcRow = (h - 1 - y) * rowBytes;
        const dstRow = y * rowBytes;
        flipped.set(rawPixels.subarray(srcRow, srcRow + rowBytes), dstRow);
      }

      return { width: w, height: h, samples: effSamples, pixels: flipped };
    } finally {
      gl.bindRenderbuffer(gl.RENDERBUFFER, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      if (this._fbWidth > 0 && this._fbHeight > 0) {
        gl.viewport(0, 0, this._fbWidth, this._fbHeight);
      }
      this._freeFbo(fboCapResolve);
      this._freeRenderbuffer(capResolveColorRb);
      this._freeFbo(fboCapMsaa);
      this._freeRenderbuffer(capColorRb);
      this._freeRenderbuffer(capDepthStencilRb);
    }
  }

  /** Returns the total number of live WebGL2 handles owned directly by this `SharedGpuContext`. */
  getAllocatedResourceCount(): number {
    const texCount = (this.glyphAtlas?.getTexture() ? 1 : 0) + this._liveTextures.size;
    return (
      this._livePrograms.size +
      this._liveFbos.size +
      this._liveRenderbuffers.size +
      this._liveVaos.size +
      this._liveBuffers.size +
      texCount +
      (this._pendingHotspotSync ? 1 : 0)
    );
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    const gl = this.gl;

    if (this.canvas) {
      this.canvas.removeEventListener('webglcontextlost', this._onCanvasContextLostBound);
      this.canvas.removeEventListener('webglcontextrestored', this._onCanvasContextRestoredBound);
    }

    this.setPendingHotspotSync(null);

    gl.useProgram(null);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    if (typeof gl.PIXEL_PACK_BUFFER === 'number') {
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindRenderbuffer(gl.RENDERBUFFER, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, null);
    if (gl.TEXTURE_2D_ARRAY) {
      gl.bindTexture(gl.TEXTURE_2D_ARRAY, null);
    }

    this.glyphAtlas.dispose();

    for (const tex of this._liveTextures) gl.deleteTexture(tex);
    this._liveTextures.clear();

    for (const buf of this._liveBuffers) gl.deleteBuffer(buf);
    this._liveBuffers.clear();

    for (const vao of this._liveVaos) gl.deleteVertexArray(vao);
    this._liveVaos.clear();

    for (const rb of this._liveRenderbuffers) gl.deleteRenderbuffer(rb);
    this._liveRenderbuffers.clear();

    for (const fbo of this._liveFbos) gl.deleteFramebuffer(fbo);
    this._liveFbos.clear();

    for (const prog of this._livePrograms) gl.deleteProgram(prog);
    this._livePrograms.clear();

    this._resetLazyHandles();
    this._contextLostListeners.clear();
    this._contextRestoredListeners.clear();
    this._atlasInvalidatedListeners.clear();
    this._sharedBytesCallbacks.clear();

    if (this._loseContextOnDispose && typeof gl.getExtension === 'function') {
      try {
        const loseExt = gl.getExtension('WEBGL_lose_context') as
          | { loseContext?: () => void }
          | null;
        loseExt?.loseContext?.();
      } catch {
        // Ignore if context is already lost.
      }
    }
  }

  destroy(): void {
    this.dispose();
  }
}
