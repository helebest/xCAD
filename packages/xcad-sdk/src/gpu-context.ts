import { GlyphAtlas } from './glyph-atlas.js';
import {
  CLIP_FRAG_SRC,
  CLIP_VERT_SRC,
  DOT_FRAG_SRC,
  DOT_VERT_SRC,
  FLAT_VERT_SRC,
  IMAGE_FRAG_SRC,
  IMAGE_VERT_SRC,
  LINE_FRAG_SRC,
  LINE_VERT_SRC,
  TEXT_FRAG_SRC,
  TEXT_VERT_SRC,
  TRI_FRAG_SRC,
  TRI_VERT_SRC,
} from './shaders.js';
import type { ThumbnailBitmapResult } from './types.js';

export interface ProgramInfo {
  program: WebGLProgram;
  uniforms: Record<string, WebGLUniformLocation | null>;
}

export interface SharedGpuContextOptions {
  preserveDrawingBuffer?: boolean;
  fontFamily?: string;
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

  private readonly livePrograms = new Set<WebGLProgram>();
  private readonly liveFbos = new Set<WebGLFramebuffer>();
  private readonly liveRenderbuffers = new Set<WebGLRenderbuffer>();

  private readonly contextLostListeners = new Set<() => void>();
  private readonly contextRestoredListeners = new Set<() => void>();
  private readonly atlasInvalidatedListeners = new Set<() => void>();
  private readonly sharedBytesCallbacks = new Set<(key: string, bytes: number) => void>();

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

  private initializeGpuObjects(): void {
    const gl = this.gl;
    const rawMaxSamples = Number(gl.getParameter(gl.MAX_SAMPLES) ?? 0);
    this.maxSamples = Number.isFinite(rawMaxSamples) ? Math.min(4, Math.max(0, rawMaxSamples)) : 0;
    this.fbWidth = 0;
    this.fbHeight = 0;
    this.thumbWidth = 0;
    this.thumbHeight = 0;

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
      ],
      true,
    );
    this.textProg = createProgram(
      gl,
      TEXT_VERT_SRC,
      TEXT_FRAG_SRC,
      ['u_rteToClip', 'u_lightBg', 'u_enforceContrast', 'u_bgColor', 'u_atlas'],
      true,
    );
    this.clipProg = createProgram(gl, CLIP_VERT_SRC, CLIP_FRAG_SRC, ['u_rteToClip'], false);
    this.imageProg = createProgram(
      gl,
      IMAGE_VERT_SRC,
      IMAGE_FRAG_SRC,
      ['u_rteToClip', 'u_layerId', 'u_orderAndFlags', 'u_imageTex', 'u_alpha', 'u_forceOpaque'],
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
          for (const cb of this.atlasInvalidatedListeners) {
            cb();
          }
        }
      },
      (bytes) => {
        this.emitSharedBytes('glyph-atlas', bytes);
      },
    );
  }

  /** Handles browser `webglcontextlost` event (`preventDefault()` enables automatic restore). */
  handleContextLost(ev?: Event): void {
    if (this.disposed) return;
    if (ev && typeof ev.preventDefault === 'function') {
      ev.preventDefault();
    }
    this.contextLost = true;
    for (const cb of this.contextLostListeners) {
      cb();
    }
  }

  /** Handles browser `webglcontextrestored`: rebuilds programs, FBOs, and `GlyphAtlas`, then notifies scenes. */
  handleContextRestored(): void {
    if (this.disposed) return;
    this.contextLost = false;

    // Prior GL handles were invalidated by the lost context; clear tracking sets and rebuild fresh handles.
    this.glyphAtlas.dispose();
    this.livePrograms.clear();
    this.liveFbos.clear();
    this.liveRenderbuffers.clear();
    this.fboThumb = null;
    this.thumbColorRb = null;
    this.thumbDepthStencilRb = null;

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
    this.emitSharedBytes('main-fbo', fboBytes);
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

  /** Returns the total number of live WebGL2 handles owned directly by this `SharedGpuContext`. */
  getAllocatedResourceCount(): number {
    const texCount = this.glyphAtlas?.getTexture() ? 1 : 0;
    return (
      this.livePrograms.size +
      this.liveFbos.size +
      this.liveRenderbuffers.size +
      texCount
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

    gl.useProgram(null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindRenderbuffer(gl.RENDERBUFFER, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, null);
    if (gl.TEXTURE_2D_ARRAY) {
      gl.bindTexture(gl.TEXTURE_2D_ARRAY, null);
    }

    this.glyphAtlas.dispose();

    for (const rb of this.liveRenderbuffers) gl.deleteRenderbuffer(rb);
    this.liveRenderbuffers.clear();

    for (const fbo of this.liveFbos) gl.deleteFramebuffer(fbo);
    this.liveFbos.clear();

    for (const prog of this.livePrograms) gl.deleteProgram(prog);
    this.livePrograms.clear();

    this.fboThumb = null;
    this.thumbColorRb = null;
    this.thumbDepthStencilRb = null;
    this.contextLostListeners.clear();
    this.contextRestoredListeners.clear();
    this.atlasInvalidatedListeners.clear();
    this.sharedBytesCallbacks.clear();
  }

  destroy(): void {
    this.dispose();
  }
}
