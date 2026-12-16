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
  private readonly fontFamily: string | undefined;
  private readonly loseContextOnDispose: boolean;
  private disposed = false;
  private contextLost = false;
  private contextGeneration = 1;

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
  private fboThumb: WebGLFramebuffer | null = null;
  private thumbColorRb: WebGLRenderbuffer | null = null;
  private thumbDepthStencilRb: WebGLRenderbuffer | null = null;
  private thumbWidth = 0;
  private thumbHeight = 0;

  private maxSamples = 0;
  private fbWidth = 0;
  private fbHeight = 0;
  private mainFboBytes = 0;

  // Lazy compare / multi-overlay resources (allocated on demand, released on exit).
  private diffCompositeProg: ProgramInfo | null = null;
  private overlayCompositeProg: ProgramInfo | null = null;
  private hotspotReduceProg: ProgramInfo | null = null;
  private fullscreenVao: WebGLVertexArrayObject | null = null;
  private rectClipVao: WebGLVertexArrayObject | null = null;
  private rectClipVbo: WebGLBuffer | null = null;

  private texCompareA: WebGLTexture | null = null;
  private texCompareB: WebGLTexture | null = null;
  private fboCompareResolveA: WebGLFramebuffer | null = null;
  private fboCompareResolveB: WebGLFramebuffer | null = null;
  private compareWidth = 0;
  private compareHeight = 0;

  // Lazy full-extent hotspot detection buffers (`512x512` -> `64x64` + async PBO + fenceSync).
  private fboHotspot512: WebGLFramebuffer | null = null;
  private texHotspotA: WebGLTexture | null = null;
  private texHotspotB: WebGLTexture | null = null;
  private texHotspotDiff512: WebGLTexture | null = null;
  private hotspotDepthStencilRb: WebGLRenderbuffer | null = null;
  private fboHotspot64: WebGLFramebuffer | null = null;
  private texHotspot64: WebGLTexture | null = null;
  private pboHotspot64: WebGLBuffer | null = null;
  private pendingHotspotSync: WebGLSync | null = null;

  private readonly livePrograms = new Set<WebGLProgram>();
  private readonly liveFbos = new Set<WebGLFramebuffer>();
  private readonly liveRenderbuffers = new Set<WebGLRenderbuffer>();
  private readonly liveTextures = new Set<WebGLTexture>();
  private readonly liveVaos = new Set<WebGLVertexArrayObject>();
  private readonly liveBuffers = new Set<WebGLBuffer>();

  private readonly contextLostListeners = new Set<() => void>();
  private readonly contextRestoredListeners = new Set<() => void>();
  private readonly atlasInvalidatedListeners = new Set<() => void>();
  private readonly sharedBytesCallbacks = new Set<(key: string, bytes: number) => void>();
  private readonly registeredWebFonts = new Map<string, string>();

  private readonly onCanvasContextLostBound: (ev: Event) => void;
  private readonly onCanvasContextRestoredBound: () => void;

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

    this.fontFamily = options.fontFamily;
    this.loseContextOnDispose = Boolean(options.loseContextOnDispose);
    if (options.onGlyphAtlasInvalidated) {
      this.atlasInvalidatedListeners.add(options.onGlyphAtlasInvalidated);
    }
    if (options.onSharedBytesChanged) {
      this.sharedBytesCallbacks.add(options.onSharedBytesChanged);
    }

    this.initializeGpuObjects();

    this.onCanvasContextLostBound = (ev: Event) => {
      this.handleContextLost(ev);
    };
    this.onCanvasContextRestoredBound = () => {
      this.handleContextRestored();
    };

    if (this.canvas) {
      this.canvas.addEventListener('webglcontextlost', this.onCanvasContextLostBound);
      this.canvas.addEventListener('webglcontextrestored', this.onCanvasContextRestoredBound);
    }
  }

  private emitSharedBytes(key: string, bytes: number): void {
    for (const cb of this.sharedBytesCallbacks) {
      cb(key, bytes);
    }
  }

  private allocFbo(): WebGLFramebuffer {
    const f = this.gl.createFramebuffer();
    if (!f) throw new Error('Failed to create WebGLFramebuffer');
    this.liveFbos.add(f);
    return f;
  }

  private allocRenderbuffer(): WebGLRenderbuffer {
    const r = this.gl.createRenderbuffer();
    if (!r) throw new Error('Failed to create WebGLRenderbuffer');
    this.liveRenderbuffers.add(r);
    return r;
  }

  private allocTexture(): WebGLTexture {
    const t = this.gl.createTexture();
    if (!t) throw new Error('Failed to create WebGLTexture');
    this.liveTextures.add(t);
    return t;
  }

  private allocVao(): WebGLVertexArrayObject {
    const v = this.gl.createVertexArray();
    if (!v) throw new Error('Failed to create WebGLVertexArrayObject');
    this.liveVaos.add(v);
    return v;
  }

  private allocBuffer(): WebGLBuffer {
    const b = this.gl.createBuffer();
    if (!b) throw new Error('Failed to create WebGLBuffer');
    this.liveBuffers.add(b);
    return b;
  }

  private freeFbo(f: WebGLFramebuffer | null): void {
    if (f && this.liveFbos.delete(f)) {
      this.gl.deleteFramebuffer(f);
    }
  }

  private freeRenderbuffer(r: WebGLRenderbuffer | null): void {
    if (r && this.liveRenderbuffers.delete(r)) {
      this.gl.deleteRenderbuffer(r);
    }
  }

  private freeTexture(t: WebGLTexture | null): void {
    if (t && this.liveTextures.delete(t)) {
      this.gl.deleteTexture(t);
    }
  }

  private freeBuffer(b: WebGLBuffer | null): void {
    if (b && this.liveBuffers.delete(b)) {
      this.gl.deleteBuffer(b);
    }
  }

  private initializeGpuObjects(): void {
    const gl = this.gl;
    const rawMaxSamples = Number(gl.getParameter(gl.MAX_SAMPLES) ?? 0);
    this.maxSamples = Number.isFinite(rawMaxSamples) ? Math.min(4, Math.max(0, rawMaxSamples)) : 0;
    this.fbWidth = 0;
    this.fbHeight = 0;
    this.mainFboBytes = 0;
    this.thumbWidth = 0;
    this.thumbHeight = 0;
    this.compareWidth = 0;
    this.compareHeight = 0;

    this.flatProg = createProgram(
      gl,
      FLAT_VERT_SRC,
      TRI_FRAG_SRC,
      [
        'u_rteToClip',
        'u_lightBg',
        'u_enforceContrast',
        'u_bgColor',
        'u_activeViewportId',
        'u_allowWipeout',
        'u_showText',
        'u_forceOpaque',
        'u_renderMode',
        'u_wipeoutEraseAlpha',
        'u_colorOverride',
      ],
      true,
    );
    this.dotProg = createProgram(
      gl,
      DOT_VERT_SRC,
      DOT_FRAG_SRC,
      [
        'u_rteToClip',
        'u_dpr',
        'u_lightBg',
        'u_enforceContrast',
        'u_bgColor',
        'u_showLineweight',
        'u_lwtScale',
        'u_showText',
        'u_activeViewportId',
        'u_forceOpaque',
        'u_renderMode',
        'u_colorOverride',
      ],
      true,
    );
    this.triProg = createProgram(
      gl,
      TRI_VERT_SRC,
      TRI_FRAG_SRC,
      [
        'u_rteToClip',
        'u_lightBg',
        'u_enforceContrast',
        'u_bgColor',
        'u_activeViewportId',
        'u_forceOpaque',
        'u_renderMode',
        'u_wipeoutEraseAlpha',
        'u_colorOverride',
      ],
      true,
    );
    this.lineProg = createProgram(
      gl,
      LINE_VERT_SRC,
      LINE_FRAG_SRC,
      [
        'u_rteToClip',
        'u_viewportPx',
        'u_dpr',
        'u_lightBg',
        'u_enforceContrast',
        'u_bgColor',
        'u_showLineweight',
        'u_lwtScale',
        'u_showText',
        'u_activeViewportId',
        'u_forceOpaque',
        'u_renderMode',
        'u_colorOverride',
      ],
      true,
    );
    this.textProg = createProgram(
      gl,
      TEXT_VERT_SRC,
      TEXT_FRAG_SRC,
      [
        'u_rteToClip',
        'u_lightBg',
        'u_enforceContrast',
        'u_bgColor',
        'u_atlas',
        'u_renderMode',
        'u_colorOverride',
      ],
      true,
    );
    this.clipProg = createProgram(gl, CLIP_VERT_SRC, CLIP_FRAG_SRC, ['u_rteToClip'], false);
    this.imageProg = createProgram(
      gl,
      IMAGE_VERT_SRC,
      IMAGE_FRAG_SRC,
      [
        'u_rteToClip',
        'u_layerId',
        'u_orderAndFlags',
        'u_imageTex',
        'u_alpha',
        'u_forceOpaque',
        'u_renderMode',
        'u_monochrome',
        'u_colorOverride',
      ],
      true,
    );

    this.livePrograms.add(this.flatProg.program);
    this.livePrograms.add(this.dotProg.program);
    this.livePrograms.add(this.triProg.program);
    this.livePrograms.add(this.lineProg.program);
    this.livePrograms.add(this.textProg.program);
    this.livePrograms.add(this.clipProg.program);
    this.livePrograms.add(this.imageProg.program);

    this.fboMsaa = this.allocFbo();
    this.colorMsaaRb = this.allocRenderbuffer();
    this.depthStencilMsaaRb = this.allocRenderbuffer();
    this.fboResolve = this.allocFbo();
    this.resolveColorRb = this.allocRenderbuffer();

    this.glyphAtlas = new GlyphAtlas(
      gl,
      this.fontFamily,
      () => {
        if (!this.disposed) {
          this.invalidateCompareCoverageCache();
          for (const cb of this.atlasInvalidatedListeners) {
            cb();
          }
        }
      },
      (bytes) => {
        this.emitSharedBytes('glyph-atlas', bytes);
      },
    );
    for (const [canonicalName, cssFamily] of this.registeredWebFonts) {
      this.glyphAtlas.registerWebFontFamily(canonicalName, cssFamily);
    }
  }

  /** Registers a dynamic WebFont family on the shared `GlyphAtlas` (preserved across WebGL context restore). */
  registerWebFontFamily(canonicalName: string, cssFamily: string): void {
    const canon = normalizeCanonicalFontFamily(canonicalName);
    const trimmedCss = cssFamily.trim();
    if (!canon || !trimmedCss) return;
    this.registeredWebFonts.set(canon.toLowerCase(), trimmedCss);
    if (!this.disposed) {
      this.glyphAtlas.registerWebFontFamily(canon, trimmedCss);
    }
  }

  /** Handles browser `webglcontextlost` event (`preventDefault()` enables automatic restore). */
  handleContextLost(ev?: Event): void {
    if (this.disposed) return;
    if (ev && typeof ev.preventDefault === 'function') {
      ev.preventDefault();
    }
    this.contextLost = true;
    this.invalidateCompareCoverageCache();
    for (const cb of this.contextLostListeners) {
      cb();
    }
  }

  /** Handles browser `webglcontextrestored`: rebuilds programs, FBOs, and `GlyphAtlas`, then notifies scenes. */
  handleContextRestored(): void {
    if (this.disposed) return;
    this.contextLost = false;
    this.invalidateCompareCoverageCache();

    // Prior GL handles were invalidated by the lost context; clear tracking sets and rebuild fresh handles.
    this.glyphAtlas.dispose();
    this.livePrograms.clear();
    this.liveFbos.clear();
    this.liveRenderbuffers.clear();
    this.liveTextures.clear();
    this.liveVaos.clear();
    this.liveBuffers.clear();
    this.fboThumb = null;
    this.thumbColorRb = null;
    this.thumbDepthStencilRb = null;
    this.diffCompositeProg = null;
    this.overlayCompositeProg = null;
    this.hotspotReduceProg = null;
    this.fullscreenVao = null;
    this.rectClipVao = null;
    this.rectClipVbo = null;
    this.texCompareA = null;
    this.texCompareB = null;
    this.fboCompareResolveA = null;
    this.fboCompareResolveB = null;
    this.fboHotspot512 = null;
    this.texHotspotA = null;
    this.texHotspotB = null;
    this.texHotspotDiff512 = null;
    this.hotspotDepthStencilRb = null;
    this.fboHotspot64 = null;
    this.texHotspot64 = null;
    this.pboHotspot64 = null;
    this.pendingHotspotSync = null;
    this.emitSharedBytes('compare-fbo', 0);
    this.emitSharedBytes('hotspot-fbo', 0);

    this.initializeGpuObjects();
    this.contextGeneration += 1;

    for (const cb of this.contextRestoredListeners) {
      cb();
    }
  }

  onContextLost(cb: () => void): () => void {
    this.contextLostListeners.add(cb);
    return () => this.contextLostListeners.delete(cb);
  }

  onContextRestored(cb: () => void): () => void {
    this.contextRestoredListeners.add(cb);
    return () => this.contextRestoredListeners.delete(cb);
  }

  onGlyphAtlasInvalidated(cb: () => void): () => void {
    this.atlasInvalidatedListeners.add(cb);
    return () => this.atlasInvalidatedListeners.delete(cb);
  }

  onSharedBytesChanged(cb: (key: string, bytes: number) => void): () => void {
    this.sharedBytesCallbacks.add(cb);
    cb('glyph-atlas', this.glyphAtlas.getAllocatedBytes());
    return () => this.sharedBytesCallbacks.delete(cb);
  }

  isContextLost(): boolean {
    return this.contextLost;
  }

  getContextGeneration(): number {
    return this.contextGeneration;
  }

  isDisposed(): boolean {
    return this.disposed;
  }

  getFramebufferSize(): [number, number] {
    return [this.fbWidth, this.fbHeight];
  }

  ensureFramebuffers(width: number, height: number): void {
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    if (w === this.fbWidth && h === this.fbHeight) return;

    this.fbWidth = w;
    this.fbHeight = h;
    const gl = this.gl;

    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboMsaa);

    gl.bindRenderbuffer(gl.RENDERBUFFER, this.colorMsaaRb);
    if (this.maxSamples > 0) {
      gl.renderbufferStorageMultisample(gl.RENDERBUFFER, this.maxSamples, gl.RGBA8, w, h);
    } else {
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
    }
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, this.colorMsaaRb);

    gl.bindRenderbuffer(gl.RENDERBUFFER, this.depthStencilMsaaRb);
    if (this.maxSamples > 0) {
      gl.renderbufferStorageMultisample(
        gl.RENDERBUFFER,
        this.maxSamples,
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

    const msaaMult = Math.max(1, this.maxSamples);
    const fboBytes = w * h * 4 * (msaaMult * 2 + 1);
    this.mainFboBytes = fboBytes;
    this.emitSharedBytes('main-fbo', fboBytes);
  }

  getMainFboBytes(): number {
    return this.mainFboBytes;
  }

  getMaxSamples(): number {
    return this.maxSamples;
  }

  /** Lazily compiles compare/overlay/hotspot fullscreen programs and empty fullscreen VAO. */
  ensureComparePrograms(): CompareProgramBundle {
    if (this.disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const gl = this.gl;
    if (!this.diffCompositeProg) {
      this.diffCompositeProg = createProgram(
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
      this.livePrograms.add(this.diffCompositeProg.program);
    }
    if (!this.overlayCompositeProg) {
      this.overlayCompositeProg = createProgram(
        gl,
        FULLSCREEN_QUAD_VERT_SRC,
        OVERLAY_COMPOSITE_FRAG_SRC,
        ['u_sheetTex', 'u_opacityScale'],
        false,
      );
      this.livePrograms.add(this.overlayCompositeProg.program);
    }
    if (!this.hotspotReduceProg) {
      this.hotspotReduceProg = createProgram(
        gl,
        FULLSCREEN_QUAD_VERT_SRC,
        HOTSPOT_REDUCE_FRAG_SRC,
        ['u_sourceTex'],
        false,
      );
      this.livePrograms.add(this.hotspotReduceProg.program);
    }
    if (!this.fullscreenVao) {
      this.fullscreenVao = this.allocVao();
    }
    return {
      diffCompositeProg: this.diffCompositeProg,
      overlayCompositeProg: this.overlayCompositeProg,
      hotspotReduceProg: this.hotspotReduceProg,
      fullscreenVao: this.fullscreenVao,
    };
  }

  /** Lazily allocates a 4-vertex dynamic VAO/VBO for rotated Paper-Space rectangular viewport stencil clipping. */
  ensureRectClipResources(): { vao: WebGLVertexArrayObject; vbo: WebGLBuffer } {
    if (this.disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const gl = this.gl;
    if (!this.rectClipVao || !this.rectClipVbo) {
      this.rectClipVbo = this.allocBuffer();
      this.rectClipVao = this.allocVao();
      gl.bindVertexArray(this.rectClipVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.rectClipVbo);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
      gl.bindVertexArray(null);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
    }
    return { vao: this.rectClipVao, vbo: this.rectClipVbo };
  }

  private configureRgba8Texture(tex: WebGLTexture, w: number, h: number): void {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, null);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  private compareCoverageCacheKey: string | null = null;
  private compareCoverageCacheOwner: object | null = null;

  matchesCompareCoverageCache(owner: object, key: string): boolean {
    return this.compareCoverageCacheOwner === owner && this.compareCoverageCacheKey === key;
  }

  setCompareCoverageCache(owner: object, key: string): void {
    this.compareCoverageCacheOwner = owner;
    this.compareCoverageCacheKey = key;
  }

  invalidateCompareCoverageCache(): void {
    this.compareCoverageCacheOwner = null;
    this.compareCoverageCacheKey = null;
  }

  /**
   * Lazily allocates the two single-sample `RGBA8` textures (`texCompareA` / `texCompareB`) and
   * their resolve FBOs (`fboCompareResolveA` / `fboCompareResolveB`), reused by both Diff Mode and
   * Multi-Overlay Mode (`texSheetScratch` / `texOverlayAccum`).
   */
  ensureCompareTextures(width: number, height: number): CompareTextureBundle {
    if (this.disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    const gl = this.gl;

    if (!this.texCompareA || !this.texCompareB || !this.fboCompareResolveA || !this.fboCompareResolveB) {
      this.texCompareA = this.allocTexture();
      this.texCompareB = this.allocTexture();
      this.fboCompareResolveA = this.allocFbo();
      this.fboCompareResolveB = this.allocFbo();
      this.compareWidth = 0;
      this.compareHeight = 0;
      this.invalidateCompareCoverageCache();
    }

    if (w !== this.compareWidth || h !== this.compareHeight) {
      this.compareWidth = w;
      this.compareHeight = h;
      this.invalidateCompareCoverageCache();

      this.configureRgba8Texture(this.texCompareA, w, h);
      this.configureRgba8Texture(this.texCompareB, w, h);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboCompareResolveA);
      gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.texCompareA, 0);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboCompareResolveB);
      gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.texCompareB, 0);

      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      this.emitSharedBytes('compare-fbo', 2 * w * h * 4);
    }

    return {
      width: this.compareWidth,
      height: this.compareHeight,
      texCompareA: this.texCompareA,
      texCompareB: this.texCompareB,
      fboCompareResolveA: this.fboCompareResolveA,
      fboCompareResolveB: this.fboCompareResolveB,
    };
  }

  /** Releases compare/overlay textures & FBOs immediately on exiting compare/overlay mode. */
  releaseCompareTextures(): void {
    this.invalidateCompareCoverageCache();
    this.freeFbo(this.fboCompareResolveA);
    this.freeFbo(this.fboCompareResolveB);
    this.freeTexture(this.texCompareA);
    this.freeTexture(this.texCompareB);
    this.fboCompareResolveA = null;
    this.fboCompareResolveB = null;
    this.texCompareA = null;
    this.texCompareB = null;
    this.compareWidth = 0;
    this.compareHeight = 0;
    this.emitSharedBytes('compare-fbo', 0);
  }

  /**
   * Lazily allocates dedicated `512×512` (`RGBA8 + DEPTH24_STENCIL8`) and `64×64` Max-Reduction
   * hotspot buffers plus a `16 KiB` `PIXEL_PACK_BUFFER` for non-blocking async readback.
   */
  ensureHotspotFramebuffers(): HotspotFramebufferBundle {
    if (this.disposed) {
      throw new Error('SharedGpuContext has been disposed');
    }
    const gl = this.gl;
    const renderSize = 512;
    const gridSize = 64;

    if (
      !this.fboHotspot512 ||
      !this.texHotspotA ||
      !this.texHotspotB ||
      !this.texHotspotDiff512 ||
      !this.hotspotDepthStencilRb ||
      !this.fboHotspot64 ||
      !this.texHotspot64
    ) {
      this.fboHotspot512 = this.allocFbo();
      this.texHotspotA = this.allocTexture();
      this.texHotspotB = this.allocTexture();
      this.texHotspotDiff512 = this.allocTexture();
      this.hotspotDepthStencilRb = this.allocRenderbuffer();
      this.fboHotspot64 = this.allocFbo();
      this.texHotspot64 = this.allocTexture();

      this.configureRgba8Texture(this.texHotspotA, renderSize, renderSize);
      this.configureRgba8Texture(this.texHotspotB, renderSize, renderSize);
      this.configureRgba8Texture(this.texHotspotDiff512, renderSize, renderSize);
      this.configureRgba8Texture(this.texHotspot64, gridSize, gridSize);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboHotspot512);
      gl.framebufferTexture2D?.(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.TEXTURE_2D,
        this.texHotspotA,
        0,
      );
      gl.bindRenderbuffer(gl.RENDERBUFFER, this.hotspotDepthStencilRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH24_STENCIL8, renderSize, renderSize);
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.DEPTH_STENCIL_ATTACHMENT,
        gl.RENDERBUFFER,
        this.hotspotDepthStencilRb,
      );
      gl.bindRenderbuffer(gl.RENDERBUFFER, null);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboHotspot64);
      gl.framebufferTexture2D?.(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.TEXTURE_2D,
        this.texHotspot64,
        0,
      );
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);

      if (typeof gl.PIXEL_PACK_BUFFER === 'number') {
        this.pboHotspot64 = this.allocBuffer();
        gl.bindBuffer(gl.PIXEL_PACK_BUFFER, this.pboHotspot64);
        gl.bufferData(gl.PIXEL_PACK_BUFFER, gridSize * gridSize * 4, gl.STREAM_READ ?? 0x88e1);
        gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
      }

      // 3 x 512x512 RGBA8 (3 MiB) + 512x512 DEPTH24_STENCIL8 (1 MiB) + 64x64 RGBA8 (16 KiB) + 16 KiB PBO
      const hotspotBytes = renderSize * renderSize * 16 + gridSize * gridSize * 8;
      this.emitSharedBytes('hotspot-fbo', hotspotBytes);
    }

    return {
      renderSize,
      gridSize,
      fboHotspot512: this.fboHotspot512,
      texHotspotA: this.texHotspotA,
      texHotspotB: this.texHotspotB,
      texHotspotDiff512: this.texHotspotDiff512,
      depthStencilRb512: this.hotspotDepthStencilRb,
      fboHotspot64: this.fboHotspot64,
      texHotspot64: this.texHotspot64,
      pboHotspot64: this.pboHotspot64,
    };
  }

  setPendingHotspotSync(sync: WebGLSync | null): void {
    if (this.pendingHotspotSync && this.pendingHotspotSync !== sync) {
      this.gl.deleteSync?.(this.pendingHotspotSync);
    }
    this.pendingHotspotSync = sync;
  }

  getPendingHotspotSync(): WebGLSync | null {
    return this.pendingHotspotSync;
  }

  /** Releases dedicated hotspot FBOs, textures, PBO, and any in-flight GPU fence sync. */
  releaseHotspotFramebuffers(): void {
    this.setPendingHotspotSync(null);
    this.freeFbo(this.fboHotspot512);
    this.freeFbo(this.fboHotspot64);
    this.freeTexture(this.texHotspotA);
    this.freeTexture(this.texHotspotB);
    this.freeTexture(this.texHotspotDiff512);
    this.freeTexture(this.texHotspot64);
    this.freeRenderbuffer(this.hotspotDepthStencilRb);
    this.freeBuffer(this.pboHotspot64);
    this.fboHotspot512 = null;
    this.fboHotspot64 = null;
    this.texHotspotA = null;
    this.texHotspotB = null;
    this.texHotspotDiff512 = null;
    this.texHotspot64 = null;
    this.hotspotDepthStencilRb = null;
    this.pboHotspot64 = null;
    this.emitSharedBytes('hotspot-fbo', 0);
  }

  /** Ensures lazy offscreen `fboThumb` (`RGBA8` + `DEPTH24_STENCIL8`) for zero-extra-context thumbnails. */
  ensureThumbnailFramebuffer(width: number, height: number): WebGLFramebuffer {
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    const gl = this.gl;

    if (!this.fboThumb) {
      this.fboThumb = this.allocFbo();
      this.thumbColorRb = this.allocRenderbuffer();
      this.thumbDepthStencilRb = this.allocRenderbuffer();
    }

    if (w !== this.thumbWidth || h !== this.thumbHeight) {
      this.thumbWidth = w;
      this.thumbHeight = h;

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboThumb);
      gl.bindRenderbuffer(gl.RENDERBUFFER, this.thumbColorRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, w, h);
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.COLOR_ATTACHMENT0,
        gl.RENDERBUFFER,
        this.thumbColorRb,
      );

      gl.bindRenderbuffer(gl.RENDERBUFFER, this.thumbDepthStencilRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH24_STENCIL8, w, h);
      gl.framebufferRenderbuffer(
        gl.FRAMEBUFFER,
        gl.DEPTH_STENCIL_ATTACHMENT,
        gl.RENDERBUFFER,
        this.thumbDepthStencilRb,
      );

      gl.bindRenderbuffer(gl.RENDERBUFFER, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      this.emitSharedBytes('thumb-fbo', w * h * 8);
    }

    return this.fboThumb;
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
    if (this.disposed || this.contextLost) {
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
    if (this.disposed || this.contextLost) return 4096;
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
    if (this.disposed || this.contextLost) {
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
      w * h > 2048 * 2048 ? Math.min(2, this.maxSamples) : Math.min(4, this.maxSamples);
    const effSamples =
      requestedSamples !== undefined && Number.isFinite(requestedSamples) && requestedSamples >= 0
        ? Math.min(Math.floor(requestedSamples), this.maxSamples)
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
      fboCapMsaa = this.allocFbo();
      capColorRb = this.allocRenderbuffer();
      capDepthStencilRb = this.allocRenderbuffer();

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
        fboCapResolve = this.allocFbo();
        capResolveColorRb = this.allocRenderbuffer();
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
      if (this.fbWidth > 0 && this.fbHeight > 0) {
        gl.viewport(0, 0, this.fbWidth, this.fbHeight);
      }
      this.freeFbo(fboCapResolve);
      this.freeRenderbuffer(capResolveColorRb);
      this.freeFbo(fboCapMsaa);
      this.freeRenderbuffer(capColorRb);
      this.freeRenderbuffer(capDepthStencilRb);
    }
  }

  /** Returns the total number of live WebGL2 handles owned directly by this `SharedGpuContext`. */
  getAllocatedResourceCount(): number {
    const texCount = (this.glyphAtlas?.getTexture() ? 1 : 0) + this.liveTextures.size;
    return (
      this.livePrograms.size +
      this.liveFbos.size +
      this.liveRenderbuffers.size +
      this.liveVaos.size +
      this.liveBuffers.size +
      texCount +
      (this.pendingHotspotSync ? 1 : 0)
    );
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    const gl = this.gl;

    if (this.canvas) {
      this.canvas.removeEventListener('webglcontextlost', this.onCanvasContextLostBound);
      this.canvas.removeEventListener('webglcontextrestored', this.onCanvasContextRestoredBound);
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

    for (const tex of this.liveTextures) gl.deleteTexture(tex);
    this.liveTextures.clear();

    for (const buf of this.liveBuffers) gl.deleteBuffer(buf);
    this.liveBuffers.clear();

    for (const vao of this.liveVaos) gl.deleteVertexArray(vao);
    this.liveVaos.clear();

    for (const rb of this.liveRenderbuffers) gl.deleteRenderbuffer(rb);
    this.liveRenderbuffers.clear();

    for (const fbo of this.liveFbos) gl.deleteFramebuffer(fbo);
    this.liveFbos.clear();

    for (const prog of this.livePrograms) gl.deleteProgram(prog);
    this.livePrograms.clear();

    this.fboThumb = null;
    this.thumbColorRb = null;
    this.thumbDepthStencilRb = null;
    this.diffCompositeProg = null;
    this.overlayCompositeProg = null;
    this.hotspotReduceProg = null;
    this.fullscreenVao = null;
    this.rectClipVao = null;
    this.rectClipVbo = null;
    this.texCompareA = null;
    this.texCompareB = null;
    this.fboCompareResolveA = null;
    this.fboCompareResolveB = null;
    this.fboHotspot512 = null;
    this.texHotspotA = null;
    this.texHotspotB = null;
    this.texHotspotDiff512 = null;
    this.hotspotDepthStencilRb = null;
    this.fboHotspot64 = null;
    this.texHotspot64 = null;
    this.pboHotspot64 = null;
    this.contextLostListeners.clear();
    this.contextRestoredListeners.clear();
    this.atlasInvalidatedListeners.clear();
    this.sharedBytesCallbacks.clear();

    if (this.loseContextOnDispose && typeof gl.getExtension === 'function') {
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
