import {
  SharedXcfWorkerBridge,
  WasmSnapScene,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  ensureCoreInitialized,
  makeSceneKey,
  type SearchIndexSummary,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfIndexedPayload,
} from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import { SharedGpuContext } from './gpu-context.js';
import type { XCadClient } from './index.js';
import { XCadWebGL2Renderer, resolveEffectiveImageHash } from './renderer.js';
import { GpuResourcePool } from './resource-pool.js';
import {
  TileStreamer,
  buildTileDescriptorsFromLod0,
  type TileStreamDescriptor,
} from './tile-streamer.js';
import {
  SNAP_MASK_ALL,
  type BackgroundTheme,
  type FlyToBboxOptions,
  type PickPrimitiveOptions,
  type PickPrimitiveResult,
  type ScreenRect,
  type SnapKindName,
  type SnapQueryOptions,
  type SnapQueryResult,
  type SnapSettings,
  type ThumbnailBitmapResult,
  type TileStreamProgress,
  type ViewerLayerState,
  type ViewerSceneSummary,
  type ViewerTool,
  type XCadViewerOptions,
} from './types.js';

const COMPACT_UPGRADE_POLL_BACKOFF_MS = [250, 600, 1500] as const;

interface ViewerSceneRecord {
  sceneKey: string;
  docId: string | null;
  layoutId: string | null;
  client: XCadClient | null;
  summary: ViewerSceneSummary;
  layers: ViewerLayerState[];
  extents: [number, number, number, number];
  camera: CadCamera;
  tileStreamer: TileStreamer | null;
  rasterAbort: AbortController | null;
  inFlightImageHashes: Set<string>;
  snapScene: WasmSnapScene | null;
  snapPacks: Map<number, ArrayBuffer>;
  vpt0Bytes: Uint8Array;
  vpc0Bytes: Uint8Array;
  driftReloadAttempted: boolean;
  encoderUpgradeTimer: ReturnType<typeof setTimeout> | null;
  encoderVersion: number | null;
  etag: string | null;
  layoutGeneration: number | null;
  xcfChecksumHex: string | null;
  layerVisibleBitset: Uint32Array;
}

function readXcfHeaderChecksumHex(buffer: ArrayBuffer): string | null {
  if (buffer.byteLength < 24) return null;
  const dv = new DataView(buffer);
  const lo = dv.getUint32(16, true);
  const hi = dv.getUint32(20, true);
  return `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
}

function extractConcatChunkBytes(
  indexed: XcfIndexedPayload,
  tag: 'VPT0' | 'VPC0',
): Uint8Array {
  const slices = indexed.chunksByTag[tag];
  if (!slices || slices.length === 0) return new Uint8Array(0);
  let total = 0;
  for (const s of slices) total += s.byteLength;
  if (total === 0) return new Uint8Array(0);
  const out = new Uint8Array(total);
  let off = 0;
  for (const s of slices) {
    out.set(new Uint8Array(indexed.buffer, s.byteOffset, s.byteLength), off);
    off += s.byteLength;
  }
  return out;
}

function buildDefaultLayerVisibleBitset(layers: readonly ViewerLayerState[]): Uint32Array {
  const bitset = new Uint32Array(2048);
  bitset.fill(0xffffffff);
  for (const lyr of layers) {
    if (!lyr.runtimeVisible) {
      const id = lyr.layerId & 0xffff;
      bitset[id >>> 5] = (bitset[id >>> 5]! & ~(1 << (id & 31))) >>> 0;
    }
  }
  return bitset;
}

function snapKindCodeToName(code: number): SnapKindName {
  switch (code) {
    case 1:
      return 'endpoint';
    case 2:
      return 'midpoint';
    case 3:
      return 'center';
    case 4:
      return 'quadrant';
    case 5:
      return 'intersection';
    case 6:
      return 'perpendicular';
    default:
      return 'nearest';
  }
}

function isDriftTileError(err: Error): boolean {
  const msg = err.message || '';
  return (
    /checksum_xxh3 mismatch/i.test(msg) ||
    /origin_f64 mismatch/i.test(msg) ||
    /\b404\b/.test(msg) ||
    /not found/i.test(msg)
  );
}

function computeNormalizedSceneExtents(indexed: XcfIndexedPayload): [number, number, number, number] {
  const extents = indexed.head.wcsExtents;
  const totalPrims =
    indexed.counts.lines + indexed.counts.tris + indexed.counts.texts + indexed.counts.entities;
  const finiteExtents =
    Number.isFinite(extents[0]) &&
    Number.isFinite(extents[1]) &&
    Number.isFinite(extents[2]) &&
    Number.isFinite(extents[3]) &&
    extents[2] >= extents[0] &&
    extents[3] >= extents[1];

  const hasExtentSpan = finiteExtents && (extents[2] > extents[0] || extents[3] > extents[1]);
  const hasPointExtent =
    finiteExtents &&
    (totalPrims > 0 || extents[0] !== 0 || extents[1] !== 0 || extents[2] !== 0 || extents[3] !== 0);

  if (hasExtentSpan || hasPointExtent) {
    const spanX = extents[2] - extents[0];
    const spanY = extents[3] - extents[1];
    const pad = Math.max(spanX, spanY) > 0 ? Math.max(spanX, spanY) * 0.05 : 50;
    const minX = spanX > 0 ? extents[0] : extents[0] - pad;
    const maxX = spanX > 0 ? extents[2] : extents[2] + pad;
    const minY = spanY > 0 ? extents[1] : extents[1] - pad;
    const maxY = spanY > 0 ? extents[3] : extents[3] + pad;
    return [minX, minY, maxX, maxY];
  }
  return [-100, -100, 100, 100];
}

export interface LoadSceneOptions {
  docId?: string;
  layoutId?: string;
  rasterBindings?: Readonly<Record<string, string>>;
  tileDescriptors?: readonly TileStreamDescriptor[];
  client?: XCadClient;
  /** Layout XCF encoder generation (`1` = legacy, `2` = analytic geometry enabled). */
  encoderVersion?: number;
  /** Layout XCF ETag (hex XXH3 checksum) used to detect true server revisions on drift reloads. */
  etag?: string;
  /** Monotonic server layout generation counter for drift reload deduplication. */
  layoutGeneration?: number;
  /** Keep existing camera if reloading the same scene key (default `false`). */
  preserveCamera?: boolean;
  /** Whether to activate and paint this scene in the foreground (default `true`). */
  activate?: boolean;
  /** Internal background refresh flag: never hijacks foreground tab selection or cancels foreground loads. */
  backgroundRefresh?: boolean;
}

/**
 * Framework-free interactive 2D CAD WebGL2 viewer combining:
 * - Single workbench-wide `SharedGpuContext` + `GpuResourcePool` (zero Chromium 16-context exhaustion)
 * - Persistent `SharedXcfWorkerBridge` (zero-copy `ArrayBuffer` transfer, `LOD0` origin lock, `search.xcf` search)
 * - `CadCamera` (`Float64` pan, cursor-centered zoom, fit extents, window zoom, smooth `flyToBbox`)
 * - `XCadWebGL2Renderer` (`DEPTH24_STENCIL8` 2-pass pipeline, `TEXTURE_2D_ARRAY` `GlyphAtlas`, `TileStreamer`, `IMG0` Stencil `0x01/0x02`)
 */
export class XCadViewer {
  private readonly canvas: HTMLCanvasElement;
  private readonly gl: WebGL2RenderingContext;
  private readonly sharedContext: SharedGpuContext;
  private readonly ownsSharedContext: boolean;
  private readonly resourcePool: GpuResourcePool;
  private readonly ownsResourcePool: boolean;
  private readonly renderer: XCadWebGL2Renderer;
  private readonly workerBridge: SharedXcfWorkerBridge;
  private readonly ownsWorkerBridge: boolean;
  private readonly options: XCadViewerOptions;
  private client: XCadClient | null;

  private camera: CadCamera;
  private disposed = false;
  private tool: ViewerTool = 'pan';
  private layers: ViewerLayerState[] = [];
  private sceneSummary: ViewerSceneSummary | null = null;
  private sceneExtents: [number, number, number, number] = [-100, -100, 100, 100];
  private activeSceneKey: string;
  private viewerLoadSeq = 0;
  private readonly sceneRecords = new Map<string, ViewerSceneRecord>();

  private dragging = false;
  private dragMode: ViewerTool | null = null;
  private dragStartX = 0;
  private dragStartY = 0;
  private lastPointerX = 0;
  private lastPointerY = 0;
  private activePointerId: number | null = null;
  private rafId: number | null = null;
  private flyRafId: number | null = null;
  private flyResolve: (() => void) | null = null;
  private resizeObserver: ResizeObserver | null = null;

  private unsubscribeContextLost: (() => void) | null = null;
  private unsubscribeContextRestored: (() => void) | null = null;
  private unsubscribePoolEvicted: (() => void) | null = null;

  private snapEnabled = true;
  private snapMask = SNAP_MASK_ALL;
  private snapAperturePx = 12;

  private readonly onPointerDownBound: (ev: PointerEvent) => void;
  private readonly onPointerMoveBound: (ev: PointerEvent) => void;
  private readonly onPointerUpBound: (ev: PointerEvent) => void;
  private readonly onPointerCancelBound: () => void;
  private readonly onWheelBound: (ev: WheelEvent) => void;
  private readonly onDblClickBound: () => void;

  constructor(canvas: HTMLCanvasElement, options: XCadViewerOptions = {}) {
    this.canvas = canvas;
    this.options = options;
    this.client = options.client ?? null;

    if (options.sharedContext) {
      this.sharedContext = options.sharedContext;
      this.ownsSharedContext = false;
    } else {
      this.sharedContext = new SharedGpuContext(canvas, {
        ...(options.preserveDrawingBuffer !== undefined
          ? { preserveDrawingBuffer: options.preserveDrawingBuffer }
          : {}),
        ...(options.fontFamily !== undefined ? { fontFamily: options.fontFamily } : {}),
      });
      this.ownsSharedContext = true;
    }

    this.gl = this.sharedContext.gl;

    if (options.resourcePool) {
      this.resourcePool = options.resourcePool;
      this.ownsResourcePool = false;
    } else {
      this.resourcePool = new GpuResourcePool();
      this.ownsResourcePool = true;
    }

    this.camera = new CadCamera();
    this.renderer = new XCadWebGL2Renderer(this.sharedContext, {
      ...options,
      sharedContext: this.sharedContext,
      resourcePool: this.resourcePool,
    });
    this.activeSceneKey = this.renderer.getDefaultSceneKey();

    if (options.sharedWorkerBridge) {
      this.workerBridge = options.sharedWorkerBridge;
      this.ownsWorkerBridge = false;
    } else {
      this.workerBridge = new SharedXcfWorkerBridge({
        ...(options.disableWorker !== undefined ? { disableWorker: options.disableWorker } : {}),
      });
      this.ownsWorkerBridge = true;
    }

    this.syncCanvasSize();

    this.onPointerDownBound = (ev) => this.handlePointerDown(ev);
    this.onPointerMoveBound = (ev) => this.handlePointerMove(ev);
    this.onPointerUpBound = (ev) => this.handlePointerUp(ev);
    this.onPointerCancelBound = () => this.handlePointerCancel();
    this.onWheelBound = (ev) => this.handleWheel(ev);
    this.onDblClickBound = () => this.fitExtents();

    canvas.addEventListener('pointerdown', this.onPointerDownBound);
    canvas.addEventListener('pointermove', this.onPointerMoveBound);
    canvas.addEventListener('pointerup', this.onPointerUpBound);
    canvas.addEventListener('pointercancel', this.onPointerCancelBound);
    canvas.addEventListener('wheel', this.onWheelBound, { passive: false });
    canvas.addEventListener('dblclick', this.onDblClickBound);

    if (typeof ResizeObserver !== 'undefined') {
      this.resizeObserver = new ResizeObserver(() => {
        if (this.syncCanvasSize()) {
          this.scheduleRender();
          this.updateActiveTileStreamer();
        }
      });
      this.resizeObserver.observe(canvas);
    }

    this.unsubscribeContextLost = this.sharedContext.onContextLost(() => {
      this.options.onContextLost?.();
    });
    this.unsubscribePoolEvicted = this.resourcePool.onSceneEvicted((evictedKey) => {
      const rec = this.sceneRecords.get(evictedKey);
      if (rec?.snapScene) {
        rec.snapScene.free();
        rec.snapScene = null;
      }
    });
    this.unsubscribeContextRestored = this.sharedContext.onContextRestored(() => {
      if (!this.disposed) {
        const activeRecord = this.sceneRecords.get(this.activeSceneKey);
        const activeClient = activeRecord?.client ?? this.client;
        if (activeRecord && activeClient && activeRecord.docId) {
          void this.loadMissingRasterTexturesForRecord(activeRecord, activeClient);
        }
        this.options.onContextRestored?.();
        this.scheduleRender();
      }
    });

    // Auto-upgrade lazy CJK `unicode-range` `.woff2` glyphs as soon as `loadingdone` fires,
    // plus refresh once initial `document.fonts.ready` settles when TXT0 runs exist.
    this.renderer.setOnGlyphAtlasInvalidated(() => {
      if (!this.disposed && this.renderer.hasTextContent()) {
        this.scheduleRender();
      }
    });
    if (typeof document !== 'undefined' && document.fonts && 'ready' in document.fonts) {
      void document.fonts.ready.then(() => {
        if (!this.disposed) {
          this.renderer.resetGlyphAtlas();
          if (this.renderer.hasTextContent()) {
            this.scheduleRender();
          }
        }
      });
    }

    this.renderNow();
  }

  private assertActive(): void {
    if (this.disposed) {
      throw new Error('XCadViewer has been disposed');
    }
  }

  setClient(client: XCadClient | null): void {
    this.client = client;
  }

  getCanvas(): HTMLCanvasElement {
    return this.canvas;
  }

  getCamera(): CadCamera {
    return this.camera;
  }

  getRenderer(): XCadWebGL2Renderer {
    return this.renderer;
  }

  getSharedGpuContext(): SharedGpuContext {
    return this.sharedContext;
  }

  getResourcePool(): GpuResourcePool {
    return this.resourcePool;
  }

  getWorkerBridge(): SharedXcfWorkerBridge {
    return this.workerBridge;
  }

  getActiveSceneKey(): string {
    return this.activeSceneKey;
  }

  getAllocatedResourceCount(): number {
    return (
      this.renderer.getAllocatedResourceCount() +
      (this.ownsSharedContext ? this.sharedContext.getAllocatedResourceCount() : 0)
    );
  }

  isDisposed(): boolean {
    return this.disposed;
  }

  getSceneSummary(): ViewerSceneSummary | null {
    return this.sceneSummary;
  }

  getLayers(): readonly ViewerLayerState[] {
    return this.layers;
  }

  getTool(): ViewerTool {
    return this.tool;
  }

  setTool(tool: ViewerTool): void {
    this.tool = tool;
    this.options.onToolChange?.(tool);
    if (tool !== 'zoom-window') {
      this.options.onWindowZoomChange?.(null);
    }
  }

  setTheme(theme: BackgroundTheme): void {
    this.assertActive();
    this.renderer.setTheme(theme);
    this.renderNow();
  }

  getTheme(): BackgroundTheme {
    return this.renderer.getTheme();
  }

  setShowLineweight(show: boolean): void {
    this.assertActive();
    this.renderer.setShowLineweight(show);
    this.renderNow();
  }

  /** Live slider drag update (`0.00 ms`, uniform-only — call `commitLineweightScale()` on slider release). */
  setLineweightScale(factor: number): void {
    this.assertActive();
    this.renderer.setLineweightScale(factor);
    this.scheduleRender();
  }

  getLineweightScale(): number {
    return this.renderer.getLineweightScale();
  }

  /** Drag-release commit: re-buckets retained `LIN0` slices ONLY when crossing a populated hairline tier. */
  commitLineweightScale(): boolean {
    this.assertActive();
    const rebucketed = this.renderer.commitLineweightScale();
    this.renderNow();
    return rebucketed;
  }

  /** Toggles both Pass-2 `TXT0` and SHX `LINE_FLAG_GLYPH_STROKE` (`u_showText`) in `0.00 ms`. */
  setShowText(visible: boolean): void {
    this.assertActive();
    this.renderer.setShowText(visible);
    this.renderNow();
  }

  getShowText(): boolean {
    return this.renderer.getShowText();
  }

  getSnapSettings(): SnapSettings {
    return {
      enabled: this.snapEnabled,
      mask: this.snapMask,
      aperturePx: this.snapAperturePx,
    };
  }

  setSnapEnabled(enabled: boolean): void {
    this.snapEnabled = Boolean(enabled);
    if (!this.snapEnabled) {
      this.options.onSnapResult?.(null);
    }
  }

  setSnapMask(mask: number): void {
    this.snapMask = mask & SNAP_MASK_ALL;
  }

  setSnapAperturePx(aperturePx: number): void {
    if (!Number.isFinite(aperturePx)) return;
    this.snapAperturePx = Math.min(24, Math.max(6, Math.round(aperturePx)));
  }

  /** Returns the number of live mounted `WasmSnapScene` slots for `sceneKey` (`0` when evicted/unloaded). */
  getActiveSnapSlotCount(sceneKey = this.activeSceneKey): number {
    return this.sceneRecords.get(sceneKey)?.snapScene?.slot_count() ?? 0;
  }

  private ensureRecordSnapScene(record: ViewerSceneRecord): WasmSnapScene | null {
    if (record.snapScene) return record.snapScene;
    if (record.snapPacks.size === 0) return null;
    const snap = new WasmSnapScene();
    if (record.vpt0Bytes.byteLength > 0 || record.vpc0Bytes.byteLength > 0) {
      snap.set_viewports(record.vpt0Bytes, record.vpc0Bytes);
    }
    for (const [slotId, packBuf] of record.snapPacks.entries()) {
      snap.mount_slot(slotId, new Uint8Array(packBuf));
    }
    record.snapScene = snap;
    return snap;
  }

  private clearRecordUpgradeTimer(record: ViewerSceneRecord): void {
    if (record.encoderUpgradeTimer !== null) {
      clearTimeout(record.encoderUpgradeTimer);
      record.encoderUpgradeTimer = null;
    }
  }

  private disposeRecordSnap(record: ViewerSceneRecord, clearPacks: boolean): void {
    if (record.snapScene) {
      record.snapScene.free();
      record.snapScene = null;
    }
    if (clearPacks) {
      record.snapPacks.clear();
    }
  }

  /**
   * Synchronous 7-level OSnap query in world (WCS) coordinates against the main-thread `WasmSnapScene`.
   * Respects `snapEnabled` (`F3`) unless `options.ignoreEnabledFlag` is true.
   */
  querySnapAtWorld(
    worldX: number,
    worldY: number,
    options: SnapQueryOptions = {},
  ): SnapQueryResult | null {
    this.assertActive();
    if (!this.snapEnabled && !options.ignoreEnabledFlag) {
      this.options.onSnapResult?.(null);
      return null;
    }
    const record = this.sceneRecords.get(options.sceneKey ?? this.activeSceneKey);
    if (!record) {
      this.options.onSnapResult?.(null);
      return null;
    }
    const snap = this.ensureRecordSnapScene(record);
    if (!snap) {
      this.options.onSnapResult?.(null);
      return null;
    }

    const ox = record.camera.originX;
    const oy = record.camera.originY;
    const cursorRteX = worldX - ox;
    const cursorRteY = worldY - oy;
    const radiusRte =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this.snapAperturePx / Math.max(1e-9, record.camera.scale);
    const mask = (options.maskOverride ?? this.snapMask) & SNAP_MASK_ALL;
    const hasBase = options.basePointWorld !== undefined && options.basePointWorld !== null;
    const baseRteX = hasBase ? options.basePointWorld!.x - ox : 0;
    const baseRteY = hasBase ? options.basePointWorld!.y - oy : 0;
    const layerBitset =
      this.renderer.getLayerVisibleBitset(record.sceneKey) ?? record.layerVisibleBitset;
    const lockedVpt =
      options.lockedViewportId !== undefined && options.lockedViewportId !== null
        ? options.lockedViewportId
        : -1;

    const raw = snap.query_snap(
      cursorRteX,
      cursorRteY,
      radiusRte,
      mask,
      hasBase,
      baseRteX,
      baseRteY,
      layerBitset,
      lockedVpt,
    );
    if (raw.length < 8) {
      this.options.onSnapResult?.(null);
      return null;
    }
    const rteX = raw[0]!;
    const rteY = raw[1]!;
    const kindCode = Math.round(raw[2]!);
    const hit: SnapQueryResult = {
      x: rteX + ox,
      y: rteY + oy,
      rteX,
      rteY,
      kind: snapKindCodeToName(kindCode),
      kindCode,
      slotId: Math.round(raw[3]!),
      entityIdx: Math.round(raw[4]!),
      layerId: Math.round(raw[5]!),
      viewportId: Math.round(raw[6]!),
      distRte: raw[7]!,
    };
    this.options.onSnapResult?.(hit);
    return hit;
  }

  /** Synchronous 7-level OSnap query from CSS canvas pixel coordinates. */
  querySnapAtScreen(
    screenX: number,
    screenY: number,
    options: SnapQueryOptions = {},
  ): SnapQueryResult | null {
    const record = this.sceneRecords.get(options.sceneKey ?? this.activeSceneKey);
    const cam = record?.camera ?? this.camera;
    const world = cam.screenToWorld(screenX, screenY);
    return this.querySnapAtWorld(world.x, world.y, options);
  }

  /**
   * Independent analytic primitive picker (`M-03`, `M-04`, `M-06`), unaffected by `F3` / `snapEnabled` or OSnap mask.
   */
  queryPickPrimitiveAtWorld(
    worldX: number,
    worldY: number,
    options: PickPrimitiveOptions = {},
  ): PickPrimitiveResult | null {
    this.assertActive();
    const record = this.sceneRecords.get(options.sceneKey ?? this.activeSceneKey);
    if (!record) return null;
    const snap = this.ensureRecordSnapScene(record);
    if (!snap) return null;

    const ox = record.camera.originX;
    const oy = record.camera.originY;
    const cursorRteX = worldX - ox;
    const cursorRteY = worldY - oy;
    const radiusRte =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this.snapAperturePx / Math.max(1e-9, record.camera.scale);
    const layerBitset =
      this.renderer.getLayerVisibleBitset(record.sceneKey) ?? record.layerVisibleBitset;
    const lockedVpt =
      options.lockedViewportId !== undefined && options.lockedViewportId !== null
        ? options.lockedViewportId
        : -1;

    const raw = snap.query_pick_primitive(cursorRteX, cursorRteY, radiusRte, layerBitset, lockedVpt);
    if (raw.length < 15) return null;

    const kindCode = Math.round(raw[0]!);
    const slotId = Math.round(raw[1]!);
    const entityIdx = Math.round(raw[2]!);
    const layerId = Math.round(raw[3]!);
    const viewportId = Math.round(raw[4]!);
    const distRte = raw[5]!;
    const flags = Math.round(raw[14]!);

    if (kindCode === 1) {
      const p0Rte: [number, number] = [raw[6]!, raw[7]!];
      const p1Rte: [number, number] = [raw[8]!, raw[9]!];
      return {
        kind: 'segment',
        slotId,
        entityIdx,
        layerId,
        viewportId,
        distRte,
        p0Rte,
        p1Rte,
        p0World: [p0Rte[0] + ox, p0Rte[1] + oy],
        p1World: [p1Rte[0] + ox, p1Rte[1] + oy],
        flags,
      };
    }
    if (kindCode === 2) {
      const centerRte: [number, number] = [raw[6]!, raw[7]!];
      return {
        kind: 'arc',
        slotId,
        entityIdx,
        layerId,
        viewportId,
        distRte,
        centerRte,
        centerWorld: [centerRte[0] + ox, centerRte[1] + oy],
        radius: raw[8]!,
        startAngleRad: raw[9]!,
        sweepAngleRad: raw[10]!,
        flags,
      };
    }
    if (kindCode === 3) {
      const centroidRte: [number, number] = [raw[8]!, raw[9]!];
      return {
        kind: 'ring',
        slotId,
        entityIdx,
        layerId,
        viewportId,
        distRte,
        area: raw[6]!,
        perimeter: raw[7]!,
        centroidRte,
        centroidWorld: [centroidRte[0] + ox, centroidRte[1] + oy],
        bboxRte: [raw[10]!, raw[11]!, raw[12]!, raw[13]!],
        flags,
      };
    }
    return null;
  }

  /** Independent analytic primitive picker from CSS canvas pixel coordinates. */
  queryPickPrimitiveAtScreen(
    screenX: number,
    screenY: number,
    options: PickPrimitiveOptions = {},
  ): PickPrimitiveResult | null {
    const record = this.sceneRecords.get(options.sceneKey ?? this.activeSceneKey);
    const cam = record?.camera ?? this.camera;
    const world = cam.screenToWorld(screenX, screenY);
    return this.queryPickPrimitiveAtWorld(world.x, world.y, options);
  }

  setLayerVisibility(layerId: number, visible: boolean): void {
    this.assertActive();
    this.renderer.setLayerVisibility(layerId, visible, this.activeSceneKey);
    const activeRecord = this.sceneRecords.get(this.activeSceneKey);
    if (activeRecord) {
      const id = layerId & 0xffff;
      const wordIdx = id >>> 5;
      const bitMask = (1 << (id & 31)) >>> 0;
      const prev = activeRecord.layerVisibleBitset[wordIdx] ?? 0;
      activeRecord.layerVisibleBitset[wordIdx] = visible
        ? (prev | bitMask) >>> 0
        : (prev & ~bitMask) >>> 0;
    }
    for (const lyr of this.layers) {
      if (lyr.layerId === layerId) {
        lyr.runtimeVisible = visible;
      }
    }
    this.renderNow();
  }

  setAllLayersVisibility(visible: boolean): void {
    this.assertActive();
    this.renderer.setAllLayersVisibility(visible, this.activeSceneKey);
    const activeRecord = this.sceneRecords.get(this.activeSceneKey);
    activeRecord?.layerVisibleBitset.fill(visible ? 0xffffffff : 0x00000000);
    for (const lyr of this.layers) {
      lyr.runtimeVisible = visible;
    }
    this.renderNow();
  }

  fitExtents(): void {
    this.assertActive();
    this.cancelFlyAnimation();
    this.syncCanvasSize();
    this.camera.fitExtents(this.sceneExtents);
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.renderNow();
    this.updateActiveTileStreamer();
  }

  zoomBy(factor: number): void {
    this.assertActive();
    this.cancelFlyAnimation();
    this.camera.zoomAtScreenPoint(
      factor,
      this.camera.viewportWidth * 0.5,
      this.camera.viewportHeight * 0.5,
    );
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.renderNow();
    this.updateActiveTileStreamer();
  }

  /**
   * Smoothly transitions the camera to focus on world/WCS bounding box `[minX, minY, maxX, maxY]`
   * (or RTE box when `isRte` is true via `flyToRteBbox`) using cubic ease-out (`< 300ms`).
   */
  flyToBbox(
    bbox: readonly [number, number, number, number],
    options: FlyToBboxOptions = {},
  ): Promise<void> {
    this.assertActive();
    this.cancelFlyAnimation();
    this.syncCanvasSize();

    const durationMs = Math.min(299, Math.max(0, options.durationMs ?? 180));
    const padding = Math.max(1.0, options.padding ?? 1.35);

    const minX = Math.min(bbox[0], bbox[2]);
    const maxX = Math.max(bbox[0], bbox[2]);
    const minY = Math.min(bbox[1], bbox[3]);
    const maxY = Math.max(bbox[1], bbox[3]);

    const targetCx = (minX + maxX) * 0.5;
    const targetCy = (minY + maxY) * 0.5;
    const spanX = Math.max(1e-3, (maxX - minX) * padding);
    const spanY = Math.max(1e-3, (maxY - minY) * padding);
    const targetScale = Math.min(
      1e7,
      Math.max(1e-7, Math.min(this.camera.viewportWidth / spanX, this.camera.viewportHeight / spanY)),
    );

    const startCx = this.camera.centerX;
    const startCy = this.camera.centerY;
    const startScale = this.camera.scale;

    const applyAt = (t: number) => {
      const eased = 1 - Math.pow(1 - t, 3);
      this.camera.centerX = startCx + (targetCx - startCx) * eased;
      this.camera.centerY = startCy + (targetCy - startCy) * eased;
      // Log-space scale interpolation yields visually uniform zoom velocity.
      this.camera.scale = startScale * Math.pow(targetScale / Math.max(1e-9, startScale), eased);
      this.options.onCameraChange?.(this.camera.getZoomPercent());
      this.renderNow();
    };

    if (durationMs <= 0 || typeof requestAnimationFrame !== 'function') {
      applyAt(1);
      this.updateActiveTileStreamer();
      return Promise.resolve();
    }

    return new Promise<void>((resolve) => {
      this.flyResolve = resolve;
      const startTime = typeof performance !== 'undefined' ? performance.now() : Date.now();
      const finish = () => {
        this.flyRafId = null;
        if (this.flyResolve === resolve) {
          this.flyResolve = null;
        }
        resolve();
      };
      const step = () => {
        if (this.disposed) {
          finish();
          return;
        }
        const now = typeof performance !== 'undefined' ? performance.now() : Date.now();
        const rawT = Math.min(1, (now - startTime) / durationMs);
        applyAt(rawT);
        if (rawT < 1) {
          this.flyRafId = requestAnimationFrame(step);
        } else {
          this.updateActiveTileStreamer();
          finish();
        }
      };
      this.flyRafId = requestAnimationFrame(step);
    });
  }

  /** Convenience helper for `searchText` matches whose `runBboxRte` is in RTE coordinates. */
  flyToRteBbox(
    bboxRte: readonly [number, number, number, number],
    options: FlyToBboxOptions = {},
  ): Promise<void> {
    const ox = this.camera.originX;
    const oy = this.camera.originY;
    return this.flyToBbox(
      [bboxRte[0] + ox, bboxRte[1] + oy, bboxRte[2] + ox, bboxRte[3] + oy],
      options,
    );
  }

  private cancelFlyAnimation(): void {
    if (this.flyRafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.flyRafId);
      this.flyRafId = null;
    }
    if (this.flyResolve) {
      const resolve = this.flyResolve;
      this.flyResolve = null;
      resolve();
    }
  }

  /**
   * Backward-compatible single-scene XCF loader (mounts under this renderer's default scene key).
   */
  async loadXcfBuffer(
    buffer: ArrayBuffer,
    options: LoadSceneOptions = {},
  ): Promise<ViewerSceneSummary> {
    return this.loadSceneBuffer(this.renderer.getDefaultSceneKey(), buffer, options);
  }

  /**
   * Multi-tab / multi-layout scene loader sharing the single `SharedGpuContext` and
   * `SharedXcfWorkerBridge`, automatically wiring `TileStreamer` for `ProgressiveLod0(1)`
   * and authorized `IMG0` texture loading!
   */
  async loadSceneBuffer(
    sceneKey: string,
    buffer: ArrayBuffer,
    options: LoadSceneOptions = {},
  ): Promise<ViewerSceneSummary> {
    this.assertActive();
    const backgroundRefresh = Boolean(options.backgroundRefresh);
    const activate = options.activate ?? true;
    const seqBefore = this.viewerLoadSeq;
    const mySeq = !backgroundRefresh && activate ? ++this.viewerLoadSeq : seqBefore;
    if (!backgroundRefresh && activate) {
      this.cancelFlyAnimation();
    }

    const expectedPrevRecord = backgroundRefresh ? this.sceneRecords.get(sceneKey) : undefined;
    const xcfChecksumHex = readXcfHeaderChecksumHex(buffer);

    const [indexed] = await Promise.all([
      this.workerBridge.mountScene(sceneKey, buffer),
      ensureCoreInitialized(),
    ]);
    if (this.disposed) {
      throw new Error('XCadViewer was disposed while loading XCF payload');
    }

    const prevRecord = this.sceneRecords.get(sceneKey);
    if (backgroundRefresh && prevRecord !== expectedPrevRecord) {
      return prevRecord?.summary ?? this.sceneSummary!;
    }

    const shouldActivate = backgroundRefresh
      ? this.activeSceneKey === sceneKey && this.viewerLoadSeq === seqBefore
      : activate && mySeq === this.viewerLoadSeq;

    if (shouldActivate && this.activeSceneKey !== sceneKey) {
      this.sceneRecords.get(this.activeSceneKey)?.tileStreamer?.suspend();
    }

    const preserveOverrides = Boolean((options.preserveCamera || backgroundRefresh) && prevRecord);
    const prevLayerOverrideMap = preserveOverrides
      ? new Map(prevRecord!.layers.map((l) => [l.layerId, l.runtimeVisible]))
      : null;
    const prevLayerBitsetSnapshot = preserveOverrides
      ? (this.renderer.getLayerVisibleBitset(sceneKey) ?? prevRecord!.layerVisibleBitset).slice()
      : null;

    if (prevRecord) {
      this.clearRecordUpgradeTimer(prevRecord);
      this.disposeRecordSnap(prevRecord, true);
      prevRecord.tileStreamer?.dispose();
      prevRecord.rasterAbort?.abort();
    }

    this.renderer.uploadScene(indexed, sceneKey, shouldActivate);
    if (options.rasterBindings) {
      this.renderer.updateRasterBindings(options.rasterBindings, sceneKey);
    }

    const layers: ViewerLayerState[] = indexed.layers.map((lyr) => {
      const override = prevLayerOverrideMap?.get(lyr.layerId);
      return {
        ...lyr,
        runtimeVisible: override !== undefined ? override : lyr.visible && !lyr.frozen,
      };
    });

    const layerVisibleBitset = prevLayerBitsetSnapshot ?? buildDefaultLayerVisibleBitset(layers);
    if (prevLayerBitsetSnapshot) {
      this.renderer.setLayerVisibleBitset(prevLayerBitsetSnapshot, sceneKey);
    } else {
      const rendererMask = this.renderer.getLayerVisibleBitset(sceneKey);
      if (rendererMask) {
        layerVisibleBitset.set(rendererMask);
      }
    }

    const extents = computeNormalizedSceneExtents(indexed);

    const cam =
      options.preserveCamera && prevRecord ? prevRecord.camera : new CadCamera();
    cam.setOrigin(indexed.head.originF64);
    const rect = this.canvas.getBoundingClientRect();
    const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
    cam.setViewport(
      Math.max(1, Math.round(rect.width || this.canvas.clientWidth || this.canvas.width || 640)),
      Math.max(1, Math.round(rect.height || this.canvas.clientHeight || this.canvas.height || 480)),
      dpr,
    );
    if (!options.preserveCamera || !prevRecord) {
      cam.fitExtents(extents);
    }

    const summary: ViewerSceneSummary = {
      head: indexed.head,
      layouts: indexed.layouts,
      layers,
      viewports: indexed.viewports,
      mode: indexed.mode,
      tiles: indexed.tiles,
      images: indexed.images,
      counts: indexed.counts,
    };

    const vpt0Bytes = extractConcatChunkBytes(indexed, 'VPT0');
    const vpc0Bytes = extractConcatChunkBytes(indexed, 'VPC0');
    const snapPacks = new Map<number, ArrayBuffer>();
    let snapScene: WasmSnapScene | null = null;
    if (indexed.snapPackBuffer && indexed.snapPackBuffer.byteLength > 0) {
      snapPacks.set(0, indexed.snapPackBuffer);
      // Guard background LRU eviction: only allocate live WasmSnapScene if scene remains GPU-resident.
      if (shouldActivate || this.resourcePool.isSceneResident(sceneKey)) {
        snapScene = new WasmSnapScene();
        if (vpt0Bytes.byteLength > 0 || vpc0Bytes.byteLength > 0) {
          snapScene.set_viewports(vpt0Bytes, vpc0Bytes);
        }
        snapScene.mount_slot(0, new Uint8Array(indexed.snapPackBuffer));
      }
    }

    const activeClient = options.client ?? this.client;
    const record: ViewerSceneRecord = {
      sceneKey,
      docId: options.docId ?? null,
      layoutId: options.layoutId ?? null,
      client: activeClient,
      summary,
      layers,
      extents,
      camera: cam,
      tileStreamer: null,
      rasterAbort: null,
      inFlightImageHashes: new Set(),
      snapScene,
      snapPacks,
      vpt0Bytes,
      vpc0Bytes,
      driftReloadAttempted: false,
      encoderUpgradeTimer: null,
      encoderVersion: options.encoderVersion ?? null,
      etag: options.etag ?? xcfChecksumHex,
      layoutGeneration: options.layoutGeneration ?? null,
      xcfChecksumHex,
      layerVisibleBitset,
    };

    // Configure TileStreamer if ProgressiveLod0 with tiles and a client is available.
    let tileStreamer: TileStreamer | null = null;
    if (
      indexed.mode === XCF_MODE_PROGRESSIVE_LOD0 &&
      indexed.tiles.length > 0 &&
      activeClient &&
      (options.tileDescriptors || (options.docId && options.layoutId))
    ) {
      const descriptors =
        options.tileDescriptors ??
        buildTileDescriptorsFromLod0(options.docId!, options.layoutId!, indexed.tiles);
      tileStreamer = new TileStreamer({
        sceneKey,
        tiles: descriptors,
        client: activeClient,
        workerBridge: this.workerBridge,
        onTileReady: (tileId, indexedTile) => {
          if (this.disposed) return;
          this.renderer.mountTile(tileId, indexedTile, sceneKey);
          if (indexedTile.snapPackBuffer && indexedTile.snapPackBuffer.byteLength > 0) {
            record.snapPacks.set(tileId + 1, indexedTile.snapPackBuffer);
            record.snapScene?.mount_slot(tileId + 1, new Uint8Array(indexedTile.snapPackBuffer));
          }
          if (this.activeSceneKey === sceneKey) {
            this.scheduleRender();
          }
        },
        onTileError: (_tileId, err) => {
          if (
            this.disposed ||
            record.driftReloadAttempted ||
            !isDriftTileError(err) ||
            !record.docId ||
            !record.layoutId ||
            !activeClient
          ) {
            return;
          }
          record.driftReloadAttempted = true;
          record.tileStreamer?.suspend();
          void this.reloadSceneForDrift(record, activeClient);
        },
        onProgress: (progress) => {
          if (!this.disposed && this.activeSceneKey === sceneKey) {
            this.options.onTileProgress?.(progress);
          }
        },
      });
    }

    record.tileStreamer = tileStreamer;
    this.sceneRecords.set(sceneKey, record);

    if (shouldActivate) {
      this.activeSceneKey = sceneKey;
      this.camera = cam;
      this.layers = layers;
      this.sceneExtents = extents;
      this.sceneSummary = summary;
      this.syncCanvasSize();
      this.options.onCameraChange?.(this.camera.getZoomPercent());
      this.options.onSceneLoaded?.(summary);
      this.renderNow();
      tileStreamer?.updateViewport(this.camera);
    }

    if (indexed.images.length > 0 && activeClient && record.docId) {
      void this.loadMissingRasterTexturesForRecord(record, activeClient);
    }

    if (
      indexed.mode === XCF_MODE_COMPACT &&
      options.encoderVersion !== undefined &&
      options.encoderVersion < 2 &&
      record.docId &&
      record.layoutId &&
      activeClient
    ) {
      this.scheduleCompactEncoderUpgradePoll(record, activeClient, 0);
    }

    return summary;
  }

  private async reloadSceneForDrift(
    record: ViewerSceneRecord,
    client: XCadClient,
  ): Promise<void> {
    if (this.disposed || !record.docId || !record.layoutId) return;
    try {
      const detail = await client.getDrawing(record.docId);
      if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
      const layout = detail.layouts.find((l) => l.layoutId === record.layoutId);
      if (!layout) return;

      // Bound drift reloads: only reload when etag, layoutGeneration, or encoderVersion advanced.
      const prevEtag = record.etag ?? record.xcfChecksumHex;
      const etagChanged =
        Boolean(layout.etag) && (prevEtag === null || layout.etag !== prevEtag);
      const genChanged =
        layout.layoutGeneration !== undefined &&
        (record.layoutGeneration === null || layout.layoutGeneration !== record.layoutGeneration);
      const encChanged =
        layout.encoderVersion !== undefined &&
        (record.encoderVersion === null || layout.encoderVersion !== record.encoderVersion);
      if (!etagChanged && !genChanged && !encChanged) {
        return;
      }

      const freshBuf = await client.fetchLayoutXcf(layout.xcfUrl);
      if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
      const freshChecksum = readXcfHeaderChecksumHex(freshBuf);
      if (
        freshChecksum !== null &&
        record.xcfChecksumHex !== null &&
        freshChecksum === record.xcfChecksumHex &&
        !genChanged &&
        !encChanged
      ) {
        return;
      }

      await this.loadSceneBuffer(record.sceneKey, freshBuf, {
        docId: record.docId,
        layoutId: record.layoutId,
        client,
        ...(detail.rasterBindings ? { rasterBindings: detail.rasterBindings } : {}),
        ...(layout.encoderVersion !== undefined ? { encoderVersion: layout.encoderVersion } : {}),
        ...(layout.etag ? { etag: layout.etag } : {}),
        ...(layout.layoutGeneration !== undefined
          ? { layoutGeneration: layout.layoutGeneration }
          : {}),
        preserveCamera: true,
        backgroundRefresh: true,
      });
      if (!this.disposed) {
        this.options.onLayoutMetadataRefreshed?.(detail, layout);
      }
    } catch {
      // Transient reload failures leave the current LOD0 frame intact.
    }
  }

  private scheduleCompactEncoderUpgradePoll(
    record: ViewerSceneRecord,
    client: XCadClient,
    attemptIdx: number,
  ): void {
    if (
      this.disposed ||
      attemptIdx >= COMPACT_UPGRADE_POLL_BACKOFF_MS.length ||
      !record.docId ||
      !record.layoutId
    ) {
      return;
    }
    const delayMs = COMPACT_UPGRADE_POLL_BACKOFF_MS[attemptIdx]!;
    record.encoderUpgradeTimer = setTimeout(() => {
      record.encoderUpgradeTimer = null;
      if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
      void (async () => {
        try {
          const detail = await client.getDrawing(record.docId!);
          if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
          const layout = detail.layouts.find((l) => l.layoutId === record.layoutId);
          if (!layout) return;
          if ((layout.encoderVersion ?? 1) >= 2) {
            const freshBuf = await client.fetchLayoutXcf(layout.xcfUrl);
            if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
            await this.loadSceneBuffer(record.sceneKey, freshBuf, {
              docId: record.docId!,
              layoutId: record.layoutId!,
              client,
              ...(detail.rasterBindings ? { rasterBindings: detail.rasterBindings } : {}),
              ...(layout.encoderVersion !== undefined
                ? { encoderVersion: layout.encoderVersion }
                : {}),
              ...(layout.etag ? { etag: layout.etag } : {}),
              ...(layout.layoutGeneration !== undefined
                ? { layoutGeneration: layout.layoutGeneration }
                : {}),
              preserveCamera: true,
              backgroundRefresh: true,
            });
            if (!this.disposed) {
              this.options.onLayoutMetadataRefreshed?.(detail, layout);
            }
          } else {
            this.scheduleCompactEncoderUpgradePoll(record, client, attemptIdx + 1);
          }
        } catch {
          this.scheduleCompactEncoderUpgradePoll(record, client, attemptIdx + 1);
        }
      })();
    }, delayMs);
  }

  /**
   * Switches active tab/layout in `< 16 ms` when hot-resident on GPU (zero VBO re-upload),
   * or restores automatically in `< 150 ms` if background LRU-evicted.
   */
  switchScene(sceneKey: string): ViewerSceneSummary | null {
    this.assertActive();
    this.viewerLoadSeq += 1;
    this.cancelFlyAnimation();
    const record = this.sceneRecords.get(sceneKey);
    if (!record) return null;

    if (this.activeSceneKey !== sceneKey) {
      this.sceneRecords.get(this.activeSceneKey)?.tileStreamer?.suspend();
    }

    if (record.snapScene === null && record.snapPacks.size > 0) {
      this.ensureRecordSnapScene(record);
    }

    this.renderer.setActiveScene(sceneKey);
    this.activeSceneKey = sceneKey;
    this.camera = record.camera;
    this.layers = record.layers;
    this.sceneExtents = record.extents;
    this.sceneSummary = record.summary;
    this.syncCanvasSize();
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onSceneLoaded?.(record.summary);
    this.renderNow();
    record.tileStreamer?.updateViewport(this.camera);

    const activeClient = record.client ?? this.client;
    if (record.summary.images && record.summary.images.length > 0 && activeClient && record.docId) {
      void this.loadMissingRasterTexturesForRecord(record, activeClient);
    }
    return record.summary;
  }

  /** Closes a tab/layout scene, freeing GPU VBOs/textures, aborting tile fetches, and evicting worker cache. */
  closeScene(sceneKey: string): void {
    const record = this.sceneRecords.get(sceneKey);
    if (record) {
      this.clearRecordUpgradeTimer(record);
      this.disposeRecordSnap(record, true);
      record.tileStreamer?.dispose();
      record.rasterAbort?.abort();
      this.sceneRecords.delete(sceneKey);
    }
    this.renderer.removeScene(sceneKey);
    this.workerBridge.evictScene(sceneKey);

    if (this.activeSceneKey === sceneKey && !this.disposed) {
      this.viewerLoadSeq += 1;
      this.cancelFlyAnimation();
      const emptyKey = this.renderer.getDefaultSceneKey();
      this.activeSceneKey = emptyKey;
      this.camera = new CadCamera();
      this.layers = [];
      this.sceneSummary = null;
      this.sceneExtents = [-100, -100, 100, 100];
      this.syncCanvasSize();
      this.renderer.setActiveScene(emptyKey);
      this.renderNow();
    }
  }

  /** Hot-updates `rasterBindings` (after Stage-2 companion image upload) and loads newly bound textures immediately! */
  async updateRasterBindings(
    newBindings: Readonly<Record<string, string>>,
    sceneKey = this.activeSceneKey,
    clientOverride?: XCadClient,
  ): Promise<void> {
    this.assertActive();
    this.renderer.updateRasterBindings(newBindings, sceneKey);
    const record = this.sceneRecords.get(sceneKey);
    const activeClient = clientOverride ?? record?.client ?? this.client;
    if (record && activeClient && record.docId) {
      await this.loadMissingRasterTexturesForRecord(record, activeClient);
    }
    if (this.activeSceneKey === sceneKey) {
      this.renderNow();
    }
  }

  private async loadMissingRasterTexturesForRecord(
    record: ViewerSceneRecord,
    client: XCadClient,
  ): Promise<void> {
    if (!record.docId || this.disposed) return;
    const resident = this.renderer.getOrCreateScene(record.sceneKey);
    const hashesToLoad: string[] = [];
    const seen = new Set<string>();
    for (const img of resident.images) {
      const effHash = resolveEffectiveImageHash(img, resident.rasterBindings);
      if (
        effHash &&
        !seen.has(effHash) &&
        !resident.imageTextures.has(effHash) &&
        !record.inFlightImageHashes.has(effHash)
      ) {
        seen.add(effHash);
        hashesToLoad.push(effHash);
      }
    }
    if (hashesToLoad.length === 0) return;

    const ac = new AbortController();
    const prevAbort = record.rasterAbort;
    record.rasterAbort = ac;
    void prevAbort;

    const MAX_IMAGE_CONCURRENCY = 4;
    let nextIdx = 0;
    const worker = async () => {
      while (!this.disposed && !ac.signal.aborted) {
        const idx = nextIdx++;
        if (idx >= hashesToLoad.length) break;
        const hashHex = hashesToLoad[idx]!;
        if (resident.imageTextures.has(hashHex) || record.inFlightImageHashes.has(hashHex)) {
          continue;
        }
        record.inFlightImageHashes.add(hashHex);
        try {
          const blob = await client.fetchRasterImageBlob(record.docId!, hashHex, ac.signal);
          if (this.disposed || ac.signal.aborted) return;
          if (typeof createImageBitmap === 'function') {
            const bitmap = await createImageBitmap(blob, {
              imageOrientation: 'flipY',
              premultiplyAlpha: 'none',
            });
            if (this.disposed || ac.signal.aborted) {
              bitmap.close();
              return;
            }
            this.renderer.uploadImageTexture(hashHex, bitmap, record.sceneKey);
            bitmap.close();
            if (this.activeSceneKey === record.sceneKey) {
              this.scheduleRender();
            }
          }
        } catch {
          // Transient raster load failures remain retryable on next switch/rebind.
        } finally {
          record.inFlightImageHashes.delete(hashHex);
        }
      }
    };

    const workers = Array.from(
      { length: Math.min(MAX_IMAGE_CONCURRENCY, hashesToLoad.length) },
      () => worker(),
    );
    await Promise.all(workers);
  }

  /** Loads and mounts a layout's `search.xcf` (`SearchIndex`) into the shared Worker. */
  async loadSearchIndex(
    sceneKey: string,
    searchUrlOrBuffer: string | ArrayBuffer,
    signal?: AbortSignal,
  ): Promise<SearchIndexSummary> {
    this.assertActive();
    let buffer: ArrayBuffer;
    if (typeof searchUrlOrBuffer === 'string') {
      if (!this.client) {
        throw new Error('XCadClient is required to fetch search.xcf by URL');
      }
      buffer = await this.client.fetchSearchXcf(searchUrlOrBuffer, signal);
    } else {
      buffer = searchUrlOrBuffer;
    }
    return this.workerBridge.mountSearchIndex(sceneKey, buffer);
  }

  /** Executes 1:1 Unicode scalar case-folded full-text search in the shared Worker. */
  async searchText(
    query: string,
    options: TextSearchOptions = {},
    sceneKey = this.activeSceneKey,
  ): Promise<TextSearchMatch[]> {
    this.assertActive();
    return this.workerBridge.searchText(sceneKey, query, options);
  }

  getTileProgress(sceneKey = this.activeSceneKey): TileStreamProgress | null {
    return this.sceneRecords.get(sceneKey)?.tileStreamer?.getProgress() ?? null;
  }

  /** Renders a thumbnail (`ImageBitmap`/`ImageData`) using the single shared `SharedGpuContext.fboThumb`. */
  async renderThumbnailToBitmap(
    width: number,
    height: number,
    sceneKey = this.activeSceneKey,
  ): Promise<ThumbnailBitmapResult> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    return this.renderer.renderThumbnailToBitmap(sceneKey, width, height, record?.extents);
  }

  private updateActiveTileStreamer(): void {
    const record = this.sceneRecords.get(this.activeSceneKey);
    record?.tileStreamer?.updateViewport(this.camera);
  }

  syncCanvasSize(): boolean {
    const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
    const rect = this.canvas.getBoundingClientRect();
    const cssW = Math.max(1, Math.round(rect.width || this.canvas.clientWidth || this.canvas.width || 640));
    const cssH = Math.max(1, Math.round(rect.height || this.canvas.clientHeight || this.canvas.height || 480));
    const pxW = Math.max(1, Math.round(cssW * dpr));
    const pxH = Math.max(1, Math.round(cssH * dpr));

    const changed =
      this.canvas.width !== pxW ||
      this.canvas.height !== pxH ||
      this.camera.viewportWidth !== cssW ||
      this.camera.viewportHeight !== cssH ||
      this.camera.dpr !== dpr;

    if (this.canvas.width !== pxW) this.canvas.width = pxW;
    if (this.canvas.height !== pxH) this.canvas.height = pxH;
    this.camera.setViewport(cssW, cssH, dpr);
    return changed;
  }

  scheduleRender(): void {
    if (this.disposed || this.rafId !== null) return;
    if (typeof requestAnimationFrame === 'function') {
      this.rafId = requestAnimationFrame(() => {
        this.rafId = null;
        this.renderNow();
      });
    } else {
      this.renderNow();
    }
  }

  renderNow(): void {
    if (this.disposed) return;
    this.renderer.render(this.camera, this.canvas.width, this.canvas.height);
  }

  private getLocalPointer(ev: MouseEvent | PointerEvent): [number, number] {
    const rect = this.canvas.getBoundingClientRect();
    return [ev.clientX - rect.left, ev.clientY - rect.top];
  }

  private handlePointerDown(ev: PointerEvent): void {
    if (this.disposed) return;
    if (ev.button !== 0 && ev.button !== 1) return;
    this.cancelFlyAnimation();
    const [x, y] = this.getLocalPointer(ev);
    this.dragging = true;
    this.dragMode = ev.button === 1 ? 'pan' : this.tool;
    this.activePointerId = ev.pointerId;
    this.dragStartX = x;
    this.dragStartY = y;
    this.lastPointerX = x;
    this.lastPointerY = y;
    try {
      this.canvas.setPointerCapture(ev.pointerId);
    } catch {
      // Ignore synthetic events without active pointer capture.
    }
  }

  private handlePointerMove(ev: PointerEvent): void {
    if (this.disposed) return;
    const [x, y] = this.getLocalPointer(ev);

    if (!this.dragging) {
      this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
      return;
    }

    if (this.dragMode === 'zoom-window') {
      this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
      const rect: ScreenRect = {
        x: Math.min(this.dragStartX, x),
        y: Math.min(this.dragStartY, y),
        width: Math.abs(x - this.dragStartX),
        height: Math.abs(y - this.dragStartY),
      };
      this.options.onWindowZoomChange?.(rect);
      return;
    }

    const dx = x - this.lastPointerX;
    const dy = y - this.lastPointerY;
    this.lastPointerX = x;
    this.lastPointerY = y;
    this.camera.panByScreenDelta(dx, dy);
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
    this.scheduleRender();
    this.updateActiveTileStreamer();
  }

  private releaseActivePointer(): void {
    if (this.activePointerId !== null) {
      try {
        this.canvas.releasePointerCapture(this.activePointerId);
      } catch {
        // Ignore if not captured.
      }
      this.activePointerId = null;
    }
  }

  private handlePointerCancel(): void {
    if (this.disposed || !this.dragging) return;
    const mode = this.dragMode;
    this.dragging = false;
    this.dragMode = null;
    this.releaseActivePointer();
    if (mode === 'zoom-window') {
      this.options.onWindowZoomChange?.(null);
    }
  }

  private handlePointerUp(ev: PointerEvent): void {
    if (this.disposed || !this.dragging) return;
    const [x, y] = this.getLocalPointer(ev);
    const mode = this.dragMode;
    this.dragging = false;
    this.dragMode = null;
    this.releaseActivePointer();

    if (mode === 'zoom-window') {
      this.tool = 'pan';
      this.options.onToolChange?.('pan');
      this.options.onWindowZoomChange?.(null);
      if (Math.abs(x - this.dragStartX) >= 6 && Math.abs(y - this.dragStartY) >= 6) {
        this.camera.zoomToScreenWindow(this.dragStartX, this.dragStartY, x, y);
        this.options.onCameraChange?.(this.camera.getZoomPercent());
        this.renderNow();
        this.updateActiveTileStreamer();
      }
    }
  }

  private handleWheel(ev: WheelEvent): void {
    if (this.disposed) return;
    ev.preventDefault();
    this.cancelFlyAnimation();
    const [x, y] = this.getLocalPointer(ev);
    const factor = ev.deltaY < 0 ? 1.15 : 1 / 1.15;
    this.camera.zoomAtScreenPoint(factor, x, y);
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
    this.scheduleRender();
    this.updateActiveTileStreamer();
  }

  /** Releases all WebGL2 handles, DOM listeners, ResizeObserver, rAF, TileStreamers, and owned Worker/Context. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;

    this.cancelFlyAnimation();
    if (this.rafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }

    this.resizeObserver?.disconnect();
    this.resizeObserver = null;

    this.unsubscribeContextLost?.();
    this.unsubscribeContextLost = null;
    this.unsubscribeContextRestored?.();
    this.unsubscribeContextRestored = null;
    this.unsubscribePoolEvicted?.();
    this.unsubscribePoolEvicted = null;

    this.canvas.removeEventListener('pointerdown', this.onPointerDownBound);
    this.canvas.removeEventListener('pointermove', this.onPointerMoveBound);
    this.canvas.removeEventListener('pointerup', this.onPointerUpBound);
    this.canvas.removeEventListener('pointercancel', this.onPointerCancelBound);
    this.canvas.removeEventListener('wheel', this.onWheelBound);
    this.canvas.removeEventListener('dblclick', this.onDblClickBound);

    for (const record of this.sceneRecords.values()) {
      this.clearRecordUpgradeTimer(record);
      this.disposeRecordSnap(record, true);
      record.tileStreamer?.dispose();
      record.rasterAbort?.abort();
    }
    this.sceneRecords.clear();

    this.renderer.setOnGlyphAtlasInvalidated(null);
    this.renderer.dispose();
    if (this.ownsResourcePool) {
      this.resourcePool.dispose();
    }
    if (this.ownsSharedContext) {
      this.sharedContext.dispose();
    }
    if (this.ownsWorkerBridge) {
      this.workerBridge.dispose();
    }
    void this.gl;
    void makeSceneKey;
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}
