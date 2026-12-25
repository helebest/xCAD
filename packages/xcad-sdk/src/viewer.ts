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
  type StandaloneXcfLoadProgress,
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
  _sceneKey: string;
  _docId: string | null;
  _revId: string | null;
  _layoutId: string | null;
  _client: XCadClient | null;
  _summary: ViewerSceneSummary;
  _layers: ViewerLayerState[];
  _extents: [number, number, number, number];
  _camera: CadCamera;
  _tileStreamer: TileStreamer | null;
  _rasterAbort: AbortController | null;
  _inFlightImageHashes: Set<string>;
  _snapScene: WasmSnapScene | null;
  _snapPacks: Map<number, ArrayBuffer>;
  _ent0Table: Ent0SlotTable;
  _vpt0Bytes: Uint8Array;
  _vpc0Bytes: Uint8Array;
  _driftReloadAttempted: boolean;
  _encoderUpgradeTimer: ReturnType<typeof setTimeout> | null;
  _encoderVersion: number | null;
  _etag: string | null;
  _layoutGeneration: number | null;
  _xcfChecksumHex: string | null;
  _layerVisibleBitset: Uint32Array;
  _backgroundHydrationPromise: Promise<void> | null;
  _rasterLoadPromise: Promise<void> | null;
  _ensureSearchIndex: (() => Promise<void>) | null;
  _streamCleanup: (() => void) | null;
  _inlineRasters: XcfInlineRasterSlice[];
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
  private readonly _canvas: HTMLCanvasElement;
  private readonly _gl: WebGL2RenderingContext;
  private readonly _sharedContext: SharedGpuContext;
  private readonly _ownsSharedContext: boolean;
  private readonly _resourcePool: GpuResourcePool;
  private readonly _ownsResourcePool: boolean;
  private readonly _renderer: XCadWebGL2Renderer;
  private readonly _workerBridge: SharedXcfWorkerBridge;
  private readonly _ownsWorkerBridge: boolean;
  private readonly _options: XCadViewerOptions;
  private _client: XCadClient | null;

  private _camera: CadCamera;
  private _viewRotationRad = 0;
  private _disposed = false;
  private _tool: ViewerTool = 'pan';
  private _layers: ViewerLayerState[] = [];
  private _sceneSummary: ViewerSceneSummary | null = null;
  private _sceneExtents: [number, number, number, number] = [-100, -100, 100, 100];
  private _activeSceneKey: string;
  private _viewerLoadSeq = 0;
  private readonly _sceneRecords = new Map<string, ViewerSceneRecord>();

  private _zoomEnabled = true;
  private _zoomSpeed = 1;
  private _panEnabled = true;
  private _panSpeed = 1;

  private _dragging = false;
  private _dragMode: ViewerTool | null = null;
  private _dragStartX = 0;
  private _dragStartY = 0;
  private _lastPointerX = 0;
  private _lastPointerY = 0;
  private _activePointerId: number | null = null;
  private _rafId: number | null = null;
  private _flyRafId: number | null = null;
  private _flyResolve: (() => void) | null = null;
  private _resizeObserver: ResizeObserver | null = null;

  private _unsubscribeContextLost: (() => void) | null = null;
  private _unsubscribeContextRestored: (() => void) | null = null;
  private _unsubscribePoolEvicted: (() => void) | null = null;

  private _snapEnabled = true;
  private _snapMask = SNAP_MASK_ALL;
  private _snapAperturePx = 12;
  private readonly _measurementStore = new MeasurementSessionStore();

  private _compareMode: CompareOverlayMode = 'none';
  private _diffConfig: DiffCompareConfig | null = null;
  private _overlayConfig: MultiOverlayConfig | null = null;
  private _diffHotspots: DiffHotspot[] = [];
  private _compareVramAssessment: CompareVramBudgetAssessment | null = null;
  private readonly _comparePinnedKeys = new Set<string>();
  private readonly _multiTileScheduler: MultiSceneTileScheduler;
  private _hotspotPollRafId: number | null = null;
  private _hotspotRefreshRafId: number | null = null;
  private readonly _preCompareCameraSnapshots = new Map<
    string,
    { centerX: number; centerY: number; scale: number }
  >();

  private _watermarkConfig: WatermarkConfig = { ...DEFAULT_WATERMARK_CONFIG };
  private _watermarkEnforcedLock = false;
  private readonly _watermarkListeners = new Set<(config: WatermarkConfig) => void>();

  private readonly _onPointerDownBound: (ev: PointerEvent) => void;
  private readonly _onPointerMoveBound: (ev: PointerEvent) => void;
  private readonly _onPointerUpBound: (ev: PointerEvent) => void;
  private readonly _onPointerCancelBound: () => void;
  private readonly _onWheelBound: (ev: WheelEvent) => void;
  private readonly _onDblClickBound: (ev: MouseEvent) => void;

  constructor(canvas: HTMLCanvasElement, options: XCadViewerOptions = {}) {
    this._canvas = canvas;
    this._options = options;
    this._client = options.client ?? null;

    if (options.sharedContext) {
      this._sharedContext = options.sharedContext;
      this._ownsSharedContext = false;
    } else {
      this._sharedContext = new SharedGpuContext(canvas, {
        ...(options.preserveDrawingBuffer !== undefined
          ? { preserveDrawingBuffer: options.preserveDrawingBuffer }
          : {}),
        ...(options.loseContextOnDispose !== undefined
          ? { loseContextOnDispose: options.loseContextOnDispose }
          : {}),
        ...(options.fontFamily !== undefined ? { fontFamily: options.fontFamily } : {}),
      });
      this._ownsSharedContext = true;
    }

    this._gl = this._sharedContext.gl;

    if (options.resourcePool) {
      this._resourcePool = options.resourcePool;
      this._ownsResourcePool = false;
    } else {
      this._resourcePool = new GpuResourcePool();
      this._ownsResourcePool = true;
    }

    this._camera = new CadCamera();
    this._renderer = new XCadWebGL2Renderer(this._sharedContext, {
      ...options,
      sharedContext: this._sharedContext,
      resourcePool: this._resourcePool,
    });
    this._activeSceneKey = this._renderer.getDefaultSceneKey();

    this._multiTileScheduler = new MultiSceneTileScheduler({
      maxGlobalConcurrency: MAX_GLOBAL_TILE_CONCURRENCY,
      onSyncStateChange: (syncing) => {
        if (this._disposed) return;
        this._emitCompareOverlayState();
        if (!syncing && this._compareMode === 'diff' && this._diffConfig) {
          this.refreshDiffHotspots();
        }
      },
    });

    if (options.sharedWorkerBridge) {
      this._workerBridge = options.sharedWorkerBridge;
      this._ownsWorkerBridge = false;
    } else {
      this._workerBridge = new SharedXcfWorkerBridge({
        ...(options.disableWorker !== undefined ? { disableWorker: options.disableWorker } : {}),
      });
      this._ownsWorkerBridge = true;
    }

    this.syncCanvasSize();

    this._onPointerDownBound = (ev) => this._handlePointerDown(ev);
    this._onPointerMoveBound = (ev) => this._handlePointerMove(ev);
    this._onPointerUpBound = (ev) => this._handlePointerUp(ev);
    this._onPointerCancelBound = () => this._handlePointerCancel();
    this._onWheelBound = (ev) => this._handleWheel(ev);
    this._onDblClickBound = (ev) => {
      if (!ev.defaultPrevented && this._zoomEnabled) {
        this.fitExtents();
      }
    };

    canvas.addEventListener('pointerdown', this._onPointerDownBound);
    canvas.addEventListener('pointermove', this._onPointerMoveBound);
    canvas.addEventListener('pointerup', this._onPointerUpBound);
    canvas.addEventListener('pointercancel', this._onPointerCancelBound);
    canvas.addEventListener('wheel', this._onWheelBound, { passive: false });
    canvas.addEventListener('dblclick', this._onDblClickBound);

    if (typeof ResizeObserver !== 'undefined') {
      this._resizeObserver = new ResizeObserver(() => {
        if (this.syncCanvasSize()) {
          this.scheduleRender();
          this._updateActiveTileStreamer();
        }
      });
      this._resizeObserver.observe(canvas);
    }

    this._unsubscribeContextLost = this._sharedContext.onContextLost(() => {
      this._options.onContextLost?.();
    });
    this._unsubscribePoolEvicted = this._resourcePool.onSceneEvicted((evictedKey) => {
      const rec = this._sceneRecords.get(evictedKey);
      if (rec?._snapScene) {
        rec._snapScene.free();
        rec._snapScene = null;
      }
    });
    this._unsubscribeContextRestored = this._sharedContext.onContextRestored(() => {
      if (!this._disposed) {
        const keysToRestore = new Set<string>([this._activeSceneKey, ...this._comparePinnedKeys]);
        for (const key of keysToRestore) {
          const rec = this._sceneRecords.get(key);
          if (rec && rec._inlineRasters.length > 0) {
            void this._decodeInlineRastersForRecord(rec, rec._inlineRasters);
          }
          const recClient = rec?._client ?? this._client;
          if (rec && recClient && rec._docId) {
            void this._loadMissingRasterTexturesForRecord(rec, recClient);
          }
        }
        this._options.onContextRestored?.();
        this.scheduleRender();
      }
    });

    // Auto-upgrade lazy CJK `unicode-range` `.woff2` glyphs as soon as `loadingdone` fires,
    // plus refresh once initial `document.fonts.ready` settles when TXT0 runs exist.
    this._renderer.setOnGlyphAtlasInvalidated(() => {
      if (!this._disposed && this._renderer.hasTextContent()) {
        this.scheduleRender();
      }
    });
    if (typeof document !== 'undefined' && document.fonts && 'ready' in document.fonts) {
      void document.fonts.ready.then(() => {
        if (!this._disposed) {
          this._renderer.resetGlyphAtlas();
          if (this._renderer.hasTextContent()) {
            this.scheduleRender();
          }
        }
      });
    }

    this.renderNow();
  }

  private _assertActive(): void {
    if (this._disposed) {
      throw new Error('XCadViewer has been disposed');
    }
  }

  setClient(client: XCadClient | null): void {
    this._client = client;
  }

  getCanvas(): HTMLCanvasElement {
    return this._canvas;
  }

  getCamera(): CadCamera {
    return this._camera;
  }

  getRenderer(): XCadWebGL2Renderer {
    return this._renderer;
  }

  getSharedGpuContext(): SharedGpuContext {
    return this._sharedContext;
  }

  getResourcePool(): GpuResourcePool {
    return this._resourcePool;
  }

  getWorkerBridge(): SharedXcfWorkerBridge {
    return this._workerBridge;
  }

  getActiveSceneKey(): string {
    return this._activeSceneKey;
  }

  getAllocatedResourceCount(): number {
    return (
      this._renderer.getAllocatedResourceCount() +
      (this._ownsSharedContext ? this._sharedContext.getAllocatedResourceCount() : 0)
    );
  }

  isDisposed(): boolean {
    return this._disposed;
  }

  getSceneSummary(): ViewerSceneSummary | null {
    return this._sceneSummary;
  }

  getLayers(): readonly ViewerLayerState[] {
    return this._layers;
  }

  getTool(): ViewerTool {
    return this._tool;
  }

  setZoomEnabled(enabled: boolean, speed?: number): void {
    this._zoomEnabled = Boolean(enabled);
    if (speed !== undefined && Number.isFinite(speed) && speed > 0) {
      this._zoomSpeed = Math.min(10, Math.max(0.1, speed));
    }
    if (!this._zoomEnabled) {
      if (this._dragging && this._dragMode === 'zoom-window') {
        this._handlePointerCancel();
      }
      if (this._tool === 'zoom-window') {
        this._tool = 'pan';
        this._options.onToolChange?.('pan');
        this._options.onWindowZoomChange?.(null);
      }
    }
  }

  isZoomEnabled(): boolean {
    return this._zoomEnabled;
  }

  setPanEnabled(enabled: boolean, speed?: number): void {
    this._panEnabled = Boolean(enabled);
    if (speed !== undefined && Number.isFinite(speed) && speed > 0) {
      this._panSpeed = Math.min(10, Math.max(0.1, speed));
    }
  }

  isPanEnabled(): boolean {
    return this._panEnabled;
  }

  setTool(tool: ViewerTool): void {
    if (tool === 'zoom-window' && !this._zoomEnabled) {
      return;
    }
    if (tool !== 'zoom-window' && this._dragging && this._dragMode === 'zoom-window') {
      this._dragging = false;
      this._dragMode = null;
      this._releaseActivePointer();
    }
    this._tool = tool;
    this._options.onToolChange?.(tool);
    if (tool !== 'zoom-window') {
      this._options.onWindowZoomChange?.(null);
    }
  }

  setTheme(theme: BackgroundTheme): void {
    this._assertActive();
    this._renderer.setTheme(theme);
    this.renderNow();
  }

  getTheme(): BackgroundTheme {
    return this._renderer.getTheme();
  }

  setShowLineweight(show: boolean): void {
    this._assertActive();
    this._renderer.setShowLineweight(show);
    this.renderNow();
  }

  /** Live slider drag update (`0.00 ms`, uniform-only — call `commitLineweightScale()` on slider release). */
  setLineweightScale(factor: number): void {
    this._assertActive();
    this._renderer.setLineweightScale(factor);
    this.scheduleRender();
  }

  getLineweightScale(): number {
    return this._renderer.getLineweightScale();
  }

  /** Drag-release commit: re-buckets retained `LIN0` slices ONLY when crossing a populated hairline tier. */
  commitLineweightScale(): boolean {
    this._assertActive();
    const rebucketed = this._renderer.commitLineweightScale();
    this.renderNow();
    return rebucketed;
  }

  /** Toggles both Pass-2 `TXT0` and SHX `LINE_FLAG_GLYPH_STROKE` (`u_showText`) in `0.00 ms`. */
  setShowText(visible: boolean): void {
    this._assertActive();
    this._renderer.setShowText(visible);
    this.renderNow();
  }

  getShowText(): boolean {
    return this._renderer.getShowText();
  }

  getSnapSettings(): SnapSettings {
    return {
      enabled: this._snapEnabled,
      mask: this._snapMask,
      aperturePx: this._snapAperturePx,
    };
  }

  setSnapEnabled(enabled: boolean): void {
    this._snapEnabled = Boolean(enabled);
    if (!this._snapEnabled) {
      this._options.onSnapResult?.(null);
    }
  }

  setSnapMask(mask: number): void {
    this._snapMask = mask & SNAP_MASK_ALL;
  }

  setSnapAperturePx(aperturePx: number): void {
    if (!Number.isFinite(aperturePx)) return;
    this._snapAperturePx = Math.min(24, Math.max(6, Math.round(aperturePx)));
  }

  /** Returns the number of live mounted `WasmSnapScene` slots for `sceneKey` (`0` when evicted/unloaded). */
  getActiveSnapSlotCount(sceneKey = this._activeSceneKey): number {
    return this._sceneRecords.get(sceneKey)?._snapScene?.slot_count() ?? 0;
  }

  /** Returns the number of mounted compact `ENT0` slots for `sceneKey`. */
  getActiveEnt0SlotCount(sceneKey = this._activeSceneKey): number {
    return this._sceneRecords.get(sceneKey)?._ent0Table.slotCount() ?? 0;
  }

  /** Looks up a 32-byte `ENT0` entity record in Layout World coordinates by `(slotId, entityIdx)`. */
  lookupEntityRecord(
    slotId: number,
    entityIdx: number,
    sceneKey = this._activeSceneKey,
  ): Ent0EntityRecord | null {
    return this._sceneRecords.get(sceneKey)?._ent0Table.lookup(slotId, entityIdx) ?? null;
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
    const key = options.sceneKey ?? this._activeSceneKey;
    const record = this._sceneRecords.get(key);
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
    const isPaper = this._isPaperRecord(record);
    const normalizePaperAnchor = (anchor: MarkupAnchor): MarkupAnchor =>
      isPaper ? { ...anchor, viewportId: 0 } : anchor;

    const snapOpts: SnapQueryOptions = { sceneKey: key };
    if (options.radiusWorld !== undefined) snapOpts.radiusWorld = options.radiusWorld;
    if (options.lockedViewportId !== undefined) snapOpts.lockedViewportId = options.lockedViewportId;
    const snapHit = this.querySnapAtWorld(worldX, worldY, snapOpts);
    if (snapHit) {
      const anchor = record._ent0Table.resolveAnchorFromHit(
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
        record._ent0Table.resolveAnchorFromHit(
          { slotId: pick.slotId, entityIdx: pick.entityIdx, viewportId: pick.viewportId },
          [worldX, worldY],
        ),
      );
    }
    return normalizePaperAnchor(record._ent0Table.resolveAnchorFromHit(null, [worldX, worldY]));
  }

  /** Returns the current camera's visible Layout World bounding box `[minX, minY, maxX, maxY]`. */
  getVisibleWorldBbox(): [number, number, number, number] {
    return this._camera.getVisibleWorldBbox();
  }

  /**
   * Returns the Layout World clip boundary polygon for a paper-space `VPT0 / VPC0` viewport
   * (`viewportId > 0`), or `null` when `viewportId === 0` or not found.
   */
  getViewportClipPolygonWcs(
    viewportId: number,
    sceneKey = this._activeSceneKey,
  ): Array<[number, number]> | null {
    if (viewportId <= 0) return null;
    const record = this._sceneRecords.get(sceneKey);
    if (!record) return null;
    const vp = record._summary.viewports.find((v) => v.viewportId === viewportId);
    if (!vp) return null;
    const [ox, oy] = record._summary.head.originF64;
    if (vp.clipVertCount >= 3 && record._vpc0Bytes.byteLength >= (vp.clipVertStart + vp.clipVertCount) * 8) {
      const dv = new DataView(
        record._vpc0Bytes.buffer,
        record._vpc0Bytes.byteOffset,
        record._vpc0Bytes.byteLength,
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

  private _ensureRecordSnapScene(record: ViewerSceneRecord): WasmSnapScene | null {
    if (record._snapScene) return record._snapScene;
    if (record._snapPacks.size === 0 && record._vpt0Bytes.byteLength === 0) return null;
    const snap = new WasmSnapScene();
    if (record._vpt0Bytes.byteLength > 0 || record._vpc0Bytes.byteLength > 0) {
      snap.set_viewports(record._vpt0Bytes, record._vpc0Bytes);
    }
    for (const [slotId, packBuf] of record._snapPacks.entries()) {
      snap.mount_slot(slotId, new Uint8Array(packBuf));
    }
    record._snapScene = snap;
    return snap;
  }

  private _clearRecordUpgradeTimer(record: ViewerSceneRecord): void {
    if (record._encoderUpgradeTimer !== null) {
      clearTimeout(record._encoderUpgradeTimer);
      record._encoderUpgradeTimer = null;
    }
  }

  private _disposeRecordSnap(record: ViewerSceneRecord, clearPacks: boolean): void {
    if (record._snapScene) {
      record._snapScene.free();
      record._snapScene = null;
    }
    if (clearPacks) {
      record._snapPacks.clear();
      record._ent0Table.clear();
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
    this._assertActive();
    if (!this._snapEnabled && !options.ignoreEnabledFlag) {
      this._options.onSnapResult?.(null);
      return null;
    }
    const record = this._sceneRecords.get(options.sceneKey ?? this._activeSceneKey);
    if (!record) {
      this._options.onSnapResult?.(null);
      return null;
    }
    const snap = this._ensureRecordSnapScene(record);
    if (!snap) {
      this._options.onSnapResult?.(null);
      return null;
    }

    const ox = record._camera.originX;
    const oy = record._camera.originY;
    const cursorRteX = worldX - ox;
    const cursorRteY = worldY - oy;
    const radiusRte =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this._snapAperturePx / Math.max(1e-9, record._camera.scale);
    const mask = (options.maskOverride ?? this._snapMask) & SNAP_MASK_ALL;
    const hasBase = options.basePointWorld !== undefined && options.basePointWorld !== null;
    const baseRteX = hasBase ? options.basePointWorld!.x - ox : 0;
    const baseRteY = hasBase ? options.basePointWorld!.y - oy : 0;
    const layerBitset =
      this._renderer.getLayerVisibleBitset(record._sceneKey) ?? record._layerVisibleBitset;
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
      this._options.onSnapResult?.(null);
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
    this._options.onSnapResult?.(hit);
    return hit;
  }

  /** Synchronous 7-level OSnap query from CSS canvas pixel coordinates. */
  querySnapAtScreen(
    screenX: number,
    screenY: number,
    options: SnapQueryOptions = {},
  ): SnapQueryResult | null {
    const record = this._sceneRecords.get(options.sceneKey ?? this._activeSceneKey);
    const cam = record?._camera ?? this._camera;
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
    this._assertActive();
    const record = this._sceneRecords.get(options.sceneKey ?? this._activeSceneKey);
    if (!record) return null;
    const snap = this._ensureRecordSnapScene(record);
    if (!snap) return null;

    const ox = record._camera.originX;
    const oy = record._camera.originY;
    const cursorRteX = worldX - ox;
    const cursorRteY = worldY - oy;
    const radiusRte =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this._snapAperturePx / Math.max(1e-9, record._camera.scale);
    const layerBitset =
      this._renderer.getLayerVisibleBitset(record._sceneKey) ?? record._layerVisibleBitset;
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
    const record = this._sceneRecords.get(options.sceneKey ?? this._activeSceneKey);
    const cam = record?._camera ?? this._camera;
    const world = cam.screenToWorld(screenX, screenY);
    return this.queryPickPrimitiveAtWorld(world.x, world.y, options);
  }

  /** Returns the session-scoped measurement ledger & `M-07` calibration store. */
  getMeasurementStore(): MeasurementSessionStore {
    return this._measurementStore;
  }

  /** Returns `$INSUNITS` and `HEAD.measurement` metadata for `sceneKey`. */
  getActiveSceneUnitMeta(sceneKey = this._activeSceneKey): MeasureSceneUnitMeta {
    const rec = this._sceneRecords.get(sceneKey);
    if (!rec) return { insUnits: 4, measurement: 1 };
    return {
      insUnits: rec._summary.head.insUnits,
      measurement: rec._summary.head.measurement,
    };
  }

  private _isPaperRecord(record: ViewerSceneRecord): boolean {
    return record._summary.head.layoutKind !== 0;
  }

  private _buildSpaceDescriptorFromCode(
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
    const snap = this._ensureRecordSnapScene(record);
    const ox = record._camera.originX;
    const oy = record._camera.originY;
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

  private _unprojectRteWithRecord(
    record: ViewerSceneRecord,
    space: MeasureSpaceDescriptor,
    rteX: number,
    rteY: number,
  ): { true2: [number, number]; wcs3: [number, number, number] } {
    const ox = record._camera.originX;
    const oy = record._camera.originY;
    const snap = this._ensureRecordSnapScene(record);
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
    sceneKey = this._activeSceneKey,
  ): MeasureSpaceDescriptor {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    if (!record || !this._isPaperRecord(record)) {
      return {
        kind: 'model',
        spaceCode: -1,
        viewportId: null,
        viewportScale: 1,
        linearScale: 1,
        isTilted3dProjection: false,
      };
    }
    const ox = record._camera.originX;
    const oy = record._camera.originY;
    const snap = this._ensureRecordSnapScene(record);
    if (!snap) {
      return this._buildSpaceDescriptorFromCode(record, pickedViewportId ?? 0);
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
      if (code < 0) return this._buildSpaceDescriptorFromCode(record, -1);
      if (code === 0) return this._buildSpaceDescriptorFromCode(record, 0);
      return {
        kind: 'viewport',
        spaceCode: code,
        viewportId: code,
        linearScale: raw[1]!,
        isTilted3dProjection: raw[2]! !== 0,
        viewportScale: raw[3]!,
      };
    }
    return this._buildSpaceDescriptorFromCode(record, 0);
  }

  /** Checks whether `(worldX, worldY)` lies inside the clip boundary of `viewportId`. */
  isPointInLockedViewportAtWorld(
    worldX: number,
    worldY: number,
    viewportId: number,
    sceneKey = this._activeSceneKey,
  ): boolean {
    this._assertActive();
    if (viewportId <= 0) return true;
    const record = this._sceneRecords.get(sceneKey);
    if (!record) return false;
    const snap = this._ensureRecordSnapScene(record);
    if (!snap) return true;
    const res = snap.measure_scene_op(
      MEASURE_SCENE_OP_POINT_IN_VIEWPORT,
      new Float64Array([viewportId, worldX - record._camera.originX, worldY - record._camera.originY]),
      new Uint32Array(0),
    );
    return (res[0] ?? 0) !== 0;
  }

  /** Lists all calibratable measurement spaces for a loaded scene (`Model` OR `[PaperSheet, ...VPT0]`). */
  getAvailableMeasureSpaces(sceneKey = this._activeSceneKey): MeasureSpaceDescriptor[] {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    if (!record || !this._isPaperRecord(record)) {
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
    const spaces: MeasureSpaceDescriptor[] = [this._buildSpaceDescriptorFromCode(record, 0)];
    const seenIds = new Set<number>();
    for (const vp of record._summary.viewports) {
      if (vp.viewportId > 0 && !seenIds.has(vp.viewportId)) {
        seenIds.add(vp.viewportId);
        spaces.push(this._buildSpaceDescriptorFromCode(record, vp.viewportId));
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
    sceneKey = this._activeSceneKey,
  ): [number, number][] | null {
    this._assertActive();
    if (viewportId <= 0) return null;
    const record = this._sceneRecords.get(sceneKey);
    if (!record) return null;
    const vp = record._summary.viewports.find((v) => v.viewportId === viewportId);
    if (!vp) return null;

    if (
      vp.clipVertCount >= 3 &&
      record._vpc0Bytes.byteLength >= (vp.clipVertStart + vp.clipVertCount) * 8
    ) {
      const dv = new DataView(
        record._vpc0Bytes.buffer,
        record._vpc0Bytes.byteOffset,
        record._vpc0Bytes.byteLength,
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
    sceneKey = this._activeSceneKey,
  ): Omit<CoordinateMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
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
    const rteX = worldX - record._camera.originX;
    const rteY = worldY - record._camera.originY;
    const { wcs3 } = this._unprojectRteWithRecord(record, resolvedSpace, rteX, rteY);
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
    sceneKey = this._activeSceneKey,
  ): Omit<LengthMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(p0World.x, p0World.y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
    const p0Rte: [number, number] = [p0World.x - ox, p0World.y - oy];
    const p1Rte: [number, number] = [p1World.x - ox, p1World.y - oy];
    const p0True = record
      ? this._unprojectRteWithRecord(record, resolvedSpace, p0Rte[0], p0Rte[1]).true2
      : ([p0World.x, p0World.y] as [number, number]);
    const p1True = record
      ? this._unprojectRteWithRecord(record, resolvedSpace, p1Rte[0], p1Rte[1]).true2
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
    sceneKey = this._activeSceneKey,
  ): Omit<PolylineMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    const first = pointsWorld[0] ?? { x: 0, y: 0 };
    const resolvedSpace = space ?? this.resolveMeasureSpaceAtWorld(first.x, first.y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
    const pointsRte: [number, number][] = [];
    const pointsTrue: [number, number][] = [];
    for (const p of pointsWorld) {
      const rx = p.x - ox;
      const ry = p.y - oy;
      pointsRte.push([rx, ry]);
      pointsTrue.push(
        record
          ? this._unprojectRteWithRecord(record, resolvedSpace, rx, ry).true2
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
    this._assertActive();
    const sceneKey = options.sceneKey ?? this._activeSceneKey;
    const record = this._sceneRecords.get(sceneKey);
    if (!record) return null;
    const snap = this._ensureRecordSnapScene(record);
    if (!snap) return null;
    const ox = record._camera.originX;
    const oy = record._camera.originY;
    const radiusRte =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this._snapAperturePx / Math.max(1e-9, record._camera.scale);
    const layerBitset =
      this._renderer.getLayerVisibleBitset(record._sceneKey) ?? record._layerVisibleBitset;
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

    const spaceCode = this._isPaperRecord(record) ? viewportId : -1;
    const space = this._buildSpaceDescriptorFromCode(record, spaceCode);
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
    sceneKey = this._activeSceneKey,
  ): Omit<AreaMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> | null {
    this._assertActive();
    if (pointsWorld.length < 3 || pointsWorld.length > 256) return null;
    const record = this._sceneRecords.get(sceneKey);
    const first = pointsWorld[0]!;
    const resolvedSpace = space ?? this.resolveMeasureSpaceAtWorld(first.x, first.y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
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
        ? this._unprojectRteWithRecord(record, resolvedSpace, rx, ry).true2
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
    sceneKey = this._activeSceneKey,
  ): Omit<AngleMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(lineA[0].x, lineA[0].y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this._unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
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
    sceneKey = this._activeSceneKey,
  ): Omit<AngleMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(vertexWorld.x, vertexWorld.y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this._unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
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
    this._assertActive();
    const pick = this.queryPickPrimitiveAtWorld(worldX, worldY, options);
    if (!pick || pick.kind !== 'arc') return null;
    const sceneKey = options.sceneKey ?? this._activeSceneKey;
    const record = this._sceneRecords.get(sceneKey);
    const spaceCode = record && this._isPaperRecord(record) ? pick.viewportId : -1;
    const space = record
      ? this._buildSpaceDescriptorFromCode(record, spaceCode)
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
    sceneKey = this._activeSceneKey,
  ): Omit<ArcMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> | null {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(p1World.x, p1World.y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this._unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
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
    sceneKey = this._activeSceneKey,
  ): Omit<ArcMeasurementRecord, 'id' | 'sessionKey' | 'calloutOffsetPx' | 'createdAtMs'> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    const resolvedSpace =
      space ?? this.resolveMeasureSpaceAtWorld(pStartWorld.x, pStartWorld.y, null, sceneKey);
    const ox = record?._camera.originX ?? 0;
    const oy = record?._camera.originY ?? 0;
    const unproj = (p: { x: number; y: number }): [number, number] =>
      record
        ? this._unprojectRteWithRecord(record, resolvedSpace, p.x - ox, p.y - oy).true2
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
    this._assertActive();
    this.setSceneLayerVisibility(this._activeSceneKey, layerId, visible);
  }

  /** Sets layer visibility on any loaded scene (used by both active view and compare/overlay sheets). */
  setSceneLayerVisibility(sceneKey: string, layerId: number, visible: boolean): void {
    this._assertActive();
    this._renderer.setLayerVisibility(layerId, visible, sceneKey);
    const rec = this._sceneRecords.get(sceneKey);
    if (rec) {
      const id = layerId & 0xffff;
      const wordIdx = id >>> 5;
      const bitMask = (1 << (id & 31)) >>> 0;
      const prev = rec._layerVisibleBitset[wordIdx] ?? 0;
      rec._layerVisibleBitset[wordIdx] = visible ? (prev | bitMask) >>> 0 : (prev & ~bitMask) >>> 0;
      for (const lyr of rec._layers) {
        if (lyr.layerId === layerId) {
          lyr.runtimeVisible = visible;
        }
      }
    }
    if (sceneKey === this._activeSceneKey) {
      for (const lyr of this._layers) {
        if (lyr.layerId === layerId) {
          lyr.runtimeVisible = visible;
        }
      }
    }
    this.renderNow();
    if (this._compareMode === 'diff' && this._isSceneParticipatingInCompare(sceneKey)) {
      this.refreshDiffHotspots();
    }
  }

  setAllLayersVisibility(visible: boolean): void {
    this._assertActive();
    this._renderer.setAllLayersVisibility(visible, this._activeSceneKey);
    const activeRecord = this._sceneRecords.get(this._activeSceneKey);
    activeRecord?._layerVisibleBitset.fill(visible ? 0xffffffff : 0x00000000);
    for (const lyr of this._layers) {
      lyr.runtimeVisible = visible;
    }
    this.renderNow();
    if (this._compareMode === 'diff' && this._isSceneParticipatingInCompare(this._activeSceneKey)) {
      this.refreshDiffHotspots();
    }
  }

  // ==================== B-16 COMPARE & MULTI-OVERLAY ENGINE ====================

  getCompareOverlayState(): CompareOverlayState {
    return {
      mode: this._compareMode,
      diff: this._diffConfig
        ? {
            ...this._diffConfig,
            alignment: {
              scale: this._diffConfig.alignment.scale,
              rotationRad: this._diffConfig.alignment.rotationRad,
              translationWcs: [
                this._diffConfig.alignment.translationWcs[0],
                this._diffConfig.alignment.translationWcs[1],
              ],
            },
            visibility: { ...this._diffConfig.visibility },
          }
        : null,
      overlay: this._overlayConfig
        ? {
            sheets: this._overlayConfig.sheets.map((s) => ({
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
      hotspots: this._diffHotspots.map((h) => ({
        ...h,
        bboxWcs: [h.bboxWcs[0], h.bboxWcs[1], h.bboxWcs[2], h.bboxWcs[3]],
        centerWcs: [h.centerWcs[0], h.centerWcs[1]],
      })),
      tilesSyncing: this._multiTileScheduler.isTilesSyncing(),
      vramAssessment: this._compareVramAssessment ? { ...this._compareVramAssessment } : null,
    };
  }

  isCompareTilesSyncing(): boolean {
    return this._multiTileScheduler.isTilesSyncing();
  }

  getDiffHotspots(): readonly DiffHotspot[] {
    return this._diffHotspots;
  }

  private _emitCompareOverlayState(): void {
    this._options.onCompareOverlayStateChange?.(this.getCompareOverlayState());
  }

  private _isSceneParticipatingInCompare(sceneKey: string): boolean {
    if (this._compareMode === 'diff' && this._diffConfig) {
      return (
        this._diffConfig.baseSceneKey === sceneKey ||
        this._diffConfig.targetSceneKey === sceneKey
      );
    }
    if (this._compareMode === 'overlay' && this._overlayConfig) {
      return this._overlayConfig.sheets.some((s) => s.sceneKey === sceneKey);
    }
    return false;
  }

  private _syncComparePinnedScenes(nextKeys: readonly string[]): void {
    const nextSet = new Set(nextKeys);
    for (const prev of Array.from(this._comparePinnedKeys)) {
      if (!nextSet.has(prev)) {
        this._comparePinnedKeys.delete(prev);
        this._resourcePool.unpinScene(prev);
      }
    }
    for (const key of nextSet) {
      if (!this._comparePinnedKeys.has(key)) {
        this._comparePinnedKeys.add(key);
        this._resourcePool.pinScene(key);
      }
      const rec = this._sceneRecords.get(key);
      if (rec) {
        this._ensureRecordSnapScene(rec);
        const recClient = rec._client ?? this._client;
        if (rec._summary.images && rec._summary.images.length > 0 && recClient && rec._docId) {
          void this._loadMissingRasterTexturesForRecord(rec, recClient);
        }
      }
    }
  }

  private _assessCompareVram(
    sceneKeys: readonly string[],
    includeHotspotFbo: boolean,
    candidateAdditionalSceneKey?: string,
  ): CompareVramBudgetAssessment {
    const estimateSceneBytes = (key: string): number => {
      const resident = this._resourcePool.getScene<SceneGpuResident>(key);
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
      cssWidth: this._camera.viewportWidth,
      cssHeight: this._camera.viewportHeight,
      dpr: this._camera.dpr,
      mainFboBytes: this._sharedContext.getMainFboBytes(),
      msaaSamples: this._sharedContext.getMaxSamples(),
      glyphAtlasBytes: this._sharedContext.glyphAtlas.getAllocatedBytes(),
      pinnedSceneBytes: pinnedBytes,
      candidateAdditionalSceneBytes: candidateBytes,
      includeHotspotFbo,
      budgetBytes: this._resourcePool.getBudgetBytes(),
    });
  }

  private _syncMultiSceneTileScheduler(): void {
    if (this._compareMode === 'none') {
      this._multiTileScheduler.clear();
      return;
    }
    const targets: MultiSceneSheetStreamTarget[] = [];
    const participating = new Set<string>();

    if (this._compareMode === 'diff' && this._diffConfig) {
      const baseRec = this._sceneRecords.get(this._diffConfig.baseSceneKey);
      const targetRec = this._sceneRecords.get(this._diffConfig.targetSceneKey);
      if (baseRec) {
        participating.add(baseRec._sceneKey);
        targets.push({
          sceneKey: baseRec._sceneKey,
          streamer: baseRec._tileStreamer,
          originF64: baseRec._summary.head.originF64,
          alignment: createIdentityAlignment(),
          prefetchOffscreen: true,
        });
      }
      if (targetRec) {
        participating.add(targetRec._sceneKey);
        targets.push({
          sceneKey: targetRec._sceneKey,
          streamer: targetRec._tileStreamer,
          originF64: targetRec._summary.head.originF64,
          alignment: this._diffConfig.alignment,
          prefetchOffscreen: true,
        });
      }
    } else if (this._compareMode === 'overlay' && this._overlayConfig) {
      for (let i = 0; i < this._overlayConfig.sheets.length; i += 1) {
        const cfg = this._overlayConfig.sheets[i]!;
        const rec = this._sceneRecords.get(cfg.sceneKey);
        if (!rec) continue;
        participating.add(rec._sceneKey);
        targets.push({
          sceneKey: rec._sceneKey,
          streamer: rec._tileStreamer,
          originF64: rec._summary.head.originF64,
          alignment: i === 0 ? createIdentityAlignment() : cfg.alignment,
        });
      }
    }

    // Suspend only non-participating background tabs' streamers.
    for (const [key, rec] of this._sceneRecords.entries()) {
      if (!participating.has(key)) {
        rec._tileStreamer?.suspend();
      }
    }

    this._multiTileScheduler.setActiveSheets(targets);
    this._multiTileScheduler.updateCamera(this._camera);
  }

  /** Computes Model-Space explicit `$INSUNITS` auto-alignment guard between two loaded scenes. */
  computeAutoSheetAlignment(
    baseSceneKey: string,
    targetSceneKey: string,
  ): InitialAlignmentResult {
    const baseRec = this._sceneRecords.get(baseSceneKey);
    const targetRec = this._sceneRecords.get(targetSceneKey);
    if (!baseRec || !targetRec) {
      return {
        alignment: createIdentityAlignment(),
        autoScaled: false,
        requiresManualRegistration: true,
        reason: 'unitless-or-unknown',
      };
    }
    return computeInitialSheetAlignment(baseRec._summary.head, targetRec._summary.head);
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
    this._assertActive();
    const solved = solveSimilarity2PtAlignment(a1Wcs, a2Wcs, b1Wcs, b2Wcs);
    if (!solved) return null;

    if (
      this._compareMode === 'diff' &&
      this._diffConfig &&
      this._diffConfig.baseSceneKey === baseSceneKey &&
      this._diffConfig.targetSceneKey === targetSceneKey
    ) {
      this.updateDiffCompare({ alignment: solved });
    } else if (
      this._compareMode === 'overlay' &&
      this._overlayConfig &&
      this._overlayConfig.sheets[0]?.sceneKey === baseSceneKey
    ) {
      const idx = this._overlayConfig.sheets.findIndex((s) => s.sceneKey === targetSceneKey);
      if (idx > 0) {
        const nextSheets = this._overlayConfig.sheets.map((s, i) =>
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
    this._assertActive();
    const apertureA =
      options.radiusWorld !== undefined
        ? options.radiusWorld
        : this._snapAperturePx / Math.max(1e-9, this._camera.scale);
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
    const worldA = this._camera.screenToWorld(screenX, screenY);
    return this.queryCrossSheetSnapAtWorld(
      worldA.x,
      worldA.y,
      targetSceneKey,
      alignment,
      options,
    );
  }

  private _capturePreCompareCamera(sceneKey: string, cam: CadCamera): void {
    if (!sceneKey || this._preCompareCameraSnapshots.has(sceneKey)) return;
    this._preCompareCameraSnapshots.set(sceneKey, {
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
    this._assertActive();
    const assessment = this._assessCompareVram([baseSceneKey, targetSceneKey], true);
    this._compareVramAssessment = assessment;
    if (!assessment.canAddSheet) {
      this._emitCompareOverlayState();
      return this.getCompareOverlayState();
    }

    if (this._compareMode === 'none') {
      this._capturePreCompareCamera(this._activeSceneKey, this._camera);
    }

    const autoAlign = options.alignment
      ? options.alignment
      : this.computeAutoSheetAlignment(baseSceneKey, targetSceneKey).alignment;

    this._compareMode = 'diff';
    this._overlayConfig = null;
    this._diffConfig = {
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

    this._syncComparePinnedScenes([baseSceneKey, targetSceneKey]);
    this._syncMultiSceneTileScheduler();
    this.renderNow();
    this.refreshDiffHotspots();
    this._emitCompareOverlayState();
    return this.getCompareOverlayState();
  }

  /** Updates Diff Mode parameters (visibility toggles, curtain slider, palette, or alignment). */
  updateDiffCompare(
    patch: Partial<Omit<DiffCompareConfig, 'baseSceneKey' | 'targetSceneKey'>>,
  ): CompareOverlayState {
    this._assertActive();
    if (this._compareMode !== 'diff' || !this._diffConfig) {
      return this.getCompareOverlayState();
    }
    const alignmentChanged = patch.alignment !== undefined;
    this._diffConfig = {
      ...this._diffConfig,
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
      ...(patch.visibility ? { visibility: { ...this._diffConfig.visibility, ...patch.visibility } } : {}),
      ...(patch.palette ? { palette: { ...this._diffConfig.palette, ...patch.palette } } : {}),
      ...(patch.curtainEnabled !== undefined ? { curtainEnabled: patch.curtainEnabled } : {}),
      ...(patch.curtainX !== undefined
        ? { curtainX: Math.min(1, Math.max(0, patch.curtainX)) }
        : {}),
    };
    if (alignmentChanged) {
      this._syncMultiSceneTileScheduler();
      this.refreshDiffHotspots();
    }
    this.renderNow();
    this._emitCompareOverlayState();
    return this.getCompareOverlayState();
  }

  /** Activates Mode 2 (`Multi-Overlay Mode`, up to 4 sheets) with upfront 4K VRAM guard & pinning. */
  enterMultiOverlay(sheets: readonly OverlaySheetLayerConfig[]): CompareOverlayState {
    this._assertActive();
    return this._applyMultiOverlaySheets(sheets, true);
  }

  /** Updates the active Multi-Overlay sheet stack (up to 4 sheets). */
  updateMultiOverlay(sheets: readonly OverlaySheetLayerConfig[]): CompareOverlayState {
    this._assertActive();
    return this._applyMultiOverlaySheets(sheets, false);
  }

  private _applyMultiOverlaySheets(
    rawSheets: readonly OverlaySheetLayerConfig[],
    isFreshEntry = false,
    exitOnInsufficient = false,
  ): CompareOverlayState {
    const capped = rawSheets.slice(0, MAX_OVERLAY_SHEETS);
    const accepted: OverlaySheetLayerConfig[] = [];
    let latestAssessment: CompareVramBudgetAssessment | null = null;

    for (const sheet of capped) {
      const existingKeys = accepted.map((s) => s.sceneKey);
      const assessment = this._assessCompareVram(existingKeys, false, sheet.sceneKey);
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
      this._compareVramAssessment = latestAssessment;
      this._emitCompareOverlayState();
      return this.getCompareOverlayState();
    }

    if (isFreshEntry) {
      if (this._compareMode === 'none') {
        this._capturePreCompareCamera(this._activeSceneKey, this._camera);
      }
      this._cancelHotspotPoll();
      this._diffHotspots = [];
      this._diffConfig = null;
    }

    this._compareMode = 'overlay';
    this._overlayConfig = { sheets: accepted };
    this._compareVramAssessment =
      latestAssessment ?? this._assessCompareVram(accepted.map((s) => s.sceneKey), false);
    this._syncComparePinnedScenes(accepted.map((s) => s.sceneKey));
    this._syncMultiSceneTileScheduler();
    this.renderNow();
    this._emitCompareOverlayState();
    return this.getCompareOverlayState();
  }

  /** Exits Diff / Multi-Overlay mode, restores pre-compare cameras, unpins scenes, detaches scheduler, and releases FBOs. */
  exitCompareOverlay(
    preservedVramWarning: CompareVramBudgetAssessment | null = null,
  ): CompareOverlayState {
    this._cancelHotspotPoll();
    this._cancelFlyAnimation();
    const prevMode = this._compareMode;
    this._compareMode = 'none';
    this._diffConfig = null;
    this._overlayConfig = null;
    this._diffHotspots = [];
    this._compareVramAssessment = preservedVramWarning;

    // Suspend non-active background streamers BEFORE detaching the shared limiter!
    for (const [key, rec] of this._sceneRecords.entries()) {
      if (key !== this._activeSceneKey) {
        rec._tileStreamer?.suspend();
      }
    }
    this._multiTileScheduler.clear();
    this._syncComparePinnedScenes([]);

    // Restore pre-compare camera snapshots across every snapshotted scene still open (using fresh originF64).
    if (prevMode !== 'none' && this._preCompareCameraSnapshots.size > 0) {
      for (const [key, snap] of this._preCompareCameraSnapshots.entries()) {
        const rec = this._sceneRecords.get(key);
        if (rec) {
          rec._camera.setOrigin(rec._summary.head.originF64);
          rec._camera.centerX = snap.centerX;
          rec._camera.centerY = snap.centerY;
          rec._camera.scale = snap.scale;
        }
      }
      this._options.onCameraChange?.(this._camera.getZoomPercent());
    }
    this._preCompareCameraSnapshots.clear();

    if (!this._disposed) {
      this._renderer.releaseCompareResources();
      this.renderNow();
      this._updateActiveTileStreamer();
      this._emitCompareOverlayState();
    }
    return this.getCompareOverlayState();
  }

  /** Runs full-extent `512×512 -> 64×64` Max-Reduction hotspot scan and polls async PBO readback. */
  refreshDiffHotspots(): DiffHotspot[] {
    if (this._disposed || this._compareMode !== 'diff' || !this._diffConfig) {
      return this._diffHotspots;
    }
    const baseRec = this._sceneRecords.get(this._diffConfig.baseSceneKey);
    const targetRec = this._sceneRecords.get(this._diffConfig.targetSceneKey);
    if (!baseRec || !targetRec) return this._diffHotspots;

    const isProgressive = (rec: ViewerSceneRecord): boolean => {
      if (rec._summary.mode === XCF_MODE_PROGRESSIVE_LOD0) return true;
      const prog = rec._tileStreamer?.getProgress();
      return Boolean(prog && prog.totalTiles > 0);
    };
    const hasIncompleteTiles = (rec: ViewerSceneRecord): boolean => {
      const prog = rec._tileStreamer?.getProgress();
      return Boolean(prog && prog.totalTiles > 0 && prog.mountedTiles < prog.totalTiles);
    };
    const baseProg = isProgressive(baseRec);
    const targetProg = isProgressive(targetRec);
    const anyIncomplete = hasIncompleteTiles(baseRec) || hasIncompleteTiles(targetRec);

    // Mixed Compact + Progressive with incomplete tiles: defer hotspot scan until tiles finish syncing
    // so Compact's full baseSlot isn't falsely diffed against Progressive's LOD0-only baseSlot.
    if (anyIncomplete && !(baseProg && targetProg)) {
      this._cancelHotspotPoll();
      this._diffHotspots = [];
      this._emitCompareOverlayState();
      return this._diffHotspots;
    }

    // Both Progressive with incomplete tiles: render symmetric LOD0 (`baseSlotOnly`) preview.
    const baseSlotOnly = anyIncomplete && baseProg && targetProg;

    const unionExtents = computeUnionExtentsWcs(
      baseRec._extents,
      targetRec._extents,
      this._diffConfig.alignment,
    );
    const started = this._renderer.beginHotspotScan(
      this._diffConfig.baseSceneKey,
      this._diffConfig.targetSceneKey,
      this._diffConfig.alignment,
      unionExtents,
      baseSlotOnly,
    );
    if (!started) return this._diffHotspots;

    const immediate = this._renderer.pollHotspotScanResult();
    if (immediate !== null) {
      this._diffHotspots = immediate;
      this._emitCompareOverlayState();
      return this._diffHotspots;
    }

    this._scheduleHotspotPoll();
    return this._diffHotspots;
  }

  private _scheduleHotspotRefresh(): void {
    if (this._disposed || this._compareMode !== 'diff') return;
    if (typeof requestAnimationFrame !== 'function') {
      this.refreshDiffHotspots();
      return;
    }
    if (this._hotspotRefreshRafId !== null) return;
    this._hotspotRefreshRafId = requestAnimationFrame(() => {
      this._hotspotRefreshRafId = null;
      if (!this._disposed && this._compareMode === 'diff') {
        this.refreshDiffHotspots();
      }
    });
  }

  private _scheduleHotspotPoll(): void {
    this._cancelHotspotPoll();
    if (typeof requestAnimationFrame !== 'function') return;
    const tick = () => {
      this._hotspotPollRafId = null;
      if (this._disposed || this._compareMode !== 'diff') return;
      const result = this._renderer.pollHotspotScanResult();
      if (result !== null) {
        this._diffHotspots = result;
        this._emitCompareOverlayState();
      } else if (this._renderer.isHotspotScanInFlight()) {
        this._hotspotPollRafId = requestAnimationFrame(tick);
      }
    };
    this._hotspotPollRafId = requestAnimationFrame(tick);
  }

  private _cancelHotspotPoll(): void {
    if (this._hotspotPollRafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this._hotspotPollRafId);
      this._hotspotPollRafId = null;
    }
    if (this._hotspotRefreshRafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this._hotspotRefreshRafId);
      this._hotspotRefreshRafId = null;
    }
  }

  /** Flies the camera to the `index`-th detected diff hotspot (`0`-based, wrapping around). */
  async flyToDiffHotspot(index: number, options: FlyToBboxOptions = {}): Promise<void> {
    this._assertActive();
    if (this._diffHotspots.length === 0) return;
    const len = this._diffHotspots.length;
    const safeIdx = ((Math.trunc(index) % len) + len) % len;
    const target = this._diffHotspots[safeIdx]!;
    await this.flyToBbox(target.bboxWcs, { padding: 2.2, ...options });
  }

  fitExtents(): void {
    this._assertActive();
    this._cancelFlyAnimation();
    this.syncCanvasSize();
    this._camera.fitExtents(this._sceneExtents);
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this.renderNow();
    this._updateActiveTileStreamer();
  }

  zoomBy(factor: number): void {
    this._assertActive();
    this._cancelFlyAnimation();
    this._camera.zoomAtScreenPoint(
      factor,
      this._camera.viewportWidth * 0.5,
      this._camera.viewportHeight * 0.5,
    );
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this.renderNow();
    this._updateActiveTileStreamer();
  }

  /**
   * Smoothly transitions the camera to focus on world/WCS bounding box `[minX, minY, maxX, maxY]`
   * (or RTE box when `isRte` is true via `flyToRteBbox`) using cubic ease-out (`< 300ms`).
   */
  flyToBbox(
    bbox: readonly [number, number, number, number],
    options: FlyToBboxOptions = {},
  ): Promise<void> {
    this._assertActive();
    this._cancelFlyAnimation();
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
    const absCos = Math.abs(Math.cos(this._camera.rotationRad));
    const absSin = Math.abs(Math.sin(this._camera.rotationRad));
    const spanX = Math.max(1e-3, absCos * rawSpanX + absSin * rawSpanY);
    const spanY = Math.max(1e-3, absSin * rawSpanX + absCos * rawSpanY);
    const targetScale = Math.min(
      1e7,
      Math.max(1e-7, Math.min(this._camera.viewportWidth / spanX, this._camera.viewportHeight / spanY)),
    );

    const startCx = this._camera.centerX;
    const startCy = this._camera.centerY;
    const startScale = this._camera.scale;

    const applyAt = (t: number) => {
      const eased = 1 - Math.pow(1 - t, 3);
      this._camera.centerX = startCx + (targetCx - startCx) * eased;
      this._camera.centerY = startCy + (targetCy - startCy) * eased;
      // Log-space scale interpolation yields visually uniform zoom velocity.
      this._camera.scale = startScale * Math.pow(targetScale / Math.max(1e-9, startScale), eased);
      this._options.onCameraChange?.(this._camera.getZoomPercent());
      this.renderNow();
    };

    if (durationMs <= 0 || typeof requestAnimationFrame !== 'function') {
      applyAt(1);
      this._updateActiveTileStreamer();
      return Promise.resolve();
    }

    return new Promise<void>((resolve) => {
      this._flyResolve = resolve;
      const startTime = typeof performance !== 'undefined' ? performance.now() : Date.now();
      const finish = () => {
        this._flyRafId = null;
        if (this._flyResolve === resolve) {
          this._flyResolve = null;
        }
        resolve();
      };
      const step = () => {
        if (this._disposed) {
          finish();
          return;
        }
        const now = typeof performance !== 'undefined' ? performance.now() : Date.now();
        const rawT = Math.min(1, (now - startTime) / durationMs);
        applyAt(rawT);
        if (rawT < 1) {
          this._flyRafId = requestAnimationFrame(step);
        } else {
          this._updateActiveTileStreamer();
          finish();
        }
      };
      this._flyRafId = requestAnimationFrame(step);
    });
  }

  /** Convenience helper for `searchText` matches whose `runBboxRte` is in RTE coordinates. */
  flyToRteBbox(
    bboxRte: readonly [number, number, number, number],
    options: FlyToBboxOptions = {},
  ): Promise<void> {
    const ox = this._camera.originX;
    const oy = this._camera.originY;
    return this.flyToBbox(
      [bboxRte[0] + ox, bboxRte[1] + oy, bboxRte[2] + ox, bboxRte[3] + oy],
      options,
    );
  }

  private _cancelFlyAnimation(): void {
    if (this._flyRafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this._flyRafId);
      this._flyRafId = null;
    }
    if (this._flyResolve) {
      const resolve = this._flyResolve;
      this._flyResolve = null;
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
    return this.loadSceneBuffer(this._renderer.getDefaultSceneKey(), buffer, options);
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
    this._assertActive();
    const sceneKey = options.sceneKey ?? this._renderer.getDefaultSceneKey();
    const preserveCamera = options.defaultViewport === false;
    const mySeq = ++this._viewerLoadSeq;
    this._cancelFlyAnimation();

    const guardedOnProgress = options.onProgress
      ? (progress: StandaloneXcfLoadProgress) => {
          if (this._disposed || mySeq !== this._viewerLoadSeq) return;
          options.onProgress!(progress);
        }
      : undefined;

    const resolved = await resolveStandaloneXcfSource(source, {
      ...options,
      ...(guardedOnProgress ? { onProgress: guardedOnProgress } : {}),
    });
    if (this._disposed || mySeq !== this._viewerLoadSeq) {
      if (resolved.kind === 'progressiveArchive') {
        resolved.cancel();
      }
      if (this._disposed) {
        throw new Error('XCadViewer was disposed while loading standalone XCF');
      }
      const existing = this._sceneRecords.get(sceneKey)?._summary ?? this._sceneSummary;
      if (existing) {
        return existing;
      }
      const abortErr = new Error('Standalone XCF load superseded by a newer request');
      abortErr.name = 'AbortError';
      throw abortErr;
    }

    const decodeBytes =
      resolved.kind === 'singleFrame'
        ? resolved.buffer.byteLength
        : resolved.lod0Buffer.byteLength;
    try {
      guardedOnProgress?.({
        phase: 'decode',
        loadedBytes: decodeBytes,
        totalBytes: decodeBytes,
        percent: 90,
      });
    } catch (err) {
      if (resolved.kind === 'progressiveArchive') {
        resolved.cancel();
      }
      throw err;
    }

    if (resolved.kind === 'singleFrame') {
      return this._loadSceneBufferInternal(sceneKey, resolved.buffer, {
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
      const summary = await this._loadSceneBufferInternal(sceneKey, resolved.lod0Buffer, {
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
  async waitForBackgroundHydration(sceneKey = this._activeSceneKey): Promise<void> {
    const record = this._sceneRecords.get(sceneKey);
    if (record?._backgroundHydrationPromise) {
      await record._backgroundHydrationPromise;
    }
  }

  /**
   * Awaits completion of pending inline (`RAS0`) and companion (`IMG0`) raster texture uploads
   * for `sceneKey` before capturing offscreen thumbnails or snapshots.
   * Rejects with `AbortError` if `signal` aborts or the scene/viewer closes before readiness.
   */
  async waitForSceneRasters(
    sceneKey = this._activeSceneKey,
    signal?: AbortSignal,
  ): Promise<void> {
    this._assertActive();
    const makeAbortErr = () => {
      const err = new Error('Aborted while waiting for scene rasters');
      err.name = 'AbortError';
      return err;
    };
    if (signal?.aborted) {
      throw makeAbortErr();
    }
    const record = this._sceneRecords.get(sceneKey);
    if (!record) return;
    const pending = record._rasterLoadPromise;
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
      this._disposed ||
      this._sceneRecords.get(sceneKey) !== record ||
      record._rasterAbort?.signal.aborted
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
    return this._loadSceneBufferInternal(sceneKey, buffer, options);
  }

  private async _loadSceneBufferInternal(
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
    this._assertActive();
    const backgroundRefresh = Boolean(options.backgroundRefresh);
    const activate = options.activate ?? true;
    const deferBackground = Boolean(options.deferBackground);
    const seqBefore = this._viewerLoadSeq;
    const mySeq =
      options.reservedLoadSeq !== undefined
        ? options.reservedLoadSeq
        : !backgroundRefresh && activate
          ? ++this._viewerLoadSeq
          : seqBefore;
    if (options.reservedLoadSeq === undefined && !backgroundRefresh && activate) {
      this._cancelFlyAnimation();
    }

    const expectedPrevRecord = backgroundRefresh ? this._sceneRecords.get(sceneKey) : undefined;
    const xcfChecksumHex = readXcfHeaderChecksumHex(buffer);

    const [indexed] = await Promise.all([
      this._workerBridge.mountScene(
        sceneKey,
        buffer,
        deferBackground ? { deferBackground: true } : undefined,
      ),
      ensureCoreInitialized(),
    ]);
    if (this._disposed) {
      options.streamCleanup?.();
      throw new Error('XCadViewer was disposed while loading XCF payload');
    }
    if (options.reservedLoadSeq !== undefined && options.reservedLoadSeq !== this._viewerLoadSeq) {
      options.streamCleanup?.();
      const existing = this._sceneRecords.get(sceneKey)?._summary ?? this._sceneSummary;
      if (existing) {
        return existing;
      }
      const abortErr = new Error('Standalone XCF load superseded by a newer request');
      abortErr.name = 'AbortError';
      throw abortErr;
    }

    const prevRecord = this._sceneRecords.get(sceneKey);
    if (backgroundRefresh && prevRecord !== expectedPrevRecord) {
      return prevRecord?._summary ?? this._sceneSummary!;
    }

    const shouldActivate = backgroundRefresh
      ? this._activeSceneKey === sceneKey && this._viewerLoadSeq === seqBefore
      : activate && mySeq === this._viewerLoadSeq;

    if (shouldActivate && this._activeSceneKey !== sceneKey) {
      this._sceneRecords.get(this._activeSceneKey)?._tileStreamer?.suspend();
    }

    const preserveOverrides = Boolean((options.preserveCamera || backgroundRefresh) && prevRecord);
    const prevLayerOverrideMap = preserveOverrides
      ? new Map(prevRecord!._layers.map((l) => [l.layerId, l.runtimeVisible]))
      : null;
    const prevLayerBitsetSnapshot = preserveOverrides
      ? (this._renderer.getLayerVisibleBitset(sceneKey) ?? prevRecord!._layerVisibleBitset).slice()
      : null;

    if (prevRecord) {
      this._clearRecordUpgradeTimer(prevRecord);
      this._disposeRecordSnap(prevRecord, true);
      prevRecord._tileStreamer?.dispose();
      prevRecord._rasterAbort?.abort();
      prevRecord._streamCleanup?.();
      prevRecord._streamCleanup = null;
    }

    this._renderer.uploadScene(indexed, sceneKey, shouldActivate);
    if (options.rasterBindings) {
      this._renderer.updateRasterBindings(options.rasterBindings, sceneKey);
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
      this._renderer.setLayerVisibleBitset(prevLayerBitsetSnapshot, sceneKey);
    } else {
      const rendererMask = this._renderer.getLayerVisibleBitset(sceneKey);
      if (rendererMask) {
        layerVisibleBitset.set(rendererMask);
      }
    }

    const extents = computeNormalizedSceneExtents(indexed);

    const cam =
      options.preserveCamera && prevRecord ? prevRecord._camera : new CadCamera();
    cam.setOrigin(indexed.head.originF64);
    cam.setRotationRad(this._viewRotationRad);
    const rect = this._canvas.getBoundingClientRect();
    const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
    cam.setViewport(
      Math.max(1, Math.round(rect.width || this._canvas.clientWidth || this._canvas.width || 640)),
      Math.max(1, Math.round(rect.height || this._canvas.clientHeight || this._canvas.height || 480)),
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
      if (shouldActivate || this._resourcePool.isSceneResident(sceneKey)) {
        snapScene = new WasmSnapScene();
        if (vpt0Bytes.byteLength > 0 || vpc0Bytes.byteLength > 0) {
          snapScene.set_viewports(vpt0Bytes, vpc0Bytes);
        }
        snapScene.mount_slot(0, new Uint8Array(indexed.snapPackBuffer));
      }
    }

    const activeClient = options.client ?? this._client;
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
      _sceneKey: sceneKey,
      _docId: options.docId ?? null,
      _revId: options.revId ?? prevRecord?._revId ?? null,
      _layoutId: options.layoutId ?? null,
      _client: activeClient,
      _summary: summary,
      _layers: layers,
      _extents: extents,
      _camera: cam,
      _tileStreamer: null,
      _rasterAbort: null,
      _inFlightImageHashes: new Set(),
      _snapScene: snapScene,
      _snapPacks: snapPacks,
      _ent0Table: ent0Table,
      _vpt0Bytes: vpt0Bytes,
      _vpc0Bytes: vpc0Bytes,
      _driftReloadAttempted: false,
      _encoderUpgradeTimer: null,
      _encoderVersion: options.encoderVersion ?? indexed.head.encoderVersion ?? null,
      _etag: options.etag ?? xcfChecksumHex,
      _layoutGeneration: options.layoutGeneration ?? null,
      _xcfChecksumHex: xcfChecksumHex,
      _layerVisibleBitset: layerVisibleBitset,
      _backgroundHydrationPromise: null,
      _rasterLoadPromise: null,
      _ensureSearchIndex: null,
      _streamCleanup: options.streamCleanup ?? null,
      _inlineRasters: retainedInlineRasters,
    };

    if (options.fetchSearchIndex) {
      const fetchSearch = options.fetchSearchIndex;
      let searchLoadPromise: Promise<void> | null = null;
      record._ensureSearchIndex = () => {
        if (this._workerBridge.hasSearchIndex(sceneKey)) {
          return Promise.resolve();
        }
        if (!searchLoadPromise) {
          searchLoadPromise = (async () => {
            const ac = new AbortController();
            try {
              const searchBuf = await fetchSearch(ac.signal);
              if (this._disposed || this._sceneRecords.get(sceneKey) !== record) return;
              await this._workerBridge.mountSearchIndex(sceneKey, searchBuf);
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
        workerBridge: this._workerBridge,
        onTileReady: (tileId, indexedTile) => {
          if (this._disposed) return;
          this._renderer.mountTile(tileId, indexedTile, sceneKey);
          if (indexedTile.snapPackBuffer && indexedTile.snapPackBuffer.byteLength > 0) {
            record._snapPacks.set(tileId + 1, indexedTile.snapPackBuffer);
            record._snapScene?.mount_slot(tileId + 1, new Uint8Array(indexedTile.snapPackBuffer));
          }
          record._ent0Table.mountFromIndexed(tileId + 1, indexedTile);
          if (indexedTile.inlineRasters && indexedTile.inlineRasters.length > 0) {
            void this._decodeInlineRastersForRecord(record, indexedTile.inlineRasters);
          }
          if (this._activeSceneKey === sceneKey || this._isSceneParticipatingInCompare(sceneKey)) {
            this.scheduleRender();
          }
        },
        onTileError: (_tileId, err) => {
          if (
            this._disposed ||
            record._driftReloadAttempted ||
            !isDriftTileError(err) ||
            !record._docId ||
            !record._layoutId ||
            !activeClient
          ) {
            return;
          }
          record._driftReloadAttempted = true;
          record._tileStreamer?.suspend();
          void this._reloadSceneForDrift(record, activeClient);
        },
        onProgress: (progress) => {
          if (this._disposed) return;
          if (this._compareMode !== 'none') {
            this._multiTileScheduler.notifyStreamerProgress();
          }
          if (this._activeSceneKey === sceneKey) {
            this._options.onTileProgress?.(progress);
          }
        },
      });
    }

    record._tileStreamer = tileStreamer;
    this._sceneRecords.set(sceneKey, record);

    if (shouldActivate) {
      if (this._compareMode !== 'none') {
        this._capturePreCompareCamera(sceneKey, cam);
      }
      this._activeSceneKey = sceneKey;
      this._camera = cam;
      this._layers = layers;
      this._sceneExtents = extents;
      this._sceneSummary = summary;
      this.syncCanvasSize();
      this._options.onCameraChange?.(this._camera.getZoomPercent());
      this._options.onSceneLoaded?.(summary);
      this.renderNow();
      this._updateActiveTileStreamer();
    }

    // Phase-B non-blocking background hydration:
    // 1. Decode inline RAS0 bitmaps (0 HTTP requests!)
    // 2. Build deferred WasmSnapPackBuilder + compile inline SRH0/CHR0 search index in Worker
    // 3. Eagerly index in-memory ProgressiveArchive SearchIndex in background
    const inlineRasters = record._inlineRasters;
    const inlineHashes = new Set(inlineRasters.map((r) => r.assetHashHex));
    let inlineRasterPromise: Promise<void> | null = null;
    if (inlineRasters.length > 0) {
      inlineRasterPromise = Promise.resolve().then(async () => {
        if (this._disposed || this._sceneRecords.get(sceneKey) !== record) return;
        await this._decodeInlineRastersForRecord(record, inlineRasters);
      });
      void inlineRasterPromise.catch(() => {});
    }
    const needsBgHydration =
      deferBackground || inlineRasterPromise !== null || Boolean(options.eagerIndexSearch && record._ensureSearchIndex);

    if (needsBgHydration) {
      const hydrationPromise = Promise.resolve().then(async () => {
        if (this._disposed || this._sceneRecords.get(sceneKey) !== record) return;
        const tasks: Promise<void>[] = [];

        if (inlineRasterPromise) {
          tasks.push(inlineRasterPromise);
        }

        if (deferBackground) {
          tasks.push(
            (async () => {
              let bg;
              try {
                bg = await this._workerBridge.hydrateSceneBackground(sceneKey);
              } catch (err) {
                if (this._disposed || this._sceneRecords.get(sceneKey) !== record) return;
                throw err;
              }
              if (this._disposed || this._sceneRecords.get(sceneKey) !== record) return;
              if (bg.snapPackBuffer && bg.snapPackBuffer.byteLength > 0) {
                const hadSnapScene = record._snapScene !== null;
                record._snapPacks.set(0, bg.snapPackBuffer);
                if (
                  this._activeSceneKey === sceneKey ||
                  this._resourcePool.isSceneResident(sceneKey)
                ) {
                  const snap = this._ensureRecordSnapScene(record);
                  if (hadSnapScene) {
                    snap?.mount_slot(0, new Uint8Array(bg.snapPackBuffer));
                  }
                }
              }
            })(),
          );
        }

        if (options.eagerIndexSearch && record._ensureSearchIndex) {
          tasks.push(
            record._ensureSearchIndex().catch(() => {
              // On-demand searchText() will retry if background pre-indexing failed.
            }),
          );
        }

        await Promise.all(tasks);
        if (!this._disposed && this._sceneRecords.get(sceneKey) === record) {
          options.onBackgroundHydrated?.();
        }
      });
      // Prevent UnhandledPromiseRejection if viewer is disposed or caller never awaits waitForBackgroundHydration().
      void hydrationPromise.catch(() => {});
      record._backgroundHydrationPromise = hydrationPromise;
    }

    const residentForRasters = this._renderer.getOrCreateScene(sceneKey);
    const hasUnembeddedImages = indexed.images.some((img) => {
      const effHash = resolveEffectiveImageHash(img, residentForRasters.rasterBindings);
      return Boolean(effHash) && !inlineHashes.has(effHash);
    });
    let externalRasterPromise: Promise<void> | null = null;
    if (hasUnembeddedImages && activeClient && record._docId) {
      externalRasterPromise = this._loadMissingRasterTexturesForRecord(record, activeClient);
      void externalRasterPromise.catch(() => {});
    }
    if (inlineRasterPromise || externalRasterPromise) {
      const combinedRasters = Promise.all([
        inlineRasterPromise ?? Promise.resolve(),
        externalRasterPromise ?? Promise.resolve(),
      ]).then(() => {});
      void combinedRasters.catch(() => {});
      record._rasterLoadPromise = combinedRasters;
    }

    if (
      indexed.mode === XCF_MODE_COMPACT &&
      options.encoderVersion !== undefined &&
      options.encoderVersion < 2 &&
      record._docId &&
      record._layoutId &&
      activeClient
    ) {
      this._scheduleCompactEncoderUpgradePoll(record, activeClient, 0);
    }

    return summary;
  }

  private async _reloadSceneForDrift(
    record: ViewerSceneRecord,
    client: XCadClient,
  ): Promise<void> {
    if (this._disposed || !record._docId || !record._layoutId) return;
    try {
      const detail = await client.getDrawing(record._docId, record._revId ?? undefined);
      if (this._disposed || this._sceneRecords.get(record._sceneKey) !== record) return;
      const layout = detail.layouts.find((l) => l.layoutId === record._layoutId);
      if (!layout) return;

      // Bound drift reloads: only reload when etag, layoutGeneration, or encoderVersion advanced.
      const prevEtag = record._etag ?? record._xcfChecksumHex;
      const etagChanged =
        Boolean(layout.etag) && (prevEtag === null || layout.etag !== prevEtag);
      const genChanged =
        layout.layoutGeneration !== undefined &&
        (record._layoutGeneration === null || layout.layoutGeneration !== record._layoutGeneration);
      const encChanged =
        layout.encoderVersion !== undefined &&
        (record._encoderVersion === null || layout.encoderVersion !== record._encoderVersion);
      if (!etagChanged && !genChanged && !encChanged) {
        return;
      }

      const freshBuf = await client.fetchLayoutXcf(layout.xcfUrl);
      if (this._disposed || this._sceneRecords.get(record._sceneKey) !== record) return;
      const freshChecksum = readXcfHeaderChecksumHex(freshBuf);
      if (
        freshChecksum !== null &&
        record._xcfChecksumHex !== null &&
        freshChecksum === record._xcfChecksumHex &&
        !genChanged &&
        !encChanged
      ) {
        return;
      }

      await this.loadSceneBuffer(record._sceneKey, freshBuf, {
        docId: record._docId,
        ...(record._revId ? { revId: record._revId } : {}),
        layoutId: record._layoutId,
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
      if (!this._disposed) {
        if (this._compareMode !== 'none') {
          this._syncMultiSceneTileScheduler();
        }
        this._options.onLayoutMetadataRefreshed?.(detail, layout);
      }
    } catch {
      // Transient reload failures leave the current LOD0 frame intact.
    } finally {
      // If no metadata drift triggered a scene replacement, resume streaming so a single tile error cannot pause the streamer permanently.
      if (!this._disposed && this._sceneRecords.get(record._sceneKey) === record) {
        if (this._compareMode !== 'none') {
          this._updateActiveTileStreamer();
        } else if (this._activeSceneKey === record._sceneKey) {
          record._tileStreamer?.updateViewport(record._camera);
        }
      }
    }
  }

  private _scheduleCompactEncoderUpgradePoll(
    record: ViewerSceneRecord,
    client: XCadClient,
    attemptIdx: number,
  ): void {
    if (
      this._disposed ||
      attemptIdx >= COMPACT_UPGRADE_POLL_BACKOFF_MS.length ||
      !record._docId ||
      !record._layoutId
    ) {
      return;
    }
    const delayMs = COMPACT_UPGRADE_POLL_BACKOFF_MS[attemptIdx]!;
    record._encoderUpgradeTimer = setTimeout(() => {
      record._encoderUpgradeTimer = null;
      if (this._disposed || this._sceneRecords.get(record._sceneKey) !== record) return;
      void (async () => {
        try {
          const detail = await client.getDrawing(record._docId!, record._revId ?? undefined);
          if (this._disposed || this._sceneRecords.get(record._sceneKey) !== record) return;
          const layout = detail.layouts.find((l) => l.layoutId === record._layoutId);
          if (!layout) return;
          if ((layout.encoderVersion ?? 1) >= 2) {
            const freshBuf = await client.fetchLayoutXcf(layout.xcfUrl);
            if (this._disposed || this._sceneRecords.get(record._sceneKey) !== record) return;
            await this.loadSceneBuffer(record._sceneKey, freshBuf, {
              docId: record._docId!,
              ...(record._revId ? { revId: record._revId } : {}),
              layoutId: record._layoutId!,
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
            if (!this._disposed) {
              if (this._compareMode !== 'none') {
                this._syncMultiSceneTileScheduler();
              }
              this._options.onLayoutMetadataRefreshed?.(detail, layout);
            }
          } else {
            this._scheduleCompactEncoderUpgradePoll(record, client, attemptIdx + 1);
          }
        } catch {
          this._scheduleCompactEncoderUpgradePoll(record, client, attemptIdx + 1);
        }
      })();
    }, delayMs);
  }

  /**
   * Switches active tab/layout in `< 16 ms` when hot-resident on GPU (zero VBO re-upload),
   * or restores automatically in `< 150 ms` if background LRU-evicted.
   */
  switchScene(sceneKey: string): ViewerSceneSummary | null {
    this._assertActive();
    this._viewerLoadSeq += 1;
    this._cancelFlyAnimation();
    const record = this._sceneRecords.get(sceneKey);
    if (!record) return null;

    if (this._activeSceneKey !== sceneKey && !this._isSceneParticipatingInCompare(this._activeSceneKey)) {
      this._sceneRecords.get(this._activeSceneKey)?._tileStreamer?.suspend();
    }

    if (this._compareMode !== 'none') {
      this._capturePreCompareCamera(sceneKey, record._camera);
    }

    if (record._snapScene === null && record._snapPacks.size > 0) {
      this._ensureRecordSnapScene(record);
    }

    this._renderer.setActiveScene(sceneKey);
    this._activeSceneKey = sceneKey;
    record._camera.setRotationRad(this._viewRotationRad);
    this._camera = record._camera;
    this._layers = record._layers;
    this._sceneExtents = record._extents;
    this._sceneSummary = record._summary;
    this.syncCanvasSize();
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this._options.onSceneLoaded?.(record._summary);
    this.renderNow();
    this._updateActiveTileStreamer();

    if (record._inlineRasters.length > 0) {
      void this._decodeInlineRastersForRecord(record, record._inlineRasters);
    }
    const activeClient = record._client ?? this._client;
    if (record._summary.images && record._summary.images.length > 0 && activeClient && record._docId) {
      void this._loadMissingRasterTexturesForRecord(record, activeClient);
    }
    return record._summary;
  }

  /** Closes a tab/layout scene, freeing GPU VBOs/textures, aborting tile fetches, and evicting worker cache. */
  closeScene(sceneKey: string): void {
    if (this._isSceneParticipatingInCompare(sceneKey)) {
      if (this._compareMode === 'overlay' && this._overlayConfig) {
        const removedIdx = this._overlayConfig.sheets.findIndex((s) => s.sceneKey === sceneKey);
        const remaining = this._overlayConfig.sheets.filter((s) => s.sceneKey !== sceneKey);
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
          this._applyMultiOverlaySheets(rebased, false, true);
        } else {
          this.exitCompareOverlay();
        }
      } else {
        this.exitCompareOverlay();
      }
    }
    const record = this._sceneRecords.get(sceneKey);
    if (record) {
      this._clearRecordUpgradeTimer(record);
      this._disposeRecordSnap(record, true);
      record._tileStreamer?.dispose();
      record._rasterAbort?.abort();
      record._streamCleanup?.();
      record._streamCleanup = null;
      record._inlineRasters = [];
      this._sceneRecords.delete(sceneKey);
    }
    this._renderer.removeScene(sceneKey);
    this._workerBridge.evictScene(sceneKey);
    this._measurementStore.disposeSession(sceneKey);

    if (this._activeSceneKey === sceneKey && !this._disposed) {
      this._viewerLoadSeq += 1;
      this._cancelFlyAnimation();
      const emptyKey = this._renderer.getDefaultSceneKey();
      this._activeSceneKey = emptyKey;
      this._camera = new CadCamera();
      this._camera.setRotationRad(this._viewRotationRad);
      this._layers = [];
      this._sceneSummary = null;
      this._sceneExtents = [-100, -100, 100, 100];
      this.syncCanvasSize();
      this._renderer.setActiveScene(emptyKey);
      this.renderNow();
    }
  }

  /** Hot-updates `rasterBindings` (after Stage-2 companion image upload) and loads newly bound textures immediately! */
  async updateRasterBindings(
    newBindings: Readonly<Record<string, string>>,
    sceneKey = this._activeSceneKey,
    clientOverride?: XCadClient,
  ): Promise<void> {
    this._assertActive();
    this._renderer.updateRasterBindings(newBindings, sceneKey);
    const record = this._sceneRecords.get(sceneKey);
    const activeClient = clientOverride ?? record?._client ?? this._client;
    if (record && activeClient && record._docId) {
      await this._loadMissingRasterTexturesForRecord(record, activeClient);
    }
    if (this._activeSceneKey === sceneKey) {
      this.renderNow();
    }
  }

  private async _decodeInlineRastersForRecord(
    record: ViewerSceneRecord,
    rasters: readonly XcfInlineRasterSlice[],
  ): Promise<void> {
    if (this._disposed || rasters.length === 0) return;
    const resident = this._renderer.getOrCreateScene(record._sceneKey);
    const ac = record._rasterAbort ?? new AbortController();
    record._rasterAbort = ac;

    let uploadedAny = false;
    for (const slice of rasters) {
      if (this._disposed || ac.signal.aborted || this._sceneRecords.get(record._sceneKey) !== record) {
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
            this._disposed ||
            ac.signal.aborted ||
            this._sceneRecords.get(record._sceneKey) !== record
          ) {
            return;
          }
          this._renderer.uploadImageTexture(slice.assetHashHex, decoded.source, record._sceneKey);
          uploadedAny = true;
        } finally {
          decoded.close();
        }
      } catch {
        // Ignore individual corrupt raster slices without breaking scene rendering.
      }
    }

    if (uploadedAny && !this._disposed) {
      const participating = this._isSceneParticipatingInCompare(record._sceneKey);
      if (this._activeSceneKey === record._sceneKey || participating) {
        this.scheduleRender();
        if (this._compareMode === 'diff' && participating) {
          this._scheduleHotspotRefresh();
        }
      }
    }
  }

  private async _loadMissingRasterTexturesForRecord(
    record: ViewerSceneRecord,
    client: XCadClient,
  ): Promise<void> {
    if (!record._docId || this._disposed) return;
    const resident = this._renderer.getOrCreateScene(record._sceneKey);
    const hashesToLoad: string[] = [];
    const seen = new Set<string>();
    for (const img of resident.images) {
      const effHash = resolveEffectiveImageHash(img, resident.rasterBindings);
      if (
        effHash &&
        !seen.has(effHash) &&
        !resident.imageTextures.has(effHash) &&
        !record._inFlightImageHashes.has(effHash)
      ) {
        seen.add(effHash);
        hashesToLoad.push(effHash);
      }
    }
    if (hashesToLoad.length === 0) return;

    const ac =
      record._rasterAbort && !record._rasterAbort.signal.aborted
        ? record._rasterAbort
        : new AbortController();
    record._rasterAbort = ac;

    const MAX_IMAGE_CONCURRENCY = 4;
    let nextIdx = 0;
    const worker = async () => {
      while (!this._disposed && !ac.signal.aborted) {
        const idx = nextIdx++;
        if (idx >= hashesToLoad.length) break;
        const hashHex = hashesToLoad[idx]!;
        if (resident.imageTextures.has(hashHex) || record._inFlightImageHashes.has(hashHex)) {
          continue;
        }
        record._inFlightImageHashes.add(hashHex);
        try {
          const blob = await client.fetchRasterImageBlob(record._docId!, hashHex, ac.signal);
          if (this._disposed || ac.signal.aborted) return;
          if (typeof createImageBitmap === 'function') {
            const bitmap = await createImageBitmap(blob, {
              imageOrientation: 'flipY',
              premultiplyAlpha: 'none',
            });
            if (this._disposed || ac.signal.aborted) {
              bitmap.close();
              return;
            }
            this._renderer.uploadImageTexture(hashHex, bitmap, record._sceneKey);
            bitmap.close();
            const participating = this._isSceneParticipatingInCompare(record._sceneKey);
            if (this._activeSceneKey === record._sceneKey || participating) {
              this.scheduleRender();
              if (this._compareMode === 'diff' && participating) {
                this._scheduleHotspotRefresh();
              }
            }
          }
        } catch {
          // Transient raster load failures remain retryable on next switch/rebind.
        } finally {
          record._inFlightImageHashes.delete(hashHex);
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
    this._assertActive();
    let buffer: ArrayBuffer;
    if (typeof searchUrlOrBuffer === 'string') {
      if (!this._client) {
        throw new Error('XCadClient is required to fetch search.xcf by URL');
      }
      buffer = await this._client.fetchSearchXcf(searchUrlOrBuffer, signal);
    } else {
      buffer = searchUrlOrBuffer;
    }
    return this._workerBridge.mountSearchIndex(sceneKey, buffer);
  }

  /** Executes 1:1 Unicode scalar case-folded full-text search in the shared Worker. */
  async searchText(
    query: string,
    options: TextSearchOptions = {},
    sceneKey = this._activeSceneKey,
  ): Promise<TextSearchMatch[]> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    if (record?._ensureSearchIndex && !this._workerBridge.hasSearchIndex(sceneKey)) {
      await record._ensureSearchIndex();
    }
    return this._workerBridge.searchText(sceneKey, query, options);
  }

  getTileProgress(sceneKey = this._activeSceneKey): TileStreamProgress | null {
    return this._sceneRecords.get(sceneKey)?._tileStreamer?.getProgress() ?? null;
  }

  /** Renders a thumbnail (`ImageBitmap`/`ImageData`) using the single shared `SharedGpuContext.fboThumb`. */
  async renderThumbnailToBitmap(
    width: number,
    height: number,
    sceneKey = this._activeSceneKey,
  ): Promise<ThumbnailBitmapResult> {
    this._assertActive();
    const record = this._sceneRecords.get(sceneKey);
    return this._renderer.renderThumbnailToBitmap(sceneKey, width, height, record?._extents);
  }

  /** Converts double-precision Layout-World WCS `(x, y)` to CSS screen pixels (`S-02`). */
  wcsToScreen(x: number, y: number): { x: number; y: number } {
    const [sx, sy] = this._camera.worldToScreen(x, y);
    return { x: sx, y: sy };
  }

  /** Converts CSS screen pixels `(x, y)` to double-precision Layout-World WCS coordinates (`S-02`). */
  screenToWcs(x: number, y: number): { x: number; y: number } {
    return this._camera.screenToWorld(x, y);
  }

  /** Returns the current zoom percentage relative to the fitted view (`100` = fit extents). */
  getZoomPercent(): number {
    return this._camera.getZoomPercent();
  }

  /** Sets the viewer zoom percentage relative to the fitted view (`S-02`). */
  setZoomPercent(percent: number): void {
    this._assertActive();
    if (!Number.isFinite(percent) || percent <= 0) return;
    this._cancelFlyAnimation();
    this._camera.scale = Math.max(1e-7, this._camera.fitScale * (percent / 100));
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this.renderNow();
    this._updateActiveTileStreamer();
  }

  /** Restores camera center & scale cleanly, firing `onCameraChange`, redrawing, and refreshing `TileStreamer`. */
  setCameraView(centerX: number, centerY: number, scale: number): void {
    this._assertActive();
    if (!Number.isFinite(centerX) || !Number.isFinite(centerY) || !Number.isFinite(scale) || scale <= 0) {
      return;
    }
    this._cancelFlyAnimation();
    this._camera.centerX = centerX;
    this._camera.centerY = centerY;
    this._camera.scale = Math.min(1e7, Math.max(1e-7, scale));
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this.renderNow();
    this._updateActiveTileStreamer();
  }

  /**
   * Locks or unlocks server-enforced watermarking (`XCAD_WATERMARK_FORCE` / Bearer claim).
   * When locked `true`, neither `setWatermark({ enabled: false })` nor `captureViewport({ includeWatermark: false })`
   * can disable or bypass watermarking (`B-17`).
   */
  setWatermarkEnforced(enforced: boolean): WatermarkConfig {
    this._assertActive();
    this._watermarkEnforcedLock = Boolean(enforced);
    this._watermarkConfig = resolveEffectiveWatermarkConfig(
      { ...this._watermarkConfig, enforced: this._watermarkEnforcedLock },
      this._watermarkEnforcedLock,
    );
    const snapshot = this.getWatermark();
    for (const cb of this._watermarkListeners) {
      cb(snapshot);
    }
    return snapshot;
  }

  /** Returns whether dynamic watermarking is server/token-enforced and non-bypassable. */
  isWatermarkEnforced(): boolean {
    return this._watermarkEnforcedLock;
  }

  /** Updates dynamic diagonal watermark parameters (honoring `watermarkEnforced` lock). */
  setWatermark(patch: Partial<WatermarkConfig>): WatermarkConfig {
    this._assertActive();
    const { enforced: _ignoredClientEnforced, ...safePatch } = patch;
    this._watermarkConfig = resolveEffectiveWatermarkConfig(
      { ...this._watermarkConfig, ...safePatch, enforced: this._watermarkEnforcedLock },
      this._watermarkEnforcedLock,
    );
    const snapshot = this.getWatermark();
    for (const cb of this._watermarkListeners) {
      cb(snapshot);
    }
    return snapshot;
  }

  /** Returns the effective normalized `B-17` watermark configuration. */
  getWatermark(): WatermarkConfig {
    return {
      ...resolveEffectiveWatermarkConfig(this._watermarkConfig, this._watermarkEnforcedLock),
    };
  }

  /** Subscribes to watermark configuration updates. */
  onWatermarkChange(cb: (config: WatermarkConfig) => void): () => void {
    this._watermarkListeners.add(cb);
    return () => this._watermarkListeners.delete(cb);
  }

  /**
   * Strips client-supplied attribution/lock fields from caller watermark overrides whenever
   * `this.watermarkEnforcedLock` is active, preventing identity spoofing or bypass (`B-17`).
   */
  private _sanitizeWatermarkOverride(override: Partial<WatermarkConfig> | undefined): Partial<WatermarkConfig> {
    if (!override) return {};
    if (this._watermarkEnforcedLock) {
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
      Math.round(overlayCanvas.clientWidth || this._camera.viewportWidth || overlayCanvas.width || 1),
    );
    const cssH = Math.max(
      1,
      Math.round(overlayCanvas.clientHeight || this._camera.viewportHeight || overlayCanvas.height || 1),
    );
    const dpr = Math.max(1, this._camera.dpr || 1);
    const pxW = Math.max(1, Math.round(cssW * dpr));
    const pxH = Math.max(1, Math.round(cssH * dpr));
    if (overlayCanvas.width !== pxW) overlayCanvas.width = pxW;
    if (overlayCanvas.height !== pxH) overlayCanvas.height = pxH;

    const ctx2d = overlayCanvas.getContext('2d');
    if (!ctx2d) {
      return {
        rendered: false,
        effectiveEnabled: this._watermarkEnforcedLock || this._watermarkConfig.enabled,
        enforced: this._watermarkEnforcedLock,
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
      const safeOverride = this._sanitizeWatermarkOverride(override);
      return renderWatermarkGrid(
        ctx2d,
        cssW,
        cssH,
        {
          ...this._watermarkConfig,
          theme: this.getTheme(),
          ...safeOverride,
          enforced: this._watermarkEnforcedLock,
        },
        this._watermarkEnforcedLock,
      );
    } finally {
      ctx2d.restore();
    }
  }

  private _computeCaptureExtentsWcs(): [number, number, number, number] {
    const activeRecord = this._sceneRecords.get(this._activeSceneKey);
    const fallback: [number, number, number, number] = [
      ...(activeRecord?._extents ?? this._sceneExtents),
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

    if (this._compareMode === 'diff' && this._diffConfig) {
      const baseRec = this._sceneRecords.get(this._diffConfig.baseSceneKey);
      const targetRec = this._sceneRecords.get(this._diffConfig.targetSceneKey);
      let acc: [number, number, number, number] | null = null;
      if (baseRec) acc = expandAlignedExtents(acc, baseRec._extents, null);
      if (targetRec) acc = expandAlignedExtents(acc, targetRec._extents, this._diffConfig.alignment);
      if (acc) return acc;
    } else if (this._compareMode === 'overlay' && this._overlayConfig && this._overlayConfig.sheets.length > 0) {
      let acc: [number, number, number, number] | null = null;
      for (let i = 0; i < this._overlayConfig.sheets.length; i += 1) {
        const sheet = this._overlayConfig.sheets[i]!;
        if (!sheet.visible || sheet.opacity <= 0.001) continue;
        const rec = this._sceneRecords.get(sheet.sceneKey);
        if (!rec) continue;
        acc = expandAlignedExtents(acc, rec._extents, i === 0 ? null : sheet.alignment);
      }
      if (acc) return acc;
    }

    return fallback;
  }

  private _mapBboxWcsInverse(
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
    this._assertActive();
    const startSceneKey = this._activeSceneKey;
    const startCompareMode = this._compareMode;
    const startDiffCfg = this._diffConfig;
    const startOverlayCfg = this._overlayConfig;
    const logicalViewportWidth = this._camera.viewportWidth;

    const scope = options.scope ?? 'current';
    const plotStyle = options.plotStyle ?? 'color';
    const paperThemeOverride: 'light' | undefined =
      options.paperThemeOverride ?? (plotStyle === 'monochrome' ? 'light' : undefined);

    const maxCapDim = Math.min(4096, this._sharedContext.getMaxRenderbufferSize());
    const baseW = Math.max(1, Math.round(logicalViewportWidth || this._canvas.width || 1280));
    const baseH = Math.max(1, Math.round(this._camera.viewportHeight || this._canvas.height || 720));
    let targetAspect = baseW / baseH;

    const extentsWcs = scope === 'extents' ? this._computeCaptureExtentsWcs() : null;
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
      reqW = Math.max(baseW, Math.round(this._canvas.width || baseW));
      reqH = Math.max(1, Math.round(reqW / targetAspect));
    }

    const activeRecord = this._sceneRecords.get(startSceneKey);
    const capCam = new CadCamera();
    capCam.originX = this._camera.originX;
    capCam.originY = this._camera.originY;
    capCam.centerX = this._camera.centerX;
    capCam.centerY = this._camera.centerY;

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
      const scaleY = clamped.height / Math.max(1, this._camera.viewportHeight);
      capCam.scale = this._camera.scale * Math.min(scaleX, scaleY);
      capCam.fitScale = this._camera.fitScale * Math.min(scaleX, scaleY);
      capCam.rotationRad = this._camera.rotationRad;
      captureBboxWcs = capCam.getVisibleWorldBbox();
    }

    // Ensure progressive detail tiles intersecting the capture camera are mounted before readback.
    // For aligned/transformed secondary compare sheets, inverse-map captureBboxWcs into each sheet's native WCS.
    try {
      if (startCompareMode !== 'none') {
        this._multiTileScheduler.updateCamera(capCam);
        const waitTargets: Array<{ sceneKey: string; bbox: readonly [number, number, number, number] }> = [];
        if (startCompareMode === 'diff' && startDiffCfg) {
          waitTargets.push({ sceneKey: startDiffCfg.baseSceneKey, bbox: captureBboxWcs });
          waitTargets.push({
            sceneKey: startDiffCfg.targetSceneKey,
            bbox: this._mapBboxWcsInverse(captureBboxWcs, startDiffCfg.alignment),
          });
        } else if (startCompareMode === 'overlay' && startOverlayCfg) {
          for (let i = 0; i < startOverlayCfg.sheets.length; i += 1) {
            const sheet = startOverlayCfg.sheets[i]!;
            if (!sheet.visible || sheet.opacity <= 0.001) continue;
            waitTargets.push({
              sceneKey: sheet.sceneKey,
              bbox: i === 0 ? captureBboxWcs : this._mapBboxWcsInverse(captureBboxWcs, sheet.alignment),
            });
          }
        }
        await Promise.all(
          waitTargets.map((t) => this.waitForRegionTilesReady(t.bbox, 1500, t.sceneKey)),
        );
      } else {
        activeRecord?._tileStreamer?.updateViewport(capCam);
        await this.waitForRegionTilesReady(captureBboxWcs, 1500, startSceneKey);
      }
    } finally {
      if (!this._disposed) {
        this._updateActiveTileStreamer();
      }
    }

    if (
      this._disposed ||
      this._activeSceneKey !== startSceneKey ||
      this._compareMode !== startCompareMode ||
      this._diffConfig !== startDiffCfg ||
      this._overlayConfig !== startOverlayCfg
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

    const rgba = this._renderer.captureToRgba(capCam, clamped.width, clamped.height, {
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
      const safeWmOverride = this._sanitizeWatermarkOverride(options.watermark);
      const composed = composeCapturedImage(ctx2d, rgba, {
        includeMarkups: options.includeMarkups !== false,
        includeMeasurements: options.includeMeasurements !== false,
        includeWatermark:
          this._watermarkEnforcedLock ||
          Boolean(options.includeWatermark ?? this._watermarkConfig.enabled),
        watermarkEnforced: this._watermarkEnforcedLock,
        watermarkConfig: {
          ...this._watermarkConfig,
          ...safeWmOverride,
          enforced: this._watermarkEnforcedLock,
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
      this._watermarkEnforcedLock,
    );
  }

  private _updateActiveTileStreamer(): void {
    if (this._compareMode !== 'none') {
      this._multiTileScheduler.updateCamera(this._camera);
      return;
    }
    const record = this._sceneRecords.get(this._activeSceneKey);
    record?._tileStreamer?.updateViewport(this._camera);
  }

  syncCanvasSize(): boolean {
    const rawDpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
    const rect = this._canvas.getBoundingClientRect();
    const cssW = Math.max(1, Math.round(rect.width || this._canvas.clientWidth || this._canvas.width || 640));
    const cssH = Math.max(1, Math.round(rect.height || this._canvas.clientHeight || this._canvas.height || 480));

    // Bound framebuffer DPR so native and compare mainFBO allocations never exceed resourcePool budget (e.g. 4K@2x + 4x MSAA).
    const msaaMult = Math.max(1, this._sharedContext.getMaxSamples());
    const bytesPerPx = 4 * (msaaMult * 2 + 1);
    const maxFboBytes = Math.max(16 * 1024 * 1024, this._resourcePool.getBudgetBytes());
    const maxDprForBudget = Math.sqrt(maxFboBytes / Math.max(1, cssW * cssH * bytesPerPx));
    const dpr = Math.max(0.25, Math.min(rawDpr, maxDprForBudget));

    const pxW = Math.max(1, Math.round(cssW * dpr));
    const pxH = Math.max(1, Math.round(cssH * dpr));

    const changed =
      this._canvas.width !== pxW ||
      this._canvas.height !== pxH ||
      this._camera.viewportWidth !== cssW ||
      this._camera.viewportHeight !== cssH ||
      this._camera.dpr !== dpr;

    if (this._canvas.width !== pxW) this._canvas.width = pxW;
    if (this._canvas.height !== pxH) this._canvas.height = pxH;
    this._camera.setViewport(cssW, cssH, dpr);

    if (changed && this._compareMode !== 'none') {
      const prevDpr = this._compareVramAssessment?.compareDprScale ?? null;
      const prevWarn = this._compareVramAssessment?.warning ?? null;
      if (this._compareMode === 'diff' && this._diffConfig) {
        this._compareVramAssessment = this._assessCompareVram(
          [this._diffConfig.baseSceneKey, this._diffConfig.targetSceneKey],
          true,
        );
      } else if (this._compareMode === 'overlay' && this._overlayConfig) {
        this._compareVramAssessment = this._assessCompareVram(
          this._overlayConfig.sheets.map((s) => s.sceneKey),
          false,
        );
      }
      if (this._compareVramAssessment && !this._compareVramAssessment.canAddSheet) {
        this.exitCompareOverlay(this._compareVramAssessment);
      } else if (
        this._compareVramAssessment &&
        (this._compareVramAssessment.compareDprScale !== prevDpr ||
          this._compareVramAssessment.warning !== prevWarn)
      ) {
        this._emitCompareOverlayState();
      }
    }
    return changed;
  }

  scheduleRender(): void {
    if (this._disposed || this._rafId !== null) return;
    if (typeof requestAnimationFrame === 'function') {
      this._rafId = requestAnimationFrame(() => {
        this._rafId = null;
        this.renderNow();
      });
    } else {
      this.renderNow();
    }
  }

  renderNow(): void {
    if (this._disposed) return;
    const dprScale = this._compareVramAssessment?.compareDprScale;
    if (this._compareMode === 'diff' && this._diffConfig) {
      this._renderer.renderDiffCompare(
        this._camera,
        this._canvas.width,
        this._canvas.height,
        this._diffConfig,
        dprScale,
      );
      return;
    }
    if (this._compareMode === 'overlay' && this._overlayConfig) {
      this._renderer.renderMultiOverlay(
        this._camera,
        this._canvas.width,
        this._canvas.height,
        this._overlayConfig,
        dprScale,
      );
      return;
    }
    this._renderer.render(this._camera, this._canvas.width, this._canvas.height);
  }

  private _getLocalPointer(ev: MouseEvent | PointerEvent): [number, number] {
    const rect = this._canvas.getBoundingClientRect();
    return [ev.clientX - rect.left, ev.clientY - rect.top];
  }

  private _handlePointerDown(ev: PointerEvent): void {
    if (this._disposed) return;
    if (ev.button !== 0 && ev.button !== 1) return;
    const requestedMode = ev.button === 1 ? 'pan' : this._tool;
    if (requestedMode === 'pan' && !this._panEnabled) return;
    if (requestedMode === 'zoom-window' && !this._zoomEnabled) return;
    this._cancelFlyAnimation();
    const [x, y] = this._getLocalPointer(ev);
    this._dragging = true;
    this._dragMode = requestedMode;
    this._activePointerId = ev.pointerId;
    this._dragStartX = x;
    this._dragStartY = y;
    this._lastPointerX = x;
    this._lastPointerY = y;
    try {
      this._canvas.setPointerCapture(ev.pointerId);
    } catch {
      // Ignore synthetic events without active pointer capture.
    }
  }

  private _handlePointerMove(ev: PointerEvent): void {
    if (this._disposed) return;
    const [x, y] = this._getLocalPointer(ev);

    if (!this._dragging) {
      this._options.onPointerMove?.(this._camera.screenToWorld(x, y));
      return;
    }

    if (this._dragMode === 'zoom-window') {
      this._options.onPointerMove?.(this._camera.screenToWorld(x, y));
      const rect: ScreenRect = {
        x: Math.min(this._dragStartX, x),
        y: Math.min(this._dragStartY, y),
        width: Math.abs(x - this._dragStartX),
        height: Math.abs(y - this._dragStartY),
      };
      this._options.onWindowZoomChange?.(rect);
      return;
    }

    const dx = (x - this._lastPointerX) * this._panSpeed;
    const dy = (y - this._lastPointerY) * this._panSpeed;
    this._lastPointerX = x;
    this._lastPointerY = y;
    this._camera.panByScreenDelta(dx, dy);
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this._options.onPointerMove?.(this._camera.screenToWorld(x, y));
    this.scheduleRender();
    this._updateActiveTileStreamer();
  }

  private _releaseActivePointer(): void {
    if (this._activePointerId !== null) {
      try {
        this._canvas.releasePointerCapture(this._activePointerId);
      } catch {
        // Ignore if not captured.
      }
      this._activePointerId = null;
    }
  }

  private _handlePointerCancel(): void {
    if (this._disposed || !this._dragging) return;
    const mode = this._dragMode;
    this._dragging = false;
    this._dragMode = null;
    this._releaseActivePointer();
    if (mode === 'zoom-window') {
      this._options.onWindowZoomChange?.(null);
    }
  }

  private _handlePointerUp(ev: PointerEvent): void {
    if (this._disposed || !this._dragging) return;
    const [x, y] = this._getLocalPointer(ev);
    const mode = this._dragMode;
    this._dragging = false;
    this._dragMode = null;
    this._releaseActivePointer();

    if (mode === 'zoom-window') {
      this._tool = 'pan';
      this._options.onToolChange?.('pan');
      this._options.onWindowZoomChange?.(null);
      if (this._zoomEnabled && Math.abs(x - this._dragStartX) >= 6 && Math.abs(y - this._dragStartY) >= 6) {
        this._camera.zoomToScreenWindow(this._dragStartX, this._dragStartY, x, y);
        this._options.onCameraChange?.(this._camera.getZoomPercent());
        this.renderNow();
        this._updateActiveTileStreamer();
      }
    }
  }

  private _handleWheel(ev: WheelEvent): void {
    if (this._disposed) return;
    if (!this._zoomEnabled) return;
    ev.preventDefault();
    this._cancelFlyAnimation();
    const [x, y] = this._getLocalPointer(ev);
    const step = Math.pow(1.15, this._zoomSpeed);
    const factor = ev.deltaY < 0 ? step : 1 / step;
    this._camera.zoomAtScreenPoint(factor, x, y);
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this._options.onPointerMove?.(this._camera.screenToWorld(x, y));
    this.scheduleRender();
    this._updateActiveTileStreamer();
  }

  /** Returns the underlying WebGL2 canvas element (used by non-blocking problem snapshot cropping). */
  getCanvasElement(): HTMLCanvasElement {
    return this._canvas;
  }

  /**
   * Non-blockingly waits up to `maxWaitMs` (default `300ms`) when the active `ProgressiveLod0`
   * scene has visible tiles intersecting `bboxWcs` expanded by `35%` currently mounting.
   * Returns `true` if all intersecting tiles are ready, or `false` if the time budget elapsed.
   */
  async waitForRegionTilesReady(
    bboxWcs: readonly [number, number, number, number],
    maxWaitMs = 300,
    sceneKey = this._activeSceneKey,
  ): Promise<boolean> {
    if (this._disposed) return false;
    const record = this._sceneRecords.get(sceneKey);
    if (
      !record ||
      record._summary.mode !== XCF_MODE_PROGRESSIVE_LOD0 ||
      !record._tileStreamer
    ) {
      return true;
    }

    const spanX = Math.max(1e-6, Math.abs(bboxWcs[2] - bboxWcs[0]));
    const spanY = Math.max(1e-6, Math.abs(bboxWcs[3] - bboxWcs[1]));
    const padX = spanX * 0.35;
    const padY = spanY * 0.35;
    const ox = record._summary.head.originF64[0];
    const oy = record._summary.head.originF64[1];
    const expandedRte: [number, number, number, number] = [
      Math.min(bboxWcs[0], bboxWcs[2]) - padX - ox,
      Math.min(bboxWcs[1], bboxWcs[3]) - padY - oy,
      Math.max(bboxWcs[0], bboxWcs[2]) + padX - ox,
      Math.max(bboxWcs[1], bboxWcs[3]) + padY - oy,
    ];

    if (!record._tileStreamer.hasPendingOrInFlightTilesIntersectingRte(expandedRte)) {
      return true;
    }

    const deadline = Date.now() + Math.max(0, maxWaitMs);
    while (!this._disposed && Date.now() < deadline) {
      const current = this._sceneRecords.get(sceneKey);
      if (
        !current?._tileStreamer ||
        !current._tileStreamer.hasPendingOrInFlightTilesIntersectingRte(expandedRte)
      ) {
        return true;
      }
      const stepMs = Math.min(24, Math.max(4, deadline - Date.now()));
      await new Promise((resolve) => setTimeout(resolve, stepMs));
    }

    const finalRecord = this._sceneRecords.get(sceneKey);
    return !finalRecord?._tileStreamer?.hasPendingOrInFlightTilesIntersectingRte(expandedRte);
  }

  /** Releases all WebGL2 handles, DOM listeners, ResizeObserver, rAF, TileStreamers, and owned Worker/Context. */
  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;

    this._cancelHotspotPoll();
    this._syncComparePinnedScenes([]);
    this._multiTileScheduler.dispose();
    this._compareMode = 'none';
    this._diffConfig = null;
    this._overlayConfig = null;
    this._diffHotspots = [];
    this._compareVramAssessment = null;

    this._cancelFlyAnimation();
    if (this._rafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this._rafId);
      this._rafId = null;
    }

    this._resizeObserver?.disconnect();
    this._resizeObserver = null;

    this._unsubscribeContextLost?.();
    this._unsubscribeContextLost = null;
    this._unsubscribeContextRestored?.();
    this._unsubscribeContextRestored = null;
    this._unsubscribePoolEvicted?.();
    this._unsubscribePoolEvicted = null;

    this._canvas.removeEventListener('pointerdown', this._onPointerDownBound);
    this._canvas.removeEventListener('pointermove', this._onPointerMoveBound);
    this._canvas.removeEventListener('pointerup', this._onPointerUpBound);
    this._canvas.removeEventListener('pointercancel', this._onPointerCancelBound);
    this._canvas.removeEventListener('wheel', this._onWheelBound);
    this._canvas.removeEventListener('dblclick', this._onDblClickBound);

    for (const record of this._sceneRecords.values()) {
      this._clearRecordUpgradeTimer(record);
      this._disposeRecordSnap(record, true);
      record._tileStreamer?.dispose();
      record._rasterAbort?.abort();
      record._streamCleanup?.();
      record._streamCleanup = null;
      record._inlineRasters = [];
    }
    this._sceneRecords.clear();
    this._watermarkListeners.clear();

    this._renderer.setOnGlyphAtlasInvalidated(null);
    this._renderer.dispose();
    if (this._ownsResourcePool) {
      this._resourcePool.dispose();
    }
    if (this._ownsSharedContext) {
      this._sharedContext.dispose();
    }
    if (this._ownsWorkerBridge) {
      this._workerBridge.dispose();
    }
    void this._gl;
    void makeSceneKey;
  }

  /** Registers a dynamic WebFont CSS family for a canonical CAD font family and requests a redraw. */
  registerWebFontFamily(canonicalName: string, cssFamily: string): void {
    if (this._disposed) return;
    this._renderer.registerWebFontFamily(canonicalName, cssFamily);
    this.scheduleRender();
  }

  /** Sets 2D view rotation angle in radians (CCW in CAD world space) and redraws immediately. */
  setViewRotationRad(rad: number): void {
    if (this._disposed) return;
    const next = Number.isFinite(rad) ? rad : 0;
    this._viewRotationRad = next;
    this._camera.setRotationRad(next);
    for (const record of this._sceneRecords.values()) {
      record._camera.setRotationRad(next);
    }
    this._options.onCameraChange?.(this._camera.getZoomPercent());
    this.scheduleRender();
    this._updateActiveTileStreamer();
  }

  /** Returns current 2D view rotation angle in radians. */
  getViewRotationRad(): number {
    return this._viewRotationRad;
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}
