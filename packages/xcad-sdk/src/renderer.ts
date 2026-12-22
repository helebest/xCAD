import {
  IMG_FLAG_CLIP_INVERTED,
  IMG_FLAG_TRANSPARENT,
  LINE_FLAG_DOT_POINT,
  LINE_FLAG_GLYPH_STROKE,
  TEXT_DECOR_BOLD,
  TEXT_DECOR_ITALIC,
  TRI_FLAG_TRANSLUCENT,
  TRI_FLAG_WIPEOUT_MASK,
  XCF_DRAW_ORDER_MASK,
  XCF_LIN0_RECORD_BYTES,
  XCF_ORDER_FLAGS_SHIFT,
  XCF_TRI0_RECORD_BYTES,
  XCF_TXT0_RECORD_BYTES,
  type XcfChunkSlice,
  type XcfImageMeta,
  type XcfIndexedPayload,
  type XcfViewportMeta,
} from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import {
  DEFAULT_DIFF_PALETTE,
  HOTSPOT_GRID_SIZE,
  HOTSPOT_RENDER_SIZE,
  computeAlignedRteToClipMatrix3,
  createIdentityAlignment,
  extractHotspotsFromGrid64,
} from './compare-overlay.js';
import {
  computeCadCharAdvanceNorm,
  isFixedHalfwidthCjkFamily,
} from './cjk-metrics-table.js';
import {
  SUBPIXEL_TEXT_CULL_PX,
  selectQuantizedFontBucket,
  type GlyphFontStyle,
} from './glyph-atlas.js';
import { SharedGpuContext, type ProgramInfo } from './gpu-context.js';
import { normalizeRasterBasename } from './index.js';
import type { GpuResidentHandle, GpuResourcePool } from './resource-pool.js';
import { TEXT_VERTEX_STRIDE, packLayerAndAtlasPage } from './shaders.js';
import type {
  BackgroundTheme,
  DiffCompareConfig,
  DiffHotspot,
  MultiOverlayConfig,
  RendererOptions,
  SheetAlignmentTransform,
  ThumbnailBitmapResult,
} from './types.js';

export interface SceneRenderPassOptions {
  clearColor?: readonly [number, number, number, number];
  renderMode?: 'normal' | 'coverage-diff';
  wipeoutEraseAlpha?: boolean;
  colorOverride?: readonly [number, number, number, number];
  paperThemeOverride?: 'light' | undefined;
  monochrome?: boolean;
  rteToClipOverride?: Float32Array;
  effectiveScale?: number;
  effectiveDpr?: number;
  rotationSin?: number;
  skipGlyphFrameTick?: boolean;
  baseSlotOnly?: boolean;
}

export interface CaptureSceneRenderOptions {
  sceneKey?: string;
  plotStyle?: 'color' | 'monochrome';
  paperThemeOverride?: 'light';
  plottableOnly?: boolean;
  samples?: number;
  logicalViewportWidth?: number;
  /** Optional top-left pixel rect `[x, y, w, h]` outside which pixels are masked to paper color (window crop guard). */
  cropRectTopLeftPx?: readonly [number, number, number, number];
  compareMode?: 'none' | 'diff' | 'overlay';
  diffConfig?: DiffCompareConfig | null;
  overlayConfig?: MultiOverlayConfig | null;
}

const ZERO_COLOR_OVERRIDE: readonly [number, number, number, number] = [0, 0, 0, 0];
const TRANSPARENT_CLEAR_RGBA: readonly [number, number, number, number] = [0, 0, 0, 0];

/** 8 KiB Layer UBO: `uvec4[512]` = `2,048` uint32 words = `65,536` bits (`layer_id: u16`). */
export const LAYER_UBO_BYTE_LENGTH = 8192;
const LAYER_UBO_WORDS = LAYER_UBO_BYTE_LENGTH / 4;

/** Non-instanced flat vertex stride (`vec2 pos` + `rgba8` + `u32 layerVpLwt` + `u32 orderAndFlags` = 20 B = 5 u32). */
const FLAT_VERTEX_STRIDE = 20;
const FLAT_VERTEX_U32S = 5;
const LIN0_U32S = XCF_LIN0_RECORD_BYTES / 4;
const TRI0_U32S = XCF_TRI0_RECORD_BYTES / 4;
/** Lineweight threshold in 0.01 mm: `effLwt <= 25` (0.25 mm) stays on 2-vertex `gl.LINES` hairline fast path. */
export const HAIRLINE_LWT_MAX_01MM = 25;

/** Bounded glyph vertex chunk size (4,096 quads × 6 verts × 28 B = 688,128 B). */
const TEXT_VERTS_PER_QUAD = 6;
const MAX_QUADS_PER_FLUSH = 4096;
const MAX_TEXT_SCRATCH_BYTES = MAX_QUADS_PER_FLUSH * TEXT_VERTS_PER_QUAD * TEXT_VERTEX_STRIDE;

export const DARK_BG_RGBA: readonly [number, number, number, number] = [
  17 / 255,
  19 / 255,
  24 / 255,
  1.0,
];
export const LIGHT_BG_RGBA: readonly [number, number, number, number] = [
  248 / 255,
  249 / 255,
  250 / 255,
  1.0,
];
/** Eye-care slate engineering gray `#252a32` (`B-07`). */
export const GRAY_BG_RGBA: readonly [number, number, number, number] = [
  0x25 / 255,
  0x2a / 255,
  0x32 / 255,
  1.0,
];

/**
 * Exact 4-state orthogonal Stencil `0x01 + 0x02` test table for polygonal `IMG0` clipping:
 * - Bit `0x01`: outer non-rectangular viewport (`VPT0`/`VPC0`) clip mask (NEVER touched by `IMG0`!)
 * - Bit `0x02`: `IMG0` clip polygon mask written via `gl.stencilMask(0x02)` + `INVERT`
 */
export function computeImageClipStencilFunc(
  vpStencilActive: boolean,
  clipInverted: boolean,
): { ref: number; mask: number } {
  if (!clipInverted) {
    return vpStencilActive ? { ref: 0x03, mask: 0x03 } : { ref: 0x02, mask: 0x02 };
  }
  return vpStencilActive ? { ref: 0x01, mask: 0x03 } : { ref: 0x00, mask: 0x02 };
}

/**
 * Computes the raw `lwt_01mm` hairline cutoff for a given `lineweightScale` factor (`0.5..3.0`).
 * Values `<= cutoff` satisfy `lwt * factor <= 25` and remain in 2-vertex `gl.LINES` `opaqueHairlineVbo`.
 * For `factor <= 1.0`, the cutoff remains `25` so zero re-bucketing is ever needed.
 */
export function computeHairlineCutoff01mm(lineweightScale: number): number {
  const clamped = Math.min(3.0, Math.max(0.5, Number.isFinite(lineweightScale) ? lineweightScale : 1.0));
  if (clamped <= 1.0) return HAIRLINE_LWT_MAX_01MM;
  return Math.max(0, Math.floor(HAIRLINE_LWT_MAX_01MM / clamped));
}

export function resolveEffectiveImageHash(
  img: Pick<XcfImageMeta, 'assetHash64Hex' | 'name'>,
  rasterBindings: Readonly<Record<string, string>>,
): string {
  if (img.assetHash64Hex && img.assetHash64Hex.length > 0) {
    return img.assetHash64Hex;
  }
  const key = normalizeRasterBasename(img.name);
  return key ? (rasterBindings[key] ?? '') : '';
}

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
  decorFlags: number;
  orderAndFlags: number;
  drawOrder: number;
  text: string;
  fontFamily: string;
}

interface Pass2PrimMeta {
  _drawOrder: number;
  _viewportId: number;
}

export type Pass2Batch =
  | { kind: 'tri'; slotId: number; viewportId: number; start: number; count: number; minDrawOrder: number; maxDrawOrder: number }
  | { kind: 'line'; slotId: number; viewportId: number; start: number; count: number; minDrawOrder: number; maxDrawOrder: number }
  | { kind: 'text'; slotId: number; batchIdx: number; viewportId: number; runs: ParsedTextRun[]; minDrawOrder: number; maxDrawOrder: number }
  | { kind: 'image'; imageIdx: number; viewportId: number; drawOrder: number };

interface CachedTextBatchSlice {
  _startVert: number;
  _vertCount: number;
}

interface ImageTextureEntry {
  _texture: WebGLTexture;
  _width: number;
  _height: number;
  _byteLength: number;
}

export interface TileGpuSlot {
  readonly slotId: number; // -1 for base (Compact/LOD0), >= 0 for ProgressiveTile tileId
  opaqueTriVao: WebGLVertexArrayObject;
  opaqueTriVbo: WebGLBuffer;
  opaqueTriRanges: Map<number, ViewportSlice>;

  transTriVao: WebGLVertexArrayObject;
  transTriVbo: WebGLBuffer;
  transTriMeta: Pass2PrimMeta[];

  opaqueHairlineVao: WebGLVertexArrayObject;
  opaqueHairlineVbo: WebGLBuffer;
  opaqueHairlineRanges: Map<number, ViewportSlice>;

  opaqueDotVao: WebGLVertexArrayObject;
  opaqueDotVbo: WebGLBuffer;
  opaqueDotRanges: Map<number, ViewportSlice>;

  opaqueLineVao: WebGLVertexArrayObject;
  opaqueLineVbo: WebGLBuffer;
  opaqueLineRanges: Map<number, ViewportSlice>;

  transLineVao: WebGLVertexArrayObject;
  transLineVbo: WebGLBuffer;
  transLineMeta: Pass2PrimMeta[];

  textRuns: ParsedTextRun[];

  // Retained raw opaque LIN0 slices + lwt histogram for selective O(n) re-bucketing on commitLineweightScale()
  retainedLinBuf: ArrayBuffer | null;
  retainedLinSlices: readonly XcfChunkSlice[];
  opaqueLineLwtHist: Uint32Array;
  currentHairlineCutoff: number;
  bufferBytes: Map<WebGLBuffer, number>;
}

const utf8Decoder = new TextDecoder('utf-8');

function getAllSlices(
  indexed: XcfIndexedPayload,
  tag: 'LIN0' | 'TRI0' | 'TXT0' | 'VPC0',
): readonly XcfChunkSlice[] {
  const list = indexed.chunksByTag?.[tag];
  if (list && list.length > 0) return list;
  const single = indexed.chunkMap[tag];
  return single ? [single] : [];
}

type VaoAttribSpec = readonly [size: number, kind: 0 | 1 | 2, offset: number];

function configureVao(
  gl: WebGL2RenderingContext,
  vao: WebGLVertexArrayObject,
  vbo: WebGLBuffer,
  stride: number,
  specs: readonly VaoAttribSpec[],
  instanced = false,
): void {
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
  specs.forEach(([size, kind, off], loc) => {
    gl.enableVertexAttribArray(loc);
    if (kind === 2) gl.vertexAttribIPointer(loc, size, gl.UNSIGNED_INT, stride, off);
    else gl.vertexAttribPointer(loc, size, kind === 1 ? gl.UNSIGNED_BYTE : gl.FLOAT, kind === 1, stride, off);
    if (instanced) gl.vertexAttribDivisor(loc, 1);
  });
  gl.bindVertexArray(null);
  gl.bindBuffer(gl.ARRAY_BUFFER, null);
}

const configureFlatVao = (gl: WebGL2RenderingContext, vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void =>
  configureVao(gl, vao, vbo, FLAT_VERTEX_STRIDE, [[2, 0, 0], [4, 1, 8], [1, 2, 12], [1, 2, 16]]);

const configureTriVao = (gl: WebGL2RenderingContext, vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void =>
  configureVao(gl, vao, vbo, XCF_TRI0_RECORD_BYTES, [[2, 0, 0], [2, 0, 8], [2, 0, 16], [4, 1, 24], [1, 2, 28], [1, 2, 32]], true);

const configureLineVao = (gl: WebGL2RenderingContext, vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void =>
  configureVao(gl, vao, vbo, XCF_LIN0_RECORD_BYTES, [[2, 0, 0], [2, 0, 8], [4, 1, 16], [1, 2, 20], [1, 2, 24]], true);

const configureTextVao = (gl: WebGL2RenderingContext, vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void =>
  configureVao(gl, vao, vbo, TEXT_VERTEX_STRIDE, [[2, 0, 0], [2, 0, 8], [4, 1, 16], [1, 2, 20], [1, 2, 24]]);

const configureImageQuadVao = (gl: WebGL2RenderingContext, vao: WebGLVertexArrayObject, vbo: WebGLBuffer): void =>
  configureVao(gl, vao, vbo, 16, [[2, 0, 0], [2, 0, 8]]);

/**
 * Per-drawing/layout GPU resident state hosted on a shared `SharedGpuContext`.
 * Supports instant `< 16 ms` hot switching (zero VBO re-upload), exact GPU byte tracking,
 * LRU eviction (releasing GPU VBOs/textures while retaining compact/LOD0 `XcfIndexedPayload`
 * for `< 150 ms` restore), independent progressive `TileGpuSlot`s, `IMG0` textures + hot
 * `rasterBindings`, and `webglcontextrestored` auto-reupload!
 */
export class SceneGpuResident implements GpuResidentHandle {
  readonly sceneKey: string;
  readonly camera = new CadCamera();
  private readonly _ctx: SharedGpuContext;
  private readonly _onBytesChanged: ((sceneKey: string) => void) | null;

  private _disposed = false;
  private _resident = false;
  private _contextGenBuilt = 0;

  private _retainedBasePayload: XcfIndexedPayload | null = null;
  private _retainedTilePayloads = new Map<number, XcfIndexedPayload>();

  _layerUbo: WebGLBuffer | null = null;
  readonly _layerMaskWords = new Uint32Array(LAYER_UBO_WORDS);

  baseSlot: TileGpuSlot | null = null;
  readonly tileSlots = new Map<number, TileGpuSlot>();

  _textVao: WebGLVertexArrayObject | null = null;
  _textVbo: WebGLBuffer | null = null;
  _textVboByteCapacity = 0;

  _clipVao: WebGLVertexArrayObject | null = null;
  _clipVbo: WebGLBuffer | null = null;
  _clipVertCount = 0;

  _imageQuadVao: WebGLVertexArrayObject | null = null;
  _imageQuadVbo: WebGLBuffer | null = null;
  _placeholderLineVao: WebGLVertexArrayObject | null = null;
  _placeholderLineVbo: WebGLBuffer | null = null;

  _viewports: XcfViewportMeta[] = [];
  _viewportById = new Map<number, XcfViewportMeta>();
  images: XcfImageMeta[] = [];
  rasterBindings: Record<string, string> = {};
  readonly imageTextures = new Map<string, ImageTextureEntry>();

  _sceneGen = 0;
  _layerMaskGen = 0;
  pass2Batches: Pass2Batch[] = [];
  _pass2Dirty = false;
  pass2MergeCount = 0;
  reBucketCount = 0;
  _textCacheKey: string | null = null;
  _textCacheSlices = new Map<number, CachedTextBatchSlice>();

  private readonly _liveVaos = new Set<WebGLVertexArrayObject>();
  private readonly _liveBuffers = new Set<WebGLBuffer>();
  private readonly _liveTextures = new Set<WebGLTexture>();
  private readonly _bufferBytes = new Map<WebGLBuffer, number>();
  private _trackedTextureBytes = 0;
  private readonly _knownRasterBytesByHash = new Map<string, number>();
  private _trackedBufferBytes = 0;

  constructor(
    sceneKey: string,
    ctx: SharedGpuContext,
    onBytesChanged?: (sceneKey: string) => void,
  ) {
    this.sceneKey = sceneKey;
    this._ctx = ctx;
    this._onBytesChanged = onBytesChanged ?? null;
    this._layerMaskWords.fill(0xffffffff);
    this._allocateCoreHandles();
  }

  private _allocBuffer(): WebGLBuffer {
    const b = this._ctx.gl.createBuffer();
    if (!b) throw new Error('Failed to create WebGLBuffer');
    this._liveBuffers.add(b);
    return b;
  }

  private _allocVao(): WebGLVertexArrayObject {
    const v = this._ctx.gl.createVertexArray();
    if (!v) throw new Error('Failed to create WebGLVertexArrayObject');
    this._liveVaos.add(v);
    return v;
  }

  private _freeBuffer(buf: WebGLBuffer | null): void {
    if (!buf) return;
    const prev = this._bufferBytes.get(buf) ?? 0;
    if (prev > 0) {
      this._trackedBufferBytes = Math.max(0, this._trackedBufferBytes - prev);
      this._bufferBytes.delete(buf);
    }
    if (this._liveBuffers.delete(buf)) {
      this._ctx.gl.deleteBuffer(buf);
    }
  }

  private _freeVao(vao: WebGLVertexArrayObject | null): void {
    if (!vao) return;
    if (this._liveVaos.delete(vao)) {
      this._ctx.gl.deleteVertexArray(vao);
    }
  }

  _recordBufferBytes(buf: WebGLBuffer, byteLength: number): void {
    const safe = Math.max(0, Math.floor(byteLength));
    const prev = this._bufferBytes.get(buf) ?? 0;
    if (safe === prev) return;
    this._trackedBufferBytes = Math.max(0, this._trackedBufferBytes - prev + safe);
    if (safe === 0) {
      this._bufferBytes.delete(buf);
    } else {
      this._bufferBytes.set(buf, safe);
    }
  }

  _uploadBufferData(
    target: number,
    buf: WebGLBuffer,
    data: ArrayBufferView | number,
    usage: number,
  ): void {
    const gl = this._ctx.gl;
    gl.bindBuffer(target, buf);
    if (typeof data === 'number') {
      gl.bufferData(target, data, usage);
      this._recordBufferBytes(buf, data);
    } else {
      gl.bufferData(target, data, usage);
      this._recordBufferBytes(buf, data.byteLength);
    }
  }

  private _allocateSlot(slotId: number, hairlineCutoff: number): TileGpuSlot {
    const gl = this._ctx.gl;
    const opaqueTriVbo = this._allocBuffer();
    const opaqueTriVao = this._allocVao();
    configureFlatVao(gl, opaqueTriVao, opaqueTriVbo);

    const transTriVbo = this._allocBuffer();
    const transTriVao = this._allocVao();
    configureTriVao(gl, transTriVao, transTriVbo);

    const opaqueHairlineVbo = this._allocBuffer();
    const opaqueHairlineVao = this._allocVao();
    configureFlatVao(gl, opaqueHairlineVao, opaqueHairlineVbo);

    const opaqueDotVbo = this._allocBuffer();
    const opaqueDotVao = this._allocVao();
    configureFlatVao(gl, opaqueDotVao, opaqueDotVbo);

    const opaqueLineVbo = this._allocBuffer();
    const opaqueLineVao = this._allocVao();
    configureLineVao(gl, opaqueLineVao, opaqueLineVbo);

    const transLineVbo = this._allocBuffer();
    const transLineVao = this._allocVao();
    configureLineVao(gl, transLineVao, transLineVbo);

    return {
      slotId,
      opaqueTriVao,
      opaqueTriVbo,
      opaqueTriRanges: new Map(),
      transTriVao,
      transTriVbo,
      transTriMeta: [],
      opaqueHairlineVao,
      opaqueHairlineVbo,
      opaqueHairlineRanges: new Map(),
      opaqueDotVao,
      opaqueDotVbo,
      opaqueDotRanges: new Map(),
      opaqueLineVao,
      opaqueLineVbo,
      opaqueLineRanges: new Map(),
      transLineVao,
      transLineVbo,
      transLineMeta: [],
      textRuns: [],
      retainedLinBuf: null,
      retainedLinSlices: [],
      opaqueLineLwtHist: new Uint32Array(256),
      currentHairlineCutoff: hairlineCutoff,
      bufferBytes: new Map(),
    };
  }

  private _freeSlot(slot: TileGpuSlot): void {
    this._freeVao(slot.opaqueTriVao);
    this._freeBuffer(slot.opaqueTriVbo);
    this._freeVao(slot.transTriVao);
    this._freeBuffer(slot.transTriVbo);
    this._freeVao(slot.opaqueHairlineVao);
    this._freeBuffer(slot.opaqueHairlineVbo);
    this._freeVao(slot.opaqueDotVao);
    this._freeBuffer(slot.opaqueDotVbo);
    this._freeVao(slot.opaqueLineVao);
    this._freeBuffer(slot.opaqueLineVbo);
    this._freeVao(slot.transLineVao);
    this._freeBuffer(slot.transLineVbo);
  }

  private _allocateCoreHandles(): void {
    const gl = this._ctx.gl;
    this._contextGenBuilt = this._ctx.getContextGeneration();

    this._layerUbo = this._allocBuffer();
    this._uploadBufferData(gl.UNIFORM_BUFFER, this._layerUbo, this._layerMaskWords, gl.DYNAMIC_DRAW);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, this._layerUbo);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    this.baseSlot = this._allocateSlot(-1, HAIRLINE_LWT_MAX_01MM);

    this._textVbo = this._allocBuffer();
    this._textVao = this._allocVao();
    configureTextVao(gl, this._textVao, this._textVbo);
    this._textVboByteCapacity = 0;

    this._clipVbo = this._allocBuffer();
    this._clipVao = this._allocVao();
    gl.bindVertexArray(this._clipVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this._clipVbo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    this._imageQuadVbo = this._allocBuffer();
    this._imageQuadVao = this._allocVao();
    configureImageQuadVao(gl, this._imageQuadVao, this._imageQuadVbo);

    this._placeholderLineVbo = this._allocBuffer();
    this._placeholderLineVao = this._allocVao();
    configureFlatVao(gl, this._placeholderLineVao, this._placeholderLineVbo);

    this._resident = true;
  }

  getAllocatedResourceCount(): number {
    return this._liveVaos.size + this._liveBuffers.size + this._liveTextures.size;
  }

  getTrackedGpuBytes(): number {
    return this._trackedBufferBytes + this._trackedTextureBytes;
  }

  /** Returns live GPU bytes when resident, or a conservative retained-payload + raster estimate when LRU-evicted. */
  getEstimatedGpuBytes(): number {
    if (this._resident && !this._disposed) {
      return this.getTrackedGpuBytes();
    }
    let rasterBytes = 0;
    const seenHashes = new Set<string>();
    for (const img of this.images) {
      const effHash = resolveEffectiveImageHash(img, this.rasterBindings);
      if (effHash && !seenHashes.has(effHash)) {
        seenHashes.add(effHash);
        rasterBytes += this._knownRasterBytesByHash.get(effHash) ?? 0;
      }
    }
    let estimated = LAYER_UBO_BYTE_LENGTH + rasterBytes;
    if (this._retainedBasePayload) {
      estimated += Math.max(64 * 1024, Math.ceil(this._retainedBasePayload.buffer.byteLength * 1.5));
    }
    for (const tile of this._retainedTilePayloads.values()) {
      estimated += Math.max(16 * 1024, Math.ceil(tile.buffer.byteLength * 1.5));
    }
    return estimated;
  }

  getSceneGen(): number {
    return this._sceneGen;
  }

  _getCoverageCacheGen(): string {
    return `${this._sceneGen}:${this._layerMaskGen}`;
  }

  isGpuResident(): boolean {
    return this._resident && !this._disposed;
  }

  getContextGenerationBuilt(): number {
    return this._contextGenBuilt;
  }

  _getRetainedBasePayload(): XcfIndexedPayload | null {
    return this._retainedBasePayload;
  }

  getMountedTileIds(): number[] {
    return Array.from(this.tileSlots.keys());
  }

  hasTextContent(): boolean {
    if (this.baseSlot && this.baseSlot.textRuns.length > 0) return true;
    for (const slot of this.tileSlots.values()) {
      if (slot.textRuns.length > 0) return true;
    }
    return this.images.some(
      (img) => resolveEffectiveImageHash(img, this.rasterBindings).length === 0 && img.name.length > 0,
    );
  }

  setLayerVisibility(layerId: number, visible: boolean): void {
    if (this._disposed) return;
    const id = layerId & 0xffff;
    const wordIdx = id >>> 5;
    const bitMask = (1 << (id & 31)) >>> 0;
    const prev = this._layerMaskWords[wordIdx] ?? 0;
    const next = visible ? (prev | bitMask) >>> 0 : (prev & ~bitMask) >>> 0;
    if (next === prev) return;
    this._layerMaskWords[wordIdx] = next;
    this._layerMaskGen += 1;

    if (this._resident && this._layerUbo) {
      const gl = this._ctx.gl;
      gl.bindBuffer(gl.UNIFORM_BUFFER, this._layerUbo);
      gl.bufferSubData(
        gl.UNIFORM_BUFFER,
        wordIdx * 4,
        this._layerMaskWords.subarray(wordIdx, wordIdx + 1),
      );
      gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    }
  }

  setAllLayersVisibility(visible: boolean): void {
    if (this._disposed) return;
    this._layerMaskWords.fill(visible ? 0xffffffff : 0x00000000);
    this._layerMaskGen += 1;
    if (this._resident && this._layerUbo) {
      const gl = this._ctx.gl;
      gl.bindBuffer(gl.UNIFORM_BUFFER, this._layerUbo);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this._layerMaskWords);
      gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    }
  }

  getLayerVisibleBitset(): Uint32Array {
    return this._layerMaskWords;
  }

  setLayerVisibleBitset(words: Uint32Array): void {
    if (this._disposed) return;
    const len = Math.min(this._layerMaskWords.length, words.length);
    for (let i = 0; i < len; i += 1) {
      this._layerMaskWords[i] = words[i]!;
    }
    this._layerMaskGen += 1;
    if (this._resident && this._layerUbo) {
      const gl = this._ctx.gl;
      gl.bindBuffer(gl.UNIFORM_BUFFER, this._layerUbo);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this._layerMaskWords);
      gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    }
  }

  private _packOpaqueLinesIntoSlot(
    slot: TileGpuSlot,
    buf: ArrayBuffer,
    linSlices: readonly XcfChunkSlice[],
    hairlineCutoff: number,
    collectTransAndHist: boolean,
  ): Array<{ byteOff: number; drawOrder: number; viewportId: number }> {
    const gl = this._ctx.gl;
    const dv = new DataView(buf);
    const srcU32 = (buf.byteLength & 3) === 0 ? new Uint32Array(buf) : null;
    const hairCounts = new Uint32Array(256);
    const heavyCounts = new Uint32Array(256);
    const dotCounts = new Uint32Array(256);
    const transLines: Array<{ byteOff: number; drawOrder: number; viewportId: number }> = [];
    let totalHair = 0;
    let totalHeavy = 0;
    let totalDot = 0;

    if (collectTransAndHist) {
      slot.opaqueLineLwtHist.fill(0);
    }

    for (const s of linSlices) {
      const count = Math.floor(s.byteLength / XCF_LIN0_RECORD_BYTES);
      if (srcU32 && (s.byteOffset & 3) === 0) {
        let base = s.byteOffset >>> 2;
        for (let i = 0; i < count; i += 1, base += LIN0_U32S) {
          const rgbaWord = srcU32[base + 4]!;
          const alpha = (rgbaWord >>> 24) & 0xff;
          const metaWord = srcU32[base + 5]!;
          const viewportId = (metaWord >>> 16) & 0xff;
          const orderAndFlags = srcU32[base + 6]!;
          if (alpha < 255) {
            if (collectTransAndHist) {
              transLines.push({
                byteOff: base << 2,
                drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
                viewportId,
              });
            }
          } else {
            const p0x = srcU32[base]!;
            const p0y = srcU32[base + 1]!;
            const p1x = srcU32[base + 2]!;
            const p1y = srcU32[base + 3]!;
            const isZeroLen =
              (p0x === p1x || ((p0x | p1x) & 0x7fffffff) === 0) &&
              (p0y === p1y || ((p0y | p1y) & 0x7fffffff) === 0);
            const lwt01mm = (metaWord >>> 24) & 0xff;
            const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
            if ((flags & LINE_FLAG_DOT_POINT) !== 0 || isZeroLen) {
              dotCounts[viewportId] = (dotCounts[viewportId] ?? 0) + 1;
              totalDot += 1;
            } else if ((flags & LINE_FLAG_GLYPH_STROKE) !== 0) {
              hairCounts[viewportId] = (hairCounts[viewportId] ?? 0) + 1;
              totalHair += 1;
            } else {
              if (collectTransAndHist) {
                slot.opaqueLineLwtHist[lwt01mm] = (slot.opaqueLineLwtHist[lwt01mm] ?? 0) + 1;
              }
              if (lwt01mm <= hairlineCutoff) {
                hairCounts[viewportId] = (hairCounts[viewportId] ?? 0) + 1;
                totalHair += 1;
              } else {
                heavyCounts[viewportId] = (heavyCounts[viewportId] ?? 0) + 1;
                totalHeavy += 1;
              }
            }
          }
        }
      } else {
        for (let i = 0; i < count; i += 1) {
          const o = s.byteOffset + i * XCF_LIN0_RECORD_BYTES;
          const alpha = dv.getUint8(o + 19);
          const viewportId = dv.getUint8(o + 22);
          const lwt01mm = dv.getUint8(o + 23);
          const orderAndFlags = dv.getUint32(o + 24, true);
          if (alpha < 255) {
            if (collectTransAndHist) {
              transLines.push({
                byteOff: o,
                drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
                viewportId,
              });
            }
          } else {
            const p0x = dv.getUint32(o, true);
            const p0y = dv.getUint32(o + 4, true);
            const p1x = dv.getUint32(o + 8, true);
            const p1y = dv.getUint32(o + 12, true);
            const isZeroLen =
              (p0x === p1x || ((p0x | p1x) & 0x7fffffff) === 0) &&
              (p0y === p1y || ((p0y | p1y) & 0x7fffffff) === 0);
            const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
            if ((flags & LINE_FLAG_DOT_POINT) !== 0 || isZeroLen) {
              dotCounts[viewportId] = (dotCounts[viewportId] ?? 0) + 1;
              totalDot += 1;
            } else if ((flags & LINE_FLAG_GLYPH_STROKE) !== 0) {
              hairCounts[viewportId] = (hairCounts[viewportId] ?? 0) + 1;
              totalHair += 1;
            } else {
              if (collectTransAndHist) {
                slot.opaqueLineLwtHist[lwt01mm] = (slot.opaqueLineLwtHist[lwt01mm] ?? 0) + 1;
              }
              if (lwt01mm <= hairlineCutoff) {
                hairCounts[viewportId] = (hairCounts[viewportId] ?? 0) + 1;
                totalHair += 1;
              } else {
                heavyCounts[viewportId] = (heavyCounts[viewportId] ?? 0) + 1;
                totalHeavy += 1;
              }
            }
          }
        }
      }
    }

    slot.opaqueHairlineRanges.clear();
    slot.opaqueLineRanges.clear();
    slot.opaqueDotRanges.clear();

    const hairWrite = new Uint32Array(256);
    const heavyWrite = new Uint32Array(256);
    const dotWrite = new Uint32Array(256);
    let hairCursor = 0;
    let heavyCursor = 0;
    let dotCursor = 0;
    for (let vp = 0; vp < 256; vp += 1) {
      const hc = hairCounts[vp]!;
      if (hc > 0) {
        slot.opaqueHairlineRanges.set(vp, { start: hairCursor, count: hc });
        hairWrite[vp] = hairCursor * (FLAT_VERTEX_U32S * 2);
        hairCursor += hc;
      }
      const lc = heavyCounts[vp]!;
      if (lc > 0) {
        slot.opaqueLineRanges.set(vp, { start: heavyCursor, count: lc });
        heavyWrite[vp] = heavyCursor * LIN0_U32S;
        heavyCursor += lc;
      }
      const dc = dotCounts[vp]!;
      if (dc > 0) {
        slot.opaqueDotRanges.set(vp, { start: dotCursor, count: dc });
        dotWrite[vp] = dotCursor * FLAT_VERTEX_U32S;
        dotCursor += dc;
      }
    }

    const packedHair = totalHair > 0 ? new Uint32Array(totalHair * FLAT_VERTEX_U32S * 2) : null;
    const packedHeavy = totalHeavy > 0 ? new Uint32Array(totalHeavy * LIN0_U32S) : null;
    const packedDot = totalDot > 0 ? new Uint32Array(totalDot * FLAT_VERTEX_U32S) : null;

    if (packedHair || packedHeavy || packedDot) {
      for (const s of linSlices) {
        const count = Math.floor(s.byteLength / XCF_LIN0_RECORD_BYTES);
        if (srcU32 && (s.byteOffset & 3) === 0) {
          let base = s.byteOffset >>> 2;
          for (let i = 0; i < count; i += 1, base += LIN0_U32S) {
            const rgbaWord = srcU32[base + 4]!;
            if (((rgbaWord >>> 24) & 0xff) < 255) continue;
            const metaWord = srcU32[base + 5]!;
            const viewportId = (metaWord >>> 16) & 0xff;
            const lwt01mm = (metaWord >>> 24) & 0xff;
            const orderAndFlags = srcU32[base + 6]!;
            const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;

            const p0x = srcU32[base]!;
            const p0y = srcU32[base + 1]!;
            const p1x = srcU32[base + 2]!;
            const p1y = srcU32[base + 3]!;
            const isZeroLen =
              (p0x === p1x || ((p0x | p1x) & 0x7fffffff) === 0) &&
              (p0y === p1y || ((p0y | p1y) & 0x7fffffff) === 0);

            if ((flags & LINE_FLAG_DOT_POINT) !== 0 || isZeroLen) {
              const w = dotWrite[viewportId]!;
              packedDot![w] = p0x;
              packedDot![w + 1] = p0y;
              packedDot![w + 2] = rgbaWord;
              packedDot![w + 3] = metaWord;
              packedDot![w + 4] = orderAndFlags;
              dotWrite[viewportId] = w + FLAT_VERTEX_U32S;
            } else if ((flags & LINE_FLAG_GLYPH_STROKE) !== 0 || lwt01mm <= hairlineCutoff) {
              const w = hairWrite[viewportId]!;
              packedHair![w] = p0x;
              packedHair![w + 1] = p0y;
              packedHair![w + 2] = rgbaWord;
              packedHair![w + 3] = metaWord;
              packedHair![w + 4] = orderAndFlags;
              packedHair![w + 5] = p1x;
              packedHair![w + 6] = p1y;
              packedHair![w + 7] = rgbaWord;
              packedHair![w + 8] = metaWord;
              packedHair![w + 9] = orderAndFlags;
              hairWrite[viewportId] = w + FLAT_VERTEX_U32S * 2;
            } else {
              const w = heavyWrite[viewportId]!;
              packedHeavy![w] = p0x;
              packedHeavy![w + 1] = p0y;
              packedHeavy![w + 2] = p1x;
              packedHeavy![w + 3] = p1y;
              packedHeavy![w + 4] = rgbaWord;
              packedHeavy![w + 5] = metaWord;
              packedHeavy![w + 6] = orderAndFlags;
              packedHeavy![w + 7] = srcU32[base + 7]!;
              heavyWrite[viewportId] = w + LIN0_U32S;
            }
          }
        } else {
          for (let i = 0; i < count; i += 1) {
            const o = s.byteOffset + i * XCF_LIN0_RECORD_BYTES;
            const rgbaWord = dv.getUint32(o + 16, true);
            if (((rgbaWord >>> 24) & 0xff) < 255) continue;
            const metaWord = dv.getUint32(o + 20, true);
            const viewportId = (metaWord >>> 16) & 0xff;
            const lwt01mm = (metaWord >>> 24) & 0xff;
            const orderAndFlags = dv.getUint32(o + 24, true);
            const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
            const p0x = dv.getUint32(o, true);
            const p0y = dv.getUint32(o + 4, true);
            const p1x = dv.getUint32(o + 8, true);
            const p1y = dv.getUint32(o + 12, true);
            const isZeroLen =
              (p0x === p1x || ((p0x | p1x) & 0x7fffffff) === 0) &&
              (p0y === p1y || ((p0y | p1y) & 0x7fffffff) === 0);

            if ((flags & LINE_FLAG_DOT_POINT) !== 0 || isZeroLen) {
              const w = dotWrite[viewportId]!;
              packedDot![w] = p0x;
              packedDot![w + 1] = p0y;
              packedDot![w + 2] = rgbaWord;
              packedDot![w + 3] = metaWord;
              packedDot![w + 4] = orderAndFlags;
              dotWrite[viewportId] = w + FLAT_VERTEX_U32S;
            } else if ((flags & LINE_FLAG_GLYPH_STROKE) !== 0 || lwt01mm <= hairlineCutoff) {
              const w = hairWrite[viewportId]!;
              packedHair![w] = p0x;
              packedHair![w + 1] = p0y;
              packedHair![w + 2] = rgbaWord;
              packedHair![w + 3] = metaWord;
              packedHair![w + 4] = orderAndFlags;
              packedHair![w + 5] = p1x;
              packedHair![w + 6] = p1y;
              packedHair![w + 7] = rgbaWord;
              packedHair![w + 8] = metaWord;
              packedHair![w + 9] = orderAndFlags;
              hairWrite[viewportId] = w + FLAT_VERTEX_U32S * 2;
            } else {
              const w = heavyWrite[viewportId]!;
              packedHeavy![w] = p0x;
              packedHeavy![w + 1] = p0y;
              packedHeavy![w + 2] = p1x;
              packedHeavy![w + 3] = p1y;
              packedHeavy![w + 4] = rgbaWord;
              packedHeavy![w + 5] = metaWord;
              packedHeavy![w + 6] = orderAndFlags;
              packedHeavy![w + 7] = dv.getUint32(o + 28, true);
              heavyWrite[viewportId] = w + LIN0_U32S;
            }
          }
        }
      }
    }

    this._uploadBufferData(
      gl.ARRAY_BUFFER,
      slot.opaqueHairlineVbo,
      packedHair ?? 0,
      gl.STATIC_DRAW,
    );
    this._uploadBufferData(
      gl.ARRAY_BUFFER,
      slot.opaqueLineVbo,
      packedHeavy ?? 0,
      gl.STATIC_DRAW,
    );
    this._uploadBufferData(
      gl.ARRAY_BUFFER,
      slot.opaqueDotVbo,
      packedDot ?? 0,
      gl.STATIC_DRAW,
    );

    slot.currentHairlineCutoff = hairlineCutoff;
    slot.retainedLinBuf = buf;
    slot.retainedLinSlices = linSlices;
    return transLines;
  }

  private _populateSlot(slot: TileGpuSlot, indexed: XcfIndexedPayload, hairlineCutoff: number): void {
    const gl = this._ctx.gl;
    const buf = indexed.buffer;
    const dv = new DataView(buf);
    const fullBytes = new Uint8Array(buf);
    const srcU32 = (buf.byteLength & 3) === 0 ? new Uint32Array(buf) : null;

    // 1. LIN0
    const linSlices = getAllSlices(indexed, 'LIN0');
    const transLines = this._packOpaqueLinesIntoSlot(slot, buf, linSlices, hairlineCutoff, true);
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
      slot.transLineMeta = transLines.map((t) => ({
        _drawOrder: t.drawOrder,
        _viewportId: t.viewportId,
      }));
      this._uploadBufferData(gl.ARRAY_BUFFER, slot.transLineVbo, packedTrans, gl.STATIC_DRAW);
    } else {
      slot.transLineMeta = [];
      this._uploadBufferData(gl.ARRAY_BUFFER, slot.transLineVbo, 0, gl.STATIC_DRAW);
    }

    // 2. TRI0
    const triSlices = getAllSlices(indexed, 'TRI0');
    const triCounts = new Uint32Array(256);
    const transTris: Array<{ byteOff: number; drawOrder: number; viewportId: number }> = [];
    let totalOpaqueTris = 0;

    for (const s of triSlices) {
      const count = Math.floor(s.byteLength / XCF_TRI0_RECORD_BYTES);
      if (srcU32 && (s.byteOffset & 3) === 0) {
        let base = s.byteOffset >>> 2;
        for (let i = 0; i < count; i += 1, base += TRI0_U32S) {
          const rgbaWord = srcU32[base + 6]!;
          const alpha = (rgbaWord >>> 24) & 0xff;
          const metaWord = srcU32[base + 7]!;
          const viewportId = (metaWord >>> 16) & 0xff;
          const orderAndFlags = srcU32[base + 8]!;
          const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
          const isWipeout = (flags & TRI_FLAG_WIPEOUT_MASK) !== 0;
          const isTranslucent = !isWipeout && ((flags & TRI_FLAG_TRANSLUCENT) !== 0 || alpha < 255);
          if (isTranslucent) {
            transTris.push({
              byteOff: base << 2,
              drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
              viewportId,
            });
          } else {
            triCounts[viewportId] = (triCounts[viewportId] ?? 0) + 1;
            totalOpaqueTris += 1;
          }
        }
      } else {
        for (let i = 0; i < count; i += 1) {
          const o = s.byteOffset + i * XCF_TRI0_RECORD_BYTES;
          const alpha = dv.getUint8(o + 27);
          const viewportId = dv.getUint8(o + 30);
          const orderAndFlags = dv.getUint32(o + 32, true);
          const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
          const isWipeout = (flags & TRI_FLAG_WIPEOUT_MASK) !== 0;
          const isTranslucent = !isWipeout && ((flags & TRI_FLAG_TRANSLUCENT) !== 0 || alpha < 255);
          if (isTranslucent) {
            transTris.push({
              byteOff: o,
              drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
              viewportId,
            });
          } else {
            triCounts[viewportId] = (triCounts[viewportId] ?? 0) + 1;
            totalOpaqueTris += 1;
          }
        }
      }
    }

    slot.opaqueTriRanges.clear();
    const triWrite = new Uint32Array(256);
    let triCursor = 0;
    for (let vp = 0; vp < 256; vp += 1) {
      const tc = triCounts[vp]!;
      if (tc > 0) {
        slot.opaqueTriRanges.set(vp, { start: triCursor, count: tc });
        triWrite[vp] = triCursor * (FLAT_VERTEX_U32S * 3);
        triCursor += tc;
      }
    }

    if (totalOpaqueTris > 0) {
      const packedTris = new Uint32Array(totalOpaqueTris * FLAT_VERTEX_U32S * 3);
      for (const s of triSlices) {
        const count = Math.floor(s.byteLength / XCF_TRI0_RECORD_BYTES);
        if (srcU32 && (s.byteOffset & 3) === 0) {
          let base = s.byteOffset >>> 2;
          for (let i = 0; i < count; i += 1, base += TRI0_U32S) {
            const rgbaWord = srcU32[base + 6]!;
            const alpha = (rgbaWord >>> 24) & 0xff;
            const metaWord = srcU32[base + 7]!;
            const viewportId = (metaWord >>> 16) & 0xff;
            const orderAndFlags = srcU32[base + 8]!;
            const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
            const isWipeout = (flags & TRI_FLAG_WIPEOUT_MASK) !== 0;
            if (!isWipeout && ((flags & TRI_FLAG_TRANSLUCENT) !== 0 || alpha < 255)) continue;

            const w = triWrite[viewportId]!;
            packedTris[w] = srcU32[base]!;
            packedTris[w + 1] = srcU32[base + 1]!;
            packedTris[w + 2] = rgbaWord;
            packedTris[w + 3] = metaWord;
            packedTris[w + 4] = orderAndFlags;

            packedTris[w + 5] = srcU32[base + 2]!;
            packedTris[w + 6] = srcU32[base + 3]!;
            packedTris[w + 7] = rgbaWord;
            packedTris[w + 8] = metaWord;
            packedTris[w + 9] = orderAndFlags;

            packedTris[w + 10] = srcU32[base + 4]!;
            packedTris[w + 11] = srcU32[base + 5]!;
            packedTris[w + 12] = rgbaWord;
            packedTris[w + 13] = metaWord;
            packedTris[w + 14] = orderAndFlags;
            triWrite[viewportId] = w + FLAT_VERTEX_U32S * 3;
          }
        } else {
          for (let i = 0; i < count; i += 1) {
            const o = s.byteOffset + i * XCF_TRI0_RECORD_BYTES;
            const rgbaWord = dv.getUint32(o + 24, true);
            const alpha = (rgbaWord >>> 24) & 0xff;
            const metaWord = dv.getUint32(o + 28, true);
            const viewportId = (metaWord >>> 16) & 0xff;
            const orderAndFlags = dv.getUint32(o + 32, true);
            const flags = (orderAndFlags >>> XCF_ORDER_FLAGS_SHIFT) & 0xff;
            const isWipeout = (flags & TRI_FLAG_WIPEOUT_MASK) !== 0;
            if (!isWipeout && ((flags & TRI_FLAG_TRANSLUCENT) !== 0 || alpha < 255)) continue;

            const w = triWrite[viewportId]!;
            packedTris[w] = dv.getUint32(o, true);
            packedTris[w + 1] = dv.getUint32(o + 4, true);
            packedTris[w + 2] = rgbaWord;
            packedTris[w + 3] = metaWord;
            packedTris[w + 4] = orderAndFlags;

            packedTris[w + 5] = dv.getUint32(o + 8, true);
            packedTris[w + 6] = dv.getUint32(o + 12, true);
            packedTris[w + 7] = rgbaWord;
            packedTris[w + 8] = metaWord;
            packedTris[w + 9] = orderAndFlags;

            packedTris[w + 10] = dv.getUint32(o + 16, true);
            packedTris[w + 11] = dv.getUint32(o + 20, true);
            packedTris[w + 12] = rgbaWord;
            packedTris[w + 13] = metaWord;
            packedTris[w + 14] = orderAndFlags;
            triWrite[viewportId] = w + FLAT_VERTEX_U32S * 3;
          }
        }
      }
      this._uploadBufferData(gl.ARRAY_BUFFER, slot.opaqueTriVbo, packedTris, gl.STATIC_DRAW);
    } else {
      this._uploadBufferData(gl.ARRAY_BUFFER, slot.opaqueTriVbo, 0, gl.STATIC_DRAW);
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
      slot.transTriMeta = transTris.map((t) => ({
        _drawOrder: t.drawOrder,
        _viewportId: t.viewportId,
      }));
      this._uploadBufferData(gl.ARRAY_BUFFER, slot.transTriVbo, packedTrans, gl.STATIC_DRAW);
    } else {
      slot.transTriMeta = [];
      this._uploadBufferData(gl.ARRAY_BUFFER, slot.transTriVbo, 0, gl.STATIC_DRAW);
    }

    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    // 3. TXT0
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
        const decorFlags = dv.getUint8(o + 31);
        const orderAndFlags = dv.getUint32(o + 32, true);
        const textOff = dv.getUint32(o + 36, true);
        const textLen = dv.getUint32(o + 40, true);
        const fontOff = dv.getUint32(o + 44, true);
        const fontLen = dv.getUint32(o + 48, true);
        const text =
          textLen > 0 && textOff + textLen <= strPool.byteLength
            ? utf8Decoder.decode(strPool.subarray(textOff, textOff + textLen))
            : '';
        if (text.length === 0) continue;
        const fontFamily =
          fontLen > 0 && fontOff + fontLen <= strPool.byteLength
            ? utf8Decoder.decode(strPool.subarray(fontOff, fontOff + fontLen)).trim()
            : '';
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
          decorFlags: decorFlags,
          orderAndFlags: orderAndFlags,
          drawOrder: orderAndFlags & XCF_DRAW_ORDER_MASK,
          text: text,
          fontFamily: fontFamily,
        });
      }
    }
    textRuns.sort((a, b) => a.drawOrder - b.drawOrder);
    slot.textRuns = textRuns;
  }

  uploadBaseScene(
    indexed: XcfIndexedPayload,
    hairlineCutoff = HAIRLINE_LWT_MAX_01MM,
    preserveRasterBindings = false,
  ): void {
    if (this._disposed) {
      throw new Error('SceneGpuResident has been disposed');
    }
    if (!this._resident) {
      this._allocateCoreHandles();
    }

    const gl = this._ctx.gl;
    const buf = indexed.buffer;
    const fullBytes = new Uint8Array(buf);

    // Clear previously mounted tiles when replacing base scene.
    for (const slot of this.tileSlots.values()) {
      this._freeSlot(slot);
    }
    this.tileSlots.clear();
    this._retainedTilePayloads.clear();
    this._retainedBasePayload = indexed;

    if (!preserveRasterBindings) {
      this.rasterBindings = {};
      for (const entry of this.imageTextures.values()) {
        if (this._liveTextures.delete(entry._texture)) {
          gl.deleteTexture(entry._texture);
        }
      }
      this.imageTextures.clear();
      this._trackedTextureBytes = 0;
      this._knownRasterBytesByHash.clear();
    }

    this._sceneGen += 1;
    this._textCacheKey = null;
    this._textCacheSlices.clear();

    // 1. Initialize Layer UBO bits from LYR0 table.
    this._layerMaskWords.fill(0xffffffff);
    for (const lyr of indexed.layers) {
      const id = lyr.layerId & 0xffff;
      const wordIdx = id >>> 5;
      const bitMask = (1 << (id & 31)) >>> 0;
      const isVisible = lyr.visible && !lyr.frozen;
      const cur = this._layerMaskWords[wordIdx] ?? 0;
      this._layerMaskWords[wordIdx] = isVisible ? (cur | bitMask) >>> 0 : (cur & ~bitMask) >>> 0;
    }
    if (this._layerUbo) {
      gl.bindBuffer(gl.UNIFORM_BUFFER, this._layerUbo);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this._layerMaskWords);
      gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    }

    // 2. Coalesce all VPC0 chunks and upload clip vertices.
    const vpcSlices = getAllSlices(indexed, 'VPC0');
    let totalVpcBytes = 0;
    for (const s of vpcSlices) totalVpcBytes += s.byteLength;
    if (this._clipVbo) {
      if (totalVpcBytes > 0) {
        this._clipVertCount = Math.floor(totalVpcBytes / 8);
        if (vpcSlices.length === 1) {
          const s = vpcSlices[0]!;
          this._uploadBufferData(
            gl.ARRAY_BUFFER,
            this._clipVbo,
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
          this._uploadBufferData(gl.ARRAY_BUFFER, this._clipVbo, merged, gl.STATIC_DRAW);
        }
      } else {
        this._clipVertCount = 0;
        this._uploadBufferData(gl.ARRAY_BUFFER, this._clipVbo, 0, gl.STATIC_DRAW);
      }
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
    }

    // 3. Populate base slot primitives (LIN0 / TRI0 / TXT0)
    if (this.baseSlot) {
      this._populateSlot(this.baseSlot, indexed, hairlineCutoff);
    }

    // 4. Store viewports & IMG0 records
    this._viewports = indexed.viewports.slice();
    this._viewportById.clear();
    for (const vp of this._viewports) {
      this._viewportById.set(vp.viewportId, vp);
    }
    this.images = indexed.images ? indexed.images.slice() : [];

    // 5. Rebuild Pass-2 merged batch table immediately (once, not per-rAF).
    this.rebuildPass2Batches();
    this._onBytesChanged?.(this.sceneKey);
  }

  mountTile(tileId: number, indexedTile: XcfIndexedPayload, hairlineCutoff = HAIRLINE_LWT_MAX_01MM): void {
    if (this._disposed) return;
    this._retainedTilePayloads.set(tileId, indexedTile);
    if (!this._resident) return;

    const existing = this.tileSlots.get(tileId);
    if (existing) {
      this._freeSlot(existing);
      this.tileSlots.delete(tileId);
    }
    const slot = this._allocateSlot(tileId, hairlineCutoff);
    this._populateSlot(slot, indexedTile, hairlineCutoff);
    this.tileSlots.set(tileId, slot);

    this._sceneGen += 1;
    this._textCacheKey = null;
    this._textCacheSlices.clear();
    this.rebuildPass2Batches();
    this._onBytesChanged?.(this.sceneKey);
  }

  unmountTile(tileId: number): void {
    this._retainedTilePayloads.delete(tileId);
    const existing = this.tileSlots.get(tileId);
    if (!existing) return;
    this._freeSlot(existing);
    this.tileSlots.delete(tileId);
    this._sceneGen += 1;
    this._textCacheKey = null;
    this._textCacheSlices.clear();
    this.rebuildPass2Batches();
    this._onBytesChanged?.(this.sceneKey);
  }

  /**
   * Selectively re-buckets retained `LIN0` slices ONLY when `newCutoff` crosses at least one
   * populated non-glyph-stroke hairline tier! Returns `true` if any slot was re-bucketed.
   */
  _reBucketHairlinesIfNeeded(newCutoff: number): boolean {
    if (!this._resident || this._disposed) return false;
    let didRebucket = false;
    const allSlots: TileGpuSlot[] = [];
    if (this.baseSlot) allSlots.push(this.baseSlot);
    for (const s of this.tileSlots.values()) allSlots.push(s);

    for (const slot of allSlots) {
      const oldCutoff = slot.currentHairlineCutoff;
      if (oldCutoff === newCutoff || !slot.retainedLinBuf || slot.retainedLinSlices.length === 0) {
        slot.currentHairlineCutoff = newCutoff;
        continue;
      }
      const lo = Math.min(oldCutoff, newCutoff) + 1;
      const hi = Math.max(oldCutoff, newCutoff);
      let crossedPopulatedTier = false;
      for (let lwt = lo; lwt <= hi; lwt += 1) {
        if ((slot.opaqueLineLwtHist[lwt] ?? 0) > 0) {
          crossedPopulatedTier = true;
          break;
        }
      }
      if (!crossedPopulatedTier) {
        slot.currentHairlineCutoff = newCutoff;
        continue;
      }
      this._packOpaqueLinesIntoSlot(
        slot,
        slot.retainedLinBuf,
        slot.retainedLinSlices,
        newCutoff,
        false,
      );
      this._ctx.gl.bindBuffer(this._ctx.gl.ARRAY_BUFFER, null);
      this.reBucketCount += 1;
      didRebucket = true;
    }

    if (didRebucket) {
      this._onBytesChanged?.(this.sceneKey);
    }
    return didRebucket;
  }

  /** Uploads a decoded `ImageBitmap` / `HTMLImageElement` / pixel source into an `RGBA8` texture keyed by `assetHashHex`. */
  uploadImageTexture(
    assetHashHex: string,
    source:
      | ImageBitmap
      | HTMLImageElement
      | { width: number; height: number; data: Uint8Array | Uint8ClampedArray },
  ): void {
    if (this._disposed || !this._resident || !assetHashHex) return;
    const gl = this._ctx.gl;
    const prev = this.imageTextures.get(assetHashHex);
    if (prev) {
      this._trackedTextureBytes = Math.max(0, this._trackedTextureBytes - prev._byteLength);
      if (this._liveTextures.delete(prev._texture)) {
        gl.deleteTexture(prev._texture);
      }
      this.imageTextures.delete(assetHashHex);
    }

    const tex = gl.createTexture();
    if (!tex) return;
    this._liveTextures.add(tex);
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

    const isHtmlImage =
      typeof HTMLImageElement !== 'undefined' && source instanceof HTMLImageElement;
    const width = isHtmlImage ? source.naturalWidth || source.width : source.width;
    const height = isHtmlImage ? source.naturalHeight || source.height : source.height;
    if ('data' in source) {
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA8,
        width,
        height,
        0,
        gl.RGBA ?? 0x1908,
        gl.UNSIGNED_BYTE,
        source.data,
      );
    } else {
      if (isHtmlImage && gl.UNPACK_FLIP_Y_WEBGL !== undefined) {
        gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 1);
      }
      try {
        gl.texImage2D(
          gl.TEXTURE_2D,
          0,
          gl.RGBA8,
          gl.RGBA ?? 0x1908,
          gl.UNSIGNED_BYTE,
          source,
        );
      } finally {
        if (isHtmlImage && gl.UNPACK_FLIP_Y_WEBGL !== undefined) {
          gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
        }
      }
    }
    gl.bindTexture(gl.TEXTURE_2D, null);

    const byteLength = Math.max(0, width * height * 4);
    this._trackedTextureBytes += byteLength;
    this._knownRasterBytesByHash.set(assetHashHex, byteLength);
    this.imageTextures.set(assetHashHex, { _texture: tex, _width: width, _height: height, _byteLength: byteLength });
    this._sceneGen += 1;
    this._onBytesChanged?.(this.sceneKey);
  }

  /** Hot-updates `rasterBindings` (e.g. after Stage-2 companion image upload) without re-decoding XCF! */
  updateRasterBindings(newBindings: Readonly<Record<string, string>>): string[] {
    this.rasterBindings = { ...this.rasterBindings, ...newBindings };
    const newlyResolvedHashes: string[] = [];
    for (const img of this.images) {
      const eff = resolveEffectiveImageHash(img, this.rasterBindings);
      if (eff && !this.imageTextures.has(eff)) {
        newlyResolvedHashes.push(eff);
      }
    }
    this._sceneGen += 1;
    this.rebuildPass2Batches();
    return newlyResolvedHashes;
  }

  /**
   * Executes a strictly ascending global `draw_order` k-way merge across:
   * - base slot (`slotId = -1`) `transTris`, `transLines`, `textRuns`
   * - all mounted `TileGpuSlot`s (`slotId = tileId`) `transTris`, `transLines`, `textRuns`
   * - all translucent `IMG0` records (`alpha < 255 || (flags & IMG_FLAG_TRANSPARENT) !== 0`)
   * - missing-image filename hint labels
   *
   * Called ONLY on mount/unmount/binding change — NEVER per-rAF!
   */
  rebuildPass2Batches(): void {
    this.pass2Batches = buildGlobalPass2KWayMerge(
      this.baseSlot,
      this.tileSlots,
      this.images,
      this.rasterBindings,
    );
    this._pass2Dirty = false;
    this.pass2MergeCount += 1;
    this._textCacheKey = null;
    this._textCacheSlices.clear();
  }

  /** Releases all GPU VBOs/VAOs/textures while retaining CPU `XcfIndexedPayload` for `< 150 ms` restore. */
  evictGpuResources(): void {
    if (!this._resident || this._disposed) return;
    const gl = this._ctx.gl;

    if (this.baseSlot) {
      this._freeSlot(this.baseSlot);
      this.baseSlot = null;
    }
    for (const slot of this.tileSlots.values()) {
      this._freeSlot(slot);
    }
    this.tileSlots.clear();

    this._freeBuffer(this._layerUbo);
    this._layerUbo = null;
    this._freeVao(this._textVao);
    this._textVao = null;
    this._freeBuffer(this._textVbo);
    this._textVbo = null;
    this._textVboByteCapacity = 0;

    this._freeVao(this._clipVao);
    this._clipVao = null;
    this._freeBuffer(this._clipVbo);
    this._clipVbo = null;

    this._freeVao(this._imageQuadVao);
    this._imageQuadVao = null;
    this._freeBuffer(this._imageQuadVbo);
    this._imageQuadVbo = null;

    this._freeVao(this._placeholderLineVao);
    this._placeholderLineVao = null;
    this._freeBuffer(this._placeholderLineVbo);
    this._placeholderLineVbo = null;

    for (const entry of this.imageTextures.values()) {
      if (this._liveTextures.delete(entry._texture)) {
        gl.deleteTexture(entry._texture);
      }
    }
    this.imageTextures.clear();
    this._trackedTextureBytes = 0;
    this._trackedBufferBytes = 0;
    this._bufferBytes.clear();

    this._textCacheKey = null;
    this._textCacheSlices.clear();
    this._resident = false;
  }

  /** Marks all GL handles invalid after `webglcontextlost` without issuing `gl.delete*` calls. */
  _invalidateForContextLoss(): void {
    if (this._disposed) return;
    this._liveVaos.clear();
    this._liveBuffers.clear();
    this._liveTextures.clear();
    this._bufferBytes.clear();
    this.imageTextures.clear();
    this.tileSlots.clear();
    this.baseSlot = null;
    this._layerUbo = null;
    this._textVao = null;
    this._textVbo = null;
    this._clipVao = null;
    this._clipVbo = null;
    this._imageQuadVao = null;
    this._imageQuadVbo = null;
    this._placeholderLineVao = null;
    this._placeholderLineVbo = null;
    this._trackedBufferBytes = 0;
    this._trackedTextureBytes = 0;
    this._textCacheKey = null;
    this._textCacheSlices.clear();
    this._resident = false;
    this._sceneGen += 1;
  }

  /** Restores GPU handles and re-uploads retained `LOD0`/`Compact` payload (+ retained tiles) in `< 150 ms`. */
  restoreGpuResources(hairlineCutoff = HAIRLINE_LWT_MAX_01MM): boolean {
    if (this._disposed) return false;
    const needsRebuildForContext = this._contextGenBuilt !== this._ctx.getContextGeneration();
    if (needsRebuildForContext) {
      this._invalidateForContextLoss();
    }

    if (!this._resident) {
      this._allocateCoreHandles();
    }

    const base = this._retainedBasePayload;
    if (!base) {
      this._sceneGen += 1;
      return true;
    }

    const savedLayerMask = new Uint32Array(this._layerMaskWords);
    const savedTiles = Array.from(this._retainedTilePayloads.entries());

    this.uploadBaseScene(base, hairlineCutoff, true);

    // Restore runtime layer visibility mask modified by user prior to eviction/context-loss.
    this._layerMaskWords.set(savedLayerMask);
    if (this._layerUbo) {
      const gl = this._ctx.gl;
      gl.bindBuffer(gl.UNIFORM_BUFFER, this._layerUbo);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this._layerMaskWords);
      gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    }

    for (const [tileId, tilePayload] of savedTiles) {
      this.mountTile(tileId, tilePayload, hairlineCutoff);
    }
    this._sceneGen += 1;
    return true;
  }

  dispose(): void {
    if (this._disposed) return;
    this.evictGpuResources();
    this._disposed = true;
    this._knownRasterBytesByHash.clear();
    this._retainedBasePayload = null;
    this._retainedTilePayloads.clear();
    this._viewports = [];
    this._viewportById.clear();
    this.images = [];
    this.rasterBindings = {};
    this.pass2Batches = [];
  }
}

let nextRendererInstanceId = 1;

/**
 * Framework-free WebGL2 (`#version 300 es`) 2-pass CAD renderer.
 * - Backward-compatible standalone (`new XCadWebGL2Renderer(gl, options)`) OR backed by a
 *   workbench-shared `SharedGpuContext` + `GpuResourcePool` across multiple tabs/layouts
 *   (strictly 1 `WebGL2RenderingContext` total across the entire application!).
 */
export class XCadWebGL2Renderer {
  private readonly _gl: WebGL2RenderingContext;
  private readonly _ctx: SharedGpuContext;
  private readonly _ownsSharedContext: boolean;
  private readonly _resourcePool: GpuResourcePool | null;
  private readonly _defaultSceneKey: string;
  private _disposed = false;

  private _theme: BackgroundTheme;
  private _showLineweight: boolean;
  private _lineweightScale: number;
  private _showText: boolean;

  private _activeScene: SceneGpuResident;
  private readonly _ownedScenes = new Map<string, SceneGpuResident>();
  private readonly _rteToClipMat = new Float32Array(9);
  private readonly _alignedRteToClipMat = new Float32Array(9);
  private readonly _rectClipScratch = new Float32Array(8);
  private _frameCounter = 1;
  private _pendingHotspotUnionExtents: [number, number, number, number] | null = null;
  private _pendingHotspotSyncFallbackRgba: Uint8Array | null = null;
  private _hotspotScanToken = 0;
  private _pendingHotspotToken = 0;
  private _compareCoverageCacheHits = 0;

  // Bounded scratch buffer for streaming text vertices (never grows unbounded).
  private _textScratchBytes = new ArrayBuffer(64 * 1024);

  private _onGlyphAtlasInvalidated: (() => void) | null = null;
  private _unsubscribeAtlas: (() => void) | null = null;
  private _unsubscribeContextLost: (() => void) | null = null;
  private _unsubscribeContextRestored: (() => void) | null = null;
  private _unsubscribeSharedBytes: (() => void) | null = null;

  constructor(glOrCtx: WebGL2RenderingContext | SharedGpuContext, options: RendererOptions = {}) {
    if (options.sharedContext) {
      this._ctx = options.sharedContext;
      this._ownsSharedContext = false;
    } else if (glOrCtx instanceof SharedGpuContext) {
      this._ctx = glOrCtx;
      this._ownsSharedContext = false;
    } else {
      this._ctx = new SharedGpuContext(glOrCtx, {
        ...(options.fontFamily !== undefined ? { fontFamily: options.fontFamily } : {}),
        ...(options.preserveDrawingBuffer !== undefined
          ? { preserveDrawingBuffer: options.preserveDrawingBuffer }
          : {}),
        ...(options.loseContextOnDispose !== undefined
          ? { loseContextOnDispose: options.loseContextOnDispose }
          : {}),
      });
      this._ownsSharedContext = true;
    }

    this._gl = this._ctx.gl;
    this._resourcePool = options.resourcePool ?? null;
    this._theme = options.theme ?? 'dark';
    this._showLineweight = options.showLineweight ?? true;
    this._lineweightScale = Math.min(3.0, Math.max(0.5, options.lineweightScale ?? 1.0));
    this._showText = options.showText ?? true;

    if (this._resourcePool) {
      this._unsubscribeSharedBytes = this._ctx.onSharedBytesChanged((key, bytes) => {
        this._resourcePool?.trackSharedBytes(key, bytes);
      });
    }

    this._unsubscribeAtlas = this._ctx.onGlyphAtlasInvalidated(() => {
      if (!this._disposed) {
        this._ctx.invalidateCompareCoverageCache();
        for (const scene of this._ownedScenes.values()) {
          scene._textCacheKey = null;
          scene._textCacheSlices.clear();
        }
        this._onGlyphAtlasInvalidated?.();
      }
    });

    this._unsubscribeContextLost = this._ctx.onContextLost(() => {
      if (!this._disposed) {
        this._ctx.invalidateCompareCoverageCache();
        this._pendingHotspotUnionExtents = null;
        this._pendingHotspotSyncFallbackRgba = null;
        this._pendingHotspotToken = 0;
        for (const scene of this._ownedScenes.values()) {
          scene._invalidateForContextLoss();
        }
      }
    });

    this._unsubscribeContextRestored = this._ctx.onContextRestored(() => {
      if (!this._disposed) {
        this._ctx.invalidateCompareCoverageCache();
        const curGen = this._ctx.getContextGeneration();
        for (const scene of this._ownedScenes.values()) {
          if (scene.getContextGenerationBuilt() !== curGen) {
            scene._invalidateForContextLoss();
          }
        }
        this._activeScene.restoreGpuResources(computeHairlineCutoff01mm(this._lineweightScale));
      }
    });

    this._defaultSceneKey = `__default__:${nextRendererInstanceId++}`;
    const defaultScene = new SceneGpuResident(this._defaultSceneKey, this._ctx, (key) => {
      this._resourcePool?.notifySceneBytesChanged(key);
    });
    this._ownedScenes.set(this._defaultSceneKey, defaultScene);
    this._activeScene = defaultScene;
    this._resourcePool?.registerScene(defaultScene, true);
  }

  getDefaultSceneKey(): string {
    return this._defaultSceneKey;
  }

  getSharedGpuContext(): SharedGpuContext {
    return this._ctx;
  }

  getResourcePool(): GpuResourcePool | null {
    return this._resourcePool;
  }

  getActiveScene(): SceneGpuResident {
    return this._activeScene;
  }

  getFrameCounter(): number {
    return this._frameCounter;
  }

  /** Gets or creates a named `SceneGpuResident` for multi-tab/multi-layout switching on the same WebGL2 context. */
  getOrCreateScene(sceneKey: string): SceneGpuResident {
    if (this._disposed) {
      throw new Error('XCadWebGL2Renderer has been disposed');
    }
    let scene = this._ownedScenes.get(sceneKey) ?? this._resourcePool?.getScene<SceneGpuResident>(sceneKey) ?? null;
    if (!scene) {
      scene = new SceneGpuResident(sceneKey, this._ctx, (key) => {
        this._resourcePool?.notifySceneBytesChanged(key);
      });
      this._ownedScenes.set(sceneKey, scene);
      this._resourcePool?.registerScene(scene, false);
    }
    return scene;
  }

  /** Switches active scene in `< 16 ms` (zero VBO re-upload when hot; auto-restores if LRU-evicted or context-lost). */
  setActiveScene(sceneKey: string): SceneGpuResident {
    if (this._disposed) {
      throw new Error('XCadWebGL2Renderer has been disposed');
    }
    const scene = this.getOrCreateScene(sceneKey);
    this._activeScene = scene;
    const cutoff = computeHairlineCutoff01mm(this._lineweightScale);
    const needsContextRestore = scene.getContextGenerationBuilt() !== this._ctx.getContextGeneration();
    if (needsContextRestore) {
      scene._invalidateForContextLoss();
    }
    if (this._resourcePool) {
      this._resourcePool.activateScene(sceneKey);
    }
    if (!scene.isGpuResident() || scene.getContextGenerationBuilt() !== this._ctx.getContextGeneration()) {
      scene.restoreGpuResources(cutoff);
      this._resourcePool?.notifySceneBytesChanged(sceneKey);
    } else {
      scene._reBucketHairlinesIfNeeded(cutoff);
    }
    return scene;
  }

  removeScene(sceneKey: string): void {
    const scene = this._ownedScenes.get(sceneKey);
    if (!scene) return;
    if (this._resourcePool) {
      this._resourcePool.removeScene(sceneKey);
    } else {
      scene.dispose();
    }
    this._ownedScenes.delete(sceneKey);
    if (this._activeScene === scene) {
      const fallback = this.getOrCreateScene(this._defaultSceneKey);
      this._activeScene = fallback;
    }
  }

  /** Returns the total number of live WebGL2 handles owned by this renderer (must be `0` after `dispose()`). */
  getAllocatedResourceCount(): number {
    let total = this._ownsSharedContext ? this._ctx.getAllocatedResourceCount() : 0;
    for (const scene of this._ownedScenes.values()) {
      total += scene.getAllocatedResourceCount();
    }
    return total;
  }

  isDisposed(): boolean {
    return this._disposed;
  }

  setTheme(theme: BackgroundTheme): void {
    this._theme = theme;
  }

  getTheme(): BackgroundTheme {
    return this._theme;
  }

  setShowLineweight(show: boolean): void {
    this._showLineweight = show;
  }

  getShowLineweight(): boolean {
    return this._showLineweight;
  }

  /** Live drag update (`0.00 ms`, updates `u_lwtScale` only — zero VBO rebuild!). */
  setLineweightScale(factor: number): void {
    if (!Number.isFinite(factor)) return;
    this._lineweightScale = Math.min(3.0, Math.max(0.5, factor));
  }

  getLineweightScale(): number {
    return this._lineweightScale;
  }

  /**
   * Drag-release commit: re-buckets retained `LIN0` TypedArrays ONLY when `floor(25 / factor)`
   * crosses a populated hairline tier! Keeps `effLwt <= 25` on 2-vertex `gl.LINES` fast path.
   */
  commitLineweightScale(): boolean {
    if (this._disposed) return false;
    const cutoff = computeHairlineCutoff01mm(this._lineweightScale);
    return this._activeScene._reBucketHairlinesIfNeeded(cutoff);
  }

  /** Toggles both Pass-2 `TXT0` rendering AND `u_showText` SHX `LINE_FLAG_GLYPH_STROKE` culling (`0.00 ms`). */
  setShowText(visible: boolean): void {
    this._showText = visible;
  }

  getShowText(): boolean {
    return this._showText;
  }

  hasTextContent(): boolean {
    return this._activeScene.hasTextContent();
  }

  setOnGlyphAtlasInvalidated(cb: (() => void) | null): void {
    this._onGlyphAtlasInvalidated = cb;
  }

  /** Registers a dynamic WebFont CSS family for a canonical CAD font family (hot-swaps cached glyphs). */
  registerWebFontFamily(canonicalName: string, cssFamily: string): void {
    if (!this._disposed) {
      this._ctx.registerWebFontFamily(canonicalName, cssFamily);
    }
  }

  resetGlyphAtlas(): void {
    if (!this._disposed) {
      this._ctx.glyphAtlas.reset();
      this._ctx.invalidateCompareCoverageCache();
      for (const scene of this._ownedScenes.values()) {
        scene._textCacheKey = null;
        scene._textCacheSlices.clear();
      }
    }
  }

  setLayerVisibility(layerId: number, visible: boolean, sceneKey?: string): void {
    if (this._disposed) return;
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    target?.setLayerVisibility(layerId, visible);
  }

  setAllLayersVisibility(visible: boolean, sceneKey?: string): void {
    if (this._disposed) return;
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    target?.setAllLayersVisibility(visible);
  }

  getLayerVisibleBitset(sceneKey?: string): Uint32Array | null {
    if (this._disposed) return null;
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    return target ? target.getLayerVisibleBitset() : null;
  }

  setLayerVisibleBitset(words: Uint32Array, sceneKey?: string): void {
    if (this._disposed) return;
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    target?.setLayerVisibleBitset(words);
  }

  /** Uploads a validated/indexed `XCF Raw(0)` payload into the active (or specified) scene. */
  uploadScene(indexed: XcfIndexedPayload, sceneKey?: string, activate = true): void {
    if (this._disposed) {
      throw new Error('XCadWebGL2Renderer has been disposed');
    }
    const target = sceneKey
      ? activate
        ? this.setActiveScene(sceneKey)
        : this.getOrCreateScene(sceneKey)
      : this._activeScene;
    target.uploadBaseScene(indexed, computeHairlineCutoff01mm(this._lineweightScale));
  }

  /** Mounts a validated `ProgressiveTile(2)` into an independent `TileGpuSlot` on the active (or specified) scene. */
  mountTile(tileId: number, indexedTile: XcfIndexedPayload, sceneKey?: string): void {
    if (this._disposed) return;
    const target = sceneKey ? this.getOrCreateScene(sceneKey) : this._activeScene;
    target.mountTile(tileId, indexedTile, computeHairlineCutoff01mm(this._lineweightScale));
  }

  unmountTile(tileId: number, sceneKey?: string): void {
    if (this._disposed) return;
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    target?.unmountTile(tileId);
  }

  updateRasterBindings(newBindings: Readonly<Record<string, string>>, sceneKey?: string): string[] {
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    if (!target) return [];
    return target.updateRasterBindings(newBindings);
  }

  uploadImageTexture(
    assetHashHex: string,
    source:
      | ImageBitmap
      | HTMLImageElement
      | { width: number; height: number; data: Uint8Array | Uint8ClampedArray },
    sceneKey?: string,
  ): void {
    const target = sceneKey ? this._ownedScenes.get(sceneKey) : this._activeScene;
    target?.uploadImageTexture(assetHashHex, source);
  }

  /**
   * Renders the specified scene (or active scene) fitted to `width x height` into the shared
   * offscreen `fboThumb` and returns an `ImageBitmap` / `ImageData` with ZERO extra WebGL2 contexts.
   */
  async renderThumbnailToBitmap(
    sceneOrKey: SceneGpuResident | string | undefined,
    width: number,
    height: number,
    extents?: readonly [number, number, number, number],
  ): Promise<ThumbnailBitmapResult> {
    const scene =
      typeof sceneOrKey === 'string'
        ? this.getOrCreateScene(sceneOrKey)
        : sceneOrKey ?? this._activeScene;

    const cutoff = computeHairlineCutoff01mm(this._lineweightScale);
    this._resourcePool?.pinScene(scene.sceneKey);
    try {
      if (!scene.isGpuResident() || scene.getContextGenerationBuilt() !== this._ctx.getContextGeneration()) {
        scene.restoreGpuResources(cutoff);
      } else {
        scene._reBucketHairlinesIfNeeded(cutoff);
      }

      const thumbCam = new CadCamera();
      thumbCam.setViewport(width, height, 1);
      const base = scene._getRetainedBasePayload();
      if (base) {
        thumbCam.setOrigin(base.head.originF64);
        thumbCam.fitExtents(extents ?? base.head.wcsExtents, 0.06);
      } else if (extents) {
        thumbCam.fitExtents(extents, 0.06);
      } else {
        thumbCam.centerX = scene.camera.centerX;
        thumbCam.centerY = scene.camera.centerY;
        thumbCam.originX = scene.camera.originX;
        thumbCam.originY = scene.camera.originY;
        thumbCam.scale = scene.camera.scale;
      }

      return await this._ctx.renderThumbnailToBitmap(
        (fbo, w, h) => {
          this._renderSceneToTargetFbo(scene, thumbCam, fbo, w, h, false);
        },
        width,
        height,
      );
    } finally {
      this._resourcePool?.unpinScene(scene.sceneKey);
    }
  }

  /**
   * Captures the active (or specified) CAD scene — or active Compare Diff / Multi-Overlay view —
   * into an isolated transient offscreen MSAA + Resolve FBO (`O-02 / O-04`).
   *
   * Guarantees:
   * - Never resizes `main-fbo`, never triggers `GpuResourcePool` eviction, and leaks zero GL handles.
   * - In `monochrome` plot style (even from `dark` or `gray` interactive themes):
   *   `u_bgColor = [1,1,1,1]`, `u_lightBg = 1`, `u_enforceContrast = 0` so `WIPEOUT` erases to pure white;
   *   vector geometry renders with `u_colorOverride = [0,0,0,1]`; `IMG0` rasters render in continuous
   *   perceptual luminance grayscale (`u_monochrome = 1`).
   */
  captureToRgba(
    camera: CadCamera,
    width: number,
    height: number,
    options: CaptureSceneRenderOptions = {},
  ): { width: number; height: number; samples: number; pixels: Uint8ClampedArray } {
    if (this._disposed || this._ctx.isContextLost()) {
      throw new Error('XCadWebGL2Renderer is unavailable for capture');
    }

    const plotStyle = options.plotStyle ?? 'color';
    const monochrome = plotStyle === 'monochrome';
    const paperThemeOverride: 'light' | undefined =
      options.paperThemeOverride ?? (monochrome ? 'light' : undefined);
    const compareMode = options.compareMode ?? 'none';

    const buildCaptureCamera = (w: number, h: number): CadCamera => {
      const capCam = new CadCamera();
      capCam.originX = camera.originX;
      capCam.originY = camera.originY;
      capCam.centerX = camera.centerX;
      capCam.centerY = camera.centerY;
      capCam.setViewport(w, h, 1);
      const srcW = Math.max(1, camera.viewportWidth);
      const srcH = Math.max(1, camera.viewportHeight);
      const scaleX = w / srcW;
      const scaleY = h / srcH;
      const scaleRatio = Math.min(scaleX, scaleY);
      capCam.scale = camera.scale * scaleRatio;
      capCam.fitScale = camera.fitScale * scaleRatio;
      capCam.setRotationRad(camera.rotationRad);
      return capCam;
    };

    const withPlottableMask = <T>(scene: SceneGpuResident, fn: () => T): T => {
      if (!options.plottableOnly) {
        return fn();
      }
      const savedMask = new Uint32Array(scene._layerMaskWords);
      const filteredMask = new Uint32Array(savedMask);
      const layers = scene._getRetainedBasePayload()?.layers ?? [];
      for (const lyr of layers) {
        if (!lyr.plottable) {
          const id = lyr.layerId & 0xffff;
          const wordIdx = id >>> 5;
          const bitMask = (1 << (id & 31)) >>> 0;
          filteredMask[wordIdx] = ((filteredMask[wordIdx] ?? 0) & ~bitMask) >>> 0;
        }
      }
      scene.setLayerVisibleBitset(filteredMask);
      try {
        return fn();
      } finally {
        scene.setLayerVisibleBitset(savedMask);
      }
    };

    const gl = this._gl;
    const makeTransientRgbaTex = (w: number, h: number): { tex: WebGLTexture; fbo: WebGLFramebuffer } => {
      const tex = gl.createTexture();
      const fbo = gl.createFramebuffer();
      if (!tex || !fbo) {
        if (tex) gl.deleteTexture(tex);
        if (fbo) gl.deleteFramebuffer(fbo);
        throw new Error('Failed to allocate transient capture composite texture/FBO');
      }
      try {
        gl.bindTexture(gl.TEXTURE_2D, tex);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, null);
        gl.bindTexture(gl.TEXTURE_2D, null);
        gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
        gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
        if (typeof gl.checkFramebufferStatus === 'function') {
          const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
          const complete = gl.FRAMEBUFFER_COMPLETE ?? 0x8cd5;
          if (status !== complete) {
            throw new Error(`Transient composite FBO incomplete (status=0x${status.toString(16)})`);
          }
        }
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        return { tex, fbo };
      } catch (err) {
        gl.bindTexture(gl.TEXTURE_2D, null);
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        gl.deleteFramebuffer(fbo);
        gl.deleteTexture(tex);
        throw err;
      }
    };

    let usedOverlayComposite = false;
    const result = this._ctx.withTransientCaptureFbo(width, height, options.samples, (targetFbo, w, h) => {
      const capCam = buildCaptureCamera(w, h);
      const effDpr = Math.max(1, w / Math.max(1, options.logicalViewportWidth ?? camera.viewportWidth));

      // Compare Diff capture (color & monochrome): isolate temporary compare textures so main compare cache & VRAM pool are untouched.
      if (compareMode === 'diff' && options.diffConfig) {
        const diffCfg = options.diffConfig;
        const sceneA = this._ensureSceneReadyForComposite(diffCfg.baseSceneKey);
        const sceneB = this._ensureSceneReadyForComposite(diffCfg.targetSceneKey);
        if (sceneA && sceneB) {
          const progs = this._ctx.ensureComparePrograms();
          let tmpA: { tex: WebGLTexture; fbo: WebGLFramebuffer } | null = null;
          let tmpB: { tex: WebGLTexture; fbo: WebGLFramebuffer } | null = null;
          try {
            tmpA = makeTransientRgbaTex(w, h);
            tmpB = makeTransientRgbaTex(w, h);
            const originA: [number, number] = sceneA._getRetainedBasePayload()?.head.originF64 ?? [
              capCam.originX,
              capCam.originY,
            ];
            const originB: [number, number] = sceneB._getRetainedBasePayload()?.head.originF64 ?? [
              sceneB.camera.originX,
              sceneB.camera.originY,
            ];
            const matA = computeAlignedRteToClipMatrix3(
              capCam,
              originA,
              originA,
              createIdentityAlignment(),
              this._rteToClipMat,
            );
            withPlottableMask(sceneA, () => {
              this._renderSceneToTargetFbo(sceneA, capCam, targetFbo, w, h, false, {
                renderMode: 'coverage-diff',
                clearColor: TRANSPARENT_CLEAR_RGBA,
                rteToClipOverride: matA,
                effectiveDpr: effDpr,
              });
            });
            this._disableClip();
            gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, targetFbo);
            gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER ?? gl.FRAMEBUFFER, tmpA.fbo);
            gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

            const matB = computeAlignedRteToClipMatrix3(
              capCam,
              originA,
              originB,
              diffCfg.alignment,
              this._alignedRteToClipMat,
            );
            withPlottableMask(sceneB, () => {
              this._renderSceneToTargetFbo(sceneB, capCam, targetFbo, w, h, false, {
                renderMode: 'coverage-diff',
                clearColor: TRANSPARENT_CLEAR_RGBA,
                rteToClipOverride: matB,
                effectiveScale: capCam.scale * Math.max(1e-6, Math.abs(diffCfg.alignment.scale)),
                effectiveDpr: effDpr,
                rotationSin: Math.sin(capCam.rotationRad + diffCfg.alignment.rotationRad),
                skipGlyphFrameTick: true,
              });
            });
            this._disableClip();
            gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, targetFbo);
            gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER ?? gl.FRAMEBUFFER, tmpB.fbo);
            gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

            const bg: readonly [number, number, number, number] =
              monochrome || paperThemeOverride === 'light'
                ? [1, 1, 1, 1]
                : this._getThemeBackgroundRgba();
            const added: readonly [number, number, number, number] = monochrome
              ? [0.06, 0.06, 0.06, 1]
              : (diffCfg.palette?.addedRgba ?? DEFAULT_DIFF_PALETTE.addedRgba);
            const removed: readonly [number, number, number, number] = monochrome
              ? [0.42, 0.42, 0.42, 1]
              : (diffCfg.palette?.removedRgba ?? DEFAULT_DIFF_PALETTE.removedRgba);
            const unchanged: readonly [number, number, number, number] = monochrome
              ? [0.74, 0.74, 0.74, 1]
              : (diffCfg.palette?.unchangedRgba ?? DEFAULT_DIFF_PALETTE.unchangedRgba);

            gl.bindFramebuffer(gl.FRAMEBUFFER, targetFbo);
            gl.viewport(0, 0, w, h);
            this._disableClip();
            gl.disable(gl.DEPTH_TEST);
            gl.depthMask(false);
            gl.disable(gl.BLEND);
            const diffProg = progs.diffCompositeProg;
            gl.useProgram(diffProg.program);
            gl.activeTexture(gl.TEXTURE0);
            gl.bindTexture(gl.TEXTURE_2D, tmpA.tex);
            gl.uniform1i(diffProg.uniforms['u_texA'] ?? null, 0);
            gl.activeTexture(gl.TEXTURE1 ?? 0x84c1);
            gl.bindTexture(gl.TEXTURE_2D, tmpB.tex);
            gl.uniform1i(diffProg.uniforms['u_texB'] ?? null, 1);
            gl.uniform2f(diffProg.uniforms['u_texSize'] ?? null, w, h);
            gl.uniform1f(diffProg.uniforms['u_dpr'] ?? null, effDpr);
            gl.uniform4f(diffProg.uniforms['u_bgColor'] ?? null, bg[0], bg[1], bg[2], bg[3]);
            gl.uniform4f(diffProg.uniforms['u_colorAdded'] ?? null, added[0], added[1], added[2], added[3]);
            gl.uniform4f(diffProg.uniforms['u_colorRemoved'] ?? null, removed[0], removed[1], removed[2], removed[3]);
            gl.uniform4f(diffProg.uniforms['u_colorUnchanged'] ?? null, unchanged[0], unchanged[1], unchanged[2], unchanged[3]);
            gl.uniform1i(diffProg.uniforms['u_showAdded'] ?? null, diffCfg.visibility.added ? 1 : 0);
            gl.uniform1i(diffProg.uniforms['u_showRemoved'] ?? null, diffCfg.visibility.removed ? 1 : 0);
            gl.uniform1i(diffProg.uniforms['u_showUnchanged'] ?? null, diffCfg.visibility.unchanged ? 1 : 0);
            gl.uniform1i(diffProg.uniforms['u_curtainEnabled'] ?? null, diffCfg.curtainEnabled ? 1 : 0);
            gl.uniform1f(diffProg.uniforms['u_curtainX'] ?? null, Math.min(1, Math.max(0, diffCfg.curtainX)));
            gl.uniform1i(diffProg.uniforms['u_hotspotEncode'] ?? null, 0);
            gl.bindVertexArray(progs.fullscreenVao);
            gl.drawArrays(gl.TRIANGLES, 0, 3);
            gl.bindVertexArray(null);
            gl.activeTexture(gl.TEXTURE1 ?? 0x84c1);
            gl.bindTexture(gl.TEXTURE_2D, null);
            gl.activeTexture(gl.TEXTURE0);
            gl.bindTexture(gl.TEXTURE_2D, null);
            gl.depthMask(true);
            return;
          } finally {
            if (tmpA) {
              gl.deleteFramebuffer(tmpA.fbo);
              gl.deleteTexture(tmpA.tex);
            }
            if (tmpB) {
              gl.deleteFramebuffer(tmpB.fbo);
              gl.deleteTexture(tmpB.tex);
            }
          }
        }
      }

      // Multi-Overlay capture (color & monochrome): composite into transient scratch/accum textures.
      if (compareMode === 'overlay' && options.overlayConfig) {
        usedOverlayComposite = true;
        const overlayCfg = options.overlayConfig;
        const progs = this._ctx.ensureComparePrograms();
        let tmpScratch: { tex: WebGLTexture; fbo: WebGLFramebuffer } | null = null;
        let tmpAccum: { tex: WebGLTexture; fbo: WebGLFramebuffer } | null = null;
        try {
          tmpScratch = makeTransientRgbaTex(w, h);
          tmpAccum = makeTransientRgbaTex(w, h);
          const bg: readonly [number, number, number, number] =
            monochrome || paperThemeOverride === 'light'
              ? [1, 1, 1, 1]
              : this._getThemeBackgroundRgba();
          gl.bindFramebuffer(gl.FRAMEBUFFER, tmpAccum.fbo);
          gl.viewport(0, 0, w, h);
          this._disableClip();
          gl.colorMask(true, true, true, true);
          gl.clearColor(bg[0], bg[1], bg[2], 1.0);
          gl.clear(gl.COLOR_BUFFER_BIT);

          const baseSheet = overlayCfg.sheets[0];
          const baseScene = baseSheet ? this._ensureSceneReadyForComposite(baseSheet.sceneKey) : null;
          const originA: [number, number] = baseScene?._getRetainedBasePayload()?.head.originF64 ?? [
            capCam.originX,
            capCam.originY,
          ];
          const overlayProg = progs.overlayCompositeProg;
          const maxSheets = Math.min(4, overlayCfg.sheets.length);

          for (let k = 0; k < maxSheets; k += 1) {
            const sheetCfg = overlayCfg.sheets[k]!;
            if (!sheetCfg.visible || sheetCfg.opacity <= 0.001) continue;
            const scene = this._ensureSceneReadyForComposite(sheetCfg.sceneKey);
            if (!scene) continue;
            const originK: [number, number] = scene._getRetainedBasePayload()?.head.originF64 ?? [
              scene.camera.originX,
              scene.camera.originY,
            ];
            const matK =
              k === 0
                ? computeAlignedRteToClipMatrix3(
                    capCam,
                    originA,
                    originA,
                    createIdentityAlignment(),
                    this._rteToClipMat,
                  )
                : computeAlignedRteToClipMatrix3(
                    capCam,
                    originA,
                    originK,
                    sheetCfg.alignment,
                    this._alignedRteToClipMat,
                  );

            withPlottableMask(scene, () => {
              this._renderSceneToTargetFbo(scene, capCam, targetFbo, w, h, false, {
                renderMode: 'normal',
                clearColor: TRANSPARENT_CLEAR_RGBA,
                wipeoutEraseAlpha: k > 0,
                colorOverride: sheetCfg.tintRgba,
                paperThemeOverride: monochrome ? 'light' : paperThemeOverride,
                monochrome,
                rteToClipOverride: matK,
                effectiveScale:
                  k === 0
                    ? capCam.scale
                    : capCam.scale * Math.max(1e-6, Math.abs(sheetCfg.alignment.scale)),
                effectiveDpr: effDpr,
                rotationSin:
                  k === 0
                    ? Math.sin(capCam.rotationRad)
                    : Math.sin(capCam.rotationRad + sheetCfg.alignment.rotationRad),
                skipGlyphFrameTick: k > 0,
              });
            });
            this._disableClip();
            gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, targetFbo);
            gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER ?? gl.FRAMEBUFFER, tmpScratch.fbo);
            gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

            gl.bindFramebuffer(gl.FRAMEBUFFER, tmpAccum.fbo);
            gl.viewport(0, 0, w, h);
            this._disableClip();
            gl.disable(gl.DEPTH_TEST);
            gl.depthMask(false);
            gl.enable(gl.BLEND);
            gl.blendEquation?.(gl.FUNC_ADD ?? 0x8006);
            gl.blendFuncSeparate(gl.ONE, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
            gl.useProgram(overlayProg.program);
            gl.activeTexture(gl.TEXTURE0);
            gl.bindTexture(gl.TEXTURE_2D, tmpScratch.tex);
            gl.uniform1i(overlayProg.uniforms['u_sheetTex'] ?? null, 0);
            gl.uniform1f(
              overlayProg.uniforms['u_opacityScale'] ?? null,
              Math.min(1, Math.max(0, sheetCfg.opacity)),
            );
            gl.bindVertexArray(progs.fullscreenVao);
            gl.drawArrays(gl.TRIANGLES, 0, 3);
            gl.bindVertexArray(null);
            gl.bindTexture(gl.TEXTURE_2D, null);
            gl.disable(gl.BLEND);
          }

          // Copy accumulated overlay image into targetFbo for unified resolve/readback.
          gl.bindFramebuffer(gl.FRAMEBUFFER, targetFbo);
          gl.viewport(0, 0, w, h);
          gl.disable(gl.DEPTH_TEST);
          gl.disable(gl.BLEND);
          gl.useProgram(overlayProg.program);
          gl.activeTexture(gl.TEXTURE0);
          gl.bindTexture(gl.TEXTURE_2D, tmpAccum.tex);
          gl.uniform1i(overlayProg.uniforms['u_sheetTex'] ?? null, 0);
          gl.uniform1f(overlayProg.uniforms['u_opacityScale'] ?? null, 1.0);
          gl.bindVertexArray(progs.fullscreenVao);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          gl.bindVertexArray(null);
          gl.bindTexture(gl.TEXTURE_2D, null);
          gl.depthMask(true);
          return;
        } finally {
          if (tmpScratch) {
            gl.deleteFramebuffer(tmpScratch.fbo);
            gl.deleteTexture(tmpScratch.tex);
          }
          if (tmpAccum) {
            gl.deleteFramebuffer(tmpAccum.fbo);
            gl.deleteTexture(tmpAccum.tex);
          }
        }
      }

      // Single-scene capture (color or monochrome CAD plot style).
      const targetScene = options.sceneKey
        ? this._ensureSceneReadyForComposite(options.sceneKey) ?? this._activeScene
        : this._ensureSceneReadyForComposite(this._activeScene.sceneKey) ?? this._activeScene;
      withPlottableMask(targetScene, () => {
        this._renderSceneToTargetFbo(targetScene, capCam, targetFbo, w, h, false, {
          paperThemeOverride,
          monochrome,
          effectiveDpr: effDpr,
        });
      });
    });

    // Convert composited Multi-Overlay output to perceptual luminance grayscale when monochrome is requested.
    // (Monochrome Diff already renders exact grayscale [0.06, 0.42, 0.74] on pure white [1,1,1,1].)
    if (monochrome && usedOverlayComposite) {
      const px = result.pixels;
      for (let i = 0; i < px.length; i += 4) {
        const lum = Math.round(0.2126 * px[i]! + 0.7152 * px[i + 1]! + 0.0722 * px[i + 2]!);
        px[i] = lum;
        px[i + 1] = lum;
        px[i + 2] = lum;
      }
    }

    // Mask letterboxed margins outside explicit window crop rect so off-window geometry never leaks.
    if (options.cropRectTopLeftPx) {
      const [rx, ry, rw, rh] = options.cropRectTopLeftPx;
      const x0 = Math.max(0, Math.floor(rx));
      const y0 = Math.max(0, Math.floor(ry));
      const x1 = Math.min(result.width, Math.ceil(rx + rw));
      const y1 = Math.min(result.height, Math.ceil(ry + rh));
      if (x0 > 0 || y0 > 0 || x1 < result.width || y1 < result.height) {
        const bgRgba =
          monochrome || paperThemeOverride === 'light'
            ? [1, 1, 1, 1]
            : this._getThemeBackgroundRgba();
        const bgR = Math.round(bgRgba[0]! * 255);
        const bgG = Math.round(bgRgba[1]! * 255);
        const bgB = Math.round(bgRgba[2]! * 255);
        const px = result.pixels;
        for (let py = 0; py < result.height; py += 1) {
          const rowOff = py * result.width * 4;
          const outY = py < y0 || py >= y1;
          for (let pxX = 0; pxX < result.width; pxX += 1) {
            if (outY || pxX < x0 || pxX >= x1) {
              const off = rowOff + pxX * 4;
              px[off] = bgR;
              px[off + 1] = bgG;
              px[off + 2] = bgB;
              px[off + 3] = 255;
            }
          }
        }
      }
    }

    return result;
  }

  private _disableClip(): void {
    const gl = this._gl;
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.STENCIL_TEST);
  }

  private _activateViewportClip(
    scene: SceneGpuResident,
    vp: XcfViewportMeta,
    camera: CadCamera,
    rteToClip: Float32Array,
    fbWidth: number,
    fbHeight: number,
    restoreDepthMask: boolean,
    rotationSin = 0,
  ): { visible: boolean; stencilActive: boolean } {
    const gl = this._gl;

    if (
      vp.clipVertCount >= 3 &&
      vp.clipVertStart + vp.clipVertCount <= scene._clipVertCount &&
      scene._clipVao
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

      gl.useProgram(this._ctx.clipProg.program);
      gl.uniformMatrix3fv(this._ctx.clipProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.bindVertexArray(scene._clipVao);
      gl.drawArrays(gl.TRIANGLE_FAN, vp.clipVertStart, vp.clipVertCount);
      gl.bindVertexArray(null);

      gl.colorMask(true, true, true, true);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(restoreDepthMask);
      gl.stencilMask(0x00);
      gl.stencilFunc(gl.EQUAL, 0x01, 0x01);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
      return { visible: true, stencilActive: true };
    }

    // Rotated Paper-Space rectangular viewport (`|sin(theta)| > 1e-6`): route through 4-vertex
    // `clipProg` stencil `0x01` instead of axis-aligned `gl.scissor`!
    if (Math.abs(rotationSin) > 1e-6) {
      const halfW = vp.paperSize[0] * 0.5;
      const halfH = vp.paperSize[1] * 0.5;
      const cx = vp.paperCenterRte[0];
      const cy = vp.paperCenterRte[1];
      this._rectClipScratch[0] = cx - halfW;
      this._rectClipScratch[1] = cy - halfH;
      this._rectClipScratch[2] = cx + halfW;
      this._rectClipScratch[3] = cy - halfH;
      this._rectClipScratch[4] = cx + halfW;
      this._rectClipScratch[5] = cy + halfH;
      this._rectClipScratch[6] = cx - halfW;
      this._rectClipScratch[7] = cy + halfH;

      const { vao, vbo } = this._ctx.ensureRectClipResources();
      gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
      gl.bufferData(gl.ARRAY_BUFFER, this._rectClipScratch, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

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

      gl.useProgram(this._ctx.clipProg.program);
      gl.uniformMatrix3fv(this._ctx.clipProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.bindVertexArray(vao);
      gl.drawArrays(gl.TRIANGLE_FAN, 0, 4);
      gl.bindVertexArray(null);

      gl.colorMask(true, true, true, true);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(restoreDepthMask);
      gl.stencilMask(0x00);
      gl.stencilFunc(gl.EQUAL, 0x01, 0x01);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
      return { visible: true, stencilActive: true };
    }

    gl.disable(gl.STENCIL_TEST);
    const halfW = vp.paperSize[0] * 0.5;
    const halfH = vp.paperSize[1] * 0.5;
    const cx = vp.paperCenterRte[0];
    const cy = vp.paperCenterRte[1];
    // Project directly through `rteToClip` and `(fbWidth, fbHeight)` so translated/scaled
    // compare sheets and 512x512 hotspot scans clip accurately without relying on `camera.origin`.
    const corners: ReadonlyArray<readonly [number, number]> = [
      [cx - halfW, cy - halfH],
      [cx + halfW, cy - halfH],
      [cx + halfW, cy + halfH],
      [cx - halfW, cy + halfH],
    ];
    let minPxX = Number.POSITIVE_INFINITY;
    let minPxY = Number.POSITIVE_INFINITY;
    let maxPxX = Number.NEGATIVE_INFINITY;
    let maxPxY = Number.NEGATIVE_INFINITY;
    const m0 = rteToClip[0]!;
    const m1 = rteToClip[1]!;
    const m3 = rteToClip[3]!;
    const m4 = rteToClip[4]!;
    const m6 = rteToClip[6]!;
    const m7 = rteToClip[7]!;
    for (const [rx, ry] of corners) {
      const ndcX = m0 * rx + m3 * ry + m6;
      const ndcY = m1 * rx + m4 * ry + m7;
      const pxX = (ndcX * 0.5 + 0.5) * fbWidth;
      const pxY = (ndcY * 0.5 + 0.5) * fbHeight;
      if (pxX < minPxX) minPxX = pxX;
      if (pxX > maxPxX) maxPxX = pxX;
      if (pxY < minPxY) minPxY = pxY;
      if (pxY > maxPxY) maxPxY = pxY;
    }

    const minX = Math.max(0, Math.floor(minPxX));
    const minY = Math.max(0, Math.floor(minPxY));
    const maxX = Math.min(fbWidth, Math.ceil(maxPxX));
    const maxY = Math.min(fbHeight, Math.ceil(maxPxY));
    const sw = maxX - minX;
    const sh = maxY - minY;
    if (sw <= 0 || sh <= 0) {
      gl.disable(gl.SCISSOR_TEST);
      return { visible: false, stencilActive: false };
    }
    gl.enable(gl.SCISSOR_TEST);
    gl.scissor(minX, minY, sw, sh);
    return { visible: true, stencilActive: false };
  }

  private _drawImageRecord(
    scene: SceneGpuResident,
    img: XcfImageMeta,
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    enforceContrast: number,
    vpStencilActive: boolean,
    isOpaquePass: boolean,
    isCoverageDiff = false,
    colorOverride: readonly [number, number, number, number] = ZERO_COLOR_OVERRIDE,
    monochrome = false,
  ): void {
    const gl = this._gl;
    const hasClip =
      img.clipVertCount >= 3 &&
      img.clipVertStart + img.clipVertCount <= scene._clipVertCount &&
      scene._clipVao !== null;

    if (hasClip && scene._clipVao) {
      // Clear ONLY stencil bit 0x02 (NEVER touch viewport bit 0x01!).
      gl.stencilMask(0x02);
      gl.clearStencil(0);
      gl.clear(gl.STENCIL_BUFFER_BIT);

      gl.colorMask(false, false, false, false);
      gl.depthMask(false);
      gl.disable(gl.DEPTH_TEST);
      gl.enable(gl.STENCIL_TEST);
      gl.stencilMask(0x02);
      gl.stencilFunc(gl.ALWAYS, 0, 0x02);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.INVERT);

      gl.useProgram(this._ctx.clipProg.program);
      gl.uniformMatrix3fv(this._ctx.clipProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.bindVertexArray(scene._clipVao);
      gl.drawArrays(gl.TRIANGLE_FAN, img.clipVertStart, img.clipVertCount);
      gl.bindVertexArray(null);

      gl.colorMask(true, true, true, true);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(isOpaquePass);
      gl.stencilMask(0x00);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);

      const inverted = (img.flags & IMG_FLAG_CLIP_INVERTED) !== 0;
      const { ref, mask } = computeImageClipStencilFunc(vpStencilActive, inverted);
      gl.stencilFunc(gl.EQUAL, ref, mask);
    }

    const effHash = resolveEffectiveImageHash(img, scene.rasterBindings);
    const texEntry = effHash ? scene.imageTextures.get(effHash) : undefined;

    const ox = img.originRte[0];
    const oy = img.originRte[1];
    const ux = img.uExtent[0];
    const uy = img.uExtent[1];
    const vx = img.vExtent[0];
    const vy = img.vExtent[1];

    const p00x = ox;
    const p00y = oy;
    const p10x = ox + ux;
    const p10y = oy + uy;
    const p11x = ox + ux + vx;
    const p11y = oy + uy + vy;
    const p01x = ox + vx;
    const p01y = oy + vy;

    if (texEntry && scene._imageQuadVao && scene._imageQuadVbo) {
      const quadVerts = new Float32Array([
        p00x, p00y, 0, 0,
        p10x, p10y, 1, 0,
        p11x, p11y, 1, 1,
        p00x, p00y, 0, 0,
        p11x, p11y, 1, 1,
        p01x, p01y, 0, 1,
      ]);
      scene._uploadBufferData(gl.ARRAY_BUFFER, scene._imageQuadVbo, quadVerts, gl.DYNAMIC_DRAW);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

      gl.useProgram(this._ctx.imageProg.program);
      gl.uniformMatrix3fv(this._ctx.imageProg.uniforms['u_rteToClip'] ?? null, false, rteToClip);
      gl.uniform1ui(this._ctx.imageProg.uniforms['u_layerId'] ?? null, img.layerId);
      gl.uniform1ui(this._ctx.imageProg.uniforms['u_orderAndFlags'] ?? null, img.orderAndFlags);
      gl.uniform1f(this._ctx.imageProg.uniforms['u_alpha'] ?? null, img.alpha / 255);
      gl.uniform1i(this._ctx.imageProg.uniforms['u_forceOpaque'] ?? null, isOpaquePass ? 1 : 0);
      gl.uniform1i(this._ctx.imageProg.uniforms['u_renderMode'] ?? null, isCoverageDiff ? 1 : 0);
      gl.uniform1i(this._ctx.imageProg.uniforms['u_monochrome'] ?? null, monochrome ? 1 : 0);
      gl.uniform4f(
        this._ctx.imageProg.uniforms['u_colorOverride'] ?? null,
        colorOverride[0],
        colorOverride[1],
        colorOverride[2],
        colorOverride[3],
      );
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, texEntry._texture);
      gl.uniform1i(this._ctx.imageProg.uniforms['u_imageTex'] ?? null, 0);

      gl.bindVertexArray(scene._imageQuadVao);
      gl.drawArrays(gl.TRIANGLES, 0, 6);
      gl.bindVertexArray(null);
      gl.bindTexture(gl.TEXTURE_2D, null);
    } else if (scene._placeholderLineVao && scene._placeholderLineVbo) {
      // Missing image placeholder: 1 px outer frame + X diagonals using flatProg (stroke channel in coverage diff).
      const verts = new ArrayBuffer(12 * FLAT_VERTEX_STRIDE);
      const dv = new DataView(verts);
      const u8 = new Uint8Array(verts);
      const segs: ReadonlyArray<readonly [number, number, number, number]> = [
        [p00x, p00y, p10x, p10y],
        [p10x, p10y, p11x, p11y],
        [p11x, p11y, p01x, p01y],
        [p01x, p01y, p00x, p00y],
        [p00x, p00y, p11x, p11y],
        [p10x, p10y, p01x, p01y],
      ];
      const layerVp = ((img.layerId & 0xffff) | ((img.viewportId & 0xff) << 16)) >>> 0;
      const ord = img.orderAndFlags & XCF_DRAW_ORDER_MASK;
      for (let i = 0; i < segs.length; i += 1) {
        const [ax, ay, bx, by] = segs[i]!;
        const v0 = i * 2 * FLAT_VERTEX_STRIDE;
        const v1 = (i * 2 + 1) * FLAT_VERTEX_STRIDE;
        dv.setFloat32(v0, ax, true);
        dv.setFloat32(v0 + 4, ay, true);
        u8[v0 + 8] = 160;
        u8[v0 + 9] = 168;
        u8[v0 + 10] = 180;
        u8[v0 + 11] = 255;
        dv.setUint32(v0 + 12, layerVp, true);
        dv.setUint32(v0 + 16, ord, true);

        dv.setFloat32(v1, bx, true);
        dv.setFloat32(v1 + 4, by, true);
        u8[v1 + 8] = 160;
        u8[v1 + 9] = 168;
        u8[v1 + 10] = 180;
        u8[v1 + 11] = 255;
        dv.setUint32(v1 + 12, layerVp, true);
        dv.setUint32(v1 + 16, ord, true);
      }
      scene._uploadBufferData(
        gl.ARRAY_BUFFER,
        scene._placeholderLineVbo,
        new Uint8Array(verts),
        gl.DYNAMIC_DRAW,
      );
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

      const u = this._useSceneProg(
        this._ctx.flatProg,
        rteToClip,
        lightBg,
        enforceContrast,
        bg,
        colorOverride,
        img.viewportId,
        1,
        isCoverageDiff ? 2 : 0,
      );
      gl.uniform1i(u['u_allowWipeout'] ?? null, 0);
      gl.uniform1i(u['u_showText'] ?? null, 1);
      gl.uniform1i(u['u_wipeoutEraseAlpha'] ?? null, 0);

      gl.bindVertexArray(scene._placeholderLineVao);
      gl.drawArrays(gl.LINES ?? 0x0001, 0, 12);
      gl.bindVertexArray(null);
    }

    // Restore outer viewport stencil state immediately after drawing the clipped IMG0!
    if (hasClip) {
      if (vpStencilActive) {
        gl.stencilMask(0x00);
        gl.stencilFunc(gl.EQUAL, 0x01, 0x01);
        gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
      } else {
        gl.disable(gl.STENCIL_TEST);
      }
    }
  }

  private _useSceneProg(
    prog: { program: WebGLProgram; uniforms: Record<string, WebGLUniformLocation | null> },
    rteToClip: Float32Array,
    lightBg: number,
    enforceContrast: number,
    bg: readonly [number, number, number, number],
    colorOverride: readonly [number, number, number, number],
    viewportId?: number,
    forceOpaque?: number,
    renderMode?: number,
  ): Record<string, WebGLUniformLocation | null> {
    const gl = this._gl;
    const u = prog.uniforms;
    gl.useProgram(prog.program);
    gl.uniformMatrix3fv(u['u_rteToClip'] ?? null, false, rteToClip);
    gl.uniform1i(u['u_lightBg'] ?? null, lightBg);
    gl.uniform1i(u['u_enforceContrast'] ?? null, enforceContrast);
    gl.uniform4f(u['u_bgColor'] ?? null, bg[0], bg[1], bg[2], bg[3]);
    gl.uniform4f(u['u_colorOverride'] ?? null, colorOverride[0], colorOverride[1], colorOverride[2], colorOverride[3]);
    if (viewportId !== undefined) gl.uniform1ui(u['u_activeViewportId'] ?? null, viewportId);
    if (forceOpaque !== undefined) gl.uniform1i(u['u_forceOpaque'] ?? null, forceOpaque);
    if (renderMode !== undefined) gl.uniform1i(u['u_renderMode'] ?? null, renderMode);
    return u;
  }

  private _bindLwtUniforms(u: Record<string, WebGLUniformLocation | null>, effectiveDpr: number): void {
    const gl = this._gl;
    gl.uniform1f(u['u_dpr'] ?? null, effectiveDpr);
    gl.uniform1i(u['u_showLineweight'] ?? null, this._showLineweight ? 1 : 0);
    gl.uniform1f(u['u_lwtScale'] ?? null, this._lineweightScale);
    gl.uniform1i(u['u_showText'] ?? null, this._showText ? 1 : 0);
  }

  private _drawOpaqueSlotForViewport(
    slot: TileGpuSlot,
    viewportId: number,
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    enforceContrast: number,
    effectiveDpr: number,
    fbWidth: number,
    fbHeight: number,
    isCoverageDiff = false,
    wipeoutEraseAlpha = false,
    colorOverride: readonly [number, number, number, number] = ZERO_COLOR_OVERRIDE,
  ): void {
    const gl = this._gl;
    const showTextInt = this._showText ? 1 : 0;

    const triSlice = slot.opaqueTriRanges.get(viewportId);
    const hairSlice = slot.opaqueHairlineRanges.get(viewportId);
    if ((triSlice && triSlice.count > 0) || (hairSlice && hairSlice.count > 0)) {
      const u = this._useSceneProg(this._ctx.flatProg, rteToClip, lightBg, enforceContrast, bg, colorOverride, viewportId, 1);
      gl.uniform1i(u['u_showText'] ?? null, showTextInt);
      gl.uniform1i(u['u_wipeoutEraseAlpha'] ?? null, wipeoutEraseAlpha ? 1 : 0);

      if (triSlice && triSlice.count > 0) {
        gl.uniform1i(u['u_allowWipeout'] ?? null, 1);
        gl.uniform1i(u['u_renderMode'] ?? null, isCoverageDiff ? 1 : 0);
        gl.bindVertexArray(slot.opaqueTriVao);
        gl.drawArrays(gl.TRIANGLES, triSlice.start * 3, triSlice.count * 3);
        gl.bindVertexArray(null);
      }

      if (hairSlice && hairSlice.count > 0) {
        gl.uniform1i(u['u_allowWipeout'] ?? null, 0);
        gl.uniform1i(u['u_renderMode'] ?? null, isCoverageDiff ? 2 : 0);
        gl.bindVertexArray(slot.opaqueHairlineVao);
        gl.drawArrays(gl.LINES ?? 0x0001, hairSlice.start * 2, hairSlice.count * 2);
        gl.bindVertexArray(null);
      }
    }

    const dotSlice = slot.opaqueDotRanges.get(viewportId);
    if (dotSlice && dotSlice.count > 0) {
      const u = this._useSceneProg(this._ctx.dotProg, rteToClip, lightBg, enforceContrast, bg, colorOverride, viewportId, 1, isCoverageDiff ? 2 : 0);
      this._bindLwtUniforms(u, effectiveDpr);

      gl.bindVertexArray(slot.opaqueDotVao);
      gl.drawArrays(gl.POINTS ?? 0x0000, dotSlice.start, dotSlice.count);
      gl.bindVertexArray(null);
    }

    const lineSlice = slot.opaqueLineRanges.get(viewportId);
    if (lineSlice && lineSlice.count > 0) {
      const u = this._useSceneProg(this._ctx.lineProg, rteToClip, lightBg, enforceContrast, bg, colorOverride, viewportId, 1, isCoverageDiff ? 2 : 0);
      gl.uniform2f(u['u_viewportPx'] ?? null, fbWidth, fbHeight);
      this._bindLwtUniforms(u, effectiveDpr);

      gl.bindVertexArray(slot.opaqueLineVao);
      if (lineSlice.start > 0) {
        this._rebindLineOffset(slot.opaqueLineVbo, lineSlice.start * XCF_LIN0_RECORD_BYTES);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, lineSlice.count);
        this._rebindLineOffset(slot.opaqueLineVbo, 0);
      } else {
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, lineSlice.count);
      }
      gl.bindVertexArray(null);
    }
  }

  private _drawOpaqueForViewport(
    scene: SceneGpuResident,
    viewportId: number,
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    enforceContrast: number,
    effectiveDpr: number,
    fbWidth: number,
    fbHeight: number,
    vpStencilActive: boolean,
    isCoverageDiff = false,
    wipeoutEraseAlpha = false,
    colorOverride: readonly [number, number, number, number] = ZERO_COLOR_OVERRIDE,
    baseSlotOnly = false,
    monochrome = false,
  ): void {
    // 1. Opaque IMG0 records for this viewport (depth test + depth write enabled).
    for (const img of scene.images) {
      if (img.viewportId !== viewportId) continue;
      const isOpaque = img.alpha === 255 && (img.flags & IMG_FLAG_TRANSPARENT) === 0;
      if (!isOpaque) continue;
      this._drawImageRecord(
        scene,
        img,
        rteToClip,
        bg,
        lightBg,
        enforceContrast,
        vpStencilActive,
        true,
        isCoverageDiff,
        colorOverride,
        monochrome,
      );
    }

    // 2. Base slot (Compact or LOD0)
    if (scene.baseSlot) {
      this._drawOpaqueSlotForViewport(
        scene.baseSlot,
        viewportId,
        rteToClip,
        bg,
        lightBg,
        enforceContrast,
        effectiveDpr,
        fbWidth,
        fbHeight,
        isCoverageDiff,
        wipeoutEraseAlpha,
        colorOverride,
      );
    }

    // 3. All mounted ProgressiveTile slots (skipped when `baseSlotOnly` requests symmetric LOD0 hotspot diff).
    if (!baseSlotOnly) {
      for (const slot of scene.tileSlots.values()) {
        this._drawOpaqueSlotForViewport(
          slot,
          viewportId,
          rteToClip,
          bg,
          lightBg,
          enforceContrast,
          effectiveDpr,
          fbWidth,
          fbHeight,
          isCoverageDiff,
          wipeoutEraseAlpha,
          colorOverride,
        );
      }
    }
  }

  private _ensureTextScratchBytes(neededBytes: number): void {
    const capped = Math.min(MAX_TEXT_SCRATCH_BYTES, neededBytes);
    if (this._textScratchBytes.byteLength >= capped) return;
    let next = Math.max(64 * 1024, this._textScratchBytes.byteLength);
    while (next < capped) next = Math.min(MAX_TEXT_SCRATCH_BYTES, next * 2);
    this._textScratchBytes = new ArrayBuffer(next);
  }

  private _ensureTextVboCapacity(scene: SceneGpuResident, byteLen: number): void {
    if (!scene._textVbo || byteLen <= scene._textVboByteCapacity) return;
    const gl = this._gl;
    scene._textVboByteCapacity = Math.max(byteLen, scene._textVboByteCapacity * 2, 65536);
    scene._uploadBufferData(gl.ARRAY_BUFFER, scene._textVbo, scene._textVboByteCapacity, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  private _tryPrepareTextCache(
    scene: SceneGpuResident,
    camera: CadCamera,
    effectiveScale = camera.scale,
  ): boolean {
    const atlas = this._ctx.glyphAtlas;
    const atlasTex = atlas.getTexture();
    if (!atlasTex || !scene._textVbo) return false;

    const scaleKey = effectiveScale.toPrecision(6);
    const baseKey = `${scene._sceneGen}:${scaleKey}:${camera.dpr}:${atlas.getGeneration()}`;
    if (scene._textCacheKey === baseKey) {
      return true;
    }

    let totalVisibleChars = 0;
    for (const batch of scene.pass2Batches) {
      if (batch.kind !== 'text') continue;
      for (const run of batch.runs) {
        const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * effectiveScale;
        if (Number.isFinite(screenCssHeight) && screenCssHeight >= SUBPIXEL_TEXT_CULL_PX) {
          totalVisibleChars += run.text.length;
        }
      }
    }

    if (totalVisibleChars > MAX_QUADS_PER_FLUSH) {
      scene._textCacheKey = null;
      scene._textCacheSlices.clear();
      return false;
    }

    if (totalVisibleChars === 0) {
      scene._textCacheSlices.clear();
      scene._textCacheKey = baseKey;
      return true;
    }

    this._ensureTextScratchBytes(totalVisibleChars * TEXT_VERTS_PER_QUAD * TEXT_VERTEX_STRIDE);

    // Retry once if 4->8 expansion or LRU eviction incremented atlas generation mid-build.
    for (let attempt = 0; attempt < 2; attempt += 1) {
      const startGen = atlas.getGeneration();
      const dv = new DataView(this._textScratchBytes);
      const u8 = new Uint8Array(this._textScratchBytes);
      const slices = new Map<number, CachedTextBatchSlice>();
      let totalVerts = 0;
      let generationChanged = false;

      outer: for (const batch of scene.pass2Batches) {
        if (batch.kind !== 'text') continue;
        const startVert = totalVerts;
        for (const run of batch.runs) {
          const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * effectiveScale;
          if (!Number.isFinite(screenCssHeight) || screenCssHeight < SUBPIXEL_TEXT_CULL_PX) {
            continue;
          }
          const bucket = selectQuantizedFontBucket(screenCssHeight * camera.dpr);
          const fontStyle: GlyphFontStyle = {
            fontFamily: run.fontFamily,
            bold: (run.decorFlags & TEXT_DECOR_BOLD) !== 0,
            italic: (run.decorFlags & TEXT_DECOR_ITALIC) !== 0,
          };
          const isFixedHalfwidth = isFixedHalfwidthCjkFamily(run.fontFamily);
          let cursorU = 0;
          for (const ch of run.text) {
            const res = atlas.lookupOrRasterize(ch, bucket, fontStyle);
            if (atlas.getGeneration() !== startGen) {
              generationChanged = true;
              break outer;
            }
            if (res.status === 'atlas-full') {
              scene._textCacheKey = null;
              scene._textCacheSlices.clear();
              return false;
            }
            if (res.status !== 'ok') continue;
            const m = res.metrics;
            const cadAdvance = computeCadCharAdvanceNorm(run.fontFamily, ch);
            if (m.widthNorm > 0 && m.heightNorm > 0) {
              writeGlyphQuadVertices(
                dv,
                u8,
                totalVerts,
                run,
                cursorU,
                m,
                cadAdvance,
                isFixedHalfwidth,
              );
              totalVerts += TEXT_VERTS_PER_QUAD;
            }
            cursorU += cadAdvance;
          }
        }
        slices.set(batch.batchIdx, { _startVert: startVert, _vertCount: totalVerts - startVert });
      }

      if (generationChanged) {
        continue;
      }

      if (totalVerts > 0) {
        const byteLen = totalVerts * TEXT_VERTEX_STRIDE;
        this._ensureTextVboCapacity(scene, byteLen);
        const gl = this._gl;
        gl.bindBuffer(gl.ARRAY_BUFFER, scene._textVbo);
        gl.bufferSubData(gl.ARRAY_BUFFER, 0, new Uint8Array(this._textScratchBytes, 0, byteLen));
        gl.bindBuffer(gl.ARRAY_BUFFER, null);
      }

      scene._textCacheSlices = slices;
      scene._textCacheKey = `${scene._sceneGen}:${scaleKey}:${camera.dpr}:${atlas.getGeneration()}`;
      return true;
    }

    scene._textCacheKey = null;
    scene._textCacheSlices.clear();
    return false;
  }

  private _drawTextVertices(
    scene: SceneGpuResident,
    startVert: number,
    vertCount: number,
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    enforceContrast: number,
    isCoverageDiff = false,
    colorOverride: readonly [number, number, number, number] = ZERO_COLOR_OVERRIDE,
  ): void {
    const atlas = this._ctx.glyphAtlas;
    const atlasTex = atlas.getTexture();
    if (!atlasTex || vertCount <= 0 || !scene._textVao) return;
    const gl = this._gl;
    const texTarget = atlas.isArrayTexture()
      ? (gl.TEXTURE_2D_ARRAY ?? 0x8c1a)
      : gl.TEXTURE_2D;

    const u = this._useSceneProg(this._ctx.textProg, rteToClip, lightBg, enforceContrast, bg, colorOverride, undefined, undefined, isCoverageDiff ? 2 : 0);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(texTarget, atlasTex);
    gl.uniform1i(u['u_atlas'] ?? null, 0);

    gl.bindVertexArray(scene._textVao);
    gl.drawArrays(gl.TRIANGLES, startVert, vertCount);
    gl.bindVertexArray(null);
    gl.bindTexture(texTarget, null);
  }

  private _flushDynamicTextChunk(
    scene: SceneGpuResident,
    vertCount: number,
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    enforceContrast: number,
    isCoverageDiff = false,
    colorOverride: readonly [number, number, number, number] = ZERO_COLOR_OVERRIDE,
  ): void {
    if (vertCount <= 0 || !scene._textVbo) return;
    const byteLen = vertCount * TEXT_VERTEX_STRIDE;
    this._ensureTextVboCapacity(scene, byteLen);
    const gl = this._gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, scene._textVbo);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, new Uint8Array(this._textScratchBytes, 0, byteLen));
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    this._drawTextVertices(
      scene,
      0,
      vertCount,
      rteToClip,
      bg,
      lightBg,
      enforceContrast,
      isCoverageDiff,
      colorOverride,
    );
  }

  private drawTextBatchStreaming(
    scene: SceneGpuResident,
    runs: readonly ParsedTextRun[],
    rteToClip: Float32Array,
    bg: readonly [number, number, number, number],
    lightBg: number,
    enforceContrast: number,
    camera: CadCamera,
    effectiveScale = camera.scale,
    isCoverageDiff = false,
    colorOverride: readonly [number, number, number, number] = ZERO_COLOR_OVERRIDE,
  ): void {
    const atlas = this._ctx.glyphAtlas;
    if (!atlas.getTexture() || runs.length === 0) return;

    let visibleChars = 0;
    for (const run of runs) {
      const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * effectiveScale;
      if (Number.isFinite(screenCssHeight) && screenCssHeight >= SUBPIXEL_TEXT_CULL_PX) {
        visibleChars += run.text.length;
      }
    }
    if (visibleChars === 0) return;

    const STREAM_CHUNK_QUADS = 256;
    const chunkMaxQuads = Math.min(visibleChars, Math.min(MAX_QUADS_PER_FLUSH, STREAM_CHUNK_QUADS));
    this._ensureTextScratchBytes(chunkMaxQuads * TEXT_VERTS_PER_QUAD * TEXT_VERTEX_STRIDE);
    const dv = new DataView(this._textScratchBytes);
    const u8 = new Uint8Array(this._textScratchBytes);
    const maxVerts = Math.min(
      chunkMaxQuads * TEXT_VERTS_PER_QUAD,
      Math.floor(this._textScratchBytes.byteLength / TEXT_VERTEX_STRIDE),
    );

    // Pre-split visible runs into scalar arrays so chunk replays index Unicode scalars accurately.
    const visibleRuns: Array<{
      run: ParsedTextRun;
      bucket: ReturnType<typeof selectQuantizedFontBucket>;
      fontStyle: GlyphFontStyle;
      isFixedHalfwidth: boolean;
      chars: string[];
    }> = [];
    for (const run of runs) {
      const screenCssHeight = Math.hypot(run.basisVx, run.basisVy) * effectiveScale;
      if (!Number.isFinite(screenCssHeight) || screenCssHeight < SUBPIXEL_TEXT_CULL_PX) {
        continue;
      }
      visibleRuns.push({
        run,
        bucket: selectQuantizedFontBucket(screenCssHeight * camera.dpr),
        fontStyle: {
          fontFamily: run.fontFamily,
          bold: (run.decorFlags & TEXT_DECOR_BOLD) !== 0,
          italic: (run.decorFlags & TEXT_DECOR_ITALIC) !== 0,
        },
        isFixedHalfwidth: isFixedHalfwidthCjkFamily(run.fontFamily),
        chars: Array.from(run.text),
      });
    }
    if (visibleRuns.length === 0) return;

    let vertCount = 0;
    let runIdx = 0;
    let charIdx = 0;
    let cursorU = 0;

    let chunkStartRunIdx = 0;
    let chunkStartCharIdx = 0;
    let chunkStartCursorU = 0;
    let chunkReplays = 0;

    while (runIdx < visibleRuns.length) {
      const entry = visibleRuns[runIdx]!;
      if (charIdx >= entry.chars.length) {
        runIdx += 1;
        charIdx = 0;
        cursorU = 0;
        continue;
      }

      const ch = entry.chars[charIdx]!;
      const prevGen = atlas.getGeneration();
      let res = atlas.lookupOrRasterize(ch, entry.bucket, entry.fontStyle);

      if (atlas.getGeneration() !== prevGen) {
        scene._textCacheKey = null;
        scene._textCacheSlices.clear();
        if (vertCount > 0 && chunkReplays < 2) {
          // Both 4->8 layer expansion (re-creates cleared 8-layer texture) and 8-page LRU eviction
          // invalidate buffered quads in this unflushed chunk: replay cleanly from chunk start.
          vertCount = 0;
          runIdx = chunkStartRunIdx;
          charIdx = chunkStartCharIdx;
          cursorU = chunkStartCursorU;
          chunkReplays += 1;
          continue;
        }
      }

      if (res.status === 'atlas-full') {
        if (vertCount > 0) {
          this._flushDynamicTextChunk(
            scene,
            vertCount,
            rteToClip,
            bg,
            lightBg,
            enforceContrast,
            isCoverageDiff,
            colorOverride,
          );
          vertCount = 0;
        }
        atlas.reset();
        scene._textCacheKey = null;
        scene._textCacheSlices.clear();
        chunkStartRunIdx = runIdx;
        chunkStartCharIdx = charIdx;
        chunkStartCursorU = cursorU;
        chunkReplays = 0;
        res = atlas.lookupOrRasterize(ch, entry.bucket, entry.fontStyle);
      }

      if (res.status === 'ok') {
        const m = res.metrics;
        const cadAdvance = computeCadCharAdvanceNorm(entry.run.fontFamily, ch);
        if (m.widthNorm > 0 && m.heightNorm > 0) {
          if (vertCount + TEXT_VERTS_PER_QUAD > maxVerts) {
            this._flushDynamicTextChunk(
              scene,
              vertCount,
              rteToClip,
              bg,
              lightBg,
              enforceContrast,
              isCoverageDiff,
              colorOverride,
            );
            vertCount = 0;
            chunkStartRunIdx = runIdx;
            chunkStartCharIdx = charIdx;
            chunkStartCursorU = cursorU;
            chunkReplays = 0;
          }
          writeGlyphQuadVertices(
            dv,
            u8,
            vertCount,
            entry.run,
            cursorU,
            m,
            cadAdvance,
            entry.isFixedHalfwidth,
          );
          vertCount += TEXT_VERTS_PER_QUAD;
        }
        cursorU += cadAdvance;
      }

      charIdx += 1;
    }

    if (vertCount > 0) {
      this._flushDynamicTextChunk(
        scene,
        vertCount,
        rteToClip,
        bg,
        lightBg,
        enforceContrast,
        isCoverageDiff,
        colorOverride,
      );
    }
  }

  private _getThemeBackgroundRgba(): readonly [number, number, number, number] {
    return this._theme === 'light'
      ? LIGHT_BG_RGBA
      : this._theme === 'gray'
        ? GRAY_BG_RGBA
        : DARK_BG_RGBA;
  }

  private _ensureSceneReadyForComposite(sceneKey: string): SceneGpuResident | null {
    const scene = this._ownedScenes.get(sceneKey) ?? this._resourcePool?.getScene<SceneGpuResident>(sceneKey) ?? null;
    if (!scene) return null;
    const cutoff = computeHairlineCutoff01mm(this._lineweightScale);
    if (scene.getContextGenerationBuilt() !== this._ctx.getContextGeneration()) {
      scene._invalidateForContextLoss();
    }
    if (!scene.isGpuResident()) {
      scene.restoreGpuResources(cutoff);
      this._resourcePool?.notifySceneBytesChanged(sceneKey);
    } else {
      scene._reBucketHairlinesIfNeeded(cutoff);
    }
    return scene;
  }

  private _renderSceneToTargetFbo(
    scene: SceneGpuResident,
    camera: CadCamera,
    targetFbo: WebGLFramebuffer,
    w: number,
    h: number,
    resolveToCanvas: boolean,
    passOpts?: SceneRenderPassOptions,
  ): void {
    const gl = this._gl;
    if (this._ctx.isContextLost() || !scene.isGpuResident()) return;

    if (!passOpts?.skipGlyphFrameTick) {
      this._frameCounter += 1;
      this._ctx.glyphAtlas.setCurrentFrame(this._frameCounter);
    }

    const isCoverageDiff = passOpts?.renderMode === 'coverage-diff';
    const wipeoutEraseAlpha = Boolean(passOpts?.wipeoutEraseAlpha);
    const baseSlotOnly = Boolean(passOpts?.baseSlotOnly);
    const monochrome = Boolean(passOpts?.monochrome);
    const usePaperLight = passOpts?.paperThemeOverride === 'light' || monochrome;
    const colorOverride: readonly [number, number, number, number] =
      passOpts?.colorOverride ?? (monochrome ? [0, 0, 0, 1] : ZERO_COLOR_OVERRIDE);
    const effectiveScale = passOpts?.effectiveScale ?? camera.scale;
    const effectiveDpr = passOpts?.effectiveDpr ?? camera.dpr;
    const rotationSin = passOpts?.rotationSin ?? Math.sin(camera.rotationRad);

    const rteToClip = passOpts?.rteToClipOverride ?? camera.getRteToClipMatrix3(this._rteToClipMat);
    const bg: readonly [number, number, number, number] = usePaperLight
      ? [1, 1, 1, 1]
      : this._getThemeBackgroundRgba();
    const clearRgba = passOpts?.clearColor ?? (isCoverageDiff ? TRANSPARENT_CLEAR_RGBA : bg);
    const lightBg = usePaperLight ? 1 : this._theme === 'light' ? 1 : 0;
    const enforceContrast = usePaperLight ? 0 : this._theme === 'gray' ? 1 : 0;

    // Bind target FBO and explicitly disable SCISSOR_TEST & STENCIL_TEST immediately before clear.
    gl.bindFramebuffer(gl.FRAMEBUFFER, targetFbo);
    gl.viewport(0, 0, w, h);
    this._disableClip();
    gl.colorMask(true, true, true, true);
    gl.depthMask(true);
    gl.stencilMask(0xff);
    gl.clearColor(clearRgba[0], clearRgba[1], clearRgba[2], clearRgba[3]);
    gl.clearDepth(1.0);
    gl.clearStencil(0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);

    if (scene._layerUbo) {
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, scene._layerUbo);
    }

    // ==================== PASS 1: OPAQUE (depthTest=true, depthMask=true) ====================
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(true);
    gl.disable(gl.BLEND);

    this._drawOpaqueForViewport(
      scene,
      0,
      rteToClip,
      bg,
      lightBg,
      enforceContrast,
      effectiveDpr,
      w,
      h,
      false,
      isCoverageDiff,
      wipeoutEraseAlpha,
      colorOverride,
      baseSlotOnly,
      monochrome,
    );

    for (const vp of scene._viewports) {
      const clip = this._activateViewportClip(scene, vp, camera, rteToClip, w, h, true, rotationSin);
      if (clip.visible) {
        this._drawOpaqueForViewport(
          scene,
          vp.viewportId,
          rteToClip,
          bg,
          lightBg,
          enforceContrast,
          effectiveDpr,
          w,
          h,
          clip.stencilActive,
          isCoverageDiff,
          wipeoutEraseAlpha,
          colorOverride,
          baseSlotOnly,
          monochrome,
        );
      }
      this._disableClip();
    }

    // ==================== PASS 2: BLENDED on SAME FBO (depthTest=true, depthMask=false) ====================
    if (scene._pass2Dirty) {
      scene.rebuildPass2Batches();
    }
    if (scene.pass2Batches.length > 0) {
      const useCachedText = this._showText
        ? this._tryPrepareTextCache(scene, camera, effectiveScale)
        : false;

      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      if (isCoverageDiff) {
        gl.blendEquation?.(gl.MAX ?? 0x8008);
        gl.blendFuncSeparate(gl.ONE, gl.ONE, gl.ONE, gl.ONE);
      } else {
        gl.blendFuncSeparate(
          gl.SRC_ALPHA,
          gl.ONE_MINUS_SRC_ALPHA,
          gl.ONE,
          gl.ONE_MINUS_SRC_ALPHA,
        );
      }

      try {
        let activeClipVp = -1;
        let clipVisible = true;
        let vpStencilActive = false;

        for (const batch of scene.pass2Batches) {
          if (batch.kind === 'text' && !this._showText) {
            continue;
          }
          if (
            baseSlotOnly &&
            (batch.kind === 'tri' || batch.kind === 'line' || batch.kind === 'text') &&
            batch.slotId >= 0
          ) {
            continue;
          }
          if (batch.viewportId !== activeClipVp) {
            this._disableClip();
            activeClipVp = batch.viewportId;
            if (batch.viewportId === 0) {
              clipVisible = true;
              vpStencilActive = false;
            } else {
              const vp = scene._viewportById.get(batch.viewportId);
              if (vp) {
                const clip = this._activateViewportClip(
                  scene,
                  vp,
                  camera,
                  rteToClip,
                  w,
                  h,
                  false,
                  rotationSin,
                );
                clipVisible = clip.visible;
                vpStencilActive = clip.stencilActive;
              } else {
                clipVisible = false;
                vpStencilActive = false;
              }
            }
          }
          if (!clipVisible) continue;

          if (batch.kind === 'tri') {
            const slot = batch.slotId === -1 ? scene.baseSlot : scene.tileSlots.get(batch.slotId);
            if (!slot || slot.transTriMeta.length === 0) continue;
            const u = this._useSceneProg(this._ctx.triProg, rteToClip, lightBg, enforceContrast, bg, colorOverride, batch.viewportId, 0, isCoverageDiff ? 1 : 0);
            gl.uniform1i(u['u_wipeoutEraseAlpha'] ?? null, wipeoutEraseAlpha ? 1 : 0);

            gl.bindVertexArray(slot.transTriVao);
            if (batch.start > 0) {
              this._rebindTriOffset(slot.transTriVbo, batch.start * XCF_TRI0_RECORD_BYTES);
              gl.drawArraysInstanced(gl.TRIANGLES, 0, 3, batch.count);
              this._rebindTriOffset(slot.transTriVbo, 0);
            } else {
              gl.drawArraysInstanced(gl.TRIANGLES, 0, 3, batch.count);
            }
            gl.bindVertexArray(null);
          } else if (batch.kind === 'line') {
            const slot = batch.slotId === -1 ? scene.baseSlot : scene.tileSlots.get(batch.slotId);
            if (!slot || slot.transLineMeta.length === 0) continue;
            const u = this._useSceneProg(this._ctx.lineProg, rteToClip, lightBg, enforceContrast, bg, colorOverride, batch.viewportId, 0, isCoverageDiff ? 2 : 0);
            gl.uniform2f(u['u_viewportPx'] ?? null, w, h);
            this._bindLwtUniforms(u, effectiveDpr);

            gl.bindVertexArray(slot.transLineVao);
            if (batch.start > 0) {
              this._rebindLineOffset(slot.transLineVbo, batch.start * XCF_LIN0_RECORD_BYTES);
              gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, batch.count);
              this._rebindLineOffset(slot.transLineVbo, 0);
            } else {
              gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, batch.count);
            }
            gl.bindVertexArray(null);
          } else if (batch.kind === 'image') {
            const img = scene.images[batch.imageIdx];
            if (img) {
              this._drawImageRecord(
                scene,
                img,
                rteToClip,
                bg,
                lightBg,
                enforceContrast,
                vpStencilActive,
                false,
                isCoverageDiff,
                colorOverride,
                monochrome,
              );
            }
          } else if (batch.kind === 'text') {
            if (useCachedText) {
              const slice = scene._textCacheSlices.get(batch.batchIdx);
              if (slice && slice._vertCount > 0) {
                this._drawTextVertices(
                  scene,
                  slice._startVert,
                  slice._vertCount,
                  rteToClip,
                  bg,
                  lightBg,
                  enforceContrast,
                  isCoverageDiff,
                  colorOverride,
                );
              }
            } else {
              this.drawTextBatchStreaming(
                scene,
                batch.runs,
                rteToClip,
                bg,
                lightBg,
                enforceContrast,
                camera,
                effectiveScale,
                isCoverageDiff,
                colorOverride,
              );
            }
          }
        }
      } finally {
        if (isCoverageDiff) {
          gl.blendEquation?.(gl.FUNC_ADD ?? 0x8006);
        }
        this._disableClip();
        gl.disable(gl.BLEND);
        gl.depthMask(true);
      }
    }

    if (resolveToCanvas) {
      // ==================== SINGLE RESOLVE BLIT: fboMsaa -> fboResolve -> canvas ====================
      this._disableClip();
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this._ctx.fboMsaa);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this._ctx.fboResolve);
      gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this._ctx.fboResolve);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
      gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.stencilMask(0xff);
    gl.depthMask(true);
  }

  /** Renders a complete frame through Pass 1 (opaque) + Pass 2 (blended) on shared `fboMsaa`, then resolves. */
  render(camera: CadCamera, pixelWidth: number, pixelHeight: number): void {
    if (this._disposed || this._ctx.isContextLost()) return;
    const w = Math.max(1, Math.floor(pixelWidth));
    const h = Math.max(1, Math.floor(pixelHeight));
    this._ctx.ensureFramebuffers(w, h);
    this._renderSceneToTargetFbo(this._activeScene, camera, this._ctx.fboMsaa, w, h, true);
  }

  /** Returns the number of `renderDiffCompare` frames served from cached `texCompareA/B` coverage. */
  getCompareCoverageCacheHits(): number {
    return this._compareCoverageCacheHits;
  }

  /** Returns true while an async GPU hotspot PBO readback is pending completion. */
  isHotspotScanInFlight(): boolean {
    return this._pendingHotspotUnionExtents !== null && !this._disposed && !this._ctx.isContextLost();
  }

  /**
   * Mode 1 (`Diff Mode`): Dual-Channel (`R` stroke + `G` fill) MSAA Coverage Diff pipeline.
   * Reuses `fboMsaa` and lazily allocated `texCompareA` / `texCompareB`, ticking `GlyphAtlas` ONCE per frame.
   * Caches `texCompareA`/`texCompareB` across curtain drags, visibility toggles, and palette updates.
   */
  renderDiffCompare(
    camera: CadCamera,
    pixelWidth: number,
    pixelHeight: number,
    config: DiffCompareConfig,
    compareDprScale?: number,
  ): void {
    if (this._disposed || this._ctx.isContextLost()) return;
    const canvasW = Math.max(1, Math.floor(pixelWidth));
    const canvasH = Math.max(1, Math.floor(pixelHeight));
    const effDpr =
      compareDprScale !== undefined && compareDprScale > 0
        ? Math.min(camera.dpr, compareDprScale)
        : camera.dpr;
    const fboW = Math.max(1, Math.round(camera.viewportWidth * effDpr));
    const fboH = Math.max(1, Math.round(camera.viewportHeight * effDpr));

    const sceneA = this._ensureSceneReadyForComposite(config.baseSceneKey);
    const sceneB = this._ensureSceneReadyForComposite(config.targetSceneKey);
    if (!sceneA || !sceneB) return;

    this._ctx.ensureFramebuffers(fboW, fboH);
    const compareBufs = this._ctx.ensureCompareTextures(fboW, fboH);
    const progs = this._ctx.ensureComparePrograms();
    const gl = this._gl;

    const coverageKeyBase = [
      config.baseSceneKey,
      config.targetSceneKey,
      fboW,
      fboH,
      effDpr,
      camera.centerX,
      camera.centerY,
      camera.scale,
      camera.rotationRad,
      camera.viewportWidth,
      camera.viewportHeight,
      sceneA._getCoverageCacheGen(),
      sceneB._getCoverageCacheGen(),
      config.alignment.scale,
      config.alignment.rotationRad,
      config.alignment.translationWcs[0],
      config.alignment.translationWcs[1],
      this._theme,
      this._showLineweight ? 1 : 0,
      this._lineweightScale,
      this._showText ? 1 : 0,
    ].join('|');
    const prePassCoverageKey = `${coverageKeyBase}|${this._ctx.glyphAtlas.getGeneration()}`;

    if (this._ctx.matchesCompareCoverageCache(this, prePassCoverageKey)) {
      this._compareCoverageCacheHits += 1;
    } else {
      this._frameCounter += 1;
      this._ctx.glyphAtlas.setCurrentFrame(this._frameCounter);

      // 1. Render Sheet A coverage into fboMsaa -> resolve & copy to texCompareA.
      const originA: [number, number] = sceneA._getRetainedBasePayload()?.head.originF64 ?? [
        camera.originX,
        camera.originY,
      ];
      const originB: [number, number] = sceneB._getRetainedBasePayload()?.head.originF64 ?? [
        sceneB.camera.originX,
        sceneB.camera.originY,
      ];
      const matA = computeAlignedRteToClipMatrix3(
        camera,
        originA,
        originA,
        createIdentityAlignment(),
        this._rteToClipMat,
      );
      this._renderSceneToTargetFbo(sceneA, camera, this._ctx.fboMsaa, fboW, fboH, false, {
        renderMode: 'coverage-diff',
        clearColor: TRANSPARENT_CLEAR_RGBA,
        rteToClipOverride: matA,
        effectiveDpr: effDpr,
        skipGlyphFrameTick: true,
      });
      this._resolveMsaaToCompareTex(fboW, fboH, compareBufs.texCompareA, compareBufs.fboCompareResolveA);

      // 2. Render Sheet B coverage with CPU f64 RTE alignment -> resolve & copy to texCompareB.
      const matB = computeAlignedRteToClipMatrix3(
        camera,
        originA,
        originB,
        config.alignment,
        this._alignedRteToClipMat,
      );
      this._renderSceneToTargetFbo(sceneB, camera, this._ctx.fboMsaa, fboW, fboH, false, {
        renderMode: 'coverage-diff',
        clearColor: TRANSPARENT_CLEAR_RGBA,
        rteToClipOverride: matB,
        effectiveScale: camera.scale * Math.max(1e-6, Math.abs(config.alignment.scale)),
        effectiveDpr: effDpr,
        rotationSin: Math.sin(camera.rotationRad + config.alignment.rotationRad),
        skipGlyphFrameTick: true,
      });
      this._resolveMsaaToCompareTex(fboW, fboH, compareBufs.texCompareB, compareBufs.fboCompareResolveB);
      this._ctx.setCompareCoverageCache(
        this,
        `${coverageKeyBase}|${this._ctx.glyphAtlas.getGeneration()}`,
      );
    }

    // 3. Fullscreen DPR-adaptive Diff Composite pass -> canvas.
    const bg = this._getThemeBackgroundRgba();
    const added = config.palette?.addedRgba ?? DEFAULT_DIFF_PALETTE.addedRgba;
    const removed = config.palette?.removedRgba ?? DEFAULT_DIFF_PALETTE.removedRgba;
    const unchanged = config.palette?.unchangedRgba ?? DEFAULT_DIFF_PALETTE.unchangedRgba;

    this._beginFullscreenPass(null, canvasW, canvasH, false);

    const diffProg = progs.diffCompositeProg;
    this._bindDiffInputs(diffProg, compareBufs.texCompareA, compareBufs.texCompareB, fboW, fboH, effDpr);
    gl.uniform4f(diffProg.uniforms['u_bgColor'] ?? null, bg[0], bg[1], bg[2], bg[3]);
    gl.uniform4f(diffProg.uniforms['u_colorAdded'] ?? null, added[0], added[1], added[2], added[3]);
    gl.uniform4f(diffProg.uniforms['u_colorRemoved'] ?? null, removed[0], removed[1], removed[2], removed[3]);
    gl.uniform4f(diffProg.uniforms['u_colorUnchanged'] ?? null, unchanged[0], unchanged[1], unchanged[2], unchanged[3]);
    gl.uniform1i(diffProg.uniforms['u_showAdded'] ?? null, config.visibility.added ? 1 : 0);
    gl.uniform1i(diffProg.uniforms['u_showRemoved'] ?? null, config.visibility.removed ? 1 : 0);
    gl.uniform1i(diffProg.uniforms['u_showUnchanged'] ?? null, config.visibility.unchanged ? 1 : 0);
    gl.uniform1i(diffProg.uniforms['u_curtainEnabled'] ?? null, config.curtainEnabled ? 1 : 0);
    gl.uniform1f(diffProg.uniforms['u_curtainX'] ?? null, Math.min(1, Math.max(0, config.curtainX)));
    gl.uniform1i(diffProg.uniforms['u_hotspotEncode'] ?? null, 0);

    this._drawFullscreenTri(progs.fullscreenVao);
    this._unbindDiffTextures();
    gl.depthMask(true);
  }

  /**
   * Mode 2 (`Multi-Overlay Mode`, up to 4 sheets):
   * Reuses `texCompareA` as `texSheetScratch` and `texCompareB` as `texOverlayAccum`,
   * resolving each visible sheet in `fboMsaa` (with `u_wipeoutEraseAlpha = 1` for `k > 0`)
   * and compositing once with `u_opacityScale` onto `texOverlayAccum`.
   */
  renderMultiOverlay(
    camera: CadCamera,
    pixelWidth: number,
    pixelHeight: number,
    config: MultiOverlayConfig,
    compareDprScale?: number,
  ): void {
    if (this._disposed || this._ctx.isContextLost()) return;
    const canvasW = Math.max(1, Math.floor(pixelWidth));
    const canvasH = Math.max(1, Math.floor(pixelHeight));
    const effDpr =
      compareDprScale !== undefined && compareDprScale > 0
        ? Math.min(camera.dpr, compareDprScale)
        : camera.dpr;
    const fboW = Math.max(1, Math.round(camera.viewportWidth * effDpr));
    const fboH = Math.max(1, Math.round(camera.viewportHeight * effDpr));

    // Invalidate diff coverage cache because Multi-Overlay reuses texCompareA/texCompareB.
    this._ctx.invalidateCompareCoverageCache();

    this._frameCounter += 1;
    this._ctx.glyphAtlas.setCurrentFrame(this._frameCounter);

    this._ctx.ensureFramebuffers(fboW, fboH);
    const bufs = this._ctx.ensureCompareTextures(fboW, fboH);
    const progs = this._ctx.ensureComparePrograms();
    const gl = this._gl;
    const bg = this._getThemeBackgroundRgba();

    // Clear texOverlayAccum (`fboCompareResolveB`) to background color.
    gl.bindFramebuffer(gl.FRAMEBUFFER, bufs.fboCompareResolveB);
    gl.viewport(0, 0, fboW, fboH);
    this._disableClip();
    gl.colorMask(true, true, true, true);
    gl.clearColor(bg[0], bg[1], bg[2], 1.0);
    gl.clear(gl.COLOR_BUFFER_BIT);

    const baseSheet = config.sheets[0];
    const baseScene = baseSheet ? this._ensureSceneReadyForComposite(baseSheet.sceneKey) : null;
    const originA: [number, number] = baseScene?._getRetainedBasePayload()?.head.originF64 ?? [
      camera.originX,
      camera.originY,
    ];

    const overlayProg = progs.overlayCompositeProg;
    const maxSheets = Math.min(4, config.sheets.length);

    for (let k = 0; k < maxSheets; k += 1) {
      const sheetCfg = config.sheets[k]!;
      if (!sheetCfg.visible || sheetCfg.opacity <= 0.001) continue;
      const scene = this._ensureSceneReadyForComposite(sheetCfg.sceneKey);
      if (!scene) continue;

      const originK: [number, number] = scene._getRetainedBasePayload()?.head.originF64 ?? [
        scene.camera.originX,
        scene.camera.originY,
      ];
      const matK =
        k === 0
          ? computeAlignedRteToClipMatrix3(
              camera,
              originA,
              originA,
              createIdentityAlignment(),
              this._rteToClipMat,
            )
          : computeAlignedRteToClipMatrix3(
              camera,
              originA,
              originK,
              sheetCfg.alignment,
              this._alignedRteToClipMat,
            );

      this._renderSceneToTargetFbo(scene, camera, this._ctx.fboMsaa, fboW, fboH, false, {
        renderMode: 'normal',
        clearColor: TRANSPARENT_CLEAR_RGBA,
        wipeoutEraseAlpha: k > 0,
        colorOverride: sheetCfg.tintRgba,
        rteToClipOverride: matK,
        effectiveScale:
          k === 0
            ? camera.scale
            : camera.scale * Math.max(1e-6, Math.abs(sheetCfg.alignment.scale)),
        effectiveDpr: effDpr,
        rotationSin:
          k === 0
            ? Math.sin(camera.rotationRad)
            : Math.sin(camera.rotationRad + sheetCfg.alignment.rotationRad),
        skipGlyphFrameTick: true,
      });

      // Resolve sheet k via fboMsaa -> fboResolve -> copyTexSubImage2D into texSheetScratch (`texCompareA`).
      this._resolveMsaaToCompareTex(fboW, fboH, bufs.texCompareA, bufs.fboCompareResolveA);

      // Composite premultiplied texSheetScratch onto texOverlayAccum (`fboCompareResolveB`) with u_opacityScale.
      this._beginFullscreenPass(bufs.fboCompareResolveB, fboW, fboH, true);
      gl.blendEquation?.(gl.FUNC_ADD ?? 0x8006);
      gl.blendFuncSeparate(gl.ONE, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      this._drawOverlayQuad(overlayProg, progs.fullscreenVao, bufs.texCompareA, Math.min(1, Math.max(0, sheetCfg.opacity)));
      gl.disable(gl.BLEND);
    }

    // Present texOverlayAccum (`fboCompareResolveB`) to default canvas framebuffer.
    this._beginFullscreenPass(null, canvasW, canvasH, false);
    this._drawOverlayQuad(overlayProg, progs.fullscreenVao, bufs.texCompareB, 1.0);
    gl.depthMask(true);
  }

  /**
   * Full-extent Hotspot Detection (`512×512` coverage diff -> `8×8` GPU Max-Reduction `64×64` ->
   * async WebGL2 `PIXEL_PACK_BUFFER` + `gl.fenceSync` readback).
   */
  beginHotspotScan(
    baseSceneKey: string,
    targetSceneKey: string,
    alignment: SheetAlignmentTransform,
    unionExtentsWcs: readonly [number, number, number, number],
    baseSlotOnly = false,
  ): boolean {
    if (this._disposed || this._ctx.isContextLost()) return false;
    const sceneA = this._ensureSceneReadyForComposite(baseSceneKey);
    const sceneB = this._ensureSceneReadyForComposite(targetSceneKey);
    if (!sceneA || !sceneB) return false;

    const hs = this._ctx.ensureHotspotFramebuffers();
    const progs = this._ctx.ensureComparePrograms();
    const gl = this._gl;

    const originA: [number, number] = sceneA._getRetainedBasePayload()?.head.originF64 ?? [
      sceneA.camera.originX,
      sceneA.camera.originY,
    ];
    const originB: [number, number] = sceneB._getRetainedBasePayload()?.head.originF64 ?? [
      sceneB.camera.originX,
      sceneB.camera.originY,
    ];

    const hsCam = new CadCamera();
    hsCam.setViewport(HOTSPOT_RENDER_SIZE, HOTSPOT_RENDER_SIZE, 1);
    hsCam.setOrigin(originA);
    hsCam.fitExtents(unionExtentsWcs, 0.0);

    this._frameCounter += 1;
    this._ctx.glyphAtlas.setCurrentFrame(this._frameCounter);

    // 1. Render Sheet A full-extent coverage into texHotspotA (512x512).
    gl.bindFramebuffer(gl.FRAMEBUFFER, hs.fboHotspot512);
    gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, hs.texHotspotA, 0);
    this._renderSceneToTargetFbo(sceneA, hsCam, hs.fboHotspot512, hs.renderSize, hs.renderSize, false, {
      renderMode: 'coverage-diff',
      clearColor: TRANSPARENT_CLEAR_RGBA,
      effectiveDpr: 1,
      skipGlyphFrameTick: true,
      baseSlotOnly,
    });

    // 2. Render Sheet B full-extent coverage into texHotspotB (512x512).
    gl.bindFramebuffer(gl.FRAMEBUFFER, hs.fboHotspot512);
    gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, hs.texHotspotB, 0);
    const matB = computeAlignedRteToClipMatrix3(
      hsCam,
      originA,
      originB,
      alignment,
      this._alignedRteToClipMat,
    );
    this._renderSceneToTargetFbo(sceneB, hsCam, hs.fboHotspot512, hs.renderSize, hs.renderSize, false, {
      renderMode: 'coverage-diff',
      clearColor: TRANSPARENT_CLEAR_RGBA,
      rteToClipOverride: matB,
      effectiveScale: hsCam.scale * Math.max(1e-6, Math.abs(alignment.scale)),
      effectiveDpr: 1,
      rotationSin: Math.sin(alignment.rotationRad),
      skipGlyphFrameTick: true,
      baseSlotOnly,
    });

    // 3. Encode 512x512 diff mask into texHotspotDiff512 using diffCompositeProg (u_hotspotEncode = 1).
    gl.bindFramebuffer(gl.FRAMEBUFFER, hs.fboHotspot512);
    gl.framebufferTexture2D?.(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, hs.texHotspotDiff512, 0);
    this._beginFullscreenPass(hs.fboHotspot512, hs.renderSize, hs.renderSize, false);

    const diffProg = progs.diffCompositeProg;
    this._bindDiffInputs(diffProg, hs.texHotspotA, hs.texHotspotB, hs.renderSize, hs.renderSize, 1.0);
    gl.uniform1i(diffProg.uniforms['u_hotspotEncode'] ?? null, 1);
    gl.uniform1i(diffProg.uniforms['u_curtainEnabled'] ?? null, 0);
    gl.uniform1f(diffProg.uniforms['u_curtainX'] ?? null, 0.5);
    this._drawFullscreenTri(progs.fullscreenVao);

    // 4. GPU 8x8 Max-Reduction from 512x512 -> 64x64 fboHotspot64.
    gl.bindFramebuffer(gl.FRAMEBUFFER, hs.fboHotspot64);
    gl.viewport(0, 0, hs.gridSize, hs.gridSize);
    gl.useProgram(progs.hotspotReduceProg.program);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, hs.texHotspotDiff512);
    gl.uniform1i(progs.hotspotReduceProg.uniforms['u_sourceTex'] ?? null, 0);
    this._drawFullscreenTri(progs.fullscreenVao);
    this._unbindDiffTextures();

    // 5. Async WebGL2 PIXEL_PACK_BUFFER + gl.fenceSync readback (zero blocking stall).
    // Store the exact square-fitted `hsCam` f64 world bounds so non-square drawings decode accurately.
    const halfSpanWcs = (HOTSPOT_RENDER_SIZE * 0.5) / Math.max(1e-9, hsCam.scale);
    const scanToken = ++this._hotspotScanToken;
    this._pendingHotspotToken = scanToken;
    this._pendingHotspotUnionExtents = [
      hsCam.centerX - halfSpanWcs,
      hsCam.centerY - halfSpanWcs,
      hsCam.centerX + halfSpanWcs,
      hsCam.centerY + halfSpanWcs,
    ];
    this._pendingHotspotSyncFallbackRgba = null;

    gl.bindFramebuffer(gl.READ_FRAMEBUFFER ?? gl.FRAMEBUFFER, hs.fboHotspot64);
    if (
      hs.pboHotspot64 &&
      typeof gl.PIXEL_PACK_BUFFER === 'number' &&
      typeof gl.fenceSync === 'function' &&
      typeof gl.getBufferSubData === 'function'
    ) {
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, hs.pboHotspot64);
      gl.readPixels(0, 0, hs.gridSize, hs.gridSize, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, 0);
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
      const sync = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE ?? 0x9117, 0);
      this._ctx.setPendingHotspotSync(sync);
      if (!sync) {
        this._pendingHotspotUnionExtents = null;
        this._pendingHotspotToken = 0;
      }
      gl.flush?.();
    } else {
      const rgba = new Uint8Array(hs.gridSize * hs.gridSize * 4);
      if (typeof gl.readPixels === 'function') {
        gl.readPixels(0, 0, hs.gridSize, hs.gridSize, gl.RGBA ?? 0x1908, gl.UNSIGNED_BYTE, rgba);
      }
      this._pendingHotspotSyncFallbackRgba = rgba;
    }

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.depthMask(true);
    return this._pendingHotspotUnionExtents !== null;
  }

  /**
   * Non-blocking poll for async PBO hotspot readback.
   * Returns `DiffHotspot[]` once `gl.clientWaitSync` signals ready (or `[]` if aborted/lost),
   * or `null` while still in flight.
   */
  pollHotspotScanResult(): DiffHotspot[] | null {
    if (this._disposed || this._ctx.isContextLost()) {
      this._pendingHotspotUnionExtents = null;
      this._pendingHotspotSyncFallbackRgba = null;
      this._pendingHotspotToken = 0;
      return [];
    }
    if (!this._pendingHotspotUnionExtents || this._pendingHotspotToken !== this._hotspotScanToken) {
      return null;
    }
    const extents = this._pendingHotspotUnionExtents;

    if (this._pendingHotspotSyncFallbackRgba) {
      const rgba = this._pendingHotspotSyncFallbackRgba;
      this._pendingHotspotSyncFallbackRgba = null;
      this._pendingHotspotUnionExtents = null;
      this._pendingHotspotToken = 0;
      return extractHotspotsFromGrid64(rgba, extents, HOTSPOT_GRID_SIZE);
    }

    const sync = this._ctx.getPendingHotspotSync();
    if (!sync) {
      this._pendingHotspotUnionExtents = null;
      this._pendingHotspotToken = 0;
      return [];
    }

    const gl = this._gl;
    const status = gl.clientWaitSync?.(sync, 0, 0);
    const waitFailed = status === (gl.WAIT_FAILED ?? 0x911d);
    if (waitFailed) {
      this._ctx.setPendingHotspotSync(null);
      this._pendingHotspotUnionExtents = null;
      this._pendingHotspotToken = 0;
      return [];
    }
    const signaled =
      status === (gl.ALREADY_SIGNALED ?? 0x911a) ||
      status === (gl.CONDITION_SATISFIED ?? 0x911c);
    if (!signaled) {
      return null;
    }

    const hs = this._ctx.ensureHotspotFramebuffers();
    const rgba = new Uint8Array(hs.gridSize * hs.gridSize * 4);
    if (hs.pboHotspot64 && typeof gl.PIXEL_PACK_BUFFER === 'number') {
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, hs.pboHotspot64);
      gl.getBufferSubData?.(gl.PIXEL_PACK_BUFFER, 0, rgba);
      gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
    }
    this._ctx.setPendingHotspotSync(null);
    this._pendingHotspotUnionExtents = null;
    this._pendingHotspotToken = 0;
    return extractHotspotsFromGrid64(rgba, extents, HOTSPOT_GRID_SIZE);
  }

  /** Immediately releases lazy compare/overlay and hotspot GPU buffers (`0` bytes in resource pool). */
  releaseCompareResources(): void {
    this._ctx.invalidateCompareCoverageCache();
    this._pendingHotspotUnionExtents = null;
    this._pendingHotspotSyncFallbackRgba = null;
    this._pendingHotspotToken = 0;
    this._hotspotScanToken += 1;
    if (!this._ctx.isDisposed()) {
      this._ctx.releaseCompareTextures();
      this._ctx.releaseHotspotFramebuffers();
    }
  }

  private _resolveMsaaToCompareTex(
    w: number,
    h: number,
    targetTex: WebGLTexture,
    fallbackFbo: WebGLFramebuffer,
  ): void {
    const gl = this._gl;
    this._disableClip();
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this._ctx.fboMsaa);
    if (typeof gl.copyTexSubImage2D === 'function') {
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this._ctx.fboResolve);
      gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this._ctx.fboResolve);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, targetTex);
      gl.copyTexSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
      gl.bindTexture(gl.TEXTURE_2D, null);
    } else {
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, fallbackFbo);
      gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  private _beginFullscreenPass(
    fbo: WebGLFramebuffer | null,
    w: number,
    h: number,
    blend: boolean,
  ): void {
    const gl = this._gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.viewport(0, 0, w, h);
    this._disableClip();
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    if (blend) gl.enable(gl.BLEND);
    else gl.disable(gl.BLEND);
  }

  private _drawFullscreenTri(vao: WebGLVertexArrayObject): void {
    const gl = this._gl;
    gl.bindVertexArray(vao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
  }

  private _bindDiffInputs(
    prog: ProgramInfo,
    texA: WebGLTexture,
    texB: WebGLTexture,
    w: number,
    h: number,
    dpr: number,
  ): void {
    const gl = this._gl;
    gl.useProgram(prog.program);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, texA);
    gl.uniform1i(prog.uniforms['u_texA'] ?? null, 0);
    gl.activeTexture(gl.TEXTURE1 ?? 0x84c1);
    gl.bindTexture(gl.TEXTURE_2D, texB);
    gl.uniform1i(prog.uniforms['u_texB'] ?? null, 1);
    gl.uniform2f(prog.uniforms['u_texSize'] ?? null, w, h);
    gl.uniform1f(prog.uniforms['u_dpr'] ?? null, dpr);
  }

  private _unbindDiffTextures(): void {
    const gl = this._gl;
    gl.activeTexture(gl.TEXTURE1 ?? 0x84c1);
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  private _drawOverlayQuad(
    prog: ProgramInfo,
    vao: WebGLVertexArrayObject,
    tex: WebGLTexture,
    opacity: number,
  ): void {
    const gl = this._gl;
    gl.useProgram(prog.program);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.uniform1i(prog.uniforms['u_sheetTex'] ?? null, 0);
    gl.uniform1f(prog.uniforms['u_opacityScale'] ?? null, opacity);
    this._drawFullscreenTri(vao);
    gl.bindTexture(gl.TEXTURE_2D, null);
  }

  private _rebindTriOffset(vbo: WebGLBuffer, baseByteOffset: number): void {
    const gl = this._gl;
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

  private _rebindLineOffset(vbo: WebGLBuffer, baseByteOffset: number): void {
    const gl = this._gl;
    const stride = XCF_LIN0_RECORD_BYTES;
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, baseByteOffset);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, baseByteOffset + 8);
    gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, stride, baseByteOffset + 16);
    gl.vertexAttribIPointer(3, 1, gl.UNSIGNED_INT, stride, baseByteOffset + 20);
    gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, stride, baseByteOffset + 24);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
  }

  dispose(): void {
    if (this._disposed) return;
    this.releaseCompareResources();
    this._disposed = true;
    const gl = this._gl;

    this._unsubscribeAtlas?.();
    this._unsubscribeAtlas = null;
    this._unsubscribeContextLost?.();
    this._unsubscribeContextLost = null;
    this._unsubscribeContextRestored?.();
    this._unsubscribeContextRestored = null;
    this._unsubscribeSharedBytes?.();
    this._unsubscribeSharedBytes = null;

    gl.useProgram(null);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, null);
    if (gl.TEXTURE_2D_ARRAY) {
      gl.bindTexture(gl.TEXTURE_2D_ARRAY, null);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindRenderbuffer(gl.RENDERBUFFER, null);

    for (const [key, scene] of this._ownedScenes) {
      if (this._resourcePool) {
        this._resourcePool.removeScene(key);
      } else {
        scene.dispose();
      }
    }
    this._ownedScenes.clear();

    if (this._ownsSharedContext) {
      this._ctx.dispose();
    }
  }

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
    atlasPage: number;
    advanceNorm: number;
    widthNorm: number;
    heightNorm: number;
    offsetXNorm: number;
    offsetYNorm: number;
  },
  cadAdvance: number,
  isFixedHalfwidth: boolean,
): void {
  // Position the rasterized glyph cleanly within the deterministic CAD advance cell so
  // OS font substitution (e.g. Noto fallback for SimSun on macOS/Linux) never causes wide
  // glyphs like 'W' to spill into adjacent cells or narrow glyphs like 'i' to drift.
  let x0: number;
  let x1: number;
  if (cadAdvance > 0 && m.advanceNorm > cadAdvance * 1.08) {
    const scaleX = cadAdvance / m.advanceNorm;
    x0 = cursorU + m.offsetXNorm * scaleX;
    x1 = x0 + m.widthNorm * scaleX;
  } else if (isFixedHalfwidth && cadAdvance > 0 && m.advanceNorm < cadAdvance * 0.92) {
    const padX = (cadAdvance - m.advanceNorm) * 0.5;
    x0 = cursorU + padX + m.offsetXNorm;
    x1 = x0 + m.widthNorm;
  } else {
    x0 = cursorU + m.offsetXNorm;
    x1 = x0 + m.widthNorm;
  }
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

  const packedLayerPage = packLayerAndAtlasPage(run.layerId, m.atlasPage);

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
    dv.setUint32(off + 20, packedLayerPage, true);
    dv.setUint32(off + 24, run.orderAndFlags, true);
  }
}

interface MergeStream {
  _kind: 'tri' | 'line' | 'text' | 'image';
  _slotId: number;
  _cursor: number;
  _length: number;
  peekOrder(): number;
  peekViewport(): number;
  _triOrLineIndex?: () => number;
  _textRun?: () => ParsedTextRun;
  _imageIdx?: () => number;
}

/**
 * Strictly ascending global `draw_order` k-way merge across the base slot, every mounted
 * `TileGpuSlot`, translucent `IMG0` records, and missing-image filename hints.
 */
export function buildGlobalPass2KWayMerge(
  baseSlot: TileGpuSlot | null,
  tileSlots: ReadonlyMap<number, TileGpuSlot>,
  images: readonly XcfImageMeta[],
  rasterBindings: Readonly<Record<string, string>>,
): Pass2Batch[] {
  const streams: MergeStream[] = [];
  const allSlots: TileGpuSlot[] = [];
  if (baseSlot) allSlots.push(baseSlot);
  for (const slot of tileSlots.values()) allSlots.push(slot);

  for (const slot of allSlots) {
    if (slot.transTriMeta.length > 0) {
      const meta = slot.transTriMeta;
      const s: MergeStream = {
        _kind: 'tri',
        _slotId: slot.slotId,
        _cursor: 0,
        _length: meta.length,
        peekOrder: () => meta[s._cursor]!._drawOrder,
        peekViewport: () => meta[s._cursor]!._viewportId,
        _triOrLineIndex: () => s._cursor,
      };
      streams.push(s);
    }
    if (slot.transLineMeta.length > 0) {
      const meta = slot.transLineMeta;
      const s: MergeStream = {
        _kind: 'line',
        _slotId: slot.slotId,
        _cursor: 0,
        _length: meta.length,
        peekOrder: () => meta[s._cursor]!._drawOrder,
        peekViewport: () => meta[s._cursor]!._viewportId,
        _triOrLineIndex: () => s._cursor,
      };
      streams.push(s);
    }
    if (slot.textRuns.length > 0) {
      const runs = slot.textRuns;
      const s: MergeStream = {
        _kind: 'text',
        _slotId: slot.slotId,
        _cursor: 0,
        _length: runs.length,
        peekOrder: () => runs[s._cursor]!.drawOrder,
        peekViewport: () => runs[s._cursor]!.viewportId,
        _textRun: () => runs[s._cursor]!,
      };
      streams.push(s);
    }
  }

  // Translucent IMG0 stream (sorted by ascending drawOrder) + missing-image filename hints.
  const translucentImgs: Array<{ idx: number; drawOrder: number; viewportId: number }> = [];
  const missingHintRuns: ParsedTextRun[] = [];
  for (let i = 0; i < images.length; i += 1) {
    const img = images[i]!;
    const isTranslucent = img.alpha < 255 || (img.flags & IMG_FLAG_TRANSPARENT) !== 0;
    if (isTranslucent) {
      translucentImgs.push({ idx: i, drawOrder: img.drawOrder, viewportId: img.viewportId });
    }
    const effHash = resolveEffectiveImageHash(img, rasterBindings);
    if (!effHash && img.name.length > 0) {
      const uLen = Math.hypot(img.uExtent[0], img.uExtent[1]);
      const vLen = Math.hypot(img.vExtent[0], img.vExtent[1]);
      const charH = Math.max(1e-3, Math.min(uLen * 0.08, vLen * 0.14));
      const ux = uLen > 1e-9 ? img.uExtent[0] / uLen : 1;
      const uy = uLen > 1e-9 ? img.uExtent[1] / uLen : 0;
      const vx = vLen > 1e-9 ? img.vExtent[0] / vLen : 0;
      const vy = vLen > 1e-9 ? img.vExtent[1] / vLen : 1;
      missingHintRuns.push({
        anchorX: img.originRte[0] + img.uExtent[0] * 0.04 + img.vExtent[0] * 0.06,
        anchorY: img.originRte[1] + img.uExtent[1] * 0.04 + img.vExtent[1] * 0.06,
        basisUx: ux * charH,
        basisUy: uy * charH,
        basisVx: vx * charH,
        basisVy: vy * charH,
        r: 185,
        g: 194,
        b: 208,
        a: 230,
        layerId: img.layerId,
        viewportId: img.viewportId,
        decorFlags: 0,
        orderAndFlags: img.orderAndFlags & XCF_DRAW_ORDER_MASK,
        drawOrder: img.drawOrder,
        text: img.name,
        fontFamily: '',
      });
    }
  }

  if (translucentImgs.length > 0) {
    translucentImgs.sort((a, b) => a.drawOrder - b.drawOrder);
    const s: MergeStream = {
      _kind: 'image',
      _slotId: -1,
      _cursor: 0,
      _length: translucentImgs.length,
      peekOrder: () => translucentImgs[s._cursor]!.drawOrder,
      peekViewport: () => translucentImgs[s._cursor]!.viewportId,
      _imageIdx: () => translucentImgs[s._cursor]!.idx,
    };
    streams.push(s);
  }

  if (missingHintRuns.length > 0) {
    missingHintRuns.sort((a, b) => a.drawOrder - b.drawOrder);
    const s: MergeStream = {
      _kind: 'text',
      _slotId: -2,
      _cursor: 0,
      _length: missingHintRuns.length,
      peekOrder: () => missingHintRuns[s._cursor]!.drawOrder,
      peekViewport: () => missingHintRuns[s._cursor]!.viewportId,
      _textRun: () => missingHintRuns[s._cursor]!,
    };
    streams.push(s);
  }

  // Binary min-heap keyed by ascending `peekOrder()` for O(M log K) Pass-2 k-way merge.
  const heap: MergeStream[] = streams;
  const siftDown = (startIdx: number) => {
    let idx = startIdx;
    const len = heap.length;
    while (true) {
      const left = idx * 2 + 1;
      const right = left + 1;
      let smallest = idx;
      if (left < len && heap[left]!.peekOrder() < heap[smallest]!.peekOrder()) {
        smallest = left;
      }
      if (right < len && heap[right]!.peekOrder() < heap[smallest]!.peekOrder()) {
        smallest = right;
      }
      if (smallest === idx) break;
      const tmp = heap[idx]!;
      heap[idx] = heap[smallest]!;
      heap[smallest] = tmp;
      idx = smallest;
    }
  };
  for (let i = (heap.length >>> 1) - 1; i >= 0; i -= 1) {
    siftDown(i);
  }

  const batches: Pass2Batch[] = [];
  let nextTextBatchIdx = 0;

  while (heap.length > 0) {
    const chosen = heap[0]!;
    const bestOrder = chosen.peekOrder();
    const vp = chosen.peekViewport();
    const last = batches[batches.length - 1];

    if (chosen._kind === 'tri') {
      const idx = chosen._triOrLineIndex!();
      if (
        last &&
        last.kind === 'tri' &&
        last.slotId === chosen._slotId &&
        last.viewportId === vp &&
        last.start + last.count === idx
      ) {
        last.count += 1;
        last.maxDrawOrder = bestOrder;
      } else {
        batches.push({
          kind: 'tri',
          slotId: chosen._slotId,
          viewportId: vp,
          start: idx,
          count: 1,
          minDrawOrder: bestOrder,
          maxDrawOrder: bestOrder,
        });
      }
    } else if (chosen._kind === 'line') {
      const idx = chosen._triOrLineIndex!();
      if (
        last &&
        last.kind === 'line' &&
        last.slotId === chosen._slotId &&
        last.viewportId === vp &&
        last.start + last.count === idx
      ) {
        last.count += 1;
        last.maxDrawOrder = bestOrder;
      } else {
        batches.push({
          kind: 'line',
          slotId: chosen._slotId,
          viewportId: vp,
          start: idx,
          count: 1,
          minDrawOrder: bestOrder,
          maxDrawOrder: bestOrder,
        });
      }
    } else if (chosen._kind === 'text') {
      const run = chosen._textRun!();
      const textSlotGroup = chosen._slotId < 0 ? -1 : 0;
      if (last && last.kind === 'text' && last.slotId === textSlotGroup && last.viewportId === vp) {
        last.runs.push(run);
        last.maxDrawOrder = bestOrder;
      } else {
        batches.push({
          kind: 'text',
          slotId: textSlotGroup,
          batchIdx: nextTextBatchIdx++,
          viewportId: vp,
          runs: [run],
          minDrawOrder: bestOrder,
          maxDrawOrder: bestOrder,
        });
      }
    } else {
      batches.push({
        kind: 'image',
        imageIdx: chosen._imageIdx!(),
        viewportId: vp,
        drawOrder: bestOrder,
      });
    }

    chosen._cursor += 1;
    if (chosen._cursor >= chosen._length) {
      const popped = heap.pop()!;
      if (heap.length > 0) {
        heap[0] = popped;
        siftDown(0);
      }
    } else {
      siftDown(0);
    }
  }

  return batches;
}
