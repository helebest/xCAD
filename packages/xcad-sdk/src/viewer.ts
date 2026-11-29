import { XcfWorkerBridge, type XcfIndexedPayload } from 'xcad-wasm-worker';
import { CadCamera } from './camera.js';
import { XCadWebGL2Renderer } from './renderer.js';
import type {
  BackgroundTheme,
  ScreenRect,
  ViewerLayerState,
  ViewerSceneSummary,
  ViewerTool,
  XCadViewerOptions,
} from './types.js';

/**
 * Framework-free interactive 2D CAD WebGL2 viewer combining:
 * - `XcfWorkerBridge` (zero-copy `ArrayBuffer` transfer & streaming WASM indexing)
 * - `CadCamera` (`Float64` pan, cursor-centered zoom, fit extents, window zoom)
 * - `XCadWebGL2Renderer` (`DEPTH24_STENCIL8` 2-pass pipeline, 8 KiB Layer UBO, `2048²` GlyphAtlas)
 */
export class XCadViewer {
  private readonly canvas: HTMLCanvasElement;
  private readonly gl: WebGL2RenderingContext;
  private readonly renderer: XCadWebGL2Renderer;
  private readonly camera: CadCamera;
  private readonly workerBridge: XcfWorkerBridge;
  private readonly options: XCadViewerOptions;

  private disposed = false;
  private tool: ViewerTool = 'pan';
  private layers: ViewerLayerState[] = [];
  private sceneSummary: ViewerSceneSummary | null = null;
  private sceneExtents: [number, number, number, number] = [-100, -100, 100, 100];

  private dragging = false;
  private dragMode: ViewerTool | null = null;
  private dragStartX = 0;
  private dragStartY = 0;
  private lastPointerX = 0;
  private lastPointerY = 0;
  private activePointerId: number | null = null;
  private rafId: number | null = null;
  private resizeObserver: ResizeObserver | null = null;

  private readonly onPointerDownBound: (ev: PointerEvent) => void;
  private readonly onPointerMoveBound: (ev: PointerEvent) => void;
  private readonly onPointerUpBound: (ev: PointerEvent) => void;
  private readonly onPointerCancelBound: (ev: PointerEvent) => void;
  private readonly onWheelBound: (ev: WheelEvent) => void;
  private readonly onDblClickBound: () => void;

  constructor(canvas: HTMLCanvasElement, options: XCadViewerOptions = {}) {
    this.canvas = canvas;
    this.options = options;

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

    this.gl = gl;
    this.camera = new CadCamera();
    this.renderer = new XCadWebGL2Renderer(gl, options);
    this.workerBridge = new XcfWorkerBridge({
      ...(options.disableWorker !== undefined ? { disableWorker: options.disableWorker } : {}),
    });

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
        }
      });
      this.resizeObserver.observe(canvas);
    }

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

  getCanvas(): HTMLCanvasElement {
    return this.canvas;
  }

  getCamera(): CadCamera {
    return this.camera;
  }

  getRenderer(): XCadWebGL2Renderer {
    return this.renderer;
  }

  getAllocatedResourceCount(): number {
    return this.renderer.getAllocatedResourceCount();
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
    this.syncCanvasSize();
    this.camera.fitExtents(this.sceneExtents);
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.renderNow();
  }

  zoomBy(factor: number): void {
    this.assertActive();
    this.camera.zoomAtScreenPoint(
      factor,
      this.camera.viewportWidth * 0.5,
      this.camera.viewportHeight * 0.5,
    );
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.renderNow();
  }

  /**
   * Validates, indexes (in Worker when available), uploads, fits, and renders an XCF v1 binary frame.
   */
  async loadXcfBuffer(buffer: ArrayBuffer): Promise<ViewerSceneSummary> {
    this.assertActive();
    const indexed: XcfIndexedPayload = await this.workerBridge.indexXcfBuffer(buffer);
    if (this.disposed) {
      throw new Error('XCadViewer was disposed while loading XCF payload');
    }

    this.renderer.uploadScene(indexed);
    this.layers = indexed.layers.map((lyr) => ({
      ...lyr,
      runtimeVisible: lyr.visible && !lyr.frozen,
    }));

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
      this.sceneExtents = [minX, minY, maxX, maxY];
    } else {
      this.sceneExtents = [-100, -100, 100, 100];
    }

    this.syncCanvasSize();
    this.camera.setOrigin(indexed.head.originF64);
    this.camera.fitExtents(this.sceneExtents);

    this.sceneSummary = {
      head: indexed.head,
      layouts: indexed.layouts,
      layers: this.layers,
      viewports: indexed.viewports,
      counts: indexed.counts,
    };

    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onSceneLoaded?.(this.sceneSummary);
    this.renderNow();
    return this.sceneSummary;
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
    // Left button (0) or middle button (1) pans / window-zooms; right button (2) opens context menu.
    if (ev.button !== 0 && ev.button !== 1) return;
    const [x, y] = this.getLocalPointer(ev);
    this.dragging = true;
    // Middle-button drag ALWAYS pans even while zoom-window tool is armed.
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
    // Emit updated world coordinates AFTER applying camera pan.
    this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
    this.scheduleRender();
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
      }
    }
  }

  private handleWheel(ev: WheelEvent): void {
    if (this.disposed) return;
    ev.preventDefault();
    const [x, y] = this.getLocalPointer(ev);
    const factor = ev.deltaY < 0 ? 1.15 : 1 / 1.15;
    this.camera.zoomAtScreenPoint(factor, x, y);
    this.options.onCameraChange?.(this.camera.getZoomPercent());
    this.options.onPointerMove?.(this.camera.screenToWorld(x, y));
    this.scheduleRender();
  }

  /** Releases all WebGL2 handles, DOM listeners, ResizeObserver, rAF, and Worker. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;

    if (this.rafId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }

    this.resizeObserver?.disconnect();
    this.resizeObserver = null;

    this.canvas.removeEventListener('pointerdown', this.onPointerDownBound);
    this.canvas.removeEventListener('pointermove', this.onPointerMoveBound);
    this.canvas.removeEventListener('pointerup', this.onPointerUpBound);
    this.canvas.removeEventListener('pointercancel', this.onPointerCancelBound);
    this.canvas.removeEventListener('wheel', this.onWheelBound);
    this.canvas.removeEventListener('dblclick', this.onDblClickBound);

    this.renderer.setOnGlyphAtlasInvalidated(null);
    this.renderer.dispose();
    this.workerBridge.dispose();
    // Touch gl reference cleanly so TS strict mode does not warn on unused private field.
    void this.gl;
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}
