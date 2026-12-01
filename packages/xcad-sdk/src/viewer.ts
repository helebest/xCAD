import {
  MEASURE_EVAL_OP_ANGLE_3PT,
  MEASURE_EVAL_OP_ANGLE_LINES,
  MEASURE_EVAL_OP_ARC_3PT,
  MEASURE_EVAL_OP_POLYGON_AREA,
  MEASURE_SCENE_OP_PICK_RING,
  MEASURE_SCENE_OP_POINT_IN_VIEWPORT,
  MEASURE_SCENE_OP_RESOLVE_SPACE,
  MEASURE_SCENE_OP_SPACE_INFO,
  MEASURE_SCENE_OP_UNPROJECT_RTE,
  SharedXcfWorkerBridge,
  WasmSnapScene,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  ensureCoreInitialized,
  makeSceneKey,
  xcad_measure_eval,
  type SearchIndexSummary,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfIndexedPayload,
} from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import { SharedGpuContext } from './gpu-context.js';
import type { XCadClient } from './index.js';
import {
  MeasurementSessionStore,
  makeMeasureSpaceKey,
  type AngleMeasurementRecord,
  type ArcMeasurementRecord,
  type AreaMeasurementRecord,
  type CoordinateMeasurementRecord,
  type LengthMeasurementRecord,
  type MeasureSceneUnitMeta,
  type MeasureSpaceDescriptor,
  type PolylineMeasurementRecord,
} from './measurement.js';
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
  private readonly measurementStore = new MeasurementSessionStore();

  private readonly onPointerDownBound: (ev: PointerEvent) => void;
  private readonly onPointerMoveBound: (ev: PointerEvent) => void;
  private readonly onPointerUpBound: (ev: PointerEvent) => void;
  private readonly onPointerCancelBound: () => void;
  private readonly onWheelBound: (ev: WheelEvent) => void;
  private readonly onDblClickBound: (ev: MouseEvent) => void;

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
    this.onDblClickBound = (ev) => {
      if (!ev.defaultPrevented) {
        this.fitExtents();
      }
    };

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
    if (record.snapPacks.size === 0 && record.vpt0Bytes.byteLength === 0) return null;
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

  /** Returns the session-scoped measurement ledger & `M-07` calibration store. */
  getMeasurementStore(): MeasurementSessionStore {
    return this.measurementStore;
  }

  /** Returns `$INSUNITS` and `HEAD.measurement` metadata for `sceneKey`. */
  getActiveSceneUnitMeta(sceneKey = this.activeSceneKey): MeasureSceneUnitMeta {
    const rec = this.sceneRecords.get(sceneKey);
    if (!rec) return { insUnits: 4, measurement: 1 };
    return {
      insUnits: rec.summary.head.insUnits,
      measurement: rec.summary.head.measurement,
    };
  }

  private isPaperRecord(record: ViewerSceneRecord): boolean {
    return record.summary.head.layoutKind !== 0;
  }

  private buildSpaceDescriptorFromCode(
    record: ViewerSceneRecord,
    spaceCode: number,
  ): MeasureSpaceDescriptor {
    if (spaceCode < 0) {
      return {
        kind: 'model',
        spaceCode: -1,
        viewportId: null,
        viewportScale: 1,
        linearScale: 1,
        isTilted3dProjection: false,
      };
    }
    if (spaceCode === 0) {
      return {
        kind: 'paper',
        spaceCode: 0,
        viewportId: 0,
        viewportScale: 1,
        linearScale: 1,
        isTilted3dProjection: false,
      };
    }
    const snap = this.ensureRecordSnapScene(record);
    const ox = record.camera.originX;
    const oy = record.camera.originY;
    let linearScale = 1.0;
    let isTilted = false;
    let vpScale = 1.0;
    if (snap) {
      const info = snap.measure_scene_op(
        MEASURE_SCENE_OP_SPACE_INFO,
        new Float64Array([spaceCode, ox, oy]),
        new Uint32Array(0),
      );
      if (info.length >= 3) {
        linearScale = info[0]!;
        isTilted = info[1]! !== 0;
        vpScale = info[2]!;
      }
    }
    return {
      kind: 'viewport',
      spaceCode,
      viewportId: spaceCode,
      viewportScale: vpScale,
      linearScale,
      isTilted3dProjection: isTilted,
    };
  }

  private unprojectRteWithRecord(
    record: ViewerSceneRecord,
    space: MeasureSpaceDescriptor,
    rteX: number,
    rteY: number,
  ): { true2: [number, number]; wcs3: [number, number, number] } {
    const ox = record.camera.originX;
    const oy = record.camera.originY;
    const snap = this.ensureRecordSnapScene(record);
    if (snap && space.kind === 'viewport') {
      const raw = snap.measure_scene_op(
        MEASURE_SCENE_OP_UNPROJECT_RTE,
        new Float64Array([space.spaceCode, ox, oy, rteX, rteY]),
        new Uint32Array(0),
      );
      if (raw.length >= 5) {
        return {
          true2: [raw[0]!, raw[1]!],
          wcs3: [raw[2]!, raw[3]!, raw[4]!],
        };
      }
    }
    return {
      true2: [ox + rteX, oy + rteY],
      wcs3: [ox + rteX, oy + rteY, 0],
    };
  }

  /**
   * Resolves the first-pick `MeasureSpaceDescriptor` (`ModelSpace` | `PaperSheet` | `PaperViewport(k)`).
   * Pass `pickedViewportId` when `P0` snapped or picked a primitive so `vp == 0` titleblock entities
   * drawn over a viewport lock cleanly to `PaperSheet`.
   */
  resolveMeasureSpaceAtWorld(
    worldX: number,
    worldY: number,
    pickedViewportId: number | null = null,
    sceneKey = this.activeSceneKey,
  ): MeasureSpaceDescriptor {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    if (!record || !this.isPaperRecord(record)) {
      return {
        kind: 'model',
        spaceCode: -1,
        viewportId: null,
        viewportScale: 1,
        linearScale: 1,
        isTilted3dProjection: false,
      };
    }
    const ox = record.camera.originX;
    const oy = record.camera.originY;
    const snap = this.ensureRecordSnapScene(record);
    if (!snap) {
      return this.buildSpaceDescriptorFromCode(record, pickedViewportId ?? 0);
    }
    const raw = snap.measure_scene_op(
      MEASURE_SCENE_OP_RESOLVE_SPACE,
      new Float64Array([
        1,
        worldX - ox,
        worldY - oy,
        pickedViewportId === null ? -1 : pickedViewportId,
        ox,
        oy,
      ]),
      new Uint32Array(0),
    );
    if (raw.length >= 4) {
      const code = Math.round(raw[0]!);
      if (code < 0) return this.buildSpaceDescriptorFromCode(record, -1);
      if (code === 0) return this.buildSpaceDescriptorFromCode(record, 0);
      return {
        kind: 'viewport',
        spaceCode: code,
        viewportId: code,
        linearScale: raw[1]!,
        isTilted3dProjection: raw[2]! !== 0,
        viewportScale: raw[3]!,
      };
    }
    return this.buildSpaceDescriptorFromCode(record, 0);
  }

  /** Checks whether `(worldX, worldY)` lies inside the clip boundary of `viewportId`. */
  isPointInLockedViewportAtWorld(
    worldX: number,
    worldY: number,
    viewportId: number,
    sceneKey = this.activeSceneKey,
  ): boolean {
    this.assertActive();
    if (viewportId <= 0) return true;
    const record = this.sceneRecords.get(sceneKey);
    if (!record) return false;
    const snap = this.ensureRecordSnapScene(record);
    if (!snap) return true;
    const res = snap.measure_scene_op(
      MEASURE_SCENE_OP_POINT_IN_VIEWPORT,
      new Float64Array([viewportId, worldX - record.camera.originX, worldY - record.camera.originY]),
      new Uint32Array(0),
    );
    return (res[0] ?? 0) !== 0;
  }

  /** Lists all calibratable measurement spaces for a loaded scene (`Model` OR `[PaperSheet, ...VPT0]`). */
  getAvailableMeasureSpaces(sceneKey = this.activeSceneKey): MeasureSpaceDescriptor[] {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    if (!record || !this.isPaperRecord(record)) {
      return [
        {
          kind: 'model',
          spaceCode: -1,
          viewportId: null,
          viewportScale: 1,
          linearScale: 1,
          isTilted3dProjection: false,
        },
      ];
    }
    const spaces: MeasureSpaceDescriptor[] = [this.buildSpaceDescriptorFromCode(record, 0)];
    const seenIds = new Set<number>();
    for (const vp of record.summary.viewports) {
      if (vp.viewportId > 0 && !seenIds.has(vp.viewportId)) {
        seenIds.add(vp.viewportId);
        spaces.push(this.buildSpaceDescriptorFromCode(record, vp.viewportId));
      }
    }
    return spaces;
  }

  /**
   * Returns the RTE-space clip polygon (`VPC0` polygon or `paperCenterRte ± 0.5 * paperSize` rect)
   * for a Paper-Space viewport (`viewportId > 0`), or `null` for Model / PaperSheet spaces.
   */
  getViewportClipPolygonRte(
    viewportId: number,
    sceneKey = this.activeSceneKey,
  ): [number, number][] | null {
    this.assertActive();
    if (viewportId <= 0) return null;
    const record = this.sceneRecords.get(sceneKey);
    if (!record) return null;
    const vp = record.summary.viewports.find((v) => v.viewportId === viewportId);
    if (!vp) return null;

    if (
      vp.clipVertCount >= 3 &&
      record.vpc0Bytes.byteLength >= (vp.clipVertStart + vp.clipVertCount) * 8
    ) {
      const dv = new DataView(
        record.vpc0Bytes.buffer,
        record.vpc0Bytes.byteOffset,
        record.vpc0Bytes.byteLength,
      );
      const poly: [number, number][] = [];
      for (let i = 0; i < vp.clipVertCount; i += 1) {
        const off = (vp.clipVertStart + i) * 8;
        poly.push([dv.getFloat32(off, true), dv.getFloat32(off + 4, true)]);
      }
      return poly;
    }

    const [cx, cy] = vp.paperCenterRte;
    const hx = 0.5 * Math.abs(vp.paperSize[0]);
    const hy = 0.5 * Math.abs(vp.paperSize[1]);
    if (!(hx > 0 && hy > 0)) return null;
    return [
      [cx - hx, cy - hy],
      [cx + hx, cy - hy],
      [cx + hx, cy + hy],
      [cx - hx, cy + hy],
    ];
  }

  /** `M-05`: True-scale coordinate readout at `(worldX, worldY)`. */
  measureCoordinateAtWorld(
    worldX: number,
    worldY: number,
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<CoordinateMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const resolvedSpace = space ?? this.resolveMeasureSpaceAtWorld(worldX, worldY, null, sceneKey);
    if (!record) {
      return {
        kind: 'coordinate',
        space: resolvedSpace,
        spaceKey: makeMeasureSpaceKey(resolvedSpace),
        rawX: worldX,
        rawY: worldY,
        wcs3d: [worldX, worldY, 0],
        pointRte: [worldX, worldY],
      };
    }
    const rteX = worldX - record.camera.originX;
    const rteY = worldY - record.camera.originY;
    const { wcs3 } = this.unprojectRteWithRecord(record, resolvedSpace, rteX, rteY);
    return {
      kind: 'coordinate',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      rawX: wcs3[0],
      rawY: wcs3[1],
      wcs3d: wcs3,
      pointRte: [rteX, rteY],
    };
  }

  /** `M-01`: True-scale length, delta X/Y, and angle between two world points. */
  measureLengthBetweenWorld(
    p0World: { x: number; y: number },
    p1World: { x: number; y: number },
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<LengthMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(p0World.x, p0World.y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const p0Rte: [number, number] = [p0World.x - ox, p0World.y - oy];
    const p1Rte: [number, number] = [p1World.x - ox, p1World.y - oy];
    const p0True = record
      ? this.unprojectRteWithRecord(record, resolvedSpace, p0Rte[0], p0Rte[1]).true2
      : ([p0World.x, p0World.y] as [number, number]);
    const p1True = record
      ? this.unprojectRteWithRecord(record, resolvedSpace, p1Rte[0], p1Rte[1]).true2
      : ([p1World.x, p1World.y] as [number, number]);
    const dx = p1True[0] - p0True[0];
    const dy = p1True[1] - p0True[1];
    const length = Math.hypot(dx, dy);
    let ang = length > 1e-12 ? Math.atan2(dy, dx) : 0;
    if (ang < 0) ang += Math.PI * 2;
    return {
      kind: 'length',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      rawLength: length,
      rawDx: dx,
      rawDy: dy,
      angleDeg: (ang * 180) / Math.PI,
      p0Rte,
      p1Rte,
      p0True,
      p1True,
    };
  }

  /** `M-02`: True-scale continuous polyline segment and cumulative lengths. */
  measurePolylineWorld(
    pointsWorld: ReadonlyArray<{ x: number; y: number }>,
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<PolylineMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const first = pointsWorld[0] ?? { x: 0, y: 0 };
    const resolvedSpace = space ?? this.resolveMeasureSpaceAtWorld(first.x, first.y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const pointsRte: [number, number][] = [];
    const pointsTrue: [number, number][] = [];
    for (const p of pointsWorld) {
      const rx = p.x - ox;
      const ry = p.y - oy;
      pointsRte.push([rx, ry]);
      pointsTrue.push(
        record
          ? this.unprojectRteWithRecord(record, resolvedSpace, rx, ry).true2
          : [p.x, p.y],
      );
    }
    const rawSegmentLengths: number[] = [];
    let rawTotalLength = 0;
    for (let i = 0; i + 1 < pointsTrue.length; i += 1) {
      const a = pointsTrue[i]!;
      const b = pointsTrue[i + 1]!;
      const seg = Math.hypot(b[0] - a[0], b[1] - a[1]);
      rawSegmentLengths.push(seg);
      rawTotalLength += seg;
    }
    return {
      kind: 'polyline',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      rawTotalLength,
      rawSegmentLengths,
      pointsRte,
      pointsTrue,
    };
  }

  /**
   * `M-03 Mode A`: 1-click closed `RNG0` ring arbitration & true-scale area/perimeter measurement.
   * Returns `ringLoopsRte` for Canvas 2D `fill('evenodd')` contour highlighting.
   */
  pickAndMeasureRingAreaAtWorld(
    worldX: number,
    worldY: number,
    options: PickPrimitiveOptions = {},
  ): Omit<AreaMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> | null {
    this.assertActive();
    const sceneKey = options.sceneKey ?? this.activeSceneKey;
    const record = this.sceneRecords.get(sceneKey);
    if (!record) return null;
    const snap = this.ensureRecordSnapScene(record);
    if (!snap) return null;
    const ox = record.camera.originX;
    const oy = record.camera.originY;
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
    const raw = snap.measure_scene_op(
      MEASURE_SCENE_OP_PICK_RING,
      new Float64Array([worldX - ox, worldY - oy, radiusRte, lockedVpt]),
      layerBitset,
    );
    if (raw.length < 15) return null;

    const viewportId = Math.round(raw[3]!);
    const layoutArea = raw[5]!;
    const layoutPerimeter = raw[6]!;
    const centroidRte: [number, number] = [raw[7]!, raw[8]!];
    const bboxRte: [number, number, number, number] = [raw[9]!, raw[10]!, raw[11]!, raw[12]!];
    const loopCount = Math.round(raw[14]!);
    const ringLoopsRte: [number, number][][] = [];
    let cursor = 15;
    for (let li = 0; li < loopCount && cursor < raw.length; li += 1) {
      const vCount = Math.round(raw[cursor++]!);
      const loop: [number, number][] = [];
      for (let vi = 0; vi < vCount && cursor + 1 < raw.length; vi += 1) {
        loop.push([raw[cursor++]!, raw[cursor++]!]);
      }
      if (loop.length >= 3) ringLoopsRte.push(loop);
    }

    const spaceCode = this.isPaperRecord(record) ? viewportId : -1;
    const space = this.buildSpaceDescriptorFromCode(record, spaceCode);
    const s = space.linearScale;
    return {
      kind: 'area',
      mode: 'ring',
      space,
      spaceKey: makeMeasureSpaceKey(space),
      rawArea: Math.max(0, layoutArea) * s * s,
      rawPerimeter: Math.max(0, layoutPerimeter) * s,
      isSelfIntersecting: false,
      pointsRte: [],
      ringLoopsRte,
      centroidRte,
      bboxRte,
    };
  }

  /**
   * `M-03 Mode B`: Manual polygon (`3 <= N <= 256`) exact even-odd net area & perimeter via WASM.
   */
  measurePolygonAreaWorld(
    pointsWorld: ReadonlyArray<{ x: number; y: number }>,
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<AreaMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> | null {
    this.assertActive();
    if (pointsWorld.length < 3 || pointsWorld.length > 256) return null;
    const record = this.sceneRecords.get(sceneKey);
    const first = pointsWorld[0]!;
    const resolvedSpace = space ?? this.resolveMeasureSpaceAtWorld(first.x, first.y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const pointsRte: [number, number][] = [];
    const flatTrue = new Float64Array(pointsWorld.length * 2);
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    let cx = 0;
    let cy = 0;
    for (let i = 0; i < pointsWorld.length; i += 1) {
      const p = pointsWorld[i]!;
      const rx = p.x - ox;
      const ry = p.y - oy;
      pointsRte.push([rx, ry]);
      if (rx < minX) minX = rx;
      if (rx > maxX) maxX = rx;
      if (ry < minY) minY = ry;
      if (ry > maxY) maxY = ry;
      cx += rx / pointsWorld.length;
      cy += ry / pointsWorld.length;
      const t2 = record
        ? this.unprojectRteWithRecord(record, resolvedSpace, rx, ry).true2
        : ([p.x, p.y] as [number, number]);
      flatTrue[i * 2] = t2[0];
      flatTrue[i * 2 + 1] = t2[1];
    }
    const res = xcad_measure_eval(MEASURE_EVAL_OP_POLYGON_AREA, flatTrue);
    if (res.length < 4 || res[3]! !== 0) return null;
    const isSelfIntersecting = res[2]! !== 0;

    // Area-weighted polygon centroid in rebased RTE coordinates (fallback to vertex mean if degenerate/self-intersecting).
    let centroidX = cx;
    let centroidY = cy;
    if (!isSelfIntersecting && pointsRte.length >= 3) {
      let twiceArea = 0;
      let sumX = 0;
      let sumY = 0;
      const n = pointsRte.length;
      for (let i = 0; i < n; i += 1) {
        const a = pointsRte[i]!;
        const b = pointsRte[(i + 1) % n]!;
        const ax = a[0] - cx;
        const ay = a[1] - cy;
        const bx = b[0] - cx;
        const by = b[1] - cy;
        const cross = ax * by - bx * ay;
        twiceArea += cross;
        sumX += (ax + bx) * cross;
        sumY += (ay + by) * cross;
      }
      const extent = Math.max(maxX - minX, maxY - minY);
      if (Math.abs(twiceArea) > 1e-12 * extent * extent) {
        centroidX = cx + sumX / (3 * twiceArea);
        centroidY = cy + sumY / (3 * twiceArea);
      }
    }

    return {
      kind: 'area',
      mode: 'polygon',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      rawArea: res[0]!,
      rawPerimeter: res[1]!,
      isSelfIntersecting,
      pointsRte,
      ringLoopsRte: [pointsRte],
      centroidRte: [centroidX, centroidY],
      bboxRte: [minX, minY, maxX, maxY],
    };
  }

  /** `M-04` (2-line mode): Solves extended line-line angle with parallel guard and cursor sector via WASM. */
  measureAngleFromLinesWorld(
    lineA: readonly [{ x: number; y: number }, { x: number; y: number }],
    lineB: readonly [{ x: number; y: number }, { x: number; y: number }],
    cursorWorld: { x: number; y: number } | null = null,
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<AngleMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(lineA[0].x, lineA[0].y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this.unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
        : [p.x, p.y];
    const a0 = unproj(lineA[0]);
    const a1 = unproj(lineA[1]);
    const b0 = unproj(lineB[0]);
    const b1 = unproj(lineB[1]);
    const cur = cursorWorld ? unproj(cursorWorld) : null;
    const raw = xcad_measure_eval(
      MEASURE_EVAL_OP_ANGLE_LINES,
      new Float64Array([
        a0[0], a0[1], a1[0], a1[1], b0[0], b0[1], b1[0], b1[1],
        cur ? 1 : 0, cur ? cur[0] : 0, cur ? cur[1] : 0,
      ]),
    );
    const isParallel = (raw[6] ?? 1) !== 0;
    const vertexTrue: [number, number] = [raw[4] ?? 0, raw[5] ?? 0];
    const ray1AngleRad = raw[7] ?? 0;
    const ray2AngleRad = raw[8] ?? 0;

    // Compute RTE intersection for overlay anchor, gated on `!isParallel` and length-relative determinant.
    const ptsRte: [number, number][] = [
      [lineA[0].x - ox, lineA[0].y - oy],
      [lineA[1].x - ox, lineA[1].y - oy],
      [lineB[0].x - ox, lineB[0].y - oy],
      [lineB[1].x - ox, lineB[1].y - oy],
    ];
    const da = [ptsRte[1]![0] - ptsRte[0]![0], ptsRte[1]![1] - ptsRte[0]![1]];
    const db = [ptsRte[3]![0] - ptsRte[2]![0], ptsRte[3]![1] - ptsRte[2]![1]];
    const la = Math.hypot(da[0]!, da[1]!);
    const lb = Math.hypot(db[0]!, db[1]!);
    const cr = da[0]! * db[1]! - da[1]! * db[0]!;
    let vertexRte: [number, number] = [
      0.25 * (ptsRte[0]![0] + ptsRte[1]![0] + ptsRte[2]![0] + ptsRte[3]![0]),
      0.25 * (ptsRte[0]![1] + ptsRte[1]![1] + ptsRte[2]![1] + ptsRte[3]![1]),
    ];
    if (!isParallel && la > 1e-12 && lb > 1e-12 && Math.abs(cr) > 1e-9 * la * lb) {
      const t =
        ((ptsRte[2]![0] - ptsRte[0]![0]) * db[1]! - (ptsRte[2]![1] - ptsRte[0]![1]) * db[0]!) / cr;
      vertexRte = [ptsRte[0]![0] + t * da[0]!, ptsRte[0]![1] + t * da[1]!];
    }

    // Match the active true-space sector rays back to RTE-space ray directions so twisted/mirrored VPT0 arcs align.
    let ray1RteAngleRad = ray1AngleRad;
    let ray2RteAngleRad = ray2AngleRad;
    if (!isParallel && la > 1e-12 && lb > 1e-12) {
      const candDirs: [number, number][] = [
        [da[0]! / la, da[1]! / la],
        [-da[0]! / la, -da[1]! / la],
        [db[0]! / lb, db[1]! / lb],
        [-db[0]! / lb, -db[1]! / lb],
      ];
      const step = Math.max(1e-3, Math.min(la, lb) * 0.25);
      const baseTrue = record
        ? this.unprojectRteWithRecord(record, resolvedSpace, vertexRte[0], vertexRte[1]).true2
        : vertexTrue;
      const mapped = candDirs.map((dir) => {
        const probeRte: [number, number] = [
          vertexRte[0] + dir[0] * step,
          vertexRte[1] + dir[1] * step,
        ];
        const probeTrue = record
          ? this.unprojectRteWithRecord(record, resolvedSpace, probeRte[0], probeRte[1]).true2
          : probeRte;
        return {
          rteAng: Math.atan2(dir[1], dir[0]),
          trueAng: Math.atan2(probeTrue[1] - baseTrue[1], probeTrue[0] - baseTrue[0]),
        };
      });
      const angDist = (a: number, b: number) => {
        let d = (a - b) % (Math.PI * 2);
        if (d > Math.PI) d -= Math.PI * 2;
        if (d < -Math.PI) d += Math.PI * 2;
        return Math.abs(d);
      };
      const pickClosestRteAng = (targetTrueAng: number): number => {
        let best = mapped[0]!;
        let bestErr = angDist(best.trueAng, targetTrueAng);
        for (let i = 1; i < mapped.length; i += 1) {
          const err = angDist(mapped[i]!.trueAng, targetTrueAng);
          if (err < bestErr) {
            bestErr = err;
            best = mapped[i]!;
          }
        }
        return best.rteAng;
      };
      ray1RteAngleRad = pickClosestRteAng(ray1AngleRad);
      ray2RteAngleRad = pickClosestRteAng(ray2AngleRad);
    }

    return {
      kind: 'angle',
      mode: 'two-line',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      angleDeg: raw[1] ?? 0,
      supplementaryDeg: raw[3] ?? 180,
      isParallel,
      vertexRte,
      vertexTrue,
      ray1AngleRad,
      ray2AngleRad,
      ray1RteAngleRad,
      ray2RteAngleRad,
      pointsRte: ptsRte,
    };
  }

  /** `M-04` (3-point mode: vertex `V -> A -> B`) via WASM. */
  measureAngleFromPointsWorld(
    vertexWorld: { x: number; y: number },
    p1World: { x: number; y: number },
    p2World: { x: number; y: number },
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<AngleMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(vertexWorld.x, vertexWorld.y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this.unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
        : [p.x, p.y];
    const v = unproj(vertexWorld);
    const a = unproj(p1World);
    const b = unproj(p2World);
    const raw = xcad_measure_eval(
      MEASURE_EVAL_OP_ANGLE_3PT,
      new Float64Array([v[0], v[1], a[0], a[1], b[0], b[1]]),
    );
    const vRte: [number, number] = [vertexWorld.x - ox, vertexWorld.y - oy];
    const p1Rte: [number, number] = [p1World.x - ox, p1World.y - oy];
    const p2Rte: [number, number] = [p2World.x - ox, p2World.y - oy];
    return {
      kind: 'angle',
      mode: 'three-point',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      angleDeg: raw[1] ?? 0,
      supplementaryDeg: raw[3] ?? 180,
      isParallel: (raw[6] ?? 1) !== 0,
      vertexRte: vRte,
      vertexTrue: [raw[4] ?? v[0], raw[5] ?? v[1]],
      ray1AngleRad: raw[7] ?? 0,
      ray2AngleRad: raw[8] ?? 0,
      ray1RteAngleRad: Math.atan2(p1Rte[1] - vRte[1], p1Rte[0] - vRte[0]),
      ray2RteAngleRad: Math.atan2(p2Rte[1] - vRte[1], p2Rte[0] - vRte[0]),
      pointsRte: [vRte, p1Rte, p2Rte],
    };
  }

  /** `M-06` (analytic `ARC0` mode): Picks an `ARC0` primitive and computes exact true-scale arc metrics. */
  pickAndMeasureArcAtWorld(
    worldX: number,
    worldY: number,
    options: PickPrimitiveOptions = {},
  ): Omit<ArcMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> | null {
    this.assertActive();
    const pick = this.queryPickPrimitiveAtWorld(worldX, worldY, options);
    if (!pick || pick.kind !== 'arc') return null;
    const sceneKey = options.sceneKey ?? this.activeSceneKey;
    const record = this.sceneRecords.get(sceneKey);
    const spaceCode = record && this.isPaperRecord(record) ? pick.viewportId : -1;
    const space = record
      ? this.buildSpaceDescriptorFromCode(record, spaceCode)
      : ({
          kind: 'model',
          spaceCode: -1,
          viewportId: null,
          viewportScale: 1,
          linearScale: 1,
          isTilted3dProjection: false,
        } as MeasureSpaceDescriptor);
    const rawRadius = Math.abs(pick.radius) * space.linearScale;
    const absSweep = Math.min(Math.PI * 2, Math.abs(pick.sweepAngleRad));
    const rawArcLength = rawRadius * absSweep;
    const rawChordLength = 2 * rawRadius * Math.sin(0.5 * absSweep);
    const p0Rte: [number, number] = [
      pick.centerRte[0] + pick.radius * Math.cos(pick.startAngleRad),
      pick.centerRte[1] + pick.radius * Math.sin(pick.startAngleRad),
    ];
    const endAng = pick.startAngleRad + pick.sweepAngleRad;
    const p1Rte: [number, number] = [
      pick.centerRte[0] + pick.radius * Math.cos(endAng),
      pick.centerRte[1] + pick.radius * Math.sin(endAng),
    ];
    return {
      kind: 'arc',
      mode: 'analytic',
      space,
      spaceKey: makeMeasureSpaceKey(space),
      rawArcLength,
      rawRadius,
      rawChordLength,
      centralAngleDeg: (absSweep * 180) / Math.PI,
      centerRte: pick.centerRte,
      startAngleRad: pick.startAngleRad,
      sweepAngleRad: pick.sweepAngleRad,
      pointsRte: [p0Rte, p1Rte],
    };
  }

  /** `M-06` (3-point circumcircle fallback): Returns `null` when points are collinear. */
  measureArcFrom3PointsWorld(
    p1World: { x: number; y: number },
    pMidWorld: { x: number; y: number },
    p2World: { x: number; y: number },
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<ArcMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> | null {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(p1World.x, p1World.y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this.unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
        : [p.x, p.y];
    const t1 = unproj(p1World);
    const tm = unproj(pMidWorld);
    const t2 = unproj(p2World);
    const raw = xcad_measure_eval(
      MEASURE_EVAL_OP_ARC_3PT,
      new Float64Array([t1[0], t1[1], tm[0], tm[1], t2[0], t2[1]]),
    );
    if (raw.length < 9) return null;
    // Also compute RTE-space circumcenter for overlay arc rendering
    const r1: [number, number] = [p1World.x - ox, p1World.y - oy];
    const rm: [number, number] = [pMidWorld.x - ox, pMidWorld.y - oy];
    const r2: [number, number] = [p2World.x - ox, p2World.y - oy];
    const rteRaw = xcad_measure_eval(
      MEASURE_EVAL_OP_ARC_3PT,
      new Float64Array([r1[0], r1[1], rm[0], rm[1], r2[0], r2[1]]),
    );
    return {
      kind: 'arc',
      mode: 'three-point',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      rawArcLength: raw[0]!,
      rawRadius: raw[1]!,
      rawChordLength: raw[2]!,
      centralAngleDeg: raw[4]!,
      centerRte: rteRaw.length >= 9 ? [rteRaw[5]!, rteRaw[6]!] : [rm[0], rm[1]],
      startAngleRad: rteRaw.length >= 9 ? rteRaw[7]! : raw[7]!,
      sweepAngleRad: rteRaw.length >= 9 ? rteRaw[8]! : raw[8]!,
      pointsRte: [r1, rm, r2],
    };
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
    this.measurementStore.disposeSession(sceneKey);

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
