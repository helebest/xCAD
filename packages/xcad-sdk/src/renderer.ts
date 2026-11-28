import {
  TRI_FLAG_TRANSLUCENT,
  TRI_FLAG_WIPEOUT_MASK,
  XCF_DRAW_ORDER_MASK,
  XCF_LIN0_RECORD_BYTES,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TRI0_RECORD_BYTES,
  XCF_TXT0_RECORD_BYTES,
  type XcfChunkSlice,
  type XcfIndexedPayload,
  type XcfViewportMeta,
} from 'xcad-wasm-worker';
import type { CadCamera } from './camera.js';
import {
  GlyphAtlas,
  SUBPIXEL_TEXT_CULL_PX,
  selectQuantizedFontBucket,
} from './glyph-atlas.js';
import {
  CLIP_FRAG_SRC,
  CLIP_VERT_SRC,
  LINE_FRAG_SRC,
  LINE_VERT_SRC,
  TEXT_FRAG_SRC,
  TEXT_VERT_SRC,
  TRI_FRAG_SRC,
  TRI_VERT_SRC,
} from './shaders.js';
import type { BackgroundTheme, RendererOptions } from './types.js';

/** 8 KiB Layer UBO: `uvec4[512]` = `2,048` uint32 words = `65,536` bits (`layer_id: u16`). */
export const LAYER_UBO_BYTE_LENGTH = 8192;
const LAYER_UBO_WORDS = LAYER_UBO_BYTE_LENGTH / 4;

/** Bounded glyph vertex chunk size (4,096 quads × 6 verts × 28 B = 688,128 B). */
const TEXT_VERTEX_STRIDE = 28;
const TEXT_VERTS_PER_QUAD = 6;
const MAX_QUADS_PER_FLUSH = 4096;
const MAX_TEXT_SCRATCH_BYTES = MAX_QUADS_PER_FLUSH * TEXT_VERTS_PER_QUAD * TEXT_VERTEX_STRIDE;

const DARK_BG_RGBA: readonly [number, number, number, number] = [
  17 / 255,
  19 / 255,
  24 / 255,
  1.0,
];
const LIGHT_BG_RGBA: readonly [number, number, number, number] = [
  248 / 255,
  249 / 255,
  250 / 255,
  1.0,
];

interface ViewportSlice {
  start: number;
  count: number;
}

interface ParsedTextRun {
  anchorX: number;
  anchorY: number;
  basisUx: number;
  basisUy: number;
  basisVx: number;
  basisVy: number;
  r: number;
  g: number;
  b: number;
  a: number;
  layerId: number;
  viewportId: number;
  orderAndFlags: number;
  drawOrder: number;
  text: string;
}

type Pass2Batch =
  | { kind: 'tri'; viewportId: number; start: number; count: number }
  | { kind: 'line'; viewportId: number; start: number; count: number }
  | { kind: 'text'; batchIdx: number; viewportId: number; runs: ParsedTextRun[] };

interface CachedTextBatchSlice {
  startVert: number;
  vertCount: number;
}

interface ProgramInfo {
  program: WebGLProgram;
  uniforms: Record<string, WebGLUniformLocation | null>;
}

const utf8Decoder = new TextDecoder('utf-8');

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

function getAllSlices(
  indexed: XcfIndexedPayload,
  tag: 'LIN0' | 'TRI0' | 'TXT0' | 'VPC0',
): readonly XcfChunkSlice[] {
  const list = indexed.chunksByTag?.[tag];
  if (list && list.length > 0) return list;
  const single = indexed.chunkMap[tag];
  return single ? [single] : [];
}

/**
 * Framework-free WebGL2 (`#version 300 es`) 2-pass CAD renderer sharing a single
 * `fboMsaa` (`RGBA8` + `DEPTH24_STENCIL8`) across Pass 1 (opaque) and Pass 2 (blended),
 * resolved via a single `blitFramebuffer(COLOR_BUFFER_BIT)`.
 */
export class XCadWebGL2Renderer {
  private readonly gl: WebGL2RenderingContext;
  private disposed = false;

  private theme: BackgroundTheme;
  private showLineweight: boolean;

  private readonly triProg: ProgramInfo;
  private readonly lineProg: ProgramInfo;
  private readonly textProg: ProgramInfo;
  private readonly clipProg: ProgramInfo;

  private readonly layerUbo: WebGLBuffer;
  private readonly layerMaskWords = new Uint32Array(LAYER_UBO_WORDS);

  private readonly opaqueTriVao: WebGLVertexArrayObject;
  private readonly opaqueTriVbo: WebGLBuffer;
  private opaqueTriRanges = new Map<number, ViewportSlice>();

  private readonly transTriVao: WebGLVertexArrayObject;
  private readonly transTriVbo: WebGLBuffer;
  private transTriCount = 0;

  private readonly opaqueLineVao: WebGLVertexArrayObject;
  private readonly opaqueLineVbo: WebGLBuffer;
  private opaqueLineRanges = new Map<number, ViewportSlice>();

  private readonly transLineVao: WebGLVertexArrayObject;
  private readonly transLineVbo: WebGLBuffer;
  private transLineCount = 0;

  private readonly textVao: WebGLVertexArrayObject;
  private readonly textVbo: WebGLBuffer;
  private textVboByteCapacity = 0;

  private readonly clipVao: WebGLVertexArrayObject;
  private readonly clipVbo: WebGLBuffer;
  private clipVertCount = 0;

  private readonly fboMsaa: WebGLFramebuffer;
  private readonly colorMsaaRb: WebGLRenderbuffer;
  private readonly depthStencilMsaaRb: WebGLRenderbuffer;

  private readonly fboResolve: WebGLFramebuffer;
  private readonly resolveColorRb: WebGLRenderbuffer;

  private readonly glyphAtlas: GlyphAtlas;
  private readonly maxSamples: number;
  private fbWidth = 0;
  private fbHeight = 0;

  private sceneGen = 0;
  private viewports: XcfViewportMeta[] = [];
  private viewportById = new Map<number, XcfViewportMeta>();
  private pass2Batches: Pass2Batch[] = [];
  private readonly rteToClipMat = new Float32Array(9);

  // Bounded scratch buffer for streaming text vertices (never grows unbounded).
  private textScratchBytes = new ArrayBuffer(64 * 1024);

  // Cached Pass-2 text VBO metadata so layer visibility toggles reuse textVbo with zero re-upload.
  private textCacheKey: string | null = null;
  private textCacheSlices = new Map<number, CachedTextBatchSlice>();

  // Explicit resource handle tracking for zero-leak disposal verification.
  private readonly livePrograms = new Set<WebGLProgram>();
  private readonly liveVaos = new Set<WebGLVertexArrayObject>();
  private readonly liveBuffers = new Set<WebGLBuffer>();
  private readonly liveFbos = new Set<WebGLFramebuffer>();
  private readonly liveRenderbuffers = new Set<WebGLRenderbuffer>();

  constructor(gl: WebGL2RenderingContext, options: RendererOptions = {}) {
    this.gl = gl;
    this.theme = options.theme ?? 'dark';
    this.showLineweight = options.showLineweight ?? true;

    const rawMaxSamples = Number(gl.getParameter(gl.MAX_SAMPLES) ?? 0);
    this.maxSamples = Number.isFinite(rawMaxSamples) ? Math.min(4, Math.max(0, rawMaxSamples)) : 0;

    this.layerMaskWords.fill(0xffffffff);

    this.triProg = createProgram(
      gl,
      TRI_VERT_SRC,
      TRI_FRAG_SRC,
      ['u_rteToClip', 'u_lightBg', 'u_bgColor', 'u_activeViewportId', 'u_forceOpaque'],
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
        'u_showLineweight',
        'u_activeViewportId',
        'u_forceOpaque',
      ],
      true,
    );
    this.textProg = createProgram(
      gl,
      TEXT_VERT_SRC,
      TEXT_FRAG_SRC,
      ['u_rteToClip', 'u_lightBg', 'u_atlas'],
      true,
    );
    this.clipProg = createProgram(gl, CLIP_VERT_SRC, CLIP_FRAG_SRC, ['u_rteToClip'], false);

    this.livePrograms.add(this.triProg.program);
    this.livePrograms.add(this.lineProg.program);
    this.livePrograms.add(this.textProg.program);
    this.livePrograms.add(this.clipProg.program);

    // 8 KiB Layer Visibility UBO (binding 0)
    this.layerUbo = this.allocBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.layerUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, this.layerMaskWords, gl.DYNAMIC_DRAW);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, this.layerUbo);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    // Opaque & Translucent TRI0 VAOs/VBOs (40 bytes per instanced triangle)
    this.opaqueTriVbo = this.allocBuffer();
    this.opaqueTriVao = this.allocVao();
    this.configureTriVao(this.opaqueTriVao, this.opaqueTriVbo);

    this.transTriVbo = this.allocBuffer();
    this.transTriVao = this.allocVao();
    this.configureTriVao(this.transTriVao, this.transTriVbo);

    // Opaque & Translucent LIN0 VAOs/VBOs (32 bytes per instanced line quad)
    this.opaqueLineVbo = this.allocBuffer();
    this.opaqueLineVao = this.allocVao();
    this.configureLineVao(this.opaqueLineVao, this.opaqueLineVbo);

    this.transLineVbo = this.allocBuffer();
    this.transLineVao = this.allocVao();
    this.configureLineVao(this.transLineVao, this.transLineVbo);

    // Pass-2 TXT0 glyph quad VAO/VBO (28 bytes per vertex)
    this.textVbo = this.allocBuffer();
    this.textVao = this.allocVao();
    this.configureTextVao(this.textVao, this.textVbo);

    // VPC0 non-rectangular viewport clip polygon VAO/VBO (8 bytes per vertex)
    this.clipVbo = this.allocBuffer();
    this.clipVao = this.allocVao();
    gl.bindVertexArray(this.clipVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.clipVbo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    // Shared fboMsaa (RGBA8 + DEPTH24_STENCIL8) and fboResolve (RGBA8)
    this.fboMsaa = this.allocFbo();
    this.colorMsaaRb = this.allocRenderbuffer();
    this.depthStencilMsaaRb = this.allocRenderbuffer();
    this.fboResolve = this.allocFbo();
    this.resolveColorRb = this.allocRenderbuffer();

    this.glyphAtlas = new GlyphAtlas(gl, options.fontFamily);
  }

  private allocBuffer(): WebGLBuffer {
    const b = this.gl.createBuffer();
    if (!b) throw new Error('Failed to create WebGLBuffer');
    this.liveBuffers.add(b);
    return b;
  }

  private allocVao(): WebGLVertexArrayObject {
    const v = this.gl.createVertexArray();
    if (!v) throw new Error('Failed to create WebGLVertexArrayObject');
    this.liveVaos.add(v);
    return v;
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

  private configureTriVao(vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void {
    const gl = this.gl;
    const stride = XCF_TRI0_RECORD_BYTES;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, 0);
    gl.vertexAttribDivisor(0, 1);

    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, 8);
    gl.vertexAttribDivisor(1, 1);

    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, stride, 16);
    gl.vertexAttribDivisor(2, 1);

    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 4, gl.UNSIGNED_BYTE, true, stride, 24);
    gl.vertexAttribDivisor(3, 1);

    gl.enableVertexAttribArray(4);
    gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, stride, 28);
    gl.vertexAttribDivisor(4, 1);

    gl.enableVertexAttribArray(5);
    gl.vertexAttribIPointer(5, 1, gl.UNSIGNED_INT, stride, 32);
    gl.vertexAttribDivisor(5, 1);

    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  private configureLineVao(vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void {
    const gl = this.gl;
    const stride = XCF_LIN0_RECORD_BYTES;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);

    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, 0);
    gl.vertexAttribDivisor(0, 1);

    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, 8);
    gl.vertexAttribDivisor(1, 1);

    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, stride, 16);
    gl.vertexAttribDivisor(2, 1);

    gl.enableVertexAttribArray(3);
    gl.vertexAttribIPointer(3, 1, gl.UNSIGNED_INT, stride, 20);
    gl.vertexAttribDivisor(3, 1);

    gl.enableVertexAttribArray(4);
    gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, stride, 24);
    gl.vertexAttribDivisor(4, 1);

    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  private configureTextVao(vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void {
    const gl = this.gl;
    const stride = TEXT_VERTEX_STRIDE;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);

    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, 0);

    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, 8);

    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, stride, 16);

    gl.enableVertexAttribArray(3);
    gl.vertexAttribIPointer(3, 1, gl.UNSIGNED_INT, stride, 20);

    gl.enableVertexAttribArray(4);
    gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, stride, 24);

    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  private ensureFramebuffers(width: number, height: number): void {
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
  }

  /** Returns the total number of live WebGL2 handles owned by this renderer (must be `0` after `dispose()`). */
  getAllocatedResourceCount(): number {
    const texCount = this.glyphAtlas.getTexture() ? 1 : 0;
    return (
      this.livePrograms.size +
      this.liveVaos.size +
      this.liveBuffers.size +
      this.liveFbos.size +
      this.liveRenderbuffers.size +
      texCount
    );
  }

  isDisposed(): boolean {
    return this.disposed;
  }

  setTheme(theme: BackgroundTheme): void {
    this.theme = theme;
  }

  getTheme(): BackgroundTheme {
    return this.theme;
  }

  setShowLineweight(show: boolean): void {
    this.showLineweight = show;
  }

  getShowLineweight(): boolean {
    return this.showLineweight;
  }

  resetGlyphAtlas(): void {
    if (!this.disposed) {
      this.glyphAtlas.reset();
      this.textCacheKey = null;
      this.textCacheSlices.clear();
    }
  }

  /**
   * O(1) instant layer visibility toggle via single 4-byte `bufferSubData` into the 8 KiB Layer UBO.
   * Performs ZERO VBO rebuilds (including cached Pass-2 text VBO).
   */
  setLayerVisibility(layerId: number, visible: boolean): void {
    if (this.disposed) return;
    const id = layerId & 0xffff;
    const wordIdx = id >>> 5;
    const bitMask = (1 << (id & 31)) >>> 0;
    const prev = this.layerMaskWords[wordIdx] ?? 0;
    const next = visible ? (prev | bitMask) >>> 0 : (prev & ~bitMask) >>> 0;
    if (next === prev) return;
    this.layerMaskWords[wordIdx] = next;

    const gl = this.gl;
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.layerUbo);
    gl.bufferSubData(
      gl.UNIFORM_BUFFER,
      wordIdx * 4,
      this.layerMaskWords.subarray(wordIdx, wordIdx + 1),
    );
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);
  }

  /** Updates all layer visibility bits in one 8 KiB UBO upload. */
  setAllLayersVisibility(visible: boolean): void {
    if (this.disposed) return;
    this.layerMaskWords.fill(visible ? 0xffffffff : 0x00000000);
    const gl = this.gl;
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.layerUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this.layerMaskWords);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);
  }

  /** Uploads a validated/indexed `XCF Raw(0)` payload directly from its JS `ArrayBuffer`, coalescing repeated chunks. */
  uploadScene(indexed: XcfIndexedPayload): void {
    if (this.disposed) {
      throw new Error('XCadWebGL2Renderer has been disposed');
    }
    const gl = this.gl;
    const buf = indexed.buffer;
    const dv = new DataView(buf);
    const fullBytes = new Uint8Array(buf);

    this.sceneGen += 1;
    this.textCacheKey = null;
    this.textCacheSlices.clear();

    // 1. Initialize Layer UBO bits from LYR0 table.
    this.layerMaskWords.fill(0xffffffff);
    for (const lyr of indexed.layers) {
      const id = lyr.layerId & 0xffff;
      const wordIdx = id >>> 5;
      const bitMask = (1 << (id & 31)) >>> 0;
      const isVisible = lyr.visible && !lyr.frozen;
      const cur = this.layerMaskWords[wordIdx] ?? 0;
      this.layerMaskWords[wordIdx] = isVisible ? (cur | bitMask) >>> 0 : (cur & ~bitMask) >>> 0;
    }
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.layerUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this.layerMaskWords);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    // 2. Coalesce all VPC0 chunks and upload clip vertices.
    const vpcSlices = getAllSlices(indexed, 'VPC0');
    let totalVpcBytes = 0;
    for (const s of vpcSlices) totalVpcBytes += s.byteLength;
    if (totalVpcBytes > 0) {
      this.clipVertCount = Math.floor(totalVpcBytes / 8);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.clipVbo);
      if (vpcSlices.length === 1) {
        const s = vpcSlices[0]!;
        gl.bufferData(
          gl.ARRAY_BUFFER,
          fullBytes.subarray(s.byteOffset, s.byteOffset + s.byteLength),
          gl.STATIC_DRAW,
        );
      } else {
        const merged = new Uint8Array(totalVpcBytes);
        let off = 0;
        for (const s of vpcSlices) {
          merged.set(fullBytes.subarray(s.byteOffset, s.byteOffset + s.byteLength), off);
          off += s.byteLength;
        }
        gl.bufferData(gl.ARRAY_BUFFER, merged, gl.STATIC_DRAW);
      }
    } else {
      this.clipVertCount = 0;
    }

    // 3. Coalesce all LIN0 chunks, partition opaque (Pass 1 grouped by viewportId) vs translucent (Pass 2 sorted by drawOrder).
    const linSlices = getAllSlices(indexed, 'LIN0');
    const opaqueLineByVp = new Map<number, number[]>();
    const transLines: Array<{ byteOff: number; drawOrder: number; viewportId: number }> = [];

    for (const s of linSlices) {
      const count = Math.floor(s.byteLength / XCF_LIN0_RECORD_BYTES);
      for (let i = 0; i < count; i += 1) {
        const o = s.byteOffset + i * XCF_LIN0_RECORD_BYTES;
        const alpha = dv.getUint8(o + 19);
        const viewportId = dv.getUint8(o + 22);
        const orderAndFlags = dv.getUint32(o + 24, true);
        const drawOrder = orderAndFlags & XCF_DRAW_ORDER_MASK;
        if (alpha < 255) {
          transLines.push({ byteOff: o, drawOrder, viewportId });
        } else {
          let list = opaqueLineByVp.get(viewportId);
          if (!list) {
            list = [];
            opaqueLineByVp.set(viewportId, list);
          }
          list.push(o);
        }
      }
    }

    this.opaqueLineRanges.clear();
    let totalOpaqueLines = 0;
    for (const list of opaqueLineByVp.values()) totalOpaqueLines += list.length;
    if (totalOpaqueLines > 0) {
      const packed = new Uint8Array(totalOpaqueLines * XCF_LIN0_RECORD_BYTES);
      let cursor = 0;
      for (const [vpId, offsets] of opaqueLineByVp.entries()) {
        this.opaqueLineRanges.set(vpId, { start: cursor, count: offsets.length });
        for (const srcOff of offsets) {
          packed.set(
            fullBytes.subarray(srcOff, srcOff + XCF_LIN0_RECORD_BYTES),
            cursor * XCF_LIN0_RECORD_BYTES,
          );
          cursor += 1;
        }
      }
      gl.bindBuffer(gl.ARRAY_BUFFER, this.opaqueLineVbo);
      gl.bufferData(gl.ARRAY_BUFFER, packed, gl.STATIC_DRAW);
    }

    transLines.sort((a, b) => a.drawOrder - b.drawOrder);
    if (transLines.length > 0) {
      const packedTrans = new Uint8Array(transLines.length * XCF_LIN0_RECORD_BYTES);
      for (let i = 0; i < transLines.length; i += 1) {
        const srcOff = transLines[i]!.byteOff;
        packedTrans.set(
          fullBytes.subarray(srcOff, srcOff + XCF_LIN0_RECORD_BYTES),
          i * XCF_LIN0_RECORD_BYTES,
        );
      }
      this.transLineCount = transLines.length;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.transLineVbo);
      gl.bufferData(gl.ARRAY_BUFFER, packedTrans, gl.STATIC_DRAW);
    } else {
      this.transLineCount = 0;
    }

    // 4. Coalesce all TRI0 chunks, partition opaque (Pass 1 grouped by viewportId) vs translucent (Pass 2 sorted by drawOrder).
    const triSlices = getAllSlices(indexed, 'TRI0');
    const opaqueTriByVp = new Map<number, number[]>();
    const transTris: Array<{ byteOff: number; drawOrder: number; viewportId: number }> = [];

    for (const s of triSlices) {
      const count = Math.floor(s.byteLength / XCF_TRI0_RECORD_BYTES);
      for (let i = 0; i < count; i += 1) {
        const o = s.byteOffset + i * XCF_TRI0_RECORD_BYTES;
        const alpha = dv.getUint8(o + 27);
        const viewportId = dv.getUint8(o + 30);
        const orderAndFlags = dv.getUint32(o + 32, true);
        const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
        const drawOrder = orderAndFlags & XCF_DRAW_ORDER_MASK;
        const isWipeout = (flags & TRI_FLAG_WIPEOUT_MASK) !== 0;
        const isTranslucent = !isWipeout && ((flags & TRI_FLAG_TRANSLUCENT) !== 0 || alpha < 255);
        if (isTranslucent) {
          transTris.push({ byteOff: o, drawOrder, viewportId });
        } else {
          let list = opaqueTriByVp.get(viewportId);
          if (!list) {
            list = [];
            opaqueTriByVp.set(viewportId, list);
          }
          list.push(o);
        }
      }
    }

    this.opaqueTriRanges.clear();
    let totalOpaqueTris = 0;
    for (const list of opaqueTriByVp.values()) totalOpaqueTris += list.length;
    if (totalOpaqueTris > 0) {
      const packed = new Uint8Array(totalOpaqueTris * XCF_TRI0_RECORD_BYTES);
      let cursor = 0;
      for (const [vpId, offsets] of opaqueTriByVp.entries()) {
        this.opaqueTriRanges.set(vpId, { start: cursor, count: offsets.length });
        for (const srcOff of offsets) {
          packed.set(
            fullBytes.subarray(srcOff, srcOff + XCF_TRI0_RECORD_BYTES),
            cursor * XCF_TRI0_RECORD_BYTES,
          );
          cursor += 1;
        }
      }
      gl.bindBuffer(gl.ARRAY_BUFFER, this.opaqueTriVbo);
      gl.bufferData(gl.ARRAY_BUFFER, packed, gl.STATIC_DRAW);
    }

    transTris.sort((a, b) => a.drawOrder - b.drawOrder);
    if (transTris.length > 0) {
      const packedTrans = new Uint8Array(transTris.length * XCF_TRI0_RECORD_BYTES);
      for (let i = 0; i < transTris.length; i += 1) {
        const srcOff = transTris[i]!.byteOff;
        packedTrans.set(
          fullBytes.subarray(srcOff, srcOff + XCF_TRI0_RECORD_BYTES),
          i * XCF_TRI0_RECORD_BYTES,
        );
      }
      this.transTriCount = transTris.length;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.transTriVbo);
      gl.bufferData(gl.ARRAY_BUFFER, packedTrans, gl.STATIC_DRAW);
    } else {
      this.transTriCount = 0;
    }

    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    // 5. Coalesce all TXT0 chunks and merge with translucent TRI0 + LIN0 in ascending draw_order.
    const txtSlices = getAllSlices(indexed, 'TXT0');
    const strChunk = indexed.chunkMap.STR0;
    const strPool = strChunk
      ? fullBytes.subarray(strChunk.byteOffset, strChunk.byteOffset + strChunk.byteLength)
      : new Uint8Array(0);

    const textRuns: ParsedTextRun[] = [];
    for (const s of txtSlices) {
      const count = Math.floor(s.byteLength / XCF_TXT0_RECORD_BYTES);
      for (let i = 0; i < count; i += 1) {
        const o = s.byteOffset + i * XCF_TXT0_RECORD_BYTES;
        const orderAndFlags = dv.getUint32(o + 32, true);
        const textOff = dv.getUint32(o + 36, true);
        const textLen = dv.getUint32(o + 40, true);
        const text =
          textLen > 0 && textOff + textLen <= strPool.byteLength
            ? utf8Decoder.decode(strPool.subarray(textOff, textOff + textLen))
            : '';
        if (text.length === 0) continue;
        textRuns.push({
          anchorX: dv.getFloat32(o, true),
          anchorY: dv.getFloat32(o + 4, true),
          basisUx: dv.getFloat32(o + 8, true),
          basisUy: dv.getFloat32(o + 12, true),
          basisVx: dv.getFloat32(o + 16, true),
          basisVy: dv.getFloat32(o + 20, true),
          r: dv.getUint8(o + 24),
          g: dv.getUint8(o + 25),
          b: dv.getUint8(o + 26),
          a: dv.getUint8(o + 27),
          layerId: dv.getUint16(o + 28, true),
          viewportId: dv.getUint8(o + 30),
          orderAndFlags,
          drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
          text,
        });
      }
    }
    textRuns.sort((a, b) => a.drawOrder - b.drawOrder);

    this.pass2Batches = buildMergedPass2Batches(transTris, transLines, textRuns);

    // 6. Store active paper-space viewports.
    this.viewports = indexed.viewports.slice();
    this.viewportById.clear();
    for (const vp of this.viewports) {
      this.viewportById.set(vp.viewportId, vp);
    }
  }

  private disableClip(): void {
    const gl = this.gl;
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.STENCIL_TEST);
  }

  /**
   * Activates clipping for `vp`: rectangular viewports use `gl.scissor`; non-rectangular
   * viewports with `VPC0` polygon write Stencil bitplane `0x01` via even-odd fill mask.
   */
  private activateViewportClip(
    vp: XcfViewportMeta,
    camera: CadCamera,
    rteToClip: Float32Array,
    restoreDepthMask: boolean,
  ): boolean {
    const gl = this.gl;

    if (
      vp.clipVertCount >= 3 &&
      vp.clipVertStart + vp.clipVertCount <= this.clipVertCount
    ) {
      gl.disable(gl.SCISSOR_TEST);
      gl.disable(gl.STENCIL_TEST);
      gl.stencilMask(0xff);
      gl.clearStencil(0);
      gl.clear(gl.STENCIL_BUFFER_BIT);

      gl.colorMask(false, false, false, false);
      gl.depthMask(false);
      gl.disable(gl.DEPTH_TEST);
      gl.enable(gl.STENCIL_TEST);
      gl.stencilMask(0x01);
      gl.stencilFunc(gl.ALWAYS, 0, 0x01);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.INVERT);

      gl.useProgram(this.clipProg.program);
      gl.uniformMatrix3fv(this.clipProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.bindVertexArray(this.clipVao);
      gl.drawArrays(gl.TRIANGLE_FAN, vp.clipVertStart, vp.clipVertCount);
      gl.bindVertexArray(null);

      gl.colorMask(true, true, true, true);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(restoreDepthMask);
      gl.stencilMask(0x00);
      gl.stencilFunc(gl.EQUAL, 0x01, 0x01);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
      return true;
    }

    gl.disable(gl.STENCIL_TEST);
    const halfW = vp.paperSize[0] * 0.5;
    const halfH = vp.paperSize[1] * 0.5;
    const [x0, y0] = camera.rteToFramebufferPx(
      vp.paperCenterRte[0] - halfW,
      vp.paperCenterRte[1] - halfH,
    );
    const [x1, y1] = camera.rteToFramebufferPx(
      vp.paperCenterRte[0] + halfW,
      vp.paperCenterRte[1] + halfH,
    );

    const minX = Math.max(0, Math.floor(Math.min(x0, x1)));
    const minY = Math.max(0, Math.floor(Math.min(y0, y1)));
    const maxX = Math.min(this.fbWidth, Math.ceil(Math.max(x0, x1)));
    const maxY = Math.min(this.fbHeight, Math.ceil(Math.max(y0, y1)));
    const sw = maxX - minX;
    const sh = maxY - minY;
    if (sw <= 0 || sh <= 0) {
      gl.disable(gl.SCISSOR_TEST);
      return false;
    }
    gl.enable(gl.SCISSOR_TEST);
    gl.scissor(minX, minY, sw, sh);
    return true;
  }

  private drawOpaqueForViewport(
    viewportId: number,
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    camera: CadCamera,
  ): void {
    const gl = this.gl;

    const triSlice = this.opaqueTriRanges.get(viewportId);
    if (triSlice && triSlice.count > 0) {
      gl.useProgram(this.triProg.program);
      gl.uniformMatrix3fv(this.triProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.uniform1i(this.triProg.uniforms['u_lightBg'] ?? null, lightBg);
      gl.uniform4f(this.triProg.uniforms['u_bgColor'] ?? null, bg[0], bg[1], bg[2], bg[3]);
      gl.uniform1ui(this.triProg.uniforms['u_activeViewportId'] ?? null, viewportId);
      gl.uniform1i(this.triProg.uniforms['u_forceOpaque'] ?? null, 1);

      gl.bindVertexArray(this.opaqueTriVao);
      if (triSlice.start > 0) {
        this.rebindTriOffset(this.opaqueTriVbo, triSlice.start * XCF_TRI0_RECORD_BYTES);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 3, triSlice.count);
        this.rebindTriOffset(this.opaqueTriVbo, 0);
      } else {
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 3, triSlice.count);
      }
      gl.bindVertexArray(null);
    }

    const lineSlice = this.opaqueLineRanges.get(viewportId);
    if (lineSlice && lineSlice.count > 0) {
      gl.useProgram(this.lineProg.program);
      gl.uniformMatrix3fv(this.lineProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.uniform2f(this.lineProg.uniforms['u_viewportPx'] ?? null, this.fbWidth, this.fbHeight);
      gl.uniform1f(this.lineProg.uniforms['u_dpr'] ?? null, camera.dpr);
      gl.uniform1i(this.lineProg.uniforms['u_lightBg'] ?? null, lightBg);
      gl.uniform1i(
        this.lineProg.uniforms['u_showLineweight'] ?? null,
        this.showLineweight ? 1 : 0,
      );
      gl.uniform1ui(this.lineProg.uniforms['u_activeViewportId'] ?? null, viewportId);
      gl.uniform1i(this.lineProg.uniforms['u_forceOpaque'] ?? null, 1);

      gl.bindVertexArray(this.opaqueLineVao);
      if (lineSlice.start > 0) {
        this.rebindLineOffset(this.opaqueLineVbo, lineSlice.start * XCF_LIN0_RECORD_BYTES);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, lineSlice.count);
        this.rebindLineOffset(this.opaqueLineVbo, 0);
      } else {
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, lineSlice.count);
      }
      gl.bindVertexArray(null);
    }
  }

  private ensureTextScratchBytes(neededBytes: number): void {
    const capped = Math.min(MAX_TEXT_SCRATCH_BYTES, neededBytes);
    if (this.textScratchBytes.byteLength >= capped) return;
    let next = Math.max(64 * 1024, this.textScratchBytes.byteLength);
    while (next < capped) next = Math.min(MAX_TEXT_SCRATCH_BYTES, next * 2);
    this.textScratchBytes = new ArrayBuffer(next);
  }

  private ensureTextVboCapacity(byteLen: number): void {
    if (byteLen <= this.textVboByteCapacity) return;
    const gl = this.gl;
    this.textVboByteCapacity = Math.max(byteLen, this.textVboByteCapacity * 2, 65536);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.textVbo);
    gl.bufferData(gl.ARRAY_BUFFER, this.textVboByteCapacity, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  /**
   * Builds and caches all Pass-2 text batch vertices into `textVbo` when `(sceneGen, scale, dpr, atlasGen)`
   * changes and all text fits in one atlas generation. Returns `true` if cached slices are ready to draw.
   */
  private tryPrepareTextCache(camera: CadCamera): boolean {
    const atlasTex = this.glyphAtlas.getTexture();
    if (!atlasTex) return false;

    const scaleKey = camera.scale.toPrecision(6);
    const baseKey = `${this.sceneGen}:${scaleKey}:${camera.dpr}:${this.glyphAtlas.getGeneration()}`;
    if (this.textCacheKey === baseKey) {
      return true;
    }

    // Count visible (post subpixel-cull) glyphs first so zoomed-out scenes allocate zero bytes.
    let totalVisibleChars = 0;
    for (const batch of this.pass2Batches) {
      if (batch.kind !== 'text') continue;
      for (const run of batch.runs) {
        const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * camera.scale;
        if (Number.isFinite(screenCssHeight) && screenCssHeight >= SUBPIXEL_TEXT_CULL_PX) {
          totalVisibleChars += run.text.length;
        }
      }
    }

    // If total text exceeds bounded cache cap, stream per batch instead.
    if (totalVisibleChars > MAX_QUADS_PER_FLUSH) {
      this.textCacheKey = null;
      this.textCacheSlices.clear();
      return false;
    }

    if (totalVisibleChars === 0) {
      this.textCacheSlices.clear();
      this.textCacheKey = baseKey;
      return true;
    }

    this.ensureTextScratchBytes(totalVisibleChars * TEXT_VERTS_PER_QUAD * TEXT_VERTEX_STRIDE);
    const dv = new DataView(this.textScratchBytes);
    const u8 = new Uint8Array(this.textScratchBytes);
    const slices = new Map<number, CachedTextBatchSlice>();
    let totalVerts = 0;

    for (const batch of this.pass2Batches) {
      if (batch.kind !== 'text') continue;
      const startVert = totalVerts;
      for (const run of batch.runs) {
        const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * camera.scale;
        if (!Number.isFinite(screenCssHeight) || screenCssHeight < SUBPIXEL_TEXT_CULL_PX) {
          continue;
        }
        const bucket = selectQuantizedFontBucket(screenCssHeight * camera.dpr);
        let cursorU = 0;
        for (const ch of run.text) {
          const res = this.glyphAtlas.lookupOrRasterize(ch, bucket);
          if (res.status === 'atlas-full') {
            // Mid-scene atlas full: abort cache build and use dynamic flush-on-full streaming.
            this.textCacheKey = null;
            this.textCacheSlices.clear();
            return false;
          }
          if (res.status !== 'ok') continue;
          const m = res.metrics;
          if (m.widthNorm > 0 && m.heightNorm > 0) {
            writeGlyphQuadVertices(dv, u8, totalVerts, run, cursorU, m);
            totalVerts += TEXT_VERTS_PER_QUAD;
          }
          cursorU += m.advanceNorm;
        }
      }
      slices.set(batch.batchIdx, { startVert, vertCount: totalVerts - startVert });
    }

    if (totalVerts > 0) {
      const byteLen = totalVerts * TEXT_VERTEX_STRIDE;
      this.ensureTextVboCapacity(byteLen);
      const gl = this.gl;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.textVbo);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, new Uint8Array(this.textScratchBytes, 0, byteLen));
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
    }

    this.textCacheSlices = slices;
    this.textCacheKey = `${this.sceneGen}:${scaleKey}:${camera.dpr}:${this.glyphAtlas.getGeneration()}`;
    return true;
  }

  private drawTextVertices(
    startVert: number,
    vertCount: number,
    rteToClip: Float32Array,
    lightBg: number,
  ): void {
    const atlasTex = this.glyphAtlas.getTexture();
    if (!atlasTex || vertCount <= 0) return;
    const gl = this.gl;
    gl.useProgram(this.textProg.program);
    gl.uniformMatrix3fv(this.textProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
    gl.uniform1i(this.textProg.uniforms['u_lightBg'] ?? null, lightBg);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, atlasTex);
    gl.uniform1i(this.textProg.uniforms['u_atlas'] ?? null, 0);

    gl.bindVertexArray(this.textVao);
    gl.drawArrays(gl.TRIANGLES, startVert, vertCount);
    gl.bindVertexArray(null);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  private flushDynamicTextChunk(
    vertCount: number,
    rteToClip: Float32Array,
    lightBg: number,
  ): void {
    if (vertCount <= 0) return;
    const byteLen = vertCount * TEXT_VERTEX_STRIDE;
    this.ensureTextVboCapacity(byteLen);
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.textVbo);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, new Uint8Array(this.textScratchBytes, 0, byteLen));
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    this.drawTextVertices(0, vertCount, rteToClip, lightBg);
  }

  /**
   * Streams a text batch in bounded chunks with explicit flush-before-reset when the
   * 2048×2048 `GlyphAtlas` fills up mid-batch.
   */
  private drawTextBatchStreaming(
    runs: readonly ParsedTextRun[],
    rteToClip: Float32Array,
    lightBg: number,
    camera: CadCamera,
  ): void {
    if (!this.glyphAtlas.getTexture() || runs.length === 0) return;

    // Subpixel-cull first before touching scratch buffers.
    let visibleChars = 0;
    for (const run of runs) {
      const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * camera.scale;
      if (Number.isFinite(screenCssHeight) && screenCssHeight >= SUBPIXEL_TEXT_CULL_PX) {
        visibleChars += run.text.length;
      }
    }
    if (visibleChars === 0) return;

    this.ensureTextScratchBytes(
      Math.min(visibleChars, MAX_QUADS_PER_FLUSH) * TEXT_VERTS_PER_QUAD * TEXT_VERTEX_STRIDE,
    );
    const dv = new DataView(this.textScratchBytes);
    const u8 = new Uint8Array(this.textScratchBytes);
    const maxVerts = Math.floor(this.textScratchBytes.byteLength / TEXT_VERTEX_STRIDE);
    let vertCount = 0;

    for (const run of runs) {
      const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * camera.scale;
      if (!Number.isFinite(screenCssHeight) || screenCssHeight < SUBPIXEL_TEXT_CULL_PX) {
        continue;
      }
      const bucket = selectQuantizedFontBucket(screenCssHeight * camera.dpr);
      let cursorU = 0;

      for (const ch of run.text) {
        let res = this.glyphAtlas.lookupOrRasterize(ch, bucket);
        if (res.status === 'atlas-full') {
          // Flush queued vertices holding prior atlas UVs BEFORE resetting the atlas!
          this.flushDynamicTextChunk(vertCount, rteToClip, lightBg);
          vertCount = 0;
          this.glyphAtlas.reset();
          this.textCacheKey = null;
          this.textCacheSlices.clear();
          res = this.glyphAtlas.lookupOrRasterize(ch, bucket);
        }
        if (res.status !== 'ok') continue;
        const m = res.metrics;

        if (m.widthNorm > 0 && m.heightNorm > 0) {
          if (vertCount + TEXT_VERTS_PER_QUAD > maxVerts) {
            this.flushDynamicTextChunk(vertCount, rteToClip, lightBg);
            vertCount = 0;
          }
          writeGlyphQuadVertices(dv, u8, vertCount, run, cursorU, m);
          vertCount += TEXT_VERTS_PER_QUAD;
        }
        cursorU += m.advanceNorm;
      }
    }

    if (vertCount > 0) {
      this.flushDynamicTextChunk(vertCount, rteToClip, lightBg);
    }
  }

  /** Renders a complete frame through Pass 1 (opaque) + Pass 2 (blended) on shared `fboMsaa`, then resolves. */
  render(camera: CadCamera, pixelWidth: number, pixelHeight: number): void {
    if (this.disposed) return;
    const gl = this.gl;
    const w = Math.max(1, Math.floor(pixelWidth));
    const h = Math.max(1, Math.floor(pixelHeight));
    this.ensureFramebuffers(w, h);

    const rteToClip = camera.getRteToClipMatrix3(this.rteToClipMat);
    const bg = this.theme === 'light' ? LIGHT_BG_RGBA : DARK_BG_RGBA;
    const lightBg = this.theme === 'light' ? 1 : 0;

    // Bind shared fboMsaa and explicitly disable SCISSOR_TEST & STENCIL_TEST before clear.
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fboMsaa);
    gl.viewport(0, 0, w, h);
    this.disableClip();
    gl.colorMask(true, true, true, true);
    gl.depthMask(true);
    gl.stencilMask(0xff);
    gl.clearColor(bg[0], bg[1], bg[2], bg[3]);
    gl.clearDepth(1.0);
    gl.clearStencil(0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);

    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, this.layerUbo);

    // ==================== PASS 1: OPAQUE on fboMsaa (depthTest=true, depthMask=true) ====================
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(true);
    gl.disable(gl.BLEND);

    this.drawOpaqueForViewport(0, rteToClip, bg, lightBg, camera);

    for (const vp of this.viewports) {
      if (this.activateViewportClip(vp, camera, rteToClip, true)) {
        this.drawOpaqueForViewport(vp.viewportId, rteToClip, bg, lightBg, camera);
      }
      this.disableClip();
    }

    // ==================== PASS 2: BLENDED on SAME fboMsaa (depthTest=true, depthMask=false) ====================
    if (this.pass2Batches.length > 0) {
      const useCachedText = this.tryPrepareTextCache(camera);

      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendFuncSeparate(
        gl.SRC_ALPHA,
        gl.ONE_MINUS_SRC_ALPHA,
        gl.ONE,
        gl.ONE_MINUS_SRC_ALPHA,
      );

      let activeClipVp = -1;
      let clipVisible = true;

      for (const batch of this.pass2Batches) {
        if (batch.viewportId !== activeClipVp) {
          this.disableClip();
          activeClipVp = batch.viewportId;
          if (batch.viewportId === 0) {
            clipVisible = true;
          } else {
            const vp = this.viewportById.get(batch.viewportId);
            clipVisible = vp ? this.activateViewportClip(vp, camera, rteToClip, false) : false;
          }
        }
        if (!clipVisible) continue;

        if (batch.kind === 'tri' && this.transTriCount > 0) {
          gl.useProgram(this.triProg.program);
          gl.uniformMatrix3fv(this.triProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
          gl.uniform1i(this.triProg.uniforms['u_lightBg'] ?? null, lightBg);
          gl.uniform4f(this.triProg.uniforms['u_bgColor'] ?? null, bg[0], bg[1], bg[2], bg[3]);
          gl.uniform1ui(this.triProg.uniforms['u_activeViewportId'] ?? null, batch.viewportId);
          gl.uniform1i(this.triProg.uniforms['u_forceOpaque'] ?? null, 0);

          gl.bindVertexArray(this.transTriVao);
          if (batch.start > 0) {
            this.rebindTriOffset(this.transTriVbo, batch.start * XCF_TRI0_RECORD_BYTES);
            gl.drawArraysInstanced(gl.TRIANGLES, 0, 3, batch.count);
            this.rebindTriOffset(this.transTriVbo, 0);
          } else {
            gl.drawArraysInstanced(gl.TRIANGLES, 0, 3, batch.count);
          }
          gl.bindVertexArray(null);
        } else if (batch.kind === 'line' && this.transLineCount > 0) {
          gl.useProgram(this.lineProg.program);
          gl.uniformMatrix3fv(this.lineProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
          gl.uniform2f(this.lineProg.uniforms['u_viewportPx'] ?? null, this.fbWidth, this.fbHeight);
          gl.uniform1f(this.lineProg.uniforms['u_dpr'] ?? null, camera.dpr);
          gl.uniform1i(this.lineProg.uniforms['u_lightBg'] ?? null, lightBg);
          gl.uniform1i(
            this.lineProg.uniforms['u_showLineweight'] ?? null,
            this.showLineweight ? 1 : 0,
          );
          gl.uniform1ui(this.lineProg.uniforms['u_activeViewportId'] ?? null, batch.viewportId);
          gl.uniform1i(this.lineProg.uniforms['u_forceOpaque'] ?? null, 0);

          gl.bindVertexArray(this.transLineVao);
          if (batch.start > 0) {
            this.rebindLineOffset(this.transLineVbo, batch.start * XCF_LIN0_RECORD_BYTES);
            gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, batch.count);
            this.rebindLineOffset(this.transLineVbo, 0);
          } else {
            gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, batch.count);
          }
          gl.bindVertexArray(null);
        } else if (batch.kind === 'text') {
          if (useCachedText) {
            const slice = this.textCacheSlices.get(batch.batchIdx);
            if (slice && slice.vertCount > 0) {
              this.drawTextVertices(slice.startVert, slice.vertCount, rteToClip, lightBg);
            }
          } else {
            this.drawTextBatchStreaming(batch.runs, rteToClip, lightBg, camera);
          }
        }
      }

      this.disableClip();
      gl.disable(gl.BLEND);
      gl.depthMask(true);
    }

    // ==================== SINGLE RESOLVE BLIT: fboMsaa -> fboResolve -> canvas ====================
    this.disableClip();
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this.fboMsaa);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this.fboResolve);
    gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this.fboResolve);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.stencilMask(0xff);
    gl.depthMask(true);
  }

  private rebindTriOffset(vbo: WebGLBuffer, baseByteOffset: number): void {
    const gl = this.gl;
    const stride = XCF_TRI0_RECORD_BYTES;
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, baseByteOffset);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, baseByteOffset + 8);
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, stride, baseByteOffset + 16);
    gl.vertexAttribPointer(3, 4, gl.UNSIGNED_BYTE, true, stride, baseByteOffset + 24);
    gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, stride, baseByteOffset + 28);
    gl.vertexAttribIPointer(5, 1, gl.UNSIGNED_INT, stride, baseByteOffset + 32);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  private rebindLineOffset(vbo: WebGLBuffer, baseByteOffset: number): void {
    const gl = this.gl;
    const stride = XCF_LIN0_RECORD_BYTES;
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, baseByteOffset);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, baseByteOffset + 8);
    gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, stride, baseByteOffset + 16);
    gl.vertexAttribIPointer(3, 1, gl.UNSIGNED_INT, stride, baseByteOffset + 20);
    gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, stride, baseByteOffset + 24);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  /** Unbinds all active GL slots and releases all owned programs, VAOs, VBOs, UBO, FBOs, Renderbuffers, and Textures. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    const gl = this.gl;

    // Unbind active GL targets cleanly before deleting handles.
    gl.useProgram(null);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindRenderbuffer(gl.RENDERBUFFER, null);

    this.glyphAtlas.dispose();

    for (const vao of this.liveVaos) gl.deleteVertexArray(vao);
    this.liveVaos.clear();

    for (const buf of this.liveBuffers) gl.deleteBuffer(buf);
    this.liveBuffers.clear();

    for (const rb of this.liveRenderbuffers) gl.deleteRenderbuffer(rb);
    this.liveRenderbuffers.clear();

    for (const fbo of this.liveFbos) gl.deleteFramebuffer(fbo);
    this.liveFbos.clear();

    for (const prog of this.livePrograms) gl.deleteProgram(prog);
    this.livePrograms.clear();

    this.viewports = [];
    this.viewportById.clear();
    this.pass2Batches = [];
    this.opaqueTriRanges.clear();
    this.opaqueLineRanges.clear();
    this.textCacheKey = null;
    this.textCacheSlices.clear();
    this.transTriCount = 0;
    this.transLineCount = 0;
    this.clipVertCount = 0;
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}

function writeGlyphQuadVertices(
  dv: DataView,
  u8: Uint8Array,
  startVert: number,
  run: ParsedTextRun,
  cursorU: number,
  m: {
    u0: number;
    v0: number;
    u1: number;
    v1: number;
    widthNorm: number;
    heightNorm: number;
    offsetXNorm: number;
    offsetYNorm: number;
  },
): void {
  const x0 = cursorU + m.offsetXNorm;
  const x1 = x0 + m.widthNorm;
  const y0 = m.offsetYNorm;
  const y1 = y0 + m.heightNorm;

  const blx = run.anchorX + run.basisUx * x0 + run.basisVx * y0;
  const bly = run.anchorY + run.basisUy * x0 + run.basisVy * y0;
  const brx = run.anchorX + run.basisUx * x1 + run.basisVx * y0;
  const bry = run.anchorY + run.basisUy * x1 + run.basisVy * y0;
  const trx = run.anchorX + run.basisUx * x1 + run.basisVx * y1;
  const try_ = run.anchorY + run.basisUy * x1 + run.basisVy * y1;
  const tlx = run.anchorX + run.basisUx * x0 + run.basisVx * y1;
  const tly = run.anchorY + run.basisUy * x0 + run.basisVy * y1;

  const verts: ReadonlyArray<readonly [number, number, number, number]> = [
    [blx, bly, m.u0, m.v1],
    [brx, bry, m.u1, m.v1],
    [trx, try_, m.u1, m.v0],
    [blx, bly, m.u0, m.v1],
    [trx, try_, m.u1, m.v0],
    [tlx, tly, m.u0, m.v0],
  ];

  for (let i = 0; i < verts.length; i += 1) {
    const [px, py, u, v] = verts[i]!;
    const off = (startVert + i) * TEXT_VERTEX_STRIDE;
    dv.setFloat32(off, px, true);
    dv.setFloat32(off + 4, py, true);
    dv.setFloat32(off + 8, u, true);
    dv.setFloat32(off + 12, v, true);
    u8[off + 16] = run.r;
    u8[off + 17] = run.g;
    u8[off + 18] = run.b;
    u8[off + 19] = run.a;
    dv.setUint32(off + 20, run.layerId, true);
    dv.setUint32(off + 24, run.orderAndFlags, true);
  }
}

function buildMergedPass2Batches(
  transTris: ReadonlyArray<{ drawOrder: number; viewportId: number }>,
  transLines: ReadonlyArray<{ drawOrder: number; viewportId: number }>,
  textRuns: readonly ParsedTextRun[],
): Pass2Batch[] {
  const batches: Pass2Batch[] = [];
  let ti = 0;
  let li = 0;
  let xi = 0;
  let nextTextBatchIdx = 0;

  while (ti < transTris.length || li < transLines.length || xi < textRuns.length) {
    const triOrd = ti < transTris.length ? transTris[ti]!.drawOrder : Infinity;
    const lineOrd = li < transLines.length ? transLines[li]!.drawOrder : Infinity;
    const txtOrd = xi < textRuns.length ? textRuns[xi]!.drawOrder : Infinity;

    if (triOrd <= lineOrd && triOrd <= txtOrd) {
      const vp = transTris[ti]!.viewportId;
      const last = batches[batches.length - 1];
      if (last && last.kind === 'tri' && last.viewportId === vp && last.start + last.count === ti) {
        last.count += 1;
      } else {
        batches.push({ kind: 'tri', viewportId: vp, start: ti, count: 1 });
      }
      ti += 1;
    } else if (lineOrd <= txtOrd) {
      const vp = transLines[li]!.viewportId;
      const last = batches[batches.length - 1];
      if (last && last.kind === 'line' && last.viewportId === vp && last.start + last.count === li) {
        last.count += 1;
      } else {
        batches.push({ kind: 'line', viewportId: vp, start: li, count: 1 });
      }
      li += 1;
    } else {
      const run = textRuns[xi]!;
      const last = batches[batches.length - 1];
      if (last && last.kind === 'text' && last.viewportId === run.viewportId) {
        last.runs.push(run);
      } else {
        batches.push({
          kind: 'text',
          batchIdx: nextTextBatchIdx,
          viewportId: run.viewportId,
          runs: [run],
        });
        nextTextBatchIdx += 1;
      }
      xi += 1;
    }
  }

  return batches;
}
