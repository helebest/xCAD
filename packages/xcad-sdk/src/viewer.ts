import {
  SharedXcfWorkerBridge,
  XCF_MODE_PROGRESSIVE_LOD0,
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
import type {
  BackgroundTheme,
  FlyToBboxOptions,
  ScreenRect,
  ThumbnailBitmapResult,
  TileStreamProgress,
  ViewerLayerState,
  ViewerSceneSummary,
  ViewerTool,
  XCadViewerOptions,
} from './types.js';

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
  /** Keep existing camera if reloading the same scene key (default `false`). */
  preserveCamera?: boolean;
  /** Whether to activate and paint this scene in the foreground (default `true`). */
  activate?: boolean;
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

  setLayerVisibility(layerId: number, visible: boolean): void {
    this.assertActive();
    this.renderer.setLayerVisibility(layerId, visible);
    for (const lyr of this.layers) {
      if (lyr.layerId === layerId) {
        lyr.runtimeVisible = visible;
      }
    }
    this.renderNow();
  }

  setAllLayersVisibility(visible: boolean): void {
    this.assertActive();
    this.renderer.setAllLayersVisibility(visible);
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
    const activate = options.activate ?? true;
    const mySeq = activate ? ++this.viewerLoadSeq : this.viewerLoadSeq;
    if (activate) {
      this.cancelFlyAnimation();
    }

    const indexed: XcfIndexedPayload = await this.workerBridge.mountScene(sceneKey, buffer);
    if (this.disposed) {
      throw new Error('XCadViewer was disposed while loading XCF payload');
    }

    const shouldActivate = activate && mySeq === this.viewerLoadSeq;

    if (shouldActivate && this.activeSceneKey !== sceneKey) {
      this.sceneRecords.get(this.activeSceneKey)?.tileStreamer?.suspend();
    }

    const prevRecord = this.sceneRecords.get(sceneKey);
    prevRecord?.tileStreamer?.dispose();
    prevRecord?.rasterAbort?.abort();

    this.renderer.uploadScene(indexed, sceneKey, shouldActivate);
    if (options.rasterBindings) {
      this.renderer.updateRasterBindings(options.rasterBindings, sceneKey);
    }

    const layers: ViewerLayerState[] = indexed.layers.map((lyr) => ({
      ...lyr,
      runtimeVisible: lyr.visible && !lyr.frozen,
    }));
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

    // Configure TileStreamer if ProgressiveLod0 with tiles and a client is available.
    const activeClient = options.client ?? this.client;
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
          if (this.activeSceneKey === sceneKey) {
            this.scheduleRender();
          }
        },
        onProgress: (progress) => {
          if (!this.disposed && this.activeSceneKey === sceneKey) {
            this.options.onTileProgress?.(progress);
          }
        },
      });
    }

    const record: ViewerSceneRecord = {
      sceneKey,
      docId: options.docId ?? null,
      layoutId: options.layoutId ?? null,
      client: activeClient,
      summary,
      layers,
      extents,
      camera: cam,
      tileStreamer,
      rasterAbort: null,
      inFlightImageHashes: new Set(),
    };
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

    return summary;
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

    this.canvas.removeEventListener('pointerdown', this.onPointerDownBound);
    this.canvas.removeEventListener('pointermove', this.onPointerMoveBound);
    this.canvas.removeEventListener('pointerup', this.onPointerUpBound);
    this.canvas.removeEventListener('pointercancel', this.onPointerCancelBound);
    this.canvas.removeEventListener('wheel', this.onWheelBound);
    this.canvas.removeEventListener('dblclick', this.onDblClickBound);

    for (const record of this.sceneRecords.values()) {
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
