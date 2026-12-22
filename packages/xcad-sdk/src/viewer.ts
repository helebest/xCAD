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
  type XcfInlineRasterSlice,
} from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import {
  composeCapturedImage,
  finalizeCaptureCanvas,
  resolveCaptureDimensions,
  type CaptureViewportOptions,
  type CaptureViewportResult,
} from './capture.js';
import {
  DEFAULT_WATERMARK_CONFIG,
  renderWatermarkGrid,
  resolveEffectiveWatermarkConfig,
  type WatermarkConfig,
  type WatermarkRenderResult,
} from './watermark.js';
import {
  composeAlignmentWorld,
  computeInitialSheetAlignment,
  computeUnionExtentsWcs,
  createIdentityAlignment,
  evaluateCompareVramBudget,
  invertAlignmentTransform,
  invertAlignmentWorld,
  solveSimilarity2PtAlignment,
  transformPointByAlignment,
} from './compare-overlay.js';
import { SharedGpuContext } from './gpu-context.js';
import type { XCadClient } from './index.js';
import { Ent0SlotTable, ZERO_HANDLE_HEX, type Ent0EntityRecord } from './markup/ent0-table.js';
import type { MarkupAnchor } from './markup/types.js';
import {
  MeasurementSessionStore,
  makeMeasureSpaceKey,
  solveThreePointDirectedArc,
  type AngleMeasurementRecord,
  type ArcMeasurementRecord,
  type AreaMeasurementRecord,
  type CoordinateMeasurementRecord,
  type LengthMeasurementRecord,
  type MeasureSceneUnitMeta,
  type MeasureSpaceDescriptor,
  type PolylineMeasurementRecord,
} from './measurement.js';
import {
  XCadWebGL2Renderer,
  resolveEffectiveImageHash,
  type SceneGpuResident,
} from './renderer.js';
import { GpuResourcePool } from './resource-pool.js';
import {
  MAX_GLOBAL_TILE_CONCURRENCY,
  MultiSceneTileScheduler,
  TileStreamer,
  buildTileDescriptorsFromLod0,
  type MultiSceneSheetStreamTarget,
  type TileFetchClientLike,
  type TileStreamDescriptor,
} from './tile-streamer.js';
import {
  decodeInlineRasterSlice,
  resolveStandaloneXcfSource,
} from './standalone-loader.js';
import {
  MAX_OVERLAY_SHEETS,
  SNAP_MASK_ALL,
  type BackgroundTheme,
  type CompareOverlayMode,
  type CompareOverlayState,
  type CompareVramBudgetAssessment,
  type CrossSheetSnapResult,
  type DiffCompareConfig,
  type DiffHotspot,
  type FlyToBboxOptions,
  type InitialAlignmentResult,
  type LoadStandaloneXcfOptions,
  type MultiOverlayConfig,
  type OverlaySheetLayerConfig,
  type PickPrimitiveOptions,
  type PickPrimitiveResult,
  type ScreenRect,
  type SheetAlignmentTransform,
  type SnapKindName,
  type SnapQueryOptions,
  type SnapQueryResult,
  type SnapSettings,
  type StandaloneXcfSource,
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
  revId: string | null;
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
  ent0Table: Ent0SlotTable;
  vpt0Bytes: Uint8Array;
  vpc0Bytes: Uint8Array;
  driftReloadAttempted: boolean;
  encoderUpgradeTimer: ReturnType<typeof setTimeout> | null;
  encoderVersion: number | null;
  etag: string | null;
  layoutGeneration: number | null;
  xcfChecksumHex: string | null;
  layerVisibleBitset: Uint32Array;
  backgroundHydrationPromise: Promise<void> | null;
  rasterLoadPromise: Promise<void> | null;
  ensureSearchIndex: (() => Promise<void>) | null;
  streamCleanup: (() => void) | null;
  inlineRasters: XcfInlineRasterSlice[];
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
  /** Optional revision UUID binding so historical revision drift/encoder refreshes query `?revId=`. */
  revId?: string;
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

export interface CaptureViewerViewportOptions extends CaptureViewportOptions {
  drawMarkups?: (
    ctx2d: CanvasRenderingContext2D,
    width: number,
    height: number,
    camera: CadCamera,
  ) => void;
  drawMeasurements?: (
    ctx2d: CanvasRenderingContext2D,
    width: number,
    height: number,
    camera: CadCamera,
  ) => void;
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
  private viewRotationRad = 0;
  private disposed = false;
  private tool: ViewerTool = 'pan';
  private layers: ViewerLayerState[] = [];
  private sceneSummary: ViewerSceneSummary | null = null;
  private sceneExtents: [number, number, number, number] = [-100, -100, 100, 100];
  private activeSceneKey: string;
  private viewerLoadSeq = 0;
  private readonly sceneRecords = new Map<string, ViewerSceneRecord>();

  private zoomEnabled = true;
  private zoomSpeed = 1;
  private panEnabled = true;
  private panSpeed = 1;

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

  private compareMode: CompareOverlayMode = 'none';
  private diffConfig: DiffCompareConfig | null = null;
  private overlayConfig: MultiOverlayConfig | null = null;
  private diffHotspots: DiffHotspot[] = [];
  private compareVramAssessment: CompareVramBudgetAssessment | null = null;
  private readonly comparePinnedKeys = new Set<string>();
  private readonly multiTileScheduler: MultiSceneTileScheduler;
  private hotspotPollRafId: number | null = null;
  private hotspotRefreshRafId: number | null = null;
  private readonly preCompareCameraSnapshots = new Map<
    string,
    { centerX: number; centerY: number; scale: number }
  >();

  private watermarkConfig: WatermarkConfig = { ...DEFAULT_WATERMARK_CONFIG };
  private watermarkEnforcedLock = false;
  private readonly watermarkListeners = new Set<(config: WatermarkConfig) => void>();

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
        ...(options.loseContextOnDispose !== undefined
          ? { loseContextOnDispose: options.loseContextOnDispose }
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

    this.multiTileScheduler = new MultiSceneTileScheduler({
      maxGlobalConcurrency: MAX_GLOBAL_TILE_CONCURRENCY,
      onSyncStateChange: (syncing) => {
        if (this.disposed) return;
        this.emitCompareOverlayState();
        if (!syncing && this.compareMode === 'diff' && this.diffConfig) {
          this.refreshDiffHotspots();
        }
      },
    });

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
      if (!ev.defaultPrevented && this.zoomEnabled) {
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
        const keysToRestore = new Set<string>([this.activeSceneKey, ...this.comparePinnedKeys]);
        for (const key of keysToRestore) {
          const rec = this.sceneRecords.get(key);
          if (rec && rec.inlineRasters.length > 0) {
            void this.decodeInlineRastersForRecord(rec, rec.inlineRasters);
          }
          const recClient = rec?.client ?? this.client;
          if (rec && recClient && rec.docId) {
            void this.loadMissingRasterTexturesForRecord(rec, recClient);
          }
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

  setZoomEnabled(enabled: boolean, speed?: number): void {
    this.zoomEnabled = Boolean(enabled);
    if (speed !== undefined && Number.isFinite(speed) && speed > 0) {
      this.zoomSpeed = Math.min(10, Math.max(0.1, speed));
    }
    if (!this.zoomEnabled) {
      if (this.dragging && this.dragMode === 'zoom-window') {
        this.handlePointerCancel();
      }
      if (this.tool === 'zoom-window') {
        this.tool = 'pan';
        this.options.onToolChange?.('pan');
        this.options.onWindowZoomChange?.(null);
      }
    }
  }

  isZoomEnabled(): boolean {
    return this.zoomEnabled;
  }

  setPanEnabled(enabled: boolean, speed?: number): void {
    this.panEnabled = Boolean(enabled);
    if (speed !== undefined && Number.isFinite(speed) && speed > 0) {
      this.panSpeed = Math.min(10, Math.max(0.1, speed));
    }
  }

  isPanEnabled(): boolean {
    return this.panEnabled;
  }

  setTool(tool: ViewerTool): void {
    if (tool === 'zoom-window' && !this.zoomEnabled) {
      return;
    }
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

  /** Returns the number of mounted compact `ENT0` slots for `sceneKey`. */
  getActiveEnt0SlotCount(sceneKey = this.activeSceneKey): number {
    return this.sceneRecords.get(sceneKey)?.ent0Table.slotCount() ?? 0;
  }

  /** Looks up a 32-byte `ENT0` entity record in Layout World coordinates by `(slotId, entityIdx)`. */
  lookupEntityRecord(
    slotId: number,
    entityIdx: number,
    sceneKey = this.activeSceneKey,
  ): Ent0EntityRecord | null {
    return this.sceneRecords.get(sceneKey)?.ent0Table.lookup(slotId, entityIdx) ?? null;
  }

  /**
   * Resolves a dual-mode `MarkupAnchor` at `(worldX, worldY)` for the active scene:
   * - Probes `querySnapAtWorld` first, then falls back to `queryPickPrimitiveAtWorld`.
   * - If a valid `ENT0` record with `handle != 0n` is found, returns `mode: 'entity'`.
   * - Otherwise returns `mode: 'manual_wcs'` at `[worldX, worldY]`.
   */
  resolveMarkupAnchorAtWorld(
    worldX: number,
    worldY: number,
    options: { radiusWorld?: number; sceneKey?: string; lockedViewportId?: number | null } = {},
  ): MarkupAnchor {
    const key = options.sceneKey ?? this.activeSceneKey;
    const record = this.sceneRecords.get(key);
    if (!record) {
      return {
        mode: 'manual_wcs',
        entityHandleHex: ZERO_HANDLE_HEX,
        viewportId: 0,
        entityGeomHash32: 0,
        entityBboxWcs: null,
        anchorWcs: [worldX, worldY],
      };
    }
    const isPaper = this.isPaperRecord(record);
    const normalizePaperAnchor = (anchor: MarkupAnchor): MarkupAnchor =>
      isPaper ? { ...anchor, viewportId: 0 } : anchor;

    const snapOpts: SnapQueryOptions = { sceneKey: key };
    if (options.radiusWorld !== undefined) snapOpts.radiusWorld = options.radiusWorld;
    if (options.lockedViewportId !== undefined) snapOpts.lockedViewportId = options.lockedViewportId;
    const snapHit = this.querySnapAtWorld(worldX, worldY, snapOpts);
    if (snapHit) {
      const anchor = record.ent0Table.resolveAnchorFromHit(
        { slotId: snapHit.slotId, entityIdx: snapHit.entityIdx, viewportId: snapHit.viewportId },
        [snapHit.x, snapHit.y],
      );
      if (anchor.mode === 'entity') {
        return normalizePaperAnchor(anchor);
      }
    }
    const pickOpts: PickPrimitiveOptions = { sceneKey: key };
    if (options.radiusWorld !== undefined) pickOpts.radiusWorld = options.radiusWorld;
    if (options.lockedViewportId !== undefined) pickOpts.lockedViewportId = options.lockedViewportId;
    const pick = this.queryPickPrimitiveAtWorld(worldX, worldY, pickOpts);
    if (pick) {
      return normalizePaperAnchor(
        record.ent0Table.resolveAnchorFromHit(
          { slotId: pick.slotId, entityIdx: pick.entityIdx, viewportId: pick.viewportId },
          [worldX, worldY],
        ),
      );
    }
    return normalizePaperAnchor(record.ent0Table.resolveAnchorFromHit(null, [worldX, worldY]));
  }

  /** Returns the current camera's visible Layout World bounding box `[minX, minY, maxX, maxY]`. */
  getVisibleWorldBbox(): [number, number, number, number] {
    return this.camera.getVisibleWorldBbox();
  }

  /**
   * Returns the Layout World clip boundary polygon for a paper-space `VPT0 / VPC0` viewport
   * (`viewportId > 0`), or `null` when `viewportId === 0` or not found.
   */
  getViewportClipPolygonWcs(
    viewportId: number,
    sceneKey = this.activeSceneKey,
  ): Array<[number, number]> | null {
    if (viewportId <= 0) return null;
    const record = this.sceneRecords.get(sceneKey);
    if (!record) return null;
    const vp = record.summary.viewports.find((v) => v.viewportId === viewportId);
    if (!vp) return null;
    const [ox, oy] = record.summary.head.originF64;
    if (vp.clipVertCount >= 3 && record.vpc0Bytes.byteLength >= (vp.clipVertStart + vp.clipVertCount) * 8) {
      const dv = new DataView(
        record.vpc0Bytes.buffer,
        record.vpc0Bytes.byteOffset,
        record.vpc0Bytes.byteLength,
      );
      const poly: Array<[number, number]> = [];
      for (let i = 0; i < vp.clipVertCount; i += 1) {
        const off = (vp.clipVertStart + i) * 8;
        poly.push([ox + dv.getFloat32(off, true), oy + dv.getFloat32(off + 4, true)]);
      }
      return poly;
    }
    const cx = ox + vp.paperCenterRte[0];
    const cy = oy + vp.paperCenterRte[1];
    const hw = Math.abs(vp.paperSize[0]) * 0.5;
    const hh = Math.abs(vp.paperSize[1]) * 0.5;
    if (hw <= 0 || hh <= 0) return null;
    return [
      [cx - hw, cy - hh],
      [cx + hw, cy - hh],
      [cx + hw, cy + hh],
      [cx - hw, cy + hh],
    ];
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
      record.ent0Table.clear();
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

    // Match the active true-space sector rays back to RTE-space segment directions directly
    // from already-unprojected endpoints (`a1-a0`, `b1-b0`) to avoid cancellation at geodetic targets.
    let ray1RteAngleRad = ray1AngleRad;
    let ray2RteAngleRad = ray2AngleRad;
    if (!isParallel && la > 1e-12 && lb > 1e-12) {
      const trueDa: [number, number] = [a1[0] - a0[0], a1[1] - a0[1]];
      const trueDb: [number, number] = [b1[0] - b0[0], b1[1] - b0[1]];
      const mapped = [
        { rteAng: Math.atan2(da[1]!, da[0]!), trueAng: Math.atan2(trueDa[1], trueDa[0]) },
        { rteAng: Math.atan2(-da[1]!, -da[0]!), trueAng: Math.atan2(-trueDa[1], -trueDa[0]) },
        { rteAng: Math.atan2(db[1]!, db[0]!), trueAng: Math.atan2(trueDb[1], trueDb[0]) },
        { rteAng: Math.atan2(-db[1]!, -db[0]!), trueAng: Math.atan2(-trueDb[1], -trueDb[0]) },
      ];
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
    const d1x = p1Rte[0] - vRte[0];
    const d1y = p1Rte[1] - vRte[1];
    const d2x = p2Rte[0] - vRte[0];
    const d2y = p2Rte[1] - vRte[1];
    const degenerateRte = Math.hypot(d1x, d1y) <= 1e-12 || Math.hypot(d2x, d2y) <= 1e-12;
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
      ray1RteAngleRad: degenerateRte ? 0 : Math.atan2(d1y, d1x),
      ray2RteAngleRad: degenerateRte ? 0 : Math.atan2(d2y, d2x),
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

  /**
   * `M-06` (3-point directed circumcircle arc: `P_start -> P_end -> P_on`):
   * Unambiguously solves both minor (`< 180°`) and major (`> 180°`) arcs in `Float64`,
   * degrading gracefully to chord segment when points are collinear.
   */
  measureDirectedArcFrom3PointsWorld(
    pStartWorld: { x: number; y: number },
    pEndWorld: { x: number; y: number },
    pOnWorld: { x: number; y: number },
    space?: MeasureSpaceDescriptor,
    sceneKey = this.activeSceneKey,
  ): Omit<ArcMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this.assertActive();
    const record = this.sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(pStartWorld.x, pStartWorld.y, null, sceneKey);
    const ox = record?.camera.originX ?? 0;
    const oy = record?.camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this.unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
        : [p.x, p.y];
    const tStart = unproj(pStartWorld);
    const tEnd = unproj(pEndWorld);
    const tOn = unproj(pOnWorld);
    const trueSol = solveThreePointDirectedArc(tStart, tEnd, tOn);

    const rStart: [number, number] = [pStartWorld.x - ox, pStartWorld.y - oy];
    const rEnd: [number, number] = [pEndWorld.x - ox, pEndWorld.y - oy];
    const rOn: [number, number] = [pOnWorld.x - ox, pOnWorld.y - oy];
    const rteSol = solveThreePointDirectedArc(rStart, rEnd, rOn);

    return {
      kind: 'arc',
      mode: 'three-point',
      space: resolvedSpace,
      spaceKey: makeMeasureSpaceKey(resolvedSpace),
      rawArcLength: trueSol.arcLength,
      rawRadius: trueSol.radius,
      rawChordLength: trueSol.chordLength,
      centralAngleDeg: trueSol.totalAngleDeg,
      centerRte: rteSol.center,
      startAngleRad: rteSol.startAngleRad,
      sweepAngleRad: rteSol.sweepAngleRad,
      pointsRte: [rStart, rEnd, rOn],
    };
  }

  setLayerVisibility(layerId: number, visible: boolean): void {
    this.assertActive();
    this.setSceneLayerVisibility(this.activeSceneKey, layerId, visible);
  }

  /** Sets layer visibility on any loaded scene (used by both active view and compare/overlay sheets). */
  setSceneLayerVisibility(sceneKey: string, layerId: number, visible: boolean): void {
    this.assertActive();
    this.renderer.setLayerVisibility(layerId, visible, sceneKey);
    const rec = this.sceneRecords.get(sceneKey);
    if (rec) {
      const id = layerId & 0xffff;
      const wordIdx = id >>> 5;
      const bitMask = (1 << (id & 31)) >>> 0;
      const prev = rec.layerVisibleBitset[wordIdx] ?? 0;
      rec.layerVisibleBitset[wordIdx] = visible ? (prev | bitMask) >>> 0 : (prev & ~bitMask) >>> 0;
      for (const lyr of rec.layers) {
        if (lyr.layerId === layerId) {
          lyr.runtimeVisible = visible;
        }
      }
    }
    if (sceneKey === this.activeSceneKey) {
      for (const lyr of this.layers) {
        if (lyr.layerId === layerId) {
          lyr.runtimeVisible = visible;
        }
      }
    }
    this.renderNow();
    if (this.compareMode === 'diff' && this.isSceneParticipatingInCompare(sceneKey)) {
      this.refreshDiffHotspots();
    }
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
    if (this.compareMode === 'diff' && this.isSceneParticipatingInCompare(this.activeSceneKey)) {
      this.refreshDiffHotspots();
    }
  }

  // ==================== B-16 COMPARE & MULTI-OVERLAY ENGINE ====================

  getCompareOverlayState(): CompareOverlayState {
    return {
      mode: this.compareMode,
      diff: this.diffConfig
        ? {
            ...this.diffConfig,
            alignment: {
              scale: this.diffConfig.alignment.scale,
              rotationRad: this.diffConfig.alignment.rotationRad,
              translationWcs: [
                this.diffConfig.alignment.translationWcs[0],
                this.diffConfig.alignment.translationWcs[1],
              ],
            },
            visibility: { ...this.diffConfig.visibility },
          }
        : null,
      overlay: this.overlayConfig
        ? {
            sheets: this.overlayConfig.sheets.map((s) => ({
              ...s,
              tintRgba: [s.tintRgba[0], s.tintRgba[1], s.tintRgba[2], s.tintRgba[3]],
              alignment: {
                scale: s.alignment.scale,
                rotationRad: s.alignment.rotationRad,
                translationWcs: [s.alignment.translationWcs[0], s.alignment.translationWcs[1]],
              },
            })),
          }
        : null,
      hotspots: this.diffHotspots.map((h) => ({
        ...h,
        bboxWcs: [h.bboxWcs[0], h.bboxWcs[1], h.bboxWcs[2], h.bboxWcs[3]],
        centerWcs: [h.centerWcs[0], h.centerWcs[1]],
      })),
      tilesSyncing: this.multiTileScheduler.isTilesSyncing(),
      vramAssessment: this.compareVramAssessment ? { ...this.compareVramAssessment } : null,
    };
  }

  isCompareTilesSyncing(): boolean {
    return this.multiTileScheduler.isTilesSyncing();
  }

  getDiffHotspots(): readonly DiffHotspot[] {
    return this.diffHotspots;
  }

  private emitCompareOverlayState(): void {
    this.options.onCompareOverlayStateChange?.(this.getCompareOverlayState());
  }

  private isSceneParticipatingInCompare(sceneKey: string): boolean {
    if (this.compareMode === 'diff' && this.diffConfig) {
      return (
        this.diffConfig.baseSceneKey === sceneKey ||
        this.diffConfig.targetSceneKey === sceneKey
      );
    }
    if (this.compareMode === 'overlay' && this.overlayConfig) {
      return this.overlayConfig.sheets.some((s) => s.sceneKey === sceneKey);
    }
    return false;
  }

  private syncComparePinnedScenes(nextKeys: readonly string[]): void {
    const nextSet = new Set(nextKeys);
    for (const prev of Array.from(this.comparePinnedKeys)) {
      if (!nextSet.has(prev)) {
        this.comparePinnedKeys.delete(prev);
        this.resourcePool.unpinScene(prev);
      }
    }
    for (const key of nextSet) {
      if (!this.comparePinnedKeys.has(key)) {
        this.comparePinnedKeys.add(key);
        this.resourcePool.pinScene(key);
      }
      const rec = this.sceneRecords.get(key);
      if (rec) {
        this.ensureRecordSnapScene(rec);
        const recClient = rec.client ?? this.client;
        if (rec.summary.images && rec.summary.images.length > 0 && recClient && rec.docId) {
          void this.loadMissingRasterTexturesForRecord(rec, recClient);
        }
      }
    }
  }

  private assessCompareVram(
    sceneKeys: readonly string[],
    includeHotspotFbo: boolean,
    candidateAdditionalSceneKey?: string,
  ): CompareVramBudgetAssessment {
    const estimateSceneBytes = (key: string): number => {
      const resident = this.resourcePool.getScene<SceneGpuResident>(key);
      if (!resident) return 0;
      return typeof resident.getEstimatedGpuBytes === 'function'
        ? resident.getEstimatedGpuBytes()
        : resident.getTrackedGpuBytes();
    };

    let pinnedBytes = 0;
    const seen = new Set<string>();
    for (const key of sceneKeys) {
      if (seen.has(key)) continue;
      seen.add(key);
      pinnedBytes += estimateSceneBytes(key);
    }
    const candidateBytes =
      candidateAdditionalSceneKey && !seen.has(candidateAdditionalSceneKey)
        ? estimateSceneBytes(candidateAdditionalSceneKey)
        : 0;

    return evaluateCompareVramBudget({
      cssWidth: this.camera.viewportWidth,
      cssHeight: this.camera.viewportHeight,
      dpr: this.camera.dpr,
      mainFboBytes: this.sharedContext.getMainFboBytes(),
      msaaSamples: this.sharedContext.getMaxSamples(),
      glyphAtlasBytes: this.sharedContext.glyphAtlas.getAllocatedBytes(),
      pinnedSceneBytes: pinnedBytes,
      candidateAdditionalSceneBytes: candidateBytes,
      includeHotspotFbo,
      budgetBytes: this.resourcePool.getBudgetBytes(),
    });
  }

  private syncMultiSceneTileScheduler(): void {
    if (this.compareMode === 'none') {
      this.multiTileScheduler.clear();
      return;
    }
    const targets: MultiSceneSheetStreamTarget[] = [];
    const participating = new Set<string>();

    if (this.compareMode === 'diff' && this.diffConfig) {
      const baseRec = this.sceneRecords.get(this.diffConfig.baseSceneKey);
      const targetRec = this.sceneRecords.get(this.diffConfig.targetSceneKey);
      if (baseRec) {
        participating.add(baseRec.sceneKey);
        targets.push({
          sceneKey: baseRec.sceneKey,
          streamer: baseRec.tileStreamer,
          originF64: baseRec.summary.head.originF64,
          alignment: createIdentityAlignment(),
          prefetchOffscreen: true,
        });
      }
      if (targetRec) {
        participating.add(targetRec.sceneKey);
        targets.push({
          sceneKey: targetRec.sceneKey,
          streamer: targetRec.tileStreamer,
          originF64: targetRec.summary.head.originF64,
          alignment: this.diffConfig.alignment,
          prefetchOffscreen: true,
        });
      }
    } else if (this.compareMode === 'overlay' && this.overlayConfig) {
      for (let i = 0; i < this.overlayConfig.sheets.length; i += 1) {
        const cfg = this.overlayConfig.sheets[i]!;
        const rec = this.sceneRecords.get(cfg.sceneKey);
        if (!rec) continue;
        participating.add(rec.sceneKey);
        targets.push({
          sceneKey: rec.sceneKey,
          streamer: rec.tileStreamer,
          originF64: rec.summary.head.originF64,
          alignment: i === 0 ? createIdentityAlignment() : cfg.alignment,
        });
      }
    }

    // Suspend only non-participating background tabs' streamers.
    for (const [key, rec] of this.sceneRecords.entries()) {
      if (!participating.has(key)) {
        rec.tileStreamer?.suspend();
      }
    }

    this.multiTileScheduler.setActiveSheets(targets);
    this.multiTileScheduler.updateCamera(this.camera);
  }

  /** Computes Model-Space explicit `$INSUNITS` auto-alignment guard between two loaded scenes. */
  computeAutoSheetAlignment(
    baseSceneKey: string,
    targetSceneKey: string,
  ): InitialAlignmentResult {
    const baseRec = this.sceneRecords.get(baseSceneKey);
    const targetRec = this.sceneRecords.get(targetSceneKey);
    if (!baseRec || !targetRec) {
      return {
        alignment: createIdentityAlignment(),
        autoScaled: false,
        requiresManualRegistration: true,
        reason: 'unitless-or-unknown',
      };
    }
    return computeInitialSheetAlignment(baseRec.summary.head, targetRec.summary.head);
  }

  /**
   * Solves closed-form `f64` 2-point similarity `(b1, b2) -> (a1, a2)` via WASM.
   * If `baseSceneKey` and `targetSceneKey` match the active Diff or Overlay config, applies immediately.
   */
  registerSheetAlignment2Pt(
    baseSceneKey: string,
    targetSceneKey: string,
    a1Wcs: readonly [number, number],
    a2Wcs: readonly [number, number],
    b1Wcs: readonly [number, number],
    b2Wcs: readonly [number, number],
  ): SheetAlignmentTransform | null {
    this.assertActive();
    const solved = solveSimilarity2PtAlignment(a1Wcs, a2Wcs, b1Wcs, b2Wcs);
    if (!solved) return null;

    if (
      this.compareMode === 'diff' &&
      this.diffConfig &&
      this.diffConfig.baseSceneKey === baseSceneKey &&
      this.diffConfig.targetSceneKey === targetSceneKey
    ) {
      this.updateDiffCompare({ alignment: solved });
    } else if (
      this.compareMode === 'overlay' &&
      this.overlayConfig &&
      this.overlayConfig.sheets[0]?.sceneKey === baseSceneKey
    ) {
      const idx = this.overlayConfig.sheets.findIndex((s) => s.sceneKey === targetSceneKey);
      if (idx > 0) {
        const nextSheets = this.overlayConfig.sheets.map((s, i) =>
          i === idx ? { ...s, alignment: solved } : s,
        );
        this.updateMultiOverlay(nextSheets);
      }
    }
    return solved;
  }

  /**
   * Cross-sheet inverse OSnap helper:
   * Maps Sheet A WCS cursor through `T_align^{-1}` into Sheet B native WCS space, scales aperture
   * by `r_A / max(scale, 1e-9)`, and queries Sheet B's `WasmSnapScene` with Sheet B's own
   * `layerVisibleBitset` and `VPT0` clip filter!
   */
  queryCrossSheetSnapAtWorld(
    worldAX: number,
    worldAY: number,
    targetSceneKey: string,
    alignment: SheetAlignmentTransform,
    options: SnapQueryOptions = {},
  ): CrossSheetSnapResult | null {
    this.assertActive();
    const apertureA =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this.snapAperturePx / Math.max(1e-9, this.camera.scale);
    const inv = invertAlignmentWorld(alignment, [worldAX, worldAY], apertureA);
    if (!inv) return null;

    const basePtB = options.basePointWorld
      ? invertAlignmentWorld(alignment, [options.basePointWorld.x, options.basePointWorld.y], 0)
      : null;

    const hit = this.querySnapAtWorld(inv.worldB[0], inv.worldB[1], {
      ...options,
      sceneKey: targetSceneKey,
      radiusWorld: inv.scaledAperture,
      ...(basePtB ? { basePointWorld: { x: basePtB.worldB[0], y: basePtB.worldB[1] } } : {}),
    });
    if (!hit) return null;

    return {
      targetHit: hit,
      alignedWorldA: transformPointByAlignment(alignment, [hit.x, hit.y]),
    };
  }

  /** Cross-sheet inverse OSnap helper from CSS canvas pixel coordinates. */
  queryCrossSheetSnapAtScreen(
    screenX: number,
    screenY: number,
    targetSceneKey: string,
    alignment: SheetAlignmentTransform,
    options: SnapQueryOptions = {},
  ): CrossSheetSnapResult | null {
    const worldA = this.camera.screenToWorld(screenX, screenY);
    return this.queryCrossSheetSnapAtWorld(
      worldA.x,
      worldA.y,
      targetSceneKey,
      alignment,
      options,
    );
  }

  private capturePreCompareCamera(sceneKey: string, cam: CadCamera): void {
    if (!sceneKey || this.preCompareCameraSnapshots.has(sceneKey)) return;
    this.preCompareCameraSnapshots.set(sceneKey, {
      centerX: cam.centerX,
      centerY: cam.centerY,
      scale: cam.scale,
    });
  }

  /** Activates Mode 1 (`Diff Mode`) with scene pinning, 4K VRAM guard, multi-tile scheduling, and hotspot scan. */
  enterDiffCompare(
    baseSceneKey: string,
    targetSceneKey: string,
    options: Partial<Omit<DiffCompareConfig, 'baseSceneKey' | 'targetSceneKey'>> = {},
  ): CompareOverlayState {
    this.assertActive();
    const assessment = this.assessCompareVram([baseSceneKey, targetSceneKey], true);
    this.compareVramAssessment = assessment;
    if (!assessment.canAddSheet) {
      this.emitCompareOverlayState();
      return this.getCompareOverlayState();
    }

    if (this.compareMode === 'none') {
      this.capturePreCompareCamera(this.activeSceneKey, this.camera);
    }

    const autoAlign = options.alignment
      ? options.alignment
      : this.computeAutoSheetAlignment(baseSceneKey, targetSceneKey).alignment;

    this.compareMode = 'diff';
    this.overlayConfig = null;
    this.diffConfig = {
      baseSceneKey,
      targetSceneKey,
      alignment: {
        scale: autoAlign.scale,
        rotationRad: autoAlign.rotationRad,
        translationWcs: [autoAlign.translationWcs[0], autoAlign.translationWcs[1]],
      },
      visibility: {
        added: options.visibility?.added ?? true,
        removed: options.visibility?.removed ?? true,
        unchanged: options.visibility?.unchanged ?? true,
      },
      ...(options.palette ? { palette: { ...options.palette } } : {}),
      curtainEnabled: options.curtainEnabled ?? false,
      curtainX: Math.min(1, Math.max(0, options.curtainX ?? 0.5)),
    };

    this.syncComparePinnedScenes([baseSceneKey, targetSceneKey]);
    this.syncMultiSceneTileScheduler();
    this.renderNow();
    this.refreshDiffHotspots();
    this.emitCompareOverlayState();
    return this.getCompareOverlayState();
  }

  /** Updates Diff Mode parameters (visibility toggles, curtain slider, palette, or alignment). */
  updateDiffCompare(
    patch: Partial<Omit<DiffCompareConfig, 'baseSceneKey' | 'targetSceneKey'>>,
  ): CompareOverlayState {
    this.assertActive();
    if (this.compareMode !== 'diff' || !this.diffConfig) {
      return this.getCompareOverlayState();
    }
    const alignmentChanged = patch.alignment !== undefined;
    this.diffConfig = {
      ...this.diffConfig,
      ...(patch.alignment
        ? {
            alignment: {
              scale: patch.alignment.scale,
              rotationRad: patch.alignment.rotationRad,
              translationWcs: [
                patch.alignment.translationWcs[0],
                patch.alignment.translationWcs[1],
              ],
            },
          }
        : {}),
      ...(patch.visibility ? { visibility: { ...this.diffConfig.visibility, ...patch.visibility } } : {}),
      ...(patch.palette ? { palette: { ...this.diffConfig.palette, ...patch.palette } } : {}),
      ...(patch.curtainEnabled !== undefined ? { curtainEnabled: patch.curtainEnabled } : {}),
      ...(patch.curtainX !== undefined
        ? { curtainX: Math.min(1, Math.max(0, patch.curtainX)) }
        : {}),
    };
    if (alignmentChanged) {
      this.syncMultiSceneTileScheduler();
      this.refreshDiffHotspots();
    }
    this.renderNow();
    this.emitCompareOverlayState();
    return this.getCompareOverlayState();
  }

  /** Activates Mode 2 (`Multi-Overlay Mode`, up to 4 sheets) with upfront 4K VRAM guard & pinning. */
  enterMultiOverlay(sheets: readonly OverlaySheetLayerConfig[]): CompareOverlayState {
    this.assertActive();
    return this.applyMultiOverlaySheets(sheets, true);
  }

  /** Updates the active Multi-Overlay sheet stack (up to 4 sheets). */
  updateMultiOverlay(sheets: readonly OverlaySheetLayerConfig[]): CompareOverlayState {
    this.assertActive();
    return this.applyMultiOverlaySheets(sheets, false);
  }

  private applyMultiOverlaySheets(
    rawSheets: readonly OverlaySheetLayerConfig[],
    isFreshEntry = false,
    exitOnInsufficient = false,
  ): CompareOverlayState {
    const capped = rawSheets.slice(0, MAX_OVERLAY_SHEETS);
    const accepted: OverlaySheetLayerConfig[] = [];
    let latestAssessment: CompareVramBudgetAssessment | null = null;

    for (const sheet of capped) {
      const existingKeys = accepted.map((s) => s.sceneKey);
      const assessment = this.assessCompareVram(existingKeys, false, sheet.sceneKey);
      latestAssessment = assessment;
      if (!assessment.canAddSheet) {
        break;
      }
      accepted.push({
        sceneKey: sheet.sceneKey,
        visible: sheet.visible,
        opacity: Math.min(1, Math.max(0, sheet.opacity)),
        tintRgba: [sheet.tintRgba[0], sheet.tintRgba[1], sheet.tintRgba[2], sheet.tintRgba[3]],
        alignment: {
          scale: sheet.alignment.scale,
          rotationRad: sheet.alignment.rotationRad,
          translationWcs: [sheet.alignment.translationWcs[0], sheet.alignment.translationWcs[1]],
        },
      });
    }

    if (exitOnInsufficient && accepted.length < 2) {
      return this.exitCompareOverlay(latestAssessment);
    }

    if (accepted.length === 0 && capped.length > 0) {
      // VRAM budget rejected even the initial overlay sheet(s): keep prior mode intact and surface warning.
      this.compareVramAssessment = latestAssessment;
      this.emitCompareOverlayState();
      return this.getCompareOverlayState();
    }

    if (isFreshEntry) {
      if (this.compareMode === 'none') {
        this.capturePreCompareCamera(this.activeSceneKey, this.camera);
      }
      this.cancelHotspotPoll();
      this.diffHotspots = [];
      this.diffConfig = null;
    }

    this.compareMode = 'overlay';
    this.overlayConfig = { sheets: accepted };
    this.compareVramAssessment =
      latestAssessment ?? this.assessCompareVram(accepted.map((s) => s.sceneKey), false);
    this.syncComparePinnedScenes(accepted.map((s) => s.sceneKey));
    this.syncMultiSceneTileScheduler();
    this.renderNow();
    this.emitCompareOverlayState();
    return this.getCompareOverlayState();
  }

  /** Exits Diff / Multi-Overlay mode, restores pre-compare cameras, unpins scenes, detaches scheduler, and releases FBOs. */
  exitCompareOverlay(
    preservedVramWarning: CompareVramBudgetAssessment | null = null,
  ): CompareOverlayState {
    this.cancelHotspotPoll();
    this.cancelFlyAnimation();
    const prevMode = this.compareMode;
    this.compareMode = 'none';
    this.diffConfig = null;
    this.overlayConfig = null;
    this.diffHotspots = [];
    this.compareVramAssessment = preservedVramWarning;

    // Suspend non-active background streamers BEFORE detaching the shared limiter!
    for (const [key, rec] of this.sceneRecords.entries()) {
      if (key !== this.activeSceneKey) {
        rec.tileStreamer?.suspend();
      }
    }
    this.multiTileScheduler.clear();
    this.syncComparePinnedScenes([]);

    // Restore pre-compare camera snapshots across every snapshotted scene still open (using fresh originF64).
    if (prevMode !== 'none' && this.preCompareCameraSnapshots.size > 0) {
      for (const [key, snap] of this.preCompareCameraSnapshots.entries()) {
        const rec = this.sceneRecords.get(key);
        if (rec) {
          rec.camera.setOrigin(rec.summary.head.originF64);
          rec.camera.centerX = snap.centerX;
          rec.camera.centerY = snap.centerY;
          rec.camera.scale = snap.scale;
        }
      }
      this.options.onCameraChange?.(this.camera.getZoomPercent());
    }
    this.preCompareCameraSnapshots.clear();

    if (!this.disposed) {
      this.renderer.releaseCompareResources();
      this.renderNow();
      this.updateActiveTileStreamer();
      this.emitCompareOverlayState();
    }
    return this.getCompareOverlayState();
  }

  /** Runs full-extent `512×512 -> 64×64` Max-Reduction hotspot scan and polls async PBO readback. */
  refreshDiffHotspots(): DiffHotspot[] {
    if (this.disposed || this.compareMode !== 'diff' || !this.diffConfig) {
      return this.diffHotspots;
    }
    const baseRec = this.sceneRecords.get(this.diffConfig.baseSceneKey);
    const targetRec = this.sceneRecords.get(this.diffConfig.targetSceneKey);
    if (!baseRec || !targetRec) return this.diffHotspots;

    const isProgressive = (rec: ViewerSceneRecord): boolean => {
      if (rec.summary.mode === XCF_MODE_PROGRESSIVE_LOD0) return true;
      const prog = rec.tileStreamer?.getProgress();
      return Boolean(prog && prog.totalTiles > 0);
    };
    const hasIncompleteTiles = (rec: ViewerSceneRecord): boolean => {
      const prog = rec.tileStreamer?.getProgress();
      return Boolean(prog && prog.totalTiles > 0 && prog.mountedTiles < prog.totalTiles);
    };
    const baseProg = isProgressive(baseRec);
    const targetProg = isProgressive(targetRec);
    const anyIncomplete = hasIncompleteTiles(baseRec) || hasIncompleteTiles(targetRec);

    // Mixed Compact + Progressive with incomplete tiles: defer hotspot scan until tiles finish syncing
    // so Compact's full baseSlot isn't falsely diffed against Progressive's LOD0-only baseSlot.
    if (anyIncomplete && !(baseProg && targetProg)) {
      this.cancelHotspotPoll();
      this.diffHotspots = [];
      this.emitCompareOverlayState();
      return this.diffHotspots;
    }

    // Both Progressive with incomplete tiles: render symmetric LOD0 (`baseSlotOnly`) preview.
    const baseSlotOnly = anyIncomplete && baseProg && targetProg;

    const unionExtents = computeUnionExtentsWcs(
      baseRec.extents,
      targetRec.extents,
      this.diffConfig.alignment,
    );
    const started = this.renderer.beginHotspotScan(
      this.diffConfig.baseSceneKey,
      this.diffConfig.targetSceneKey,
      this.diffConfig.alignment,
      unionExtents,
      baseSlotOnly,
    );
    if (!started) return this.diffHotspots;

    const immediate = this.renderer.pollHotspotScanResult();
    if (immediate !== null) {
      this.diffHotspots = immediate;
      this.emitCompareOverlayState();
      return this.diffHotspots;
    }

    this.scheduleHotspotPoll();
    return this.diffHotspots;
  }

  private scheduleHotspotRefresh(): void {
    if (this.disposed || this.compareMode !== 'diff') return;
    if (typeof requestAnimationFrame !== 'function') {
      this.refreshDiffHotspots();
      return;
    }
    if (this.hotspotRefreshRafId !== null) return;
    this.hotspotRefreshRafId = requestAnimationFrame(() => {
      this.hotspotRefreshRafId = null;
      if (!this.disposed && this.compareMode === 'diff') {
        this.refreshDiffHotspots();
      }
    });
  }

  private scheduleHotspotPoll(): void {
    this.cancelHotspotPoll();
    if (typeof requestAnimationFrame !== 'function') return;
    const tick = () => {
      this.hotspotPollRafId = null;
      if (this.disposed || this.compareMode !== 'diff') return;
      const result = this.renderer.pollHotspotScanResult();
      if (result !== null) {
        this.diffHotspots = result;
        this.emitCompareOverlayState();
      } else if (this.renderer.isHotspotScanInFlight()) {
        this.hotspotPollRafId = requestAnimationFrame(tick);
      }
    };
    this.hotspotPollRafId = requestAnimationFrame(tick);
  }

  private cancelHotspotPoll(): void {
    if (this.hotspotPollRafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.hotspotPollRafId);
      this.hotspotPollRafId = null;
    }
    if (this.hotspotRefreshRafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.hotspotRefreshRafId);
      this.hotspotRefreshRafId = null;
    }
  }

  /** Flies the camera to the `index`-th detected diff hotspot (`0`-based, wrapping around). */
  async flyToDiffHotspot(index: number, options: FlyToBboxOptions = {}): Promise<void> {
    this.assertActive();
    if (this.diffHotspots.length === 0) return;
    const len = this.diffHotspots.length;
    const safeIdx = ((Math.trunc(index) % len) + len) % len;
    const target = this.diffHotspots[safeIdx]!;
    await this.flyToBbox(target.bboxWcs, { padding: 2.2, ...options });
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
    const rawSpanX = Math.max(1e-3, (maxX - minX) * padding);
    const rawSpanY = Math.max(1e-3, (maxY - minY) * padding);
    const absCos = Math.abs(Math.cos(this.camera.rotationRad));
    const absSin = Math.abs(Math.sin(this.camera.rotationRad));
    const spanX = Math.max(1e-3, absCos * rawSpanX + absSin * rawSpanY);
    const spanY = Math.max(1e-3, absSin * rawSpanX + absCos * rawSpanY);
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
   * Standalone single-file `.xcf` loader supporting all 3 progressive modes:
   * 1. `Compact` `ArrayBuffer`/`Uint8Array`: Two-phase non-blocking paint (Phase A uploads VBOs &
   *    resolves first frame immediately; Phase B decodes inline `RAS0` bitmaps with `0` HTTP
   *    requests and builds `WasmSnapPackBuilder` + inline `CompiledSearchIndex` in background).
   * 2. `ProgressiveArchive` `ArrayBuffer`/`Uint8Array`: Parses `TAG_SUBF`, mounts ONLY `Lod0`
   *    first (`< 50 ms` first paint), streams visible `Tile` sub-frames from memory by viewport
   *    priority, and indexes `SearchIndex` in background / on demand.
   * 3. URL (`string`): Probes `Range: bytes=0-65535`; uses `206 Partial Content` for instant `Lod0`
   *    + on-demand `Range` tiles & lazy `SearchIndex`, or falls back to `200 OK` `ReadableStream`
   *    incremental early `Lod0` mount as soon as prefix bytes arrive!
   */
  async loadStandaloneXcf(
    source: StandaloneXcfSource,
    options: LoadStandaloneXcfOptions = {},
  ): Promise<ViewerSceneSummary> {
    this.assertActive();
    const sceneKey = options.sceneKey ?? this.renderer.getDefaultSceneKey();
    const preserveCamera = options.defaultViewport === false;
    const mySeq = ++this.viewerLoadSeq;
    this.cancelFlyAnimation();

    const resolved = await resolveStandaloneXcfSource(source, options);
    if (this.disposed || mySeq !== this.viewerLoadSeq) {
      if (resolved.kind === 'progressiveArchive') {
        resolved.cancel();
      }
      if (this.disposed) {
        throw new Error('XCadViewer was disposed while loading standalone XCF');
      }
      const existing = this.sceneRecords.get(sceneKey)?.summary ?? this.sceneSummary;
      if (existing) {
        return existing;
      }
      const abortErr = new Error('Standalone XCF load superseded by a newer request');
      abortErr.name = 'AbortError';
      throw abortErr;
    }

    if (resolved.kind === 'singleFrame') {
      return this.loadSceneBufferInternal(sceneKey, resolved.buffer, {
        preserveCamera,
        deferBackground: true,
        reservedLoadSeq: mySeq,
        ...(options.onBackgroundHydrated
          ? { onBackgroundHydrated: options.onBackgroundHydrated }
          : {}),
      });
    }

    // ProgressiveArchive: mount Lod0 sub-frame immediately, wire TileStreamer & lazy SearchIndex!
    try {
      const summary = await this.loadSceneBufferInternal(sceneKey, resolved.lod0Buffer, {
        preserveCamera,
        deferBackground: true,
        reservedLoadSeq: mySeq,
        tileDescriptors: resolved.tileDescriptors,
        tileFetchClient: resolved.tileClient,
        streamCleanup: resolved.cancel,
        ...(resolved.fetchSearchIndex
          ? {
              fetchSearchIndex: resolved.fetchSearchIndex,
              eagerIndexSearch: resolved.eagerIndexSearch,
            }
          : {}),
        ...(options.onBackgroundHydrated
          ? { onBackgroundHydrated: options.onBackgroundHydrated }
          : {}),
      });
      return summary;
    } catch (err) {
      resolved.cancel();
      throw err;
    }
  }

  /**
   * Awaits completion of Phase-B background hydration (`RAS0` bitmap texture decode, deferred
   * `WasmSnapPackBuilder`, and inline `CompiledSearchIndex`) for `sceneKey`.
   */
  async waitForBackgroundHydration(sceneKey = this.activeSceneKey): Promise<void> {
    const record = this.sceneRecords.get(sceneKey);
    if (record?.backgroundHydrationPromise) {
      await record.backgroundHydrationPromise;
    }
  }

  /**
   * Awaits completion of pending inline (`RAS0`) and companion (`IMG0`) raster texture uploads
   * for `sceneKey` before capturing offscreen thumbnails or snapshots.
   * Rejects with `AbortError` if `signal` aborts or the scene/viewer closes before readiness.
   */
  async waitForSceneRasters(
    sceneKey = this.activeSceneKey,
    signal?: AbortSignal,
  ): Promise<void> {
    this.assertActive();
    const makeAbortErr = () => {
      const err = new Error('Aborted while waiting for scene rasters');
      err.name = 'AbortError';
      return err;
    };
    if (signal?.aborted) {
      throw makeAbortErr();
    }
    const record = this.sceneRecords.get(sceneKey);
    if (!record) return;
    const pending = record.rasterLoadPromise;
    if (pending) {
      if (!signal) {
        await pending;
      } else {
        await new Promise<void>((resolve, reject) => {
          const onAbort = () => reject(makeAbortErr());
          if (signal.aborted) {
            onAbort();
            return;
          }
          signal.addEventListener('abort', onAbort, { once: true });
          pending.then(
            () => {
              signal.removeEventListener('abort', onAbort);
              resolve();
            },
            (err) => {
              signal.removeEventListener('abort', onAbort);
              reject(err);
            },
          );
        });
      }
    }
    if (
      signal?.aborted ||
      this.disposed ||
      this.sceneRecords.get(sceneKey) !== record ||
      record.rasterAbort?.signal.aborted
    ) {
      throw makeAbortErr();
    }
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
    return this.loadSceneBufferInternal(sceneKey, buffer, options);
  }

  private async loadSceneBufferInternal(
    sceneKey: string,
    buffer: ArrayBuffer,
    options: LoadSceneOptions & {
      deferBackground?: boolean;
      reservedLoadSeq?: number;
      tileFetchClient?: TileFetchClientLike;
      fetchSearchIndex?: (signal?: AbortSignal) => Promise<ArrayBuffer>;
      eagerIndexSearch?: boolean;
      streamCleanup?: () => void;
      onBackgroundHydrated?: () => void;
    } = {},
  ): Promise<ViewerSceneSummary> {
    this.assertActive();
    const backgroundRefresh = Boolean(options.backgroundRefresh);
    const activate = options.activate ?? true;
    const deferBackground = Boolean(options.deferBackground);
    const seqBefore = this.viewerLoadSeq;
    const mySeq =
      options.reservedLoadSeq !== undefined
        ? options.reservedLoadSeq
        : !backgroundRefresh && activate
          ? ++this.viewerLoadSeq
          : seqBefore;
    if (options.reservedLoadSeq === undefined && !backgroundRefresh && activate) {
      this.cancelFlyAnimation();
    }

    const expectedPrevRecord = backgroundRefresh ? this.sceneRecords.get(sceneKey) : undefined;
    const xcfChecksumHex = readXcfHeaderChecksumHex(buffer);

    const [indexed] = await Promise.all([
      this.workerBridge.mountScene(
        sceneKey,
        buffer,
        deferBackground ? { deferBackground: true } : undefined,
      ),
      ensureCoreInitialized(),
    ]);
    if (this.disposed) {
      options.streamCleanup?.();
      throw new Error('XCadViewer was disposed while loading XCF payload');
    }
    if (options.reservedLoadSeq !== undefined && options.reservedLoadSeq !== this.viewerLoadSeq) {
      options.streamCleanup?.();
      const existing = this.sceneRecords.get(sceneKey)?.summary ?? this.sceneSummary;
      if (existing) {
        return existing;
      }
      const abortErr = new Error('Standalone XCF load superseded by a newer request');
      abortErr.name = 'AbortError';
      throw abortErr;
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
      prevRecord.streamCleanup?.();
      prevRecord.streamCleanup = null;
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
    cam.setRotationRad(this.viewRotationRad);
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
    const ent0Table = new Ent0SlotTable();
    ent0Table.mountFromIndexed(0, indexed);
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
    const resolvedTileClient: TileFetchClientLike | null =
      options.tileFetchClient ?? activeClient;

    const retainedInlineRasters: XcfInlineRasterSlice[] = (indexed.inlineRasters ?? []).map((r) => {
      const compactCopy = new Uint8Array(r.bytes.byteLength);
      compactCopy.set(r.bytes);
      return {
        ...r,
        byteOffset: 0,
        byteLength: compactCopy.byteLength,
        bytes: compactCopy,
      };
    });

    const record: ViewerSceneRecord = {
      sceneKey,
      docId: options.docId ?? null,
      revId: options.revId ?? prevRecord?.revId ?? null,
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
      ent0Table,
      vpt0Bytes,
      vpc0Bytes,
      driftReloadAttempted: false,
      encoderUpgradeTimer: null,
      encoderVersion: options.encoderVersion ?? indexed.head.encoderVersion ?? null,
      etag: options.etag ?? xcfChecksumHex,
      layoutGeneration: options.layoutGeneration ?? null,
      xcfChecksumHex,
      layerVisibleBitset,
      backgroundHydrationPromise: null,
      rasterLoadPromise: null,
      ensureSearchIndex: null,
      streamCleanup: options.streamCleanup ?? null,
      inlineRasters: retainedInlineRasters,
    };

    if (options.fetchSearchIndex) {
      const fetchSearch = options.fetchSearchIndex;
      let searchLoadPromise: Promise<void> | null = null;
      record.ensureSearchIndex = () => {
        if (this.workerBridge.hasSearchIndex(sceneKey)) {
          return Promise.resolve();
        }
        if (!searchLoadPromise) {
          searchLoadPromise = (async () => {
            const ac = new AbortController();
            try {
              const searchBuf = await fetchSearch(ac.signal);
              if (this.disposed || this.sceneRecords.get(sceneKey) !== record) return;
              await this.workerBridge.mountSearchIndex(sceneKey, searchBuf);
            } catch (err) {
              searchLoadPromise = null;
              throw err;
            }
          })();
        }
        return searchLoadPromise;
      };
    }

    // Configure TileStreamer if ProgressiveLod0 with tiles and a tile fetch client is available.
    let tileStreamer: TileStreamer | null = null;
    const hasCustomArchiveDescriptors = Boolean(
      options.tileDescriptors && options.tileDescriptors.length > 0,
    );
    if (
      indexed.mode === XCF_MODE_PROGRESSIVE_LOD0 &&
      resolvedTileClient &&
      (hasCustomArchiveDescriptors || (indexed.tiles.length > 0 && options.docId && options.layoutId))
    ) {
      const til0EtagById = new Map(indexed.tiles.map((t) => [t.tileId, t.etagXxh3Hex]));
      const descriptors = (
        options.tileDescriptors ??
        buildTileDescriptorsFromLod0(options.docId!, options.layoutId!, indexed.tiles)
      ).map((d) => {
        const canonicalTil0Etag = til0EtagById.get(d.tileId);
        return canonicalTil0Etag ? { ...d, etagXxh3Hex: canonicalTil0Etag } : d;
      });
      tileStreamer = new TileStreamer({
        sceneKey,
        tiles: descriptors,
        client: resolvedTileClient,
        workerBridge: this.workerBridge,
        onTileReady: (tileId, indexedTile) => {
          if (this.disposed) return;
          this.renderer.mountTile(tileId, indexedTile, sceneKey);
          if (indexedTile.snapPackBuffer && indexedTile.snapPackBuffer.byteLength > 0) {
            record.snapPacks.set(tileId + 1, indexedTile.snapPackBuffer);
            record.snapScene?.mount_slot(tileId + 1, new Uint8Array(indexedTile.snapPackBuffer));
          }
          record.ent0Table.mountFromIndexed(tileId + 1, indexedTile);
          if (indexedTile.inlineRasters && indexedTile.inlineRasters.length > 0) {
            void this.decodeInlineRastersForRecord(record, indexedTile.inlineRasters);
          }
          if (this.activeSceneKey === sceneKey || this.isSceneParticipatingInCompare(sceneKey)) {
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
          if (this.disposed) return;
          if (this.compareMode !== 'none') {
            this.multiTileScheduler.notifyStreamerProgress();
          }
          if (this.activeSceneKey === sceneKey) {
            this.options.onTileProgress?.(progress);
          }
        },
      });
    }

    record.tileStreamer = tileStreamer;
    this.sceneRecords.set(sceneKey, record);

    if (shouldActivate) {
      if (this.compareMode !== 'none') {
        this.capturePreCompareCamera(sceneKey, cam);
      }
      this.activeSceneKey = sceneKey;
      this.camera = cam;
      this.layers = layers;
      this.sceneExtents = extents;
      this.sceneSummary = summary;
      this.syncCanvasSize();
      this.options.onCameraChange?.(this.camera.getZoomPercent());
      this.options.onSceneLoaded?.(summary);
      this.renderNow();
      this.updateActiveTileStreamer();
    }

    // Phase-B non-blocking background hydration:
    // 1. Decode inline RAS0 bitmaps (0 HTTP requests!)
    // 2. Build deferred WasmSnapPackBuilder + compile inline SRH0/CHR0 search index in Worker
    // 3. Eagerly index in-memory ProgressiveArchive SearchIndex in background
    const inlineRasters = record.inlineRasters;
    const inlineHashes = new Set(inlineRasters.map((r) => r.assetHashHex));
    let inlineRasterPromise: Promise<void> | null = null;
    if (inlineRasters.length > 0) {
      inlineRasterPromise = Promise.resolve().then(async () => {
        if (this.disposed || this.sceneRecords.get(sceneKey) !== record) return;
        await this.decodeInlineRastersForRecord(record, inlineRasters);
      });
      void inlineRasterPromise.catch(() => {});
    }
    const needsBgHydration =
      deferBackground || inlineRasterPromise !== null || Boolean(options.eagerIndexSearch && record.ensureSearchIndex);

    if (needsBgHydration) {
      const hydrationPromise = Promise.resolve().then(async () => {
        if (this.disposed || this.sceneRecords.get(sceneKey) !== record) return;
        const tasks: Promise<void>[] = [];

        if (inlineRasterPromise) {
          tasks.push(inlineRasterPromise);
        }

        if (deferBackground) {
          tasks.push(
            (async () => {
              let bg;
              try {
                bg = await this.workerBridge.hydrateSceneBackground(sceneKey);
              } catch (err) {
                if (this.disposed || this.sceneRecords.get(sceneKey) !== record) return;
                throw err;
              }
              if (this.disposed || this.sceneRecords.get(sceneKey) !== record) return;
              if (bg.snapPackBuffer && bg.snapPackBuffer.byteLength > 0) {
                const hadSnapScene = record.snapScene !== null;
                record.snapPacks.set(0, bg.snapPackBuffer);
                if (
                  this.activeSceneKey === sceneKey ||
                  this.resourcePool.isSceneResident(sceneKey)
                ) {
                  const snap = this.ensureRecordSnapScene(record);
                  if (hadSnapScene) {
                    snap?.mount_slot(0, new Uint8Array(bg.snapPackBuffer));
                  }
                }
              }
            })(),
          );
        }

        if (options.eagerIndexSearch && record.ensureSearchIndex) {
          tasks.push(
            record.ensureSearchIndex().catch(() => {
              // On-demand searchText() will retry if background pre-indexing failed.
            }),
          );
        }

        await Promise.all(tasks);
        if (!this.disposed && this.sceneRecords.get(sceneKey) === record) {
          options.onBackgroundHydrated?.();
        }
      });
      // Prevent UnhandledPromiseRejection if viewer is disposed or caller never awaits waitForBackgroundHydration().
      void hydrationPromise.catch(() => {});
      record.backgroundHydrationPromise = hydrationPromise;
    }

    const residentForRasters = this.renderer.getOrCreateScene(sceneKey);
    const hasUnembeddedImages = indexed.images.some((img) => {
      const effHash = resolveEffectiveImageHash(img, residentForRasters.rasterBindings);
      return Boolean(effHash) && !inlineHashes.has(effHash);
    });
    let externalRasterPromise: Promise<void> | null = null;
    if (hasUnembeddedImages && activeClient && record.docId) {
      externalRasterPromise = this.loadMissingRasterTexturesForRecord(record, activeClient);
      void externalRasterPromise.catch(() => {});
    }
    if (inlineRasterPromise || externalRasterPromise) {
      const combinedRasters = Promise.all([
        inlineRasterPromise ?? Promise.resolve(),
        externalRasterPromise ?? Promise.resolve(),
      ]).then(() => {});
      void combinedRasters.catch(() => {});
      record.rasterLoadPromise = combinedRasters;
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
      const detail = await client.getDrawing(record.docId, record.revId ?? undefined);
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
        ...(record.revId ? { revId: record.revId } : {}),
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
        if (this.compareMode !== 'none') {
          this.syncMultiSceneTileScheduler();
        }
        this.options.onLayoutMetadataRefreshed?.(detail, layout);
      }
    } catch {
      // Transient reload failures leave the current LOD0 frame intact.
    } finally {
      // If no metadata drift triggered a scene replacement, resume streaming so a single tile error cannot pause the streamer permanently.
      if (!this.disposed && this.sceneRecords.get(record.sceneKey) === record) {
        if (this.compareMode !== 'none') {
          this.updateActiveTileStreamer();
        } else if (this.activeSceneKey === record.sceneKey) {
          record.tileStreamer?.updateViewport(record.camera);
        }
      }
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
          const detail = await client.getDrawing(record.docId!, record.revId ?? undefined);
          if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
          const layout = detail.layouts.find((l) => l.layoutId === record.layoutId);
          if (!layout) return;
          if ((layout.encoderVersion ?? 1) >= 2) {
            const freshBuf = await client.fetchLayoutXcf(layout.xcfUrl);
            if (this.disposed || this.sceneRecords.get(record.sceneKey) !== record) return;
            await this.loadSceneBuffer(record.sceneKey, freshBuf, {
              docId: record.docId!,
              ...(record.revId ? { revId: record.revId } : {}),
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
              if (this.compareMode !== 'none') {
                this.syncMultiSceneTileScheduler();
              }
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

    if (this.activeSceneKey !== sceneKey && !this.isSceneParticipatingInCompare(this.activeSceneKey)) {
      this.sceneRecords.get(this.activeSceneKey)?.tileStreamer?.suspend();
    }

    if (this.compareMode !== 'none') {
      this.capturePreCompareCamera(sceneKey, record.camera);
    }

    if (record.snapScene === null && record.snapPacks.size > 0) {
      this.ensureRecordSnapScene(record);
    }

    this.renderer.setActiveScene(sceneKey);
    this.activeSceneKey = sceneKey;
    record.camera.setRotationRad(this.viewRotationRad);
    this.camera = record.camera;
    this.layers = record.layers;
    this.sceneExtents = record.extents;
    this.sceneSummary = record.summary;
    this.syncCanvasSize();
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onSceneLoaded?.(record.summary);
    this.renderNow();
    this.updateActiveTileStreamer();

    if (record.inlineRasters.length > 0) {
      void this.decodeInlineRastersForRecord(record, record.inlineRasters);
    }
    const activeClient = record.client ?? this.client;
    if (record.summary.images && record.summary.images.length > 0 && activeClient && record.docId) {
      void this.loadMissingRasterTexturesForRecord(record, activeClient);
    }
    return record.summary;
  }

  /** Closes a tab/layout scene, freeing GPU VBOs/textures, aborting tile fetches, and evicting worker cache. */
  closeScene(sceneKey: string): void {
    if (this.isSceneParticipatingInCompare(sceneKey)) {
      if (this.compareMode === 'overlay' && this.overlayConfig) {
        const removedIdx = this.overlayConfig.sheets.findIndex((s) => s.sceneKey === sceneKey);
        const remaining = this.overlayConfig.sheets.filter((s) => s.sceneKey !== sceneKey);
        if (remaining.length >= 2) {
          let rebased: OverlaySheetLayerConfig[];
          if (removedIdx === 0) {
            const invNewBase = invertAlignmentTransform(remaining[0]!.alignment);
            rebased = remaining.map((s, idx) => {
              if (idx === 0) {
                return { ...s, alignment: createIdentityAlignment() };
              }
              const nextAlign = invNewBase
                ? composeAlignmentWorld(invNewBase, s.alignment)
                : s.alignment;
              return {
                ...s,
                alignment: {
                  scale: nextAlign.scale,
                  rotationRad: nextAlign.rotationRad,
                  translationWcs: [nextAlign.translationWcs[0], nextAlign.translationWcs[1]],
                },
              };
            });
          } else {
            rebased = remaining;
          }
          this.applyMultiOverlaySheets(rebased, false, true);
        } else {
          this.exitCompareOverlay();
        }
      } else {
        this.exitCompareOverlay();
      }
    }
    const record = this.sceneRecords.get(sceneKey);
    if (record) {
      this.clearRecordUpgradeTimer(record);
      this.disposeRecordSnap(record, true);
      record.tileStreamer?.dispose();
      record.rasterAbort?.abort();
      record.streamCleanup?.();
      record.streamCleanup = null;
      record.inlineRasters = [];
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
      this.camera.setRotationRad(this.viewRotationRad);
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

  private async decodeInlineRastersForRecord(
    record: ViewerSceneRecord,
    rasters: readonly XcfInlineRasterSlice[],
  ): Promise<void> {
    if (this.disposed || rasters.length === 0) return;
    const resident = this.renderer.getOrCreateScene(record.sceneKey);
    const ac = record.rasterAbort ?? new AbortController();
    record.rasterAbort = ac;

    let uploadedAny = false;
    for (const slice of rasters) {
      if (this.disposed || ac.signal.aborted || this.sceneRecords.get(record.sceneKey) !== record) {
        return;
      }
      if (!slice.assetHashHex || resident.imageTextures.has(slice.assetHashHex)) {
        continue;
      }
      try {
        const decoded = await decodeInlineRasterSlice(slice, ac.signal);
        if (!decoded) continue;
        try {
          if (
            this.disposed ||
            ac.signal.aborted ||
            this.sceneRecords.get(record.sceneKey) !== record
          ) {
            return;
          }
          this.renderer.uploadImageTexture(slice.assetHashHex, decoded.source, record.sceneKey);
          uploadedAny = true;
        } finally {
          decoded.close();
        }
      } catch {
        // Ignore individual corrupt raster slices without breaking scene rendering.
      }
    }

    if (uploadedAny && !this.disposed) {
      const participating = this.isSceneParticipatingInCompare(record.sceneKey);
      if (this.activeSceneKey === record.sceneKey || participating) {
        this.scheduleRender();
        if (this.compareMode === 'diff' && participating) {
          this.scheduleHotspotRefresh();
        }
      }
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

    const ac =
      record.rasterAbort && !record.rasterAbort.signal.aborted
        ? record.rasterAbort
        : new AbortController();
    record.rasterAbort = ac;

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
            const participating = this.isSceneParticipatingInCompare(record.sceneKey);
            if (this.activeSceneKey === record.sceneKey || participating) {
              this.scheduleRender();
              if (this.compareMode === 'diff' && participating) {
                this.scheduleHotspotRefresh();
              }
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
    const record = this.sceneRecords.get(sceneKey);
    if (record?.ensureSearchIndex && !this.workerBridge.hasSearchIndex(sceneKey)) {
      await record.ensureSearchIndex();
    }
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

  /** Converts double-precision Layout-World WCS `(x, y)` to CSS screen pixels (`S-02`). */
  wcsToScreen(x: number, y: number): { x: number; y: number } {
    const [sx, sy] = this.camera.worldToScreen(x, y);
    return { x: sx, y: sy };
  }

  /** Converts CSS screen pixels `(x, y)` to double-precision Layout-World WCS coordinates (`S-02`). */
  screenToWcs(x: number, y: number): { x: number; y: number } {
    return this.camera.screenToWorld(x, y);
  }

  /** Returns the current zoom percentage relative to the fitted view (`100` = fit extents). */
  getZoomPercent(): number {
    return this.camera.getZoomPercent();
  }

  /** Sets the viewer zoom percentage relative to the fitted view (`S-02`). */
  setZoomPercent(percent: number): void {
    this.assertActive();
    if (!Number.isFinite(percent) || percent <= 0) return;
    this.cancelFlyAnimation();
    this.camera.scale = Math.max(1e-7, this.camera.fitScale * (percent / 100));
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.renderNow();
    this.updateActiveTileStreamer();
  }

  /** Restores camera center & scale cleanly, firing `onCameraChange`, redrawing, and refreshing `TileStreamer`. */
  setCameraView(centerX: number, centerY: number, scale: number): void {
    this.assertActive();
    if (!Number.isFinite(centerX) || !Number.isFinite(centerY) || !Number.isFinite(scale) || scale <= 0) {
      return;
    }
    this.cancelFlyAnimation();
    this.camera.centerX = centerX;
    this.camera.centerY = centerY;
    this.camera.scale = Math.min(1e7, Math.max(1e-7, scale));
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.renderNow();
    this.updateActiveTileStreamer();
  }

  /**
   * Locks or unlocks server-enforced watermarking (`XCAD_WATERMARK_FORCE` / Bearer claim).
   * When locked `true`, neither `setWatermark({ enabled: false })` nor `captureViewport({ includeWatermark: false })`
   * can disable or bypass watermarking (`B-17`).
   */
  setWatermarkEnforced(enforced: boolean): WatermarkConfig {
    this.assertActive();
    this.watermarkEnforcedLock = Boolean(enforced);
    this.watermarkConfig = resolveEffectiveWatermarkConfig(
      { ...this.watermarkConfig, enforced: this.watermarkEnforcedLock },
      this.watermarkEnforcedLock,
    );
    const snapshot = this.getWatermark();
    for (const cb of this.watermarkListeners) {
      cb(snapshot);
    }
    return snapshot;
  }

  /** Returns whether dynamic watermarking is server/token-enforced and non-bypassable. */
  isWatermarkEnforced(): boolean {
    return this.watermarkEnforcedLock;
  }

  /** Updates dynamic diagonal watermark parameters (honoring `watermarkEnforced` lock). */
  setWatermark(patch: Partial<WatermarkConfig>): WatermarkConfig {
    this.assertActive();
    const { enforced: _ignoredClientEnforced, ...safePatch } = patch;
    this.watermarkConfig = resolveEffectiveWatermarkConfig(
      { ...this.watermarkConfig, ...safePatch, enforced: this.watermarkEnforcedLock },
      this.watermarkEnforcedLock,
    );
    const snapshot = this.getWatermark();
    for (const cb of this.watermarkListeners) {
      cb(snapshot);
    }
    return snapshot;
  }

  /** Returns the effective normalized `B-17` watermark configuration. */
  getWatermark(): WatermarkConfig {
    return {
      ...resolveEffectiveWatermarkConfig(this.watermarkConfig, this.watermarkEnforcedLock),
    };
  }

  /** Subscribes to watermark configuration updates. */
  onWatermarkChange(cb: (config: WatermarkConfig) => void): () => void {
    this.watermarkListeners.add(cb);
    return () => this.watermarkListeners.delete(cb);
  }

  /**
   * Strips client-supplied attribution/lock fields from caller watermark overrides whenever
   * `this.watermarkEnforcedLock` is active, preventing identity spoofing or bypass (`B-17`).
   */
  private sanitizeWatermarkOverride(override: Partial<WatermarkConfig> | undefined): Partial<WatermarkConfig> {
    if (!override) return {};
    if (this.watermarkEnforcedLock) {
      const {
        enabled: _e,
        enforced: _ef,
        template: _tpl,
        user: _u,
        role: _r,
        docTitle: _dt,
        rev: _rev,
        date: _date,
        ...visualOnly
      } = override;
      return visualOnly;
    }
    const { enforced: _ignored, ...safe } = override;
    return safe;
  }

  /** Renders the live `B-17` watermark grid onto a dedicated `pointer-events-none` 2D overlay canvas. */
  renderWatermarkToCanvas(
    overlayCanvas: HTMLCanvasElement,
    override: Partial<WatermarkConfig> = {},
  ): WatermarkRenderResult {
    const cssW = Math.max(
      1,
      Math.round(overlayCanvas.clientWidth || this.camera.viewportWidth || overlayCanvas.width || 1),
    );
    const cssH = Math.max(
      1,
      Math.round(overlayCanvas.clientHeight || this.camera.viewportHeight || overlayCanvas.height || 1),
    );
    const dpr = Math.max(1, this.camera.dpr || 1);
    const pxW = Math.max(1, Math.round(cssW * dpr));
    const pxH = Math.max(1, Math.round(cssH * dpr));
    if (overlayCanvas.width !== pxW) overlayCanvas.width = pxW;
    if (overlayCanvas.height !== pxH) overlayCanvas.height = pxH;

    const ctx2d = overlayCanvas.getContext('2d');
    if (!ctx2d) {
      return {
        rendered: false,
        effectiveEnabled: this.watermarkEnforcedLock || this.watermarkConfig.enabled,
        enforced: this.watermarkEnforcedLock,
        text: '',
        tileCount: 0,
        color: '',
      };
    }

    ctx2d.save();
    ctx2d.setTransform(1, 0, 0, 1, 0, 0);
    ctx2d.clearRect(0, 0, pxW, pxH);
    ctx2d.scale(dpr, dpr);
    try {
      const safeOverride = this.sanitizeWatermarkOverride(override);
      return renderWatermarkGrid(
        ctx2d,
        cssW,
        cssH,
        {
          ...this.watermarkConfig,
          theme: this.getTheme(),
          ...safeOverride,
          enforced: this.watermarkEnforcedLock,
        },
        this.watermarkEnforcedLock,
      );
    } finally {
      ctx2d.restore();
    }
  }

  private computeCaptureExtentsWcs(): [number, number, number, number] {
    const activeRecord = this.sceneRecords.get(this.activeSceneKey);
    const fallback: [number, number, number, number] = [
      ...(activeRecord?.extents ?? this.sceneExtents),
    ] as [number, number, number, number];

    const expandAlignedExtents = (
      acc: [number, number, number, number] | null,
      ext: readonly [number, number, number, number],
      alignment: SheetAlignmentTransform | null,
    ): [number, number, number, number] => {
      const corners: ReadonlyArray<[number, number]> = [
        [ext[0], ext[1]],
        [ext[2], ext[1]],
        [ext[2], ext[3]],
        [ext[0], ext[3]],
      ];
      let minX = acc ? acc[0] : Number.POSITIVE_INFINITY;
      let minY = acc ? acc[1] : Number.POSITIVE_INFINITY;
      let maxX = acc ? acc[2] : Number.NEGATIVE_INFINITY;
      let maxY = acc ? acc[3] : Number.NEGATIVE_INFINITY;
      for (const pt of corners) {
        const mapped = alignment ? transformPointByAlignment(alignment, pt) : pt;
        if (mapped[0] < minX) minX = mapped[0];
        if (mapped[1] < minY) minY = mapped[1];
        if (mapped[0] > maxX) maxX = mapped[0];
        if (mapped[1] > maxY) maxY = mapped[1];
      }
      if (!Number.isFinite(minX) || !Number.isFinite(minY)) return fallback;
      if (maxX - minX < 1e-6) maxX = minX + 1e-6;
      if (maxY - minY < 1e-6) maxY = minY + 1e-6;
      return [minX, minY, maxX, maxY];
    };

    if (this.compareMode === 'diff' && this.diffConfig) {
      const baseRec = this.sceneRecords.get(this.diffConfig.baseSceneKey);
      const targetRec = this.sceneRecords.get(this.diffConfig.targetSceneKey);
      let acc: [number, number, number, number] | null = null;
      if (baseRec) acc = expandAlignedExtents(acc, baseRec.extents, null);
      if (targetRec) acc = expandAlignedExtents(acc, targetRec.extents, this.diffConfig.alignment);
      if (acc) return acc;
    } else if (this.compareMode === 'overlay' && this.overlayConfig && this.overlayConfig.sheets.length > 0) {
      let acc: [number, number, number, number] | null = null;
      for (let i = 0; i < this.overlayConfig.sheets.length; i += 1) {
        const sheet = this.overlayConfig.sheets[i]!;
        if (!sheet.visible || sheet.opacity <= 0.001) continue;
        const rec = this.sceneRecords.get(sheet.sceneKey);
        if (!rec) continue;
        acc = expandAlignedExtents(acc, rec.extents, i === 0 ? null : sheet.alignment);
      }
      if (acc) return acc;
    }

    return fallback;
  }

  private mapBboxWcsInverse(
    bboxWcs: readonly [number, number, number, number],
    alignment: SheetAlignmentTransform,
  ): [number, number, number, number] {
    const invAlign = invertAlignmentTransform(alignment);
    if (!invAlign) {
      return [bboxWcs[0], bboxWcs[1], bboxWcs[2], bboxWcs[3]];
    }
    const corners: ReadonlyArray<[number, number]> = [
      [bboxWcs[0], bboxWcs[1]],
      [bboxWcs[2], bboxWcs[1]],
      [bboxWcs[2], bboxWcs[3]],
      [bboxWcs[0], bboxWcs[3]],
    ];
    let minX = Number.POSITIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    for (const pt of corners) {
      const inv = transformPointByAlignment(invAlign, pt);
      if (inv[0] < minX) minX = inv[0];
      if (inv[1] < minY) minY = inv[1];
      if (inv[0] > maxX) maxX = inv[0];
      if (inv[1] > maxY) maxY = inv[1];
    }
    if (!Number.isFinite(minX) || !Number.isFinite(minY)) {
      return [bboxWcs[0], bboxWcs[1], bboxWcs[2], bboxWcs[3]];
    }
    return [minX, minY, maxX, maxY];
  }

  /**
   * High-DPI offscreen capture (`O-02 / O-04`) using `SharedGpuContext.withTransientCaptureFbo`:
   * - Never resizes `main-fbo`, never triggers `GpuResourcePool` eviction, and leaks zero GL handles.
   * - Supports `current` / `extents` / `window` scopes, `color` vs `monochrome` CAD plot style
   *   (pure-white paper + pure-white `WIPEOUT` erase + black vector ink + perceptual grayscale `IMG0`),
   *   `plottableOnly` layer filtering, active `diff` / `overlay` compare composition, progressive tile
   *   readiness, 2D vector markups & measurements, and non-bypassable `B-17` watermarking.
   */
  async captureViewport(
    options: CaptureViewerViewportOptions = {},
  ): Promise<CaptureViewportResult> {
    this.assertActive();
    const startSceneKey = this.activeSceneKey;
    const startCompareMode = this.compareMode;
    const startDiffCfg = this.diffConfig;
    const startOverlayCfg = this.overlayConfig;
    const logicalViewportWidth = this.camera.viewportWidth;

    const scope = options.scope ?? 'current';
    const plotStyle = options.plotStyle ?? 'color';
    const paperThemeOverride: 'light' | undefined =
      options.paperThemeOverride ?? (plotStyle === 'monochrome' ? 'light' : undefined);

    const maxCapDim = Math.min(4096, this.sharedContext.getMaxRenderbufferSize());
    const baseW = Math.max(1, Math.round(logicalViewportWidth || this.canvas.width || 1280));
    const baseH = Math.max(1, Math.round(this.camera.viewportHeight || this.canvas.height || 720));
    let targetAspect = baseW / baseH;

    const extentsWcs = scope === 'extents' ? this.computeCaptureExtentsWcs() : null;
    if (scope === 'window' && options.windowBboxWcs) {
      const [minX, minY, maxX, maxY] = options.windowBboxWcs;
      const spanX = Math.max(1e-6, Math.abs(maxX - minX));
      const spanY = Math.max(1e-6, Math.abs(maxY - minY));
      targetAspect = spanX / spanY;
    } else if (scope === 'extents' && extentsWcs) {
      const spanX = Math.max(1e-6, Math.abs(extentsWcs[2] - extentsWcs[0]));
      const spanY = Math.max(1e-6, Math.abs(extentsWcs[3] - extentsWcs[1]));
      targetAspect = spanX / spanY;
    }

    let reqW: number;
    let reqH: number;
    if (options.width !== undefined && options.height !== undefined) {
      reqW = options.width;
      reqH = options.height;
    } else if (options.maxDimension !== undefined && options.width === undefined && options.height === undefined) {
      const maxD = Math.max(1, Math.min(maxCapDim, Math.round(options.maxDimension)));
      if (targetAspect >= 1) {
        reqW = maxD;
        reqH = Math.max(1, Math.round(maxD / targetAspect));
      } else {
        reqH = maxD;
        reqW = Math.max(1, Math.round(maxD * targetAspect));
      }
    } else if (options.width !== undefined) {
      reqW = options.width;
      reqH = Math.max(1, Math.round(reqW / targetAspect));
    } else if (options.height !== undefined) {
      reqH = options.height;
      reqW = Math.max(1, Math.round(reqH * targetAspect));
    } else {
      reqW = Math.max(baseW, Math.round(this.canvas.width || baseW));
      reqH = Math.max(1, Math.round(reqW / targetAspect));
    }

    const activeRecord = this.sceneRecords.get(startSceneKey);
    const capCam = new CadCamera();
    capCam.originX = this.camera.originX;
    capCam.originY = this.camera.originY;
    capCam.centerX = this.camera.centerX;
    capCam.centerY = this.camera.centerY;

    const clamped = resolveCaptureDimensions(reqW, reqH, maxCapDim);
    capCam.setViewport(clamped.width, clamped.height, 1);

    let captureBboxWcs: readonly [number, number, number, number];
    if (scope === 'extents' && extentsWcs) {
      capCam.fitExtents(extentsWcs, 0.04);
      captureBboxWcs = extentsWcs;
    } else if (scope === 'window' && options.windowBboxWcs) {
      capCam.fitExtents(options.windowBboxWcs, 0.0);
      captureBboxWcs = options.windowBboxWcs;
    } else {
      const scaleX = clamped.width / Math.max(1, logicalViewportWidth);
      const scaleY = clamped.height / Math.max(1, this.camera.viewportHeight);
      capCam.scale = this.camera.scale * Math.min(scaleX, scaleY);
      capCam.fitScale = this.camera.fitScale * Math.min(scaleX, scaleY);
      capCam.rotationRad = this.camera.rotationRad;
      captureBboxWcs = capCam.getVisibleWorldBbox();
    }

    // Ensure progressive detail tiles intersecting the capture camera are mounted before readback.
    // For aligned/transformed secondary compare sheets, inverse-map captureBboxWcs into each sheet's native WCS.
    try {
      if (startCompareMode !== 'none') {
        this.multiTileScheduler.updateCamera(capCam);
        const waitTargets: Array<{ sceneKey: string; bbox: readonly [number, number, number, number] }> = [];
        if (startCompareMode === 'diff' && startDiffCfg) {
          waitTargets.push({ sceneKey: startDiffCfg.baseSceneKey, bbox: captureBboxWcs });
          waitTargets.push({
            sceneKey: startDiffCfg.targetSceneKey,
            bbox: this.mapBboxWcsInverse(captureBboxWcs, startDiffCfg.alignment),
          });
        } else if (startCompareMode === 'overlay' && startOverlayCfg) {
          for (let i = 0; i < startOverlayCfg.sheets.length; i += 1) {
            const sheet = startOverlayCfg.sheets[i]!;
            if (!sheet.visible || sheet.opacity <= 0.001) continue;
            waitTargets.push({
              sceneKey: sheet.sceneKey,
              bbox: i === 0 ? captureBboxWcs : this.mapBboxWcsInverse(captureBboxWcs, sheet.alignment),
            });
          }
        }
        await Promise.all(
          waitTargets.map((t) => this.waitForRegionTilesReady(t.bbox, 1500, t.sceneKey)),
        );
      } else {
        activeRecord?.tileStreamer?.updateViewport(capCam);
        await this.waitForRegionTilesReady(captureBboxWcs, 1500, startSceneKey);
      }
    } finally {
      if (!this.disposed) {
        this.updateActiveTileStreamer();
      }
    }

    if (
      this.disposed ||
      this.activeSceneKey !== startSceneKey ||
      this.compareMode !== startCompareMode ||
      this.diffConfig !== startDiffCfg ||
      this.overlayConfig !== startOverlayCfg
    ) {
      throw new Error('Capture superseded by concurrent scene or compare state change');
    }

    let cropRectTopLeftPx: readonly [number, number, number, number] | undefined;
    if (scope === 'window' && options.windowBboxWcs) {
      const [minX, minY, maxX, maxY] = options.windowBboxWcs;
      const [sx0, sy0] = capCam.worldToScreen(minX, maxY);
      const [sx1, sy1] = capCam.worldToScreen(maxX, minY);
      const rx = Math.max(0, Math.min(sx0, sx1));
      const ry = Math.max(0, Math.min(sy0, sy1));
      const rw = Math.min(clamped.width - rx, Math.abs(sx1 - sx0));
      const rh = Math.min(clamped.height - ry, Math.abs(sy1 - sy0));
      if (rw > 0 && rh > 0) {
        cropRectTopLeftPx = [rx, ry, rw, rh];
      }
    }

    const rgba = this.renderer.captureToRgba(capCam, clamped.width, clamped.height, {
      sceneKey: startSceneKey,
      plotStyle,
      ...(paperThemeOverride ? { paperThemeOverride } : {}),
      plottableOnly: Boolean(options.plottableOnly),
      logicalViewportWidth,
      ...(cropRectTopLeftPx ? { cropRectTopLeftPx } : {}),
      compareMode: startCompareMode,
      diffConfig: startDiffCfg,
      overlayConfig: startOverlayCfg,
    });

    const outCanvas = document.createElement('canvas');
    outCanvas.width = rgba.width;
    outCanvas.height = rgba.height;
    const ctx2d = outCanvas.getContext('2d');

    const effectiveTheme: BackgroundTheme =
      plotStyle === 'monochrome' || paperThemeOverride === 'light' ? 'light' : this.getTheme();

    const clipToWindowIfNeeded = (
      fn: (c: CanvasRenderingContext2D, cw: number, ch: number) => void,
    ) => {
      return (c: CanvasRenderingContext2D, cw: number, ch: number) => {
        if (cropRectTopLeftPx) {
          c.save();
          c.beginPath();
          c.rect(
            cropRectTopLeftPx[0],
            cropRectTopLeftPx[1],
            cropRectTopLeftPx[2],
            cropRectTopLeftPx[3],
          );
          c.clip();
          try {
            fn(c, cw, ch);
          } finally {
            c.restore();
          }
        } else {
          fn(c, cw, ch);
        }
      };
    };

    let watermarkApplied = false;
    if (ctx2d) {
      const safeWmOverride = this.sanitizeWatermarkOverride(options.watermark);
      const composed = composeCapturedImage(ctx2d, rgba, {
        includeMarkups: options.includeMarkups !== false,
        includeMeasurements: options.includeMeasurements !== false,
        includeWatermark:
          this.watermarkEnforcedLock ||
          Boolean(options.includeWatermark ?? this.watermarkConfig.enabled),
        watermarkEnforced: this.watermarkEnforcedLock,
        watermarkConfig: {
          ...this.watermarkConfig,
          ...safeWmOverride,
          enforced: this.watermarkEnforcedLock,
        },
        effectiveTheme,
        ...(options.drawMarkups
          ? {
              drawMarkups: clipToWindowIfNeeded((c, cw, ch) =>
                options.drawMarkups!(c, cw, ch, capCam),
              ),
            }
          : {}),
        ...(options.drawMeasurements
          ? {
              drawMeasurements: clipToWindowIfNeeded((c, cw, ch) =>
                options.drawMeasurements!(c, cw, ch, capCam),
              ),
            }
          : {}),
      });
      watermarkApplied = composed.watermarkApplied;
    }

    return finalizeCaptureCanvas(
      outCanvas,
      rgba.pixels,
      watermarkApplied,
      options.mimeType ?? 'image/png',
      options.quality,
      this.watermarkEnforcedLock,
    );
  }

  private updateActiveTileStreamer(): void {
    if (this.compareMode !== 'none') {
      this.multiTileScheduler.updateCamera(this.camera);
      return;
    }
    const record = this.sceneRecords.get(this.activeSceneKey);
    record?.tileStreamer?.updateViewport(this.camera);
  }

  syncCanvasSize(): boolean {
    const rawDpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
    const rect = this.canvas.getBoundingClientRect();
    const cssW = Math.max(1, Math.round(rect.width || this.canvas.clientWidth || this.canvas.width || 640));
    const cssH = Math.max(1, Math.round(rect.height || this.canvas.clientHeight || this.canvas.height || 480));

    // Bound framebuffer DPR so native and compare mainFBO allocations never exceed resourcePool budget (e.g. 4K@2x + 4x MSAA).
    const msaaMult = Math.max(1, this.sharedContext.getMaxSamples());
    const bytesPerPx = 4 * (msaaMult * 2 + 1);
    const maxFboBytes = Math.max(16 * 1024 * 1024, this.resourcePool.getBudgetBytes());
    const maxDprForBudget = Math.sqrt(maxFboBytes / Math.max(1, cssW * cssH * bytesPerPx));
    const dpr = Math.max(0.25, Math.min(rawDpr, maxDprForBudget));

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

    if (changed && this.compareMode !== 'none') {
      const prevDpr = this.compareVramAssessment?.compareDprScale ?? null;
      const prevWarn = this.compareVramAssessment?.warning ?? null;
      if (this.compareMode === 'diff' && this.diffConfig) {
        this.compareVramAssessment = this.assessCompareVram(
          [this.diffConfig.baseSceneKey, this.diffConfig.targetSceneKey],
          true,
        );
      } else if (this.compareMode === 'overlay' && this.overlayConfig) {
        this.compareVramAssessment = this.assessCompareVram(
          this.overlayConfig.sheets.map((s) => s.sceneKey),
          false,
        );
      }
      if (this.compareVramAssessment && !this.compareVramAssessment.canAddSheet) {
        this.exitCompareOverlay(this.compareVramAssessment);
      } else if (
        this.compareVramAssessment &&
        (this.compareVramAssessment.compareDprScale !== prevDpr ||
          this.compareVramAssessment.warning !== prevWarn)
      ) {
        this.emitCompareOverlayState();
      }
    }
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
    const dprScale = this.compareVramAssessment?.compareDprScale;
    if (this.compareMode === 'diff' && this.diffConfig) {
      this.renderer.renderDiffCompare(
        this.camera,
        this.canvas.width,
        this.canvas.height,
        this.diffConfig,
        dprScale,
      );
      return;
    }
    if (this.compareMode === 'overlay' && this.overlayConfig) {
      this.renderer.renderMultiOverlay(
        this.camera,
        this.canvas.width,
        this.canvas.height,
        this.overlayConfig,
        dprScale,
      );
      return;
    }
    this.renderer.render(this.camera, this.canvas.width, this.canvas.height);
  }

  private getLocalPointer(ev: MouseEvent | PointerEvent): [number, number] {
    const rect = this.canvas.getBoundingClientRect();
    return [ev.clientX - rect.left, ev.clientY - rect.top];
  }

  private handlePointerDown(ev: PointerEvent): void {
    if (this.disposed) return;
    if (ev.button !== 0 && ev.button !== 1) return;
    const requestedMode = ev.button === 1 ? 'pan' : this.tool;
    if (requestedMode === 'pan' && !this.panEnabled) return;
    if (requestedMode === 'zoom-window' && !this.zoomEnabled) return;
    this.cancelFlyAnimation();
    const [x, y] = this.getLocalPointer(ev);
    this.dragging = true;
    this.dragMode = requestedMode;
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

    const dx = (x - this.lastPointerX) * this.panSpeed;
    const dy = (y - this.lastPointerY) * this.panSpeed;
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
      if (this.zoomEnabled && Math.abs(x - this.dragStartX) >= 6 && Math.abs(y - this.dragStartY) >= 6) {
        this.camera.zoomToScreenWindow(this.dragStartX, this.dragStartY, x, y);
        this.options.onCameraChange?.(this.camera.getZoomPercent());
        this.renderNow();
        this.updateActiveTileStreamer();
      }
    }
  }

  private handleWheel(ev: WheelEvent): void {
    if (this.disposed) return;
    if (!this.zoomEnabled) return;
    ev.preventDefault();
    this.cancelFlyAnimation();
    const [x, y] = this.getLocalPointer(ev);
    const step = Math.pow(1.15, this.zoomSpeed);
    const factor = ev.deltaY < 0 ? step : 1 / step;
    this.camera.zoomAtScreenPoint(factor, x, y);
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
    this.scheduleRender();
    this.updateActiveTileStreamer();
  }

  /** Returns the underlying WebGL2 canvas element (used by non-blocking problem snapshot cropping). */
  getCanvasElement(): HTMLCanvasElement {
    return this.canvas;
  }

  /**
   * Non-blockingly waits up to `maxWaitMs` (default `300ms`) when the active `ProgressiveLod0`
   * scene has visible tiles intersecting `bboxWcs` expanded by `35%` currently mounting.
   * Returns `true` if all intersecting tiles are ready, or `false` if the time budget elapsed.
   */
  async waitForRegionTilesReady(
    bboxWcs: readonly [number, number, number, number],
    maxWaitMs = 300,
    sceneKey = this.activeSceneKey,
  ): Promise<boolean> {
    if (this.disposed) return false;
    const record = this.sceneRecords.get(sceneKey);
    if (
      !record ||
      record.summary.mode !== XCF_MODE_PROGRESSIVE_LOD0 ||
      !record.tileStreamer
    ) {
      return true;
    }

    const spanX = Math.max(1e-6, Math.abs(bboxWcs[2] - bboxWcs[0]));
    const spanY = Math.max(1e-6, Math.abs(bboxWcs[3] - bboxWcs[1]));
    const padX = spanX * 0.35;
    const padY = spanY * 0.35;
    const ox = record.summary.head.originF64[0];
    const oy = record.summary.head.originF64[1];
    const expandedRte: [number, number, number, number] = [
      Math.min(bboxWcs[0], bboxWcs[2]) - padX - ox,
      Math.min(bboxWcs[1], bboxWcs[3]) - padY - oy,
      Math.max(bboxWcs[0], bboxWcs[2]) + padX - ox,
      Math.max(bboxWcs[1], bboxWcs[3]) + padY - oy,
    ];

    if (!record.tileStreamer.hasPendingOrInFlightTilesIntersectingRte(expandedRte)) {
      return true;
    }

    const deadline = Date.now() + Math.max(0, maxWaitMs);
    while (!this.disposed && Date.now() < deadline) {
      const current = this.sceneRecords.get(sceneKey);
      if (
        !current?.tileStreamer ||
        !current.tileStreamer.hasPendingOrInFlightTilesIntersectingRte(expandedRte)
      ) {
        return true;
      }
      const stepMs = Math.min(24, Math.max(4, deadline - Date.now()));
      await new Promise((resolve) => setTimeout(resolve, stepMs));
    }

    const finalRecord = this.sceneRecords.get(sceneKey);
    return !finalRecord?.tileStreamer?.hasPendingOrInFlightTilesIntersectingRte(expandedRte);
  }

  /** Releases all WebGL2 handles, DOM listeners, ResizeObserver, rAF, TileStreamers, and owned Worker/Context. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;

    this.cancelHotspotPoll();
    this.syncComparePinnedScenes([]);
    this.multiTileScheduler.dispose();
    this.compareMode = 'none';
    this.diffConfig = null;
    this.overlayConfig = null;
    this.diffHotspots = [];
    this.compareVramAssessment = null;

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
      record.streamCleanup?.();
      record.streamCleanup = null;
      record.inlineRasters = [];
    }
    this.sceneRecords.clear();
    this.watermarkListeners.clear();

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

  /** Registers a dynamic WebFont CSS family for a canonical CAD font family and requests a redraw. */
  registerWebFontFamily(canonicalName: string, cssFamily: string): void {
    if (this.disposed) return;
    this.renderer.registerWebFontFamily(canonicalName, cssFamily);
    this.scheduleRender();
  }

  /** Sets 2D view rotation angle in radians (CCW in CAD world space) and redraws immediately. */
  setViewRotationRad(rad: number): void {
    if (this.disposed) return;
    const next = Number.isFinite(rad) ? rad : 0;
    this.viewRotationRad = next;
    this.camera.setRotationRad(next);
    for (const record of this.sceneRecords.values()) {
      record.camera.setRotationRad(next);
    }
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.scheduleRender();
    this.updateActiveTileStreamer();
  }

  /** Returns current 2D view rotation angle in radians. */
  getViewRotationRad(): number {
    return this.viewRotationRad;
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}
