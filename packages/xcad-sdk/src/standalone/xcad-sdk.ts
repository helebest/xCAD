import {
  getCachedWasmModule,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfLayoutMeta,
} from 'xcad-wasm-worker';
import type { ViewerSceneSummary } from '../types.js';
import { XCadViewer } from '../viewer.js';
import { XCadAnnotationsEngine } from './annotations-engine.js';
import { XCadSdkHud } from './hud.js';
import { getSdkStrings } from './i18n.js';
import { ensureSdkStylesInjected } from './styles.js';
import { XCadSdkTips } from './tips.js';
import type {
  XCadAnnotationsController,
  XCadBackgroundMode,
  XCadLayerInfo,
  XCadLayoutInfo,
  XCadMeasureResultEvent,
  XCadMeasureToolKind,
  XCadMeasuresController,
  XCadRenderOptions,
  XCadRenderSource,
  XCadSdkEventListener,
  XCadSdkEventMap,
  XCadSdkEventName,
  XCadSdkOptions,
  XCadTipsApi,
} from './types.js';

export const STANDALONE_SDK_VERSION = '0.1.0';

function resolveContainerElement(options: XCadSdkOptions): HTMLElement {
  if (options.container && typeof options.container !== 'string') {
    return options.container;
  }
  const idOrSelector =
    typeof options.container === 'string' ? options.container : options.wrapId;
  if (!idOrSelector) {
    throw new Error('XCadSDK requires `container` or `wrapId`');
  }
  const cleanId = idOrSelector.startsWith('#') ? idOrSelector.slice(1) : idOrSelector;
  const el =
    document.getElementById(cleanId) ??
    (typeof document.querySelector === 'function' ? document.querySelector<HTMLElement>(idOrSelector) : null);
  if (!el) {
    throw new Error(`XCadSDK container not found: "${idOrSelector}"`);
  }
  return el;
}

function buildLayoutInfoList(summary: ViewerSceneSummary): {
  layouts: XCadLayoutInfo[];
  activeLayout: XCadLayoutInfo;
} {
  const encoderVersion = summary.head.encoderVersion;
  const rawLayouts: XcfLayoutMeta[] = summary.layouts ?? [];

  if (rawLayouts.length === 0) {
    const isModel = summary.head.layoutKind === 0;
    const fallback: XCadLayoutInfo = {
      id: 0,
      handle: '0',
      globalName: isModel ? '*Model_Space' : '*Paper_Space',
      nickName: isModel ? 'Model' : 'Layout1',
      isModel,
      isActive: true,
      ...(encoderVersion !== undefined ? { encoderVersion } : {}),
    };
    return { layouts: [fallback], activeLayout: fallback };
  }

  let activeIdx = rawLayouts.findIndex((l) => l.isActive === true);
  if (activeIdx < 0) {
    const expectPaper = summary.head.layoutKind !== 0;
    activeIdx = rawLayouts.findIndex((l) => l.isPaper === expectPaper);
  }
  if (activeIdx < 0) {
    activeIdx = 0;
  }

  let paperCounter = 0;
  const layouts: XCadLayoutInfo[] = rawLayouts.map((l, idx) => {
    let fallbackGlobal: string;
    if (!l.isPaper) {
      fallbackGlobal = '*Model_Space';
    } else {
      fallbackGlobal = paperCounter === 0 ? '*Paper_Space' : `*Paper_Space${paperCounter - 1}`;
      paperCounter += 1;
    }
    const isActive = idx === activeIdx;
    return {
      id: l.layoutId,
      handle: l.handleHex ?? '0',
      globalName: l.globalName && l.globalName.length > 0 ? l.globalName : fallbackGlobal,
      nickName: l.name,
      isModel: !l.isPaper,
      isActive,
      ...(encoderVersion !== undefined ? { encoderVersion } : {}),
    };
  });

  return { layouts, activeLayout: layouts[activeIdx]! };
}

/**
 * Stateless, zero-framework, single-file embeddable 2D CAD SDK (`XCadSDK`).
 *
 * - Runs completely offline when `apiHost` is `""` (default): `0` external HTTP requests, `0` 404s.
 * - Supports both `destroy() -> new XCadSDK()` (reclaiming WebGL2 context via `WEBGL_lose_context`
 *   and reusing the module-level `WebAssembly.Module` cache in `< 15 ms`) and same-instance hot
 *   `render(nextBuffer)` layout switching.
 */
export class XCadSDK {
  readonly version = STANDALONE_SDK_VERSION;
  readonly allowAnnotationModify: boolean;
  readonly Tips: XCadTipsApi;
  readonly measures: XCadMeasuresController;
  readonly annotations: XCadAnnotationsController;

  private readonly options: XCadSdkOptions;
  private readonly containerEl: HTMLElement;
  private readonly stageEl: HTMLDivElement;
  private readonly canvasEl: HTMLCanvasElement;
  private readonly overlayEl: HTMLCanvasElement;
  private readonly viewer: XCadViewer;
  private readonly hud: XCadSdkHud;
  private readonly tipsImpl: XCadSdkTips;
  private readonly annotationsEngine: XCadAnnotationsEngine;
  private readonly listeners = new Map<XCadSdkEventName, Set<XCadSdkEventListener<XCadSdkEventName>>>();

  private accessToken: string | null = null;
  private currentFileId: string | null = null;
  private bgMode: XCadBackgroundMode = 'dark';
  private annotationsVisible = true;
  private currentLayoutInfo: XCadLayoutInfo | null = null;
  private currentLayouts: XCadLayoutInfo[] = [];
  private measureAccuracy = 2;
  private measureProportion = 1;
  private activeMeasureTool: XCadMeasureToolKind | null = null;
  private measurePoints: Array<{ x: number; y: number }> = [];
  private measureOverlayShapes: Array<{
    points: Array<{ x: number; y: number }>;
    label: string;
    closed?: boolean;
  }> = [];
  private bookmarkSeq = 0;
  private stageResizeObserver: ResizeObserver | null = null;
  private disposed = false;

  private readonly onCanvasClickBound: (ev: MouseEvent) => void;
  private readonly onCanvasDblClickBound: (ev: MouseEvent) => void;

  constructor(options: XCadSdkOptions) {
    this.options = { ...options };
    this.allowAnnotationModify = Boolean(options.allowAnnotationModify);
    this.containerEl = resolveContainerElement(options);

    const doc = this.containerEl.ownerDocument ?? document;
    const strings = getSdkStrings(options.language);

    this.stageEl = doc.createElement('div');
    this.stageEl.className = 'xcad-sdk-stage';
    this.stageEl.setAttribute('data-xcad-sdk-version', this.version);

    this.canvasEl = doc.createElement('canvas');
    this.canvasEl.className = 'xcad-sdk-canvas';

    this.overlayEl = doc.createElement('canvas');
    this.overlayEl.className = 'xcad-sdk-overlay';

    this.stageEl.appendChild(this.canvasEl);
    this.stageEl.appendChild(this.overlayEl);
    this.containerEl.appendChild(this.stageEl);

    ensureSdkStylesInjected(this.stageEl);

    this.tipsImpl = new XCadSdkTips(this.stageEl, strings.loading);
    this.Tips = this.tipsImpl;

    this.measures = {
      get accuracy(): number {
        return sdkRef.measureAccuracy;
      },
      set accuracy(v: number) {
        if (Number.isFinite(v)) {
          sdkRef.measureAccuracy = Math.max(0, Math.min(6, Math.round(v)));
        }
      },
      get proportion(): number {
        return sdkRef.measureProportion;
      },
      setProportion: (value: number): number => {
        if (Number.isFinite(value) && value > 0) {
          this.measureProportion = value;
        }
        return this.measureProportion;
      },
    };
    const sdkRef = this;

    this.viewer = new XCadViewer(this.canvasEl, {
      loseContextOnDispose: true,
      preserveDrawingBuffer: true,
      ...(options.disableWorker !== undefined ? { disableWorker: options.disableWorker } : {}),
      onCameraChange: (zoomPercent) => {
        if (this.disposed) return;
        this.annotationsEngine?.onCameraChanged();
        this.redrawMeasureOverlay();
        this.emit('zoom', { zoom: zoomPercent });
      },
    });

    this.annotationsEngine = new XCadAnnotationsEngine({
      stageEl: this.stageEl,
      canvasEl: this.canvasEl,
      overlayEl: this.overlayEl,
      viewer: this.viewer,
      strings,
      allowAnnotationModify: this.allowAnnotationModify,
      getActiveLayout: () => this.currentLayoutInfo,
      getActiveFileId: () => this.currentFileId,
      onEmitChange: (ev) => this.emit('annotationChange', ev),
      onRedraw: () => this.redrawMeasureOverlay(),
      onShowToast: (msg) => this.tipsImpl.showToast(msg),
      onActiveToolChange: (kind) => {
        if (kind !== null && this.activeMeasureTool !== null) {
          this.activeMeasureTool = null;
          this.measurePoints = [];
        }
        this.hud?.syncAnnotationTool(kind);
      },
    });
    this.annotations = this.annotationsEngine;

    this.hud = new XCadSdkHud(this.stageEl, {
      strings,
      toolbarHideItems: options.toolbarHideItems ?? {},
      isHideMarks: Boolean(options.isHideMarks),
      isHideToolbar: Boolean(options.isHideToolbar),
      getProportion: () => this.measureProportion,
      callbacks: {
        onFit: () => {
          if (!this.disposed) this.viewer.fitExtents();
        },
        onToggleWindowZoom: () => {
          if (this.disposed) return false;
          const next = this.viewer.getTool() === 'zoom-window' ? 'pan' : 'zoom-window';
          this.viewer.setTool(next);
          return next === 'zoom-window';
        },
        onToggleFullscreen: () => {
          this.toggleFullscreen();
        },
        onCycleBackground: () => {
          return this.cycleBackgroundMode();
        },
        onSelectMeasureTool: (tool) => {
          this.activeMeasureTool = tool;
          this.measurePoints = [];
          this.redrawMeasureOverlay();
        },
        onApplyProportion: (val) => {
          return this.measures.setProportion(val);
        },
        onClearMeasures: () => {
          this.measurePoints = [];
          this.measureOverlayShapes = [];
          this.redrawMeasureOverlay();
        },
        onToggleAnnotationsVisible: () => {
          this.annotationsVisible = !this.annotationsVisible;
          this.annotationsEngine.setVisible(this.annotationsVisible);
          return this.annotationsVisible;
        },
        onSelectAnnotationTool: (kind) => {
          this.annotationsEngine.setActiveTool(kind);
        },
        onSelectAnnotationColor: (color) => {
          this.annotationsEngine.setColor(color);
        },
        onSelectAnnotationLineWidth: (px) => {
          this.annotationsEngine.setLineWidth(px);
        },
        onScreenshot: () => {
          void this.exportScreenshotPng(strings.savedScreenshot);
        },
        onPrint: () => {
          void this.printViewport();
        },
        onSearchText: (query) => this.searchText(query),
        onFlyToSearchMatch: (match) => {
          if (!this.disposed) {
            void this.viewer.flyToRteBbox(match.runBboxRte, { durationMs: 160, padding: 2.0 });
          }
        },
        onAddBookmark: () => {
          this.bookmarkSeq += 1;
          const cam = this.viewer.getCamera();
          return {
            name: `#${this.bookmarkSeq} (${Math.round(this.viewer.getZoomPercent())}%)`,
            centerX: cam.centerX,
            centerY: cam.centerY,
            scale: cam.scale,
          };
        },
        onJumpBookmark: (bm) => {
          if (this.disposed) return;
          this.viewer.setCameraView(bm.centerX, bm.centerY, bm.scale);
        },
        onToggleLayer: (layerId, visible) => {
          if (this.disposed) return;
          this.viewer.setLayerVisibility(layerId, visible);
          const found = this.layers.find((l) => l.id === layerId);
          this.emit('switchLayer', {
            layerId,
            ...(found ? { name: found.name } : {}),
            status: visible,
          });
          this.hud.setSceneData(this.layers, this.currentLayouts);
        },
        onToggleAllLayers: (visible) => {
          if (this.disposed) return;
          this.viewer.setAllLayersVisibility(visible);
          this.emit('switchLayer', { all: true, status: visible });
          this.hud.setSceneData(this.layers, this.currentLayouts);
        },
        onSelectLayout: (layout) => {
          if (this.disposed) return;
          this.emit('changeLayout', {
            id: layout.id,
            nickName: layout.nickName,
            globalName: layout.globalName,
            handle: layout.handle,
          });
        },
        onCommandTrigger: (group, command) => {
          this.emit('commandTrigger', { group, command });
        },
      },
    });

    this.onCanvasClickBound = (ev: MouseEvent) => this.handleMeasureClick(ev);
    this.onCanvasDblClickBound = (ev: MouseEvent) => this.handleMeasureDblClick(ev);
    this.canvasEl.addEventListener('click', this.onCanvasClickBound);
    this.canvasEl.addEventListener('dblclick', this.onCanvasDblClickBound, { capture: true });

    if (typeof ResizeObserver !== 'undefined') {
      this.stageResizeObserver = new ResizeObserver(() => {
        if (!this.disposed) {
          this.redrawMeasureOverlay();
        }
      });
      this.stageResizeObserver.observe(this.stageEl);
    }
  }

  private assertActive(): void {
    if (this.disposed) {
      throw new Error('XCadSDK instance has been destroyed');
    }
  }

  /** Sets the access token required when `options.requireAuth` is `true`. */
  setAccessToken(token: string): boolean {
    if (typeof token !== 'string' || token.trim().length === 0) {
      this.accessToken = null;
      return false;
    }
    this.accessToken = token.trim();
    return true;
  }

  /** Returns the active layout metadata (honoring `LAYOUT_FLAG_ACTIVE` and `TAG_LAYM`). */
  get layoutInfo(): XCadLayoutInfo | null {
    return this.currentLayoutInfo ? { ...this.currentLayoutInfo } : null;
  }

  /** Returns all layouts declared in the loaded standalone `.xcf` `LAY0` + `LAYM` directory. */
  get layouts(): XCadLayoutInfo[] {
    return this.currentLayouts.map((l) => ({ ...l }));
  }

  /** Returns the current layer table with effective runtime `status` boolean. */
  get layers(): XCadLayerInfo[] {
    if (this.disposed) return [];
    return this.viewer.getLayers().map((lyr) => ({
      id: lyr.layerId,
      name: lyr.name,
      color: [lyr.rgba[0], lyr.rgba[1], lyr.rgba[2], lyr.rgba[3]],
      status: lyr.runtimeVisible,
      frozen: lyr.frozen,
      locked: lyr.locked,
      plottable: lyr.plottable,
    }));
  }

  /** Current camera zoom percentage (`100` = fitted extents). */
  get zoom(): number {
    return this.disposed ? 100 : this.viewer.getZoomPercent();
  }

  set zoom(percent: number) {
    this.assertActive();
    this.viewer.setZoomPercent(percent);
  }

  /** Returns the active `fileId` passed to `render()` if any. */
  get fileId(): string | null {
    return this.currentFileId;
  }

  /** Returns whether `destroy()` has been called. */
  isDisposed(): boolean {
    return this.disposed;
  }

  /** Returns the underlying `.xcad-sdk-stage` root element. */
  getStageElement(): HTMLDivElement {
    return this.stageEl;
  }

  /** Returns the underlying `XCadViewer` for advanced coordinate/snap integration. */
  getViewer(): XCadViewer {
    return this.viewer;
  }

  /** Returns whether the module-level `WebAssembly.Module` cache is already warm. */
  static hasCachedWasmModule(): boolean {
    return getCachedWasmModule() !== null;
  }

  /**
   * Renders a standalone `.xcf` (`ArrayBuffer`, `Uint8Array`, or URL string).
   * Calling `render()` again on a live instance hot-swaps the scene inside the existing
   * WebGL2 context and Dedicated Worker with zero context/Worker teardown overhead.
   */
  async render(source: XCadRenderSource, options: XCadRenderOptions = {}): Promise<void> {
    this.assertActive();
    if (this.options.requireAuth && !this.accessToken) {
      throw new Error('Access token is required before render() when requireAuth=true');
    }

    const prevFileId = this.currentFileId;
    const nextFileId = options.fileId ?? this.currentFileId;
    const switchedDrawing =
      options.fileId !== undefined && prevFileId !== null && options.fileId !== prevFileId;
    this.currentFileId = nextFileId;
    this.bookmarkSeq = 0;
    this.activeMeasureTool = null;
    this.measurePoints = [];
    this.measureOverlayShapes = [];
    this.annotationsEngine.setActiveTool(null);
    if (switchedDrawing) {
      this.annotationsEngine.clear();
    }
    this.hud.resetSceneState();

    let resolvedSource: XCadRenderSource = source;
    let mergedHeaders: Record<string, string> | undefined;
    if (typeof source === 'string') {
      const apiHost = (this.options.apiHost ?? '').replace(/\/+$/, '');
      if (apiHost && !/^https?:\/\//i.test(source) && !source.startsWith('//')) {
        resolvedSource = `${apiHost}${source.startsWith('/') ? '' : '/'}${source}`;
      }
      mergedHeaders = {
        ...(this.options.apiHeader ?? {}),
        ...(options.headers ?? {}),
      };
      if (this.accessToken && !mergedHeaders['Authorization']) {
        mergedHeaders['Authorization'] = `Bearer ${this.accessToken}`;
      }
    }

    const summary = await this.viewer.loadStandaloneXcf(resolvedSource, {
      defaultViewport: options.defaultViewport ?? true,
      ...(mergedHeaders && Object.keys(mergedHeaders).length > 0 ? { headers: mergedHeaders } : {}),
      ...(options.signal ? { signal: options.signal } : {}),
      ...(options.fetchImpl ? { fetchImpl: options.fetchImpl } : {}),
    });
    if (this.disposed) return;

    const { layouts, activeLayout } = buildLayoutInfoList(summary);
    this.currentLayouts = layouts;
    this.currentLayoutInfo = activeLayout;
    this.hud.setSceneData(this.layers, this.currentLayouts);
    this.annotationsEngine.onLayoutChanged();
    this.redrawMeasureOverlay();
  }

  /** Awaits Phase-B background hydration (`RAS0` bitmaps, SnapPack, inline search). */
  async waitForBackgroundHydration(): Promise<void> {
    if (this.disposed) return;
    await this.viewer.waitForBackgroundHydration();
  }

  /** Executes offline `SRH0`/`CHR0` full-text search on the loaded scene. */
  async searchText(query: string, options?: TextSearchOptions): Promise<TextSearchMatch[]> {
    this.assertActive();
    return this.viewer.searchText(query, options);
  }

  enableZoom(speed?: number): void {
    this.assertActive();
    this.viewer.setZoomEnabled(true, speed);
  }

  disableZoom(): void {
    this.assertActive();
    this.viewer.setZoomEnabled(false);
  }

  enablePan(speed?: number): void {
    this.assertActive();
    this.viewer.setPanEnabled(true, speed);
  }

  disablePan(): void {
    this.assertActive();
    this.viewer.setPanEnabled(false);
  }

  on<K extends XCadSdkEventName>(event: K, listener: XCadSdkEventListener<K>): void {
    let set = this.listeners.get(event);
    if (!set) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(listener as XCadSdkEventListener<XCadSdkEventName>);
  }

  off<K extends XCadSdkEventName>(event: K, listener: XCadSdkEventListener<K>): void {
    this.listeners.get(event)?.delete(listener as XCadSdkEventListener<XCadSdkEventName>);
  }

  protected emit<K extends XCadSdkEventName>(event: K, payload: XCadSdkEventMap[K]): void {
    const set = this.listeners.get(event);
    if (!set || set.size === 0) return;
    for (const fn of Array.from(set)) {
      fn(payload);
    }
  }

  private cycleBackgroundMode(): XCadBackgroundMode {
    const order: readonly XCadBackgroundMode[] = ['dark', 'light', 'monochrome'];
    const nextIdx = (order.indexOf(this.bgMode) + 1) % order.length;
    this.bgMode = order[nextIdx]!;
    if (this.bgMode === 'dark') {
      this.stageEl.classList.remove('xcad-sdk-monochrome');
      this.viewer.setTheme('dark');
    } else if (this.bgMode === 'light') {
      this.stageEl.classList.remove('xcad-sdk-monochrome');
      this.viewer.setTheme('light');
    } else {
      this.stageEl.classList.add('xcad-sdk-monochrome');
      this.viewer.setTheme('light');
    }
    return this.bgMode;
  }

  private toggleFullscreen(): void {
    const doc = this.stageEl.ownerDocument ?? document;
    if (doc.fullscreenElement === this.stageEl) {
      void doc.exitFullscreen?.().catch(() => {});
    } else if (typeof this.stageEl.requestFullscreen === 'function') {
      void this.stageEl.requestFullscreen().catch(() => {});
    }
  }

  private async exportScreenshotPng(toastMsg: string): Promise<void> {
    if (this.disposed) return;
    try {
      const cap = await this.viewer.captureViewport({ scope: 'current' });
      if (this.disposed) return;
      if (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function' && cap.blob) {
        const url = URL.createObjectURL(cap.blob);
        try {
          const a = (this.stageEl.ownerDocument ?? document).createElement('a');
          a.href = url;
          a.download = `${this.currentLayoutInfo?.nickName || 'xcad-view'}.png`;
          a.click();
        } finally {
          URL.revokeObjectURL(url);
        }
      }
      this.tipsImpl.showToast(toastMsg);
    } catch {
      // Ignore capture errors on headless mock canvases.
    }
  }

  private async printViewport(): Promise<void> {
    if (this.disposed || typeof window === 'undefined' || typeof window.print !== 'function') return;
    window.print();
  }

  private formatMetric(value: number, unit: string): string {
    return `${value.toFixed(this.measureAccuracy)} ${unit}`.trim();
  }

  private emitMeasure(ev: XCadMeasureResultEvent): void {
    this.emit('measureResult', ev);
    this.tipsImpl.showToast(ev.formatted, 2600);
  }

  private handleMeasureClick(ev: MouseEvent): void {
    if (this.disposed || !this.activeMeasureTool || this.activeMeasureTool === 'setProportion') {
      return;
    }
    const rect = this.canvasEl.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    const rawPt = this.viewer.screenToWcs(sx, sy);
    const snap = this.viewer.querySnapAtWorld(rawPt.x, rawPt.y);
    const pt = snap ? { x: snap.x, y: snap.y } : rawPt;
    const scale = this.measureProportion;

    if (this.activeMeasureTool === 'coordinate') {
      const coord = this.viewer.measureCoordinateAtWorld(pt.x, pt.y);
      const x = coord.rawX * scale;
      const y = coord.rawY * scale;
      const formatted = `X=${x.toFixed(this.measureAccuracy)}, Y=${y.toFixed(this.measureAccuracy)}`;
      this.measureOverlayShapes.push({ points: [pt], label: formatted });
      this.redrawMeasureOverlay();
      this.emitMeasure({
        kind: 'coordinate',
        value: Math.hypot(x, y),
        formatted,
        unit: '',
        detail: { x, y },
      });
      return;
    }

    if (this.activeMeasureTool === 'arc') {
      const analytic = this.viewer.pickAndMeasureArcAtWorld(pt.x, pt.y);
      if (analytic) {
        const len = analytic.rawArcLength * scale;
        const formatted = `L=${this.formatMetric(len, '')} R=${(analytic.rawRadius * scale).toFixed(this.measureAccuracy)}`;
        this.measureOverlayShapes.push({ points: [pt], label: formatted });
        this.redrawMeasureOverlay();
        this.emitMeasure({
          kind: 'arc',
          value: len,
          formatted,
          unit: '',
          detail: { arcLength: len, radius: analytic.rawRadius * scale },
        });
        return;
      }
      this.measurePoints.push(pt);
      if (this.measurePoints.length === 3) {
        const arc = this.viewer.measureArcFrom3PointsWorld(
          this.measurePoints[0]!,
          this.measurePoints[1]!,
          this.measurePoints[2]!,
        );
        if (arc) {
          const len = arc.rawArcLength * scale;
          const formatted = `L=${this.formatMetric(len, '')} R=${(arc.rawRadius * scale).toFixed(this.measureAccuracy)}`;
          this.measureOverlayShapes.push({ points: [...this.measurePoints], label: formatted });
          this.emitMeasure({
            kind: 'arc',
            value: len,
            formatted,
            unit: '',
            detail: { arcLength: len, radius: arc.rawRadius * scale },
          });
        }
        this.measurePoints = [];
      }
      this.redrawMeasureOverlay();
      return;
    }

    if (this.activeMeasureTool === 'length') {
      this.measurePoints.push(pt);
      if (this.measurePoints.length === 2) {
        const res = this.viewer.measureLengthBetweenWorld(
          this.measurePoints[0]!,
          this.measurePoints[1]!,
        );
        const val = res.rawLength * scale;
        const formatted = this.formatMetric(val, '');
        this.measureOverlayShapes.push({ points: [...this.measurePoints], label: formatted });
        this.measurePoints = [];
        this.emitMeasure({
          kind: 'length',
          value: val,
          formatted,
          unit: '',
          detail: { dx: res.rawDx * scale, dy: res.rawDy * scale, angleDeg: res.angleDeg },
        });
      }
      this.redrawMeasureOverlay();
      return;
    }

    if (this.activeMeasureTool === 'angle') {
      this.measurePoints.push(pt);
      if (this.measurePoints.length === 3) {
        const res = this.viewer.measureAngleFromPointsWorld(
          this.measurePoints[0]!,
          this.measurePoints[1]!,
          this.measurePoints[2]!,
        );
        const formatted = `${res.angleDeg.toFixed(this.measureAccuracy)}°`;
        this.measureOverlayShapes.push({ points: [...this.measurePoints], label: formatted });
        this.measurePoints = [];
        this.emitMeasure({
          kind: 'angle',
          value: res.angleDeg,
          formatted,
          unit: '°',
          detail: { supplementaryDeg: res.supplementaryDeg },
        });
      }
      this.redrawMeasureOverlay();
      return;
    }

    if (this.activeMeasureTool === 'area') {
      if (ev.detail >= 2) {
        return;
      }
      this.measurePoints.push(pt);
      this.redrawMeasureOverlay();
    }
  }

  private handleMeasureDblClick(ev: MouseEvent): void {
    if (this.disposed || this.activeMeasureTool !== 'area' || this.measurePoints.length < 3) {
      return;
    }
    ev.preventDefault();
    ev.stopImmediatePropagation?.();
    const res = this.viewer.measurePolygonAreaWorld(this.measurePoints);
    if (res) {
      const scale = this.measureProportion;
      const areaVal = res.rawArea * scale * scale;
      const formatted = `A=${this.formatMetric(areaVal, '')}`;
      this.measureOverlayShapes.push({
        points: [...this.measurePoints],
        label: formatted,
        closed: true,
      });
      this.emitMeasure({
        kind: 'area',
        value: areaVal,
        formatted,
        unit: '',
        detail: { perimeter: res.rawPerimeter * scale },
      });
    }
    this.measurePoints = [];
    this.redrawMeasureOverlay();
  }

  private redrawMeasureOverlay(): void {
    if (this.disposed) return;
    const ctx = this.overlayEl.getContext?.('2d');
    if (!ctx) return;
    const cssW = Math.max(1, Math.round(this.canvasEl.clientWidth || this.canvasEl.width || 1));
    const cssH = Math.max(1, Math.round(this.canvasEl.clientHeight || this.canvasEl.height || 1));
    if (this.overlayEl.width !== cssW) this.overlayEl.width = cssW;
    if (this.overlayEl.height !== cssH) this.overlayEl.height = cssH;
    ctx.clearRect(0, 0, cssW, cssH);

    const drawPolyline = (pts: ReadonlyArray<{ x: number; y: number }>, closed: boolean, label?: string) => {
      if (pts.length === 0) return;
      ctx.save();
      ctx.strokeStyle = '#38bdf8';
      ctx.fillStyle = '#38bdf8';
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      pts.forEach((p, idx) => {
        const s = this.viewer.wcsToScreen(p.x, p.y);
        if (idx === 0) ctx.moveTo(s.x, s.y);
        else ctx.lineTo(s.x, s.y);
      });
      if (closed && pts.length >= 3) {
        ctx.closePath();
        ctx.fillStyle = 'rgba(56, 189, 248, 0.14)';
        ctx.fill();
      }
      ctx.stroke();
      for (const p of pts) {
        const s = this.viewer.wcsToScreen(p.x, p.y);
        ctx.beginPath();
        ctx.arc(s.x, s.y, 3, 0, Math.PI * 2);
        ctx.fillStyle = '#38bdf8';
        ctx.fill();
      }
      if (label) {
        const last = this.viewer.wcsToScreen(pts[pts.length - 1]!.x, pts[pts.length - 1]!.y);
        ctx.font = '12px sans-serif';
        ctx.fillStyle = '#f8fafc';
        ctx.fillText(label, last.x + 8, last.y - 6);
      }
      ctx.restore();
    };

    for (const shape of this.measureOverlayShapes) {
      drawPolyline(shape.points, Boolean(shape.closed), shape.label);
    }
    if (this.measurePoints.length > 0) {
      drawPolyline(this.measurePoints, false);
    }
    this.annotationsEngine?.renderOverlay(ctx);
  }

  /**
   * Releases 100% of WebGL2 resources (calling `WEBGL_lose_context.loseContext()`), terminates
   * the Dedicated Worker, revokes inline Blob/Object URLs, removes all DOM listeners & elements.
   */
  destroy(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stageResizeObserver?.disconnect();
    this.stageResizeObserver = null;
    this.canvasEl.removeEventListener('click', this.onCanvasClickBound);
    this.canvasEl.removeEventListener('dblclick', this.onCanvasDblClickBound, { capture: true });
    this.hud.dispose();
    this.annotationsEngine.dispose();
    this.tipsImpl.dispose();
    this.viewer.dispose();
    this.stageEl.remove();
    this.listeners.clear();
    this.currentLayouts = [];
    this.currentLayoutInfo = null;
    this.measurePoints = [];
    this.measureOverlayShapes = [];
  }
}
