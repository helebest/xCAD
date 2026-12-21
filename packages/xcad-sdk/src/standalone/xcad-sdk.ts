import {
  getCachedWasmModule,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfLayoutMeta,
} from 'xcad-wasm-worker';
import { solveThreePointDirectedArc } from '../measurement.js';
import type { SnapKindName, SnapQueryResult, ViewerSceneSummary } from '../types.js';
import { XCadViewer } from '../viewer.js';
import {
  XCadAnnotationsEngine,
  applyMarkupThemeVars,
  hasSdkKeyboardOwnership,
} from './annotations-engine.js';
import { XCadSdkHud } from './hud.js';
import { getSdkStrings, type XCadSdkStrings } from './i18n.js';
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

function resolveContainer(options: XCadSdkOptions): HTMLElement {
  if (options.container && typeof options.container !== 'string') return options.container;
  const selector = typeof options.container === 'string' ? options.container : options.wrapId;
  if (!selector) throw new Error('XCadSDK requires container');
  const elem =
    document.getElementById(selector.startsWith('#') ? selector.slice(1) : selector) ??
    document.querySelector?.<HTMLElement>(selector);
  if (!elem) throw new Error(`XCadSDK container not found: ${selector}`);
  return elem;
}

function buildLayouts(summary: ViewerSceneSummary): {
  layouts: XCadLayoutInfo[];
  activeLayout: XCadLayoutInfo;
} {
  const encoderVersion = summary.head.encoderVersion;
  const raw: XcfLayoutMeta[] = summary.layouts ?? [];
  const versionField = encoderVersion !== undefined ? { encoderVersion } : {};
  if (!raw.length) {
    const isModel = summary.head.layoutKind === 0;
    const fallback: XCadLayoutInfo = {
      id: 0,
      handle: '0',
      globalName: isModel ? '*Model_Space' : '*Paper_Space',
      nickName: isModel ? 'Model' : 'Layout1',
      isModel,
      isActive: true,
      ...versionField,
    };
    return { layouts: [fallback], activeLayout: fallback };
  }
  let activeIdx = raw.findIndex((l) => l.isActive);
  if (activeIdx < 0) activeIdx = raw.findIndex((l) => l.isPaper === (summary.head.layoutKind !== 0));
  if (activeIdx < 0) activeIdx = 0;
  let paperCounter = 0;
  const layouts: XCadLayoutInfo[] = raw.map((l, idx) => {
    let fallbackGlobal: string;
    if (!l.isPaper) {
      fallbackGlobal = '*Model_Space';
    } else {
      fallbackGlobal = paperCounter === 0 ? '*Paper_Space' : `*Paper_Space${paperCounter - 1}`;
      paperCounter += 1;
    }
    return {
      id: l.layoutId,
      handle: l.handleHex ?? '0',
      globalName: l.globalName && l.globalName.length > 0 ? l.globalName : fallbackGlobal,
      nickName: l.name,
      isModel: !l.isPaper,
      isActive: idx === activeIdx,
      ...versionField,
    };
  });
  return { layouts, activeLayout: layouts[activeIdx]! };
}

function sampleLayoutArcCurve(
  p0: { x: number; y: number },
  p1: { x: number; y: number },
  p2: { x: number; y: number },
): Array<{ x: number; y: number }> {
  const sol = solveThreePointDirectedArc([p0.x, p0.y], [p1.x, p1.y], [p2.x, p2.y]);
  if (sol.isCollinear) return [p0, p1];
  const steps = Math.max(24, Math.min(96, Math.ceil(Math.abs(sol.sweepAngleRad) / (Math.PI / 36))));
  const out: Array<{ x: number; y: number }> = [];
  for (let i = 0; i <= steps; i += 1) {
    const angle = sol.startAngleRad + (sol.sweepAngleRad * i) / steps;
    out.push({
      x: sol.center[0] + Math.cos(angle) * sol.radius,
      y: sol.center[1] + Math.sin(angle) * sol.radius,
    });
  }
  return out;
}

function sampleAnalyticArcWorld(
  ox: number,
  oy: number,
  centerRte: readonly [number, number],
  radiusRte: number,
  startAngleRad: number,
  sweepAngleRad: number,
): Array<{ x: number; y: number }> {
  const steps = Math.max(24, Math.min(96, Math.ceil(Math.abs(sweepAngleRad) / (Math.PI / 36))));
  const cx = ox + centerRte[0];
  const cy = oy + centerRte[1];
  const out: Array<{ x: number; y: number }> = [];
  for (let i = 0; i <= steps; i += 1) {
    const ang = startAngleRad + (sweepAngleRad * i) / steps;
    out.push({ x: cx + Math.cos(ang) * radiusRte, y: cy + Math.sin(ang) * radiusRte });
  }
  return out;
}

// endpoint(1) | midpoint(2) | center(4) | intersection(16) | perpendicular(32) = 55
const DEFAULT_SNAP_MASK = 1 | 2 | 4 | 16 | 32;

function traceSdkSnapReticle(
  ctx: CanvasRenderingContext2D,
  kind: SnapKindName,
  x: number,
  y: number,
  r = 6,
): void {
  ctx.beginPath();
  if (kind === 'endpoint') ctx.rect(x - r, y - r, r * 2, r * 2);
  else if (kind === 'center') ctx.arc(x, y, r, 0, Math.PI * 2);
  else {
    const pts: ReadonlyArray<readonly [number, number, boolean?]> =
      kind === 'midpoint'
        ? [[0, -r - 0.5], [r + 0.5, r * 0.85], [-r - 0.5, r * 0.85]]
        : kind === 'quadrant'
          ? [[0, -r - 0.5], [r + 0.5, 0], [0, r + 0.5], [-r - 0.5, 0]]
          : kind === 'intersection'
            ? [[-r, -r], [r, r], [r, -r, true], [-r, r]]
            : kind === 'perpendicular'
              ? [[-r, -r], [-r, r], [r, r], [-r, 0, true], [0, 0], [0, r]]
              : [[-r, -r], [r, -r], [-r, r], [r, r]];
    pts.forEach(([dx, dy, move], idx) =>
      idx === 0 || move ? ctx.moveTo(x + dx, y + dy) : ctx.lineTo(x + dx, y + dy),
    );
    if (kind !== 'intersection' && kind !== 'perpendicular') ctx.closePath();
  }
}

interface MeasureOverlayShape {
  points: Array<{ x: number; y: number }>;
  label: string;
  subLabel?: string;
  closed?: boolean;
  arcCurve?: Array<{ x: number; y: number }>;
}

/** Single-file zero-dependency standalone XCadSDK for external ERP/PDM/OA host embedding. */
export class XCadSDK {
  readonly version = STANDALONE_SDK_VERSION;
  readonly allowAnnotationModify: boolean;
  readonly Tips: XCadTipsApi;
  readonly measures: XCadMeasuresController;
  readonly annotations: XCadAnnotationsController;

  private readonly _options: XCadSdkOptions;
  private readonly _stageEl: HTMLDivElement;
  private readonly _canvasEl: HTMLCanvasElement;
  private readonly _overlayEl: HTMLCanvasElement;
  private readonly _viewer: XCadViewer;
  private readonly _hud: XCadSdkHud;
  private readonly _tips: XCadSdkTips;
  private readonly _annEngine: XCadAnnotationsEngine;
  private readonly _listeners = new Map<
    XCadSdkEventName,
    Set<XCadSdkEventListener<XCadSdkEventName>>
  >();

  private _accessToken: string | null = null;
  private _fileId: string | null = null;
  private _bgMode: XCadBackgroundMode = 'dark';
  private _annotationsVisible = true;
  private _activeLayout: XCadLayoutInfo | null = null;
  private _layouts: XCadLayoutInfo[] = [];
  private _measureAccuracy = 2;
  private _measureProportion = 1;
  private _measureTool: XCadMeasureToolKind | null = null;
  private _measurePoints: Array<{ x: number; y: number }> = [];
  private _measureCursor: { x: number; y: number } | null = null;
  private _measureShapes: MeasureOverlayShape[] = [];
  private _hoverSnap: SnapQueryResult | null = null;
  private readonly _strings: XCadSdkStrings;
  private _bookmarkSeq = 0;
  private _resizeObserver: ResizeObserver | null = null;
  private _disposed = false;

  private readonly _handleMeasureClick: (ev: MouseEvent) => void;
  private readonly _handleMeasureDblClick: (ev: MouseEvent) => void;
  private readonly _handleMeasurePointerMove: (ev: PointerEvent) => void;
  private readonly _handleCanvasPointerDown: (ev: PointerEvent) => void;
  private readonly _handleCanvasPointerEnd: () => void;
  private readonly _handleCanvasPointerLeave: () => void;
  private readonly _handleKeyDown: (ev: KeyboardEvent) => void;

  constructor(options: XCadSdkOptions) {
    this._options = { ...options };
    this.allowAnnotationModify = Boolean(options.allowAnnotationModify);
    const container = resolveContainer(options);
    const doc = container.ownerDocument ?? document;
    const strings = getSdkStrings(options.language);
    this._strings = strings;

    const makeEl = <K extends keyof HTMLElementTagNameMap>(tag: K, suffix: string) => {
      const node = doc.createElement(tag);
      node.className = `xcad-sdk-${suffix}`;
      return node;
    };
    const stageEl = makeEl('div', 'stage');
    stageEl.setAttribute('data-xcad-sdk-version', this.version);
    stageEl.setAttribute('data-xcad-theme', this._bgMode);
    applyMarkupThemeVars(stageEl, this._bgMode);
    const canvasEl = makeEl('canvas', 'canvas');
    const overlayEl = makeEl('canvas', 'overlay');
    stageEl.appendChild(canvasEl);
    stageEl.appendChild(overlayEl);
    container.appendChild(stageEl);
    ensureSdkStylesInjected(stageEl);

    this._stageEl = stageEl;
    this._canvasEl = canvasEl;
    this._overlayEl = overlayEl;
    this._tips = new XCadSdkTips(stageEl, strings.loading);
    this.Tips = this._tips;

    const self = this;
    this.measures = {
      get accuracy() {
        return self._measureAccuracy;
      },
      set accuracy(val: number) {
        if (Number.isFinite(val)) {
          self._measureAccuracy = Math.max(0, Math.min(6, Math.round(val)));
        }
      },
      get proportion() {
        return self._measureProportion;
      },
      setProportion: (val: number) => {
        if (Number.isFinite(val) && val > 0) this._measureProportion = val;
        return this._measureProportion;
      },
    };

    const viewer = new XCadViewer(canvasEl, {
      loseContextOnDispose: true,
      preserveDrawingBuffer: true,
      ...(options.disableWorker !== undefined ? { disableWorker: options.disableWorker } : {}),
      onCameraChange: (zoom) => {
        if (this._disposed) return;
        this._annEngine?.onCameraChanged();
        this._redrawOverlay();
        this.emit('zoom', { zoom });
      },
      onToolChange: (tool) => {
        if (!this._disposed) this._hud?.setWindowZoomActive(tool === 'zoom-window');
      },
    });
    this._viewer = viewer;
    viewer.setSnapEnabled(true);
    viewer.setSnapMask(DEFAULT_SNAP_MASK);
    stageEl.setAttribute('data-xcad-snap', '1');

    const annEngine = new XCadAnnotationsEngine({
      _stageEl: stageEl,
      _canvasEl: canvasEl,
      _viewer: viewer,
      _strings: strings,
      _allowAnnotationModify: this.allowAnnotationModify,
      _getActiveLayout: () => this._activeLayout,
      _getActiveFileId: () => this._fileId,
      _getThemeMode: () => this._bgMode,
      _onAnnotationChange: (ev) => this.emit('annotationChange', ev),
      _requestRedraw: () => this._redrawOverlay(),
      _showToast: (msg) => this._tips.showToast(msg),
      _onActiveToolChange: (kind) => {
        if (kind !== null && this._measureTool !== null) {
          this._measureTool = null;
          this._measurePoints = [];
          this._measureCursor = null;
        }
        this._hud?.syncAnnotationTool(kind);
      },
      _onStageHintChange: (hintKey) => this._hud?.setAnnotationStageHint(hintKey),
    });
    this._annEngine = annEngine;
    this.annotations = annEngine;

    this._hud = new XCadSdkHud(stageEl, {
      _strings: strings,
      _toolbarHideItems: options.toolbarHideItems ?? {},
      _isHideMarks: Boolean(options.isHideMarks),
      _isHideToolbar: Boolean(options.isHideToolbar),
      _getProportion: () => this._measureProportion,
      _callbacks: {
        _onPan: () => {
          if (this._disposed) return;
          viewer.setTool('pan');
          this._measureTool = null;
          this._measurePoints = [];
          this._measureCursor = null;
          annEngine.setActiveTool(null);
          this._redrawOverlay();
        },
        _onFit: () => {
          if (!this._disposed) viewer.fitExtents();
        },
        _onToggleWindowZoom: () => {
          if (this._disposed) return false;
          const next = viewer.getTool() === 'zoom-window' ? 'pan' : 'zoom-window';
          viewer.setTool(next);
          return next === 'zoom-window';
        },
        _onFullscreen: () => this._toggleFullscreen(),
        _onCycleBackground: () => this._cycleBackgroundMode(),
        _onSelectMeasureTool: (tool) => {
          this._measureTool = tool;
          this._measurePoints = [];
          this._measureCursor = null;
          if (tool !== null && viewer.getTool() === 'zoom-window') viewer.setTool('pan');
          this._redrawOverlay();
        },
        _onSetProportion: (val) => this.measures.setProportion(val),
        _onToggleAnnotationsVisible: () => {
          this._annotationsVisible = !this._annotationsVisible;
          annEngine.setVisible(this._annotationsVisible);
          return this._annotationsVisible;
        },
        _onSelectAnnotationTool: (kind) => annEngine.setActiveTool(kind),
        _onSelectAnnotationColor: (color) => annEngine.setColor(color),
        _onSelectAnnotationLineWidth: (px) => annEngine.setLineWidth(px),
        _onSelectReviewShape: (shape) => annEngine.setReviewShape(shape),
        _onSelectReviewBorder: (style) => annEngine.setReviewBorderStyle(style),
        _onSelectStampPreset: (data) => annEngine.setSelectedStamp(data),
        _onCompleteAnnotations: () => annEngine.setActiveTool(null),
        _getStampCatalog: () => annEngine.stampHooks.catalog ?? [],
        _onScreenshot: () => void this._exportScreenshot(strings.savedScreenshot),
        _onPrint: () => {
          if (!this._disposed && typeof window !== 'undefined') window.print?.();
        },
        _onSearchText: (query) => this.searchText(query),
        _onFlyToSearchMatch: (match) => {
          if (!this._disposed) {
            void viewer.flyToRteBbox(match.runBboxRte, { durationMs: 160, padding: 2 });
          }
        },
        _onAddBookmark: () => {
          const cam = viewer.getCamera();
          return {
            name: `#${++this._bookmarkSeq} (${Math.round(viewer.getZoomPercent())}%)`,
            centerX: cam.centerX,
            centerY: cam.centerY,
            scale: cam.scale,
          };
        },
        _onGotoBookmark: (bm) => {
          if (!this._disposed) viewer.setCameraView(bm.centerX, bm.centerY, bm.scale);
        },
        _onToggleLayer: (layerId, visible) => {
          if (this._disposed) return;
          viewer.setLayerVisibility(layerId, visible);
          const found = this.layers.find((l) => l.id === layerId);
          this.emit('switchLayer', {
            layerId,
            ...(found ? { name: found.name } : {}),
            status: visible,
          });
          this._hud.setSceneData(this.layers, this._layouts);
        },
        _onToggleAllLayers: (visible) => {
          if (this._disposed) return;
          viewer.setAllLayersVisibility(visible);
          this.emit('switchLayer', { all: true, status: visible });
          this._hud.setSceneData(this.layers, this._layouts);
        },
        _onSelectLayout: (layout) => {
          if (!this._disposed) {
            this.emit('changeLayout', {
              id: layout.id,
              nickName: layout.nickName,
              globalName: layout.globalName,
              handle: layout.handle,
            });
          }
        },
        _onCommandTrigger: (group, command) => this.emit('commandTrigger', { group, command }),
        _onModeStateChange: () => {
          if (!this._hud?._isSnapPickingActive() && this._hoverSnap) {
            this._setHoverSnap(null);
            this._redrawOverlay();
          }
        },
      },
    });

    this._handleMeasureClick = (ev) => this._onMeasureClick(ev);
    this._handleMeasureDblClick = (ev) => this._onMeasureDblClick(ev);
    this._handleMeasurePointerMove = (ev) => this._onMeasurePointerMove(ev);
    this._handleCanvasPointerDown = (ev) => {
      if (!this._disposed && ev.button === 0 && stageEl.getAttribute('data-xcad-cursor') !== 'crosshair') {
        stageEl.setAttribute('data-xcad-panning', '1');
      }
    };
    this._handleCanvasPointerEnd = () => stageEl.removeAttribute?.('data-xcad-panning');
    this._handleCanvasPointerLeave = () => {
      stageEl.removeAttribute?.('data-xcad-panning');
      if (this._hoverSnap) {
        this._setHoverSnap(null);
        this._redrawOverlay();
      }
    };
    this._handleKeyDown = (ev) => {
      if (
        this._disposed ||
        ev.key !== 'F3' ||
        ev.repeat ||
        !hasSdkKeyboardOwnership(stageEl, ev.target)
      ) {
        return;
      }
      const target = ev.target as { tagName?: string; type?: string; isContentEditable?: boolean } | null;
      const tag = (target?.tagName ?? '').toUpperCase();
      if (
        target?.isContentEditable ||
        tag === 'TEXTAREA' ||
        (tag === 'INPUT' &&
          !['checkbox', 'radio', 'range', 'button', 'submit', 'reset'].includes(
            (target?.type ?? '').toLowerCase(),
          ))
      ) {
        return;
      }
      ev.preventDefault?.();
      const next = !viewer.getSnapSettings().enabled;
      viewer.setSnapEnabled(next);
      stageEl.setAttribute('data-xcad-snap', next ? '1' : '0');
      if (!next) this._setHoverSnap(null);
      this._redrawOverlay();
      this._tips.showToast(next ? strings.snapOn : strings.snapOff, 1500);
    };
    canvasEl.addEventListener('click', this._handleMeasureClick);
    canvasEl.addEventListener('dblclick', this._handleMeasureDblClick, { capture: true });
    canvasEl.addEventListener('pointermove', this._handleMeasurePointerMove);
    canvasEl.addEventListener('pointerdown', this._handleCanvasPointerDown);
    canvasEl.addEventListener('pointerup', this._handleCanvasPointerEnd);
    canvasEl.addEventListener('pointercancel', this._handleCanvasPointerEnd);
    canvasEl.addEventListener('pointerleave', this._handleCanvasPointerLeave);
    doc.addEventListener('keydown', this._handleKeyDown);

    if (typeof ResizeObserver !== 'undefined') {
      this._resizeObserver = new ResizeObserver(() => {
        if (!this._disposed) {
          this._hud.updateRailAlignment();
          this._redrawOverlay();
        }
      });
      this._resizeObserver.observe(stageEl);
    }
  }

  private _assertAlive(): void {
    if (this._disposed) throw new Error('XCadSDK destroyed');
  }

  setAccessToken(token: string): boolean {
    this._accessToken = typeof token === 'string' && token.trim() ? token.trim() : null;
    return this._accessToken !== null;
  }

  get layoutInfo(): XCadLayoutInfo | null {
    return this._activeLayout ? { ...this._activeLayout } : null;
  }

  get layouts(): XCadLayoutInfo[] {
    return this._layouts.map((l) => ({ ...l }));
  }

  get layers(): XCadLayerInfo[] {
    if (this._disposed) return [];
    return this._viewer.getLayers().map((l) => ({
      id: l.layerId,
      name: l.name,
      color: [l.rgba[0], l.rgba[1], l.rgba[2], l.rgba[3]],
      status: l.runtimeVisible,
      frozen: l.frozen,
      locked: l.locked,
      plottable: l.plottable,
    }));
  }

  get zoom(): number {
    return this._disposed ? 100 : this._viewer.getZoomPercent();
  }

  set zoom(percent: number) {
    this._assertAlive();
    this._viewer.setZoomPercent(percent);
  }

  get fileId(): string | null {
    return this._fileId;
  }

  isDisposed(): boolean {
    return this._disposed;
  }

  getStageElement(): HTMLDivElement {
    return this._stageEl;
  }

  getViewer(): XCadViewer {
    return this._viewer;
  }

  static hasCachedWasmModule(): boolean {
    return getCachedWasmModule() !== null;
  }

  async render(source: XCadRenderSource, options: XCadRenderOptions = {}): Promise<void> {
    this._assertAlive();
    if (this._options.requireAuth && !this._accessToken) {
      throw new Error('Access token is required before render() when requireAuth=true');
    }
    const switchedFile =
      options.fileId !== undefined && this._fileId !== null && options.fileId !== this._fileId;
    this._fileId = options.fileId ?? this._fileId;
    this._bookmarkSeq = 0;
    this._measureTool = null;
    this._measurePoints = [];
    this._measureCursor = null;
    this._measureShapes = [];
    this._annEngine.setActiveTool(null);
    if (switchedFile) this._annEngine.clear();
    this._hud.resetSceneState();

    let resolvedSource: XCadRenderSource = source;
    let headers: Record<string, string> | undefined;
    if (typeof source === 'string') {
      const host = (this._options.apiHost ?? '').replace(/\/+$/, '');
      if (host && !/^(?:https?:)?\/\//i.test(source)) {
        resolvedSource = `${host}${source.startsWith('/') ? '' : '/'}${source}`;
      }
      headers = { ...this._options.apiHeader, ...options.headers };
      if (this._accessToken && !headers['Authorization']) {
        headers['Authorization'] = `Bearer ${this._accessToken}`;
      }
    }
    const summary = await this._viewer.loadStandaloneXcf(resolvedSource, {
      defaultViewport: options.defaultViewport ?? true,
      ...(headers && Object.keys(headers).length ? { headers } : {}),
      ...(options.signal ? { signal: options.signal } : {}),
      ...(options.fetchImpl ? { fetchImpl: options.fetchImpl } : {}),
    });
    if (this._disposed) return;
    const { layouts, activeLayout } = buildLayouts(summary);
    this._layouts = layouts;
    this._activeLayout = activeLayout;
    this._hud.setSceneData(this.layers, layouts);
    this._annEngine.onLayoutChanged();
    this._redrawOverlay();
  }

  async waitForBackgroundHydration(): Promise<void> {
    if (!this._disposed) await this._viewer.waitForBackgroundHydration();
  }

  async searchText(query: string, opts?: TextSearchOptions): Promise<TextSearchMatch[]> {
    this._assertAlive();
    return this._viewer.searchText(query, opts);
  }

  enableZoom(step?: number): void {
    this._assertAlive();
    this._viewer.setZoomEnabled(true, step);
  }

  disableZoom(): void {
    this._assertAlive();
    this._viewer.setZoomEnabled(false);
  }

  enablePan(speed?: number): void {
    this._assertAlive();
    this._viewer.setPanEnabled(true, speed);
  }

  disablePan(): void {
    this._assertAlive();
    this._viewer.setPanEnabled(false);
  }

  on<K extends XCadSdkEventName>(eventName: K, listener: XCadSdkEventListener<K>): void {
    let set = this._listeners.get(eventName);
    if (!set) {
      set = new Set();
      this._listeners.set(eventName, set);
    }
    set.add(listener as XCadSdkEventListener<XCadSdkEventName>);
  }

  off<K extends XCadSdkEventName>(eventName: K, listener: XCadSdkEventListener<K>): void {
    this._listeners.get(eventName)?.delete(listener as XCadSdkEventListener<XCadSdkEventName>);
  }

  protected emit<K extends XCadSdkEventName>(eventName: K, payload: XCadSdkEventMap[K]): void {
    const set = this._listeners.get(eventName);
    if (set) {
      for (const listener of Array.from(set)) listener(payload);
    }
  }

  private _cycleBackgroundMode(): XCadBackgroundMode {
    const order: readonly XCadBackgroundMode[] = ['dark', 'light', 'gray'];
    this._bgMode = order[(order.indexOf(this._bgMode) + 1) % 3]!;
    this._stageEl.setAttribute('data-xcad-theme', this._bgMode);
    applyMarkupThemeVars(this._stageEl, this._bgMode);
    this._viewer.setTheme(this._bgMode);
    this._annEngine?.onThemeChanged();
    this._redrawOverlay();
    return this._bgMode;
  }

  private _toggleFullscreen(): void {
    const doc = this._stageEl.ownerDocument ?? document;
    if (doc.fullscreenElement === this._stageEl) {
      void doc.exitFullscreen?.().catch(() => {});
    } else if (typeof this._stageEl.requestFullscreen === 'function') {
      void this._stageEl.requestFullscreen().catch(() => {});
    }
  }

  private async _exportScreenshot(toastMsg: string): Promise<void> {
    if (this._disposed) return;
    try {
      const capture = await this._viewer.captureViewport({ scope: 'current' });
      if (this._disposed) return;
      if (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function' && capture.blob) {
        const url = URL.createObjectURL(capture.blob);
        try {
          const anchor = (this._stageEl.ownerDocument ?? document).createElement('a');
          anchor.href = url;
          anchor.download = `${this._activeLayout?.nickName || 'xcad-view'}.png`;
          anchor.click();
        } finally {
          URL.revokeObjectURL(url);
        }
      }
      this._tips.showToast(toastMsg);
    } catch {
      // Headless canvas environments may not support toBlob.
    }
  }

  private _emitMeasureResult(ev: XCadMeasureResultEvent): void {
    this.emit('measureResult', ev);
  }

  private _measureTitles() {
    const s = this._strings;
    return {
      len: s.mTitleLen,
      area: s.mTitleArea,
      perim: s.mTitlePerim,
      coord: s.mTitleCoord,
      ang: s.mTitleAngle,
      supp: s.mTitleSupp,
      arc: s.measureArcLength,
      chord: s.measureArcChord,
    };
  }

  private _setHoverSnap(hit: SnapQueryResult | null): void {
    this._hoverSnap = hit;
    if (hit) this._stageEl.setAttribute('data-xcad-snap-hit', hit.kind);
    else this._stageEl.removeAttribute?.('data-xcad-snap-hit');
  }

  private _activeSnapRef(): { x: number; y: number } | undefined {
    const lastMeas = this._measurePoints[this._measurePoints.length - 1];
    return lastMeas ?? this._annEngine?._getLastDraftPoint() ?? undefined;
  }

  private _pickSnappedWorld(ev: { clientX: number; clientY: number }): { x: number; y: number } {
    const rect = this._canvasEl.getBoundingClientRect();
    const raw = this._viewer.screenToWcs(ev.clientX - rect.left, ev.clientY - rect.top);
    const ref = this._activeSnapRef();
    const snap = this._viewer.querySnapAtWorld(raw.x, raw.y, ref ? { basePointWorld: ref } : undefined);
    return snap ? { x: snap.x, y: snap.y } : raw;
  }

  private _onMeasureClick(ev: MouseEvent): void {
    if (this._disposed || !this._measureTool || this._measureTool === 'setProportion') return;
    const pt = this._pickSnappedWorld(ev);
    const scale = this._measureProportion;
    const precision = this._measureAccuracy;
    const fmt = (v: number) => v.toFixed(precision);

    const t = this._measureTitles();

    const recordMeasure = (
      kind: XCadMeasureResultEvent['kind'],
      value: number,
      formatted: string,
      detail: Record<string, number>,
      label: string,
      subLabel?: string,
      points = [...this._measurePoints],
      unit = '',
      arcCurve?: Array<{ x: number; y: number }>,
    ) => {
      this._measureShapes.push({
        points,
        label,
        ...(subLabel ? { subLabel } : {}),
        ...(arcCurve ? { arcCurve } : {}),
      });
      this._redrawOverlay();
      this._emitMeasureResult({ kind, value, formatted, unit, detail });
    };

    if (this._measureTool === 'coordinate') {
      const coord = this._viewer.measureCoordinateAtWorld(pt.x, pt.y);
      const x = coord.rawX * scale;
      const y = coord.rawY * scale;
      recordMeasure(
        'coordinate',
        Math.hypot(x, y),
        `X=${fmt(x)}, Y=${fmt(y)}`,
        { x, y },
        `${t.coord} X ${fmt(x)}, Y ${fmt(y)}`,
        undefined,
        [pt],
      );
      return;
    }

    if (this._measureTool === 'arc') {
      if (!this._measurePoints.length) {
        const analytic = this._viewer.pickAndMeasureArcAtWorld(pt.x, pt.y);
        if (analytic) {
          const arcLen = analytic.rawArcLength * scale;
          const radius = analytic.rawRadius * scale;
          const chord = analytic.rawChordLength * scale;
          const cam = this._viewer.getCamera();
          const p0Rte = analytic.pointsRte[0];
          const p1Rte = analytic.pointsRte[1];
          const rRte = p0Rte
            ? Math.hypot(p0Rte[0] - analytic.centerRte[0], p0Rte[1] - analytic.centerRte[1])
            : 0;
          const arcCurve =
            rRte > 1e-9
              ? sampleAnalyticArcWorld(
                  cam.originX,
                  cam.originY,
                  analytic.centerRte,
                  rRte,
                  analytic.startAngleRad,
                  analytic.sweepAngleRad,
                )
              : undefined;
          const pts =
            p0Rte && p1Rte
              ? [
                  { x: cam.originX + p0Rte[0], y: cam.originY + p0Rte[1] },
                  { x: cam.originX + p1Rte[0], y: cam.originY + p1Rte[1] },
                ]
              : [pt];
          this._hud.setMeasureArcStep(0);
          recordMeasure(
            'arc',
            arcLen,
            `L=${fmt(arcLen)} R=${fmt(radius)}`,
            {
              arcLength: arcLen,
              radius,
              chordLength: chord,
              totalAngleDeg: analytic.centralAngleDeg,
            },
            `${t.arc} ${fmt(arcLen)}`,
            `R ${fmt(radius)} · ${t.chord} ${fmt(chord)} · ${fmt(analytic.centralAngleDeg)}°`,
            pts,
            '',
            arcCurve,
          );
          return;
        }
      }
      this._measurePoints.push(pt);
      if (this._measurePoints.length < 3) {
        this._hud.setMeasureArcStep(this._measurePoints.length);
        this._redrawOverlay();
      } else {
        const completedPts = [...this._measurePoints] as [
          { x: number; y: number },
          { x: number; y: number },
          { x: number; y: number },
        ];
        this._measurePoints = [];
        this._measureCursor = null;
        this._hud.setMeasureArcStep(0);
        const [p0, p1, p2] = completedPts;
        // Measure via viewer.measureDirectedArcFrom3PointsWorld so scaled paper viewports report true lengths.
        const measured = this._viewer.measureDirectedArcFrom3PointsWorld(p0, p1, p2);
        const arcLen = measured.rawArcLength * scale;
        const radius = measured.rawRadius * scale;
        const chord = measured.rawChordLength * scale;
        const isCollinear = !Number.isFinite(radius) || radius === 0;
        recordMeasure(
          'arc',
          arcLen,
          isCollinear ? `L=${fmt(arcLen)}` : `L=${fmt(arcLen)} R=${fmt(radius)}`,
          {
            arcLength: arcLen,
            radius: isCollinear ? 0 : radius,
            chordLength: chord,
            totalAngleDeg: measured.centralAngleDeg,
          },
          `${t.arc} ${fmt(arcLen)}`,
          isCollinear
            ? `${t.chord} ${fmt(chord)} · ${fmt(measured.centralAngleDeg)}°`
            : `R ${fmt(radius)} · ${t.chord} ${fmt(chord)} · ${fmt(measured.centralAngleDeg)}°`,
          completedPts,
          '',
          sampleLayoutArcCurve(p0, p1, p2),
        );
      }
      return;
    }

    if (this._measureTool === 'length') {
      this._measurePoints.push(pt);
      if (this._measurePoints.length === 2) {
        const completedPts = [...this._measurePoints] as [
          { x: number; y: number },
          { x: number; y: number },
        ];
        this._measurePoints = [];
        this._measureCursor = null;
        const res = this._viewer.measureLengthBetweenWorld(completedPts[0], completedPts[1]);
        const val = res.rawLength * scale;
        const dx = res.rawDx * scale;
        const dy = res.rawDy * scale;
        recordMeasure(
          'length',
          val,
          fmt(val),
          { dx, dy, angleDeg: res.angleDeg },
          `${t.len} ${fmt(val)}`,
          `ΔX ${fmt(dx)} · ΔY ${fmt(dy)} · ${fmt(res.angleDeg)}°`,
          completedPts,
        );
        return;
      }
      this._redrawOverlay();
      return;
    }

    if (this._measureTool === 'angle') {
      this._measurePoints.push(pt);
      if (this._measurePoints.length === 3) {
        const completedPts = [...this._measurePoints] as [
          { x: number; y: number },
          { x: number; y: number },
          { x: number; y: number },
        ];
        this._measurePoints = [];
        this._measureCursor = null;
        const res = this._viewer.measureAngleFromPointsWorld(
          completedPts[0],
          completedPts[1],
          completedPts[2],
        );
        recordMeasure(
          'angle',
          res.angleDeg,
          `${fmt(res.angleDeg)}°`,
          { supplementaryDeg: res.supplementaryDeg },
          `${t.ang} ${fmt(res.angleDeg)}°`,
          `${t.supp} ${fmt(res.supplementaryDeg)}°`,
          completedPts,
          '°',
        );
        return;
      }
      this._redrawOverlay();
      return;
    }

    if (this._measureTool === 'area' && ev.detail < 2) {
      this._measurePoints.push(pt);
      this._redrawOverlay();
    }
  }

  private _onMeasureDblClick(ev: MouseEvent): void {
    if (this._disposed || this._measureTool !== 'area' || this._measurePoints.length < 3) return;
    ev.preventDefault();
    ev.stopImmediatePropagation?.();
    const completedPts = [...this._measurePoints];
    this._measurePoints = [];
    this._measureCursor = null;
    const res = this._viewer.measurePolygonAreaWorld(completedPts);
    if (res) {
      const t = this._measureTitles();
      const scale = this._measureProportion;
      const fmt = (v: number) => v.toFixed(this._measureAccuracy);
      const areaVal = res.rawArea * scale * scale;
      const perimVal = res.rawPerimeter * scale;
      const formatted = `A=${fmt(areaVal)}`;
      this._measureShapes.push({
        points: completedPts,
        label: `${t.area} ${fmt(areaVal)}`,
        subLabel: `${t.perim} ${fmt(perimVal)}`,
        closed: true,
      });
      this._redrawOverlay();
      this._emitMeasureResult({
        kind: 'area',
        value: areaVal,
        formatted,
        unit: '',
        detail: { perimeter: perimVal },
      });
      return;
    }
    this._redrawOverlay();
  }

  private _onMeasurePointerMove(ev: PointerEvent): void {
    if (this._disposed) return;
    let dirty = false;
    const snapActive =
      this._viewer.getSnapSettings().enabled && (this._hud._isSnapPickingActive() || ev.altKey);
    if (snapActive) {
      const rect = this._canvasEl.getBoundingClientRect();
      const raw = this._viewer.screenToWcs(ev.clientX - rect.left, ev.clientY - rect.top);
      const ref = this._activeSnapRef();
      const hit = this._viewer.querySnapAtWorld(
        raw.x,
        raw.y,
        ref ? { basePointWorld: ref } : undefined,
      );
      if (
        hit?.kind !== this._hoverSnap?.kind ||
        hit?.x !== this._hoverSnap?.x ||
        hit?.y !== this._hoverSnap?.y
      ) {
        this._setHoverSnap(hit);
        dirty = true;
      }
    } else if (this._hoverSnap) {
      this._setHoverSnap(null);
      dirty = true;
    }
    if (
      !this._measureTool ||
      this._measureTool === 'setProportion' ||
      !this._measurePoints.length
    ) {
      if (dirty) this._redrawOverlay();
      return;
    }
    this._measureCursor = this._hoverSnap
      ? { x: this._hoverSnap.x, y: this._hoverSnap.y }
      : this._pickSnappedWorld(ev);
    this._redrawOverlay();
  }

  private _redrawOverlay(): void {
    if (this._disposed) return;
    const ctx = this._overlayEl.getContext?.('2d');
    if (!ctx) return;
    const width = Math.max(1, Math.round(this._canvasEl.clientWidth || this._canvasEl.width || 1));
    const height = Math.max(1, Math.round(this._canvasEl.clientHeight || this._canvasEl.height || 1));
    if (this._overlayEl.width !== width) this._overlayEl.width = width;
    if (this._overlayEl.height !== height) this._overlayEl.height = height;
    ctx.clearRect(0, 0, width, height);

    const isLight = this._bgMode === 'light';
    const strokeCol = isLight ? '#15803d' : '#34d399';
    const fillCol = isLight ? 'rgba(21,128,61,.12)' : 'rgba(52,211,153,.12)';
    const pillBg = isLight ? '#fff' : this._bgMode === 'gray' ? '#2d333d' : '#181b22';
    const cardBorder = isLight ? '#d8dde6' : this._bgMode === 'gray' ? '#464f5e' : '#2d3340';
    const draftBorder = isLight ? '#d97706' : '#f59e0b';
    const primaryFg = isLight ? '#111827' : '#f3f4f6';
    const secondaryFg = isLight ? '#4b5563' : '#9ca3af';
    const viewer = this._viewer;

    const drawShape = (
      points: ReadonlyArray<{ x: number; y: number }>,
      closed: boolean,
      label?: string,
      subLabel?: string,
      dashed = false,
      curve?: ReadonlyArray<{ x: number; y: number }>,
      isDraft = false,
    ) => {
      if (!points.length) return;
      ctx.save();
      ctx.strokeStyle = strokeCol;
      ctx.fillStyle = strokeCol;
      ctx.lineWidth = 1.75;
      if (dashed) ctx.setLineDash?.([5, 4]);
      const trace = curve && curve.length >= 2 ? curve : points;
      ctx.beginPath();
      trace.forEach((pt, idx) => {
        const s = viewer.wcsToScreen(pt.x, pt.y);
        if (idx === 0) ctx.moveTo(s.x, s.y);
        else ctx.lineTo(s.x, s.y);
      });
      if (closed && trace.length >= 3) {
        ctx.closePath();
        ctx.fillStyle = fillCol;
        ctx.fill();
      }
      ctx.stroke();
      if (dashed) ctx.setLineDash?.([]);
      ctx.fillStyle = strokeCol;
      for (const pt of points) {
        const s = viewer.wcsToScreen(pt.x, pt.y);
        ctx.beginPath();
        ctx.arc(s.x, s.y, 3.2, 0, Math.PI * 2);
        ctx.fill();
      }
      if (label) {
        let anchor: { x: number; y: number };
        if (curve && curve.length >= 2) {
          anchor = curve[curve.length >> 1]!;
        } else if (closed && points.length >= 3) {
          let sx = 0;
          let sy = 0;
          for (const p of points) {
            sx += p.x;
            sy += p.y;
          }
          anchor = { x: sx / points.length, y: sy / points.length };
        } else if (points.length === 2) {
          anchor = {
            x: (points[0]!.x + points[1]!.x) * 0.5,
            y: (points[0]!.y + points[1]!.y) * 0.5,
          };
        } else if (points.length === 3) {
          anchor = points[0]!;
        } else {
          anchor = points[points.length - 1]!;
        }
        const s = viewer.wcsToScreen(anchor.x, anchor.y);
        ctx.font = '500 12px ui-monospace,Consolas,monospace';
        const w1 = ctx.measureText ? ctx.measureText(label).width : label.length * 7.5;
        let w2 = 0;
        if (subLabel) {
          ctx.font = '400 11px ui-monospace,Consolas,monospace';
          w2 = ctx.measureText ? ctx.measureText(subLabel).width : subLabel.length * 7;
        }
        const pillW = Math.ceil(Math.max(w1, w2)) + 16;
        const pillH = subLabel ? 40 : 24;
        const rx = Math.max(8, Math.min(width - pillW - 8, Math.round(s.x - pillW * 0.5)));
        const ry = Math.max(8, Math.min(height - pillH - 8, Math.round(s.y - pillH - 10)));
        ctx.fillStyle = pillBg;
        ctx.strokeStyle = isDraft ? draftBorder : cardBorder;
        ctx.lineWidth = 1;
        ctx.fillRect(rx, ry, pillW, pillH);
        ctx.strokeRect(rx + 0.5, ry + 0.5, pillW - 1, pillH - 1);
        ctx.textAlign = 'left';
        ctx.textBaseline = 'middle';
        ctx.font = '500 12px ui-monospace,Consolas,monospace';
        ctx.fillStyle = primaryFg;
        ctx.fillText(label, rx + 8, subLabel ? ry + 12.5 : ry + 12);
        if (subLabel) {
          ctx.font = '400 11px ui-monospace,Consolas,monospace';
          ctx.fillStyle = secondaryFg;
          ctx.fillText(subLabel, rx + 8, ry + 28.5);
        }
      }
      ctx.restore();
    };

    for (const shape of this._measureShapes) {
      drawShape(shape.points, Boolean(shape.closed), shape.label, shape.subLabel, false, shape.arcCurve);
    }
    if (this._measurePoints.length > 0) {
      const cur = this._measureCursor;
      const t = this._measureTitles();
      const scale = this._measureProportion;
      const fmt = (v: number) => v.toFixed(this._measureAccuracy);
      if (this._measureTool === 'arc' && cur) {
        if (this._measurePoints.length === 1) {
          const p0 = this._measurePoints[0]!;
          const chord = viewer.measureLengthBetweenWorld(p0, cur).rawLength * scale;
          drawShape([p0, cur], false, `${t.chord} ${fmt(chord)}`, undefined, true, undefined, true);
        } else if (this._measurePoints.length === 2) {
          const [p0, p1] = this._measurePoints as [{ x: number; y: number }, { x: number; y: number }];
          const measured = viewer.measureDirectedArcFrom3PointsWorld(p0, p1, cur);
          const arcLen = measured.rawArcLength * scale;
          const radius = measured.rawRadius * scale;
          const chord = measured.rawChordLength * scale;
          const isCollinear = !Number.isFinite(radius) || radius === 0;
          drawShape([p0, p1], false, undefined, undefined, true, undefined, true);
          drawShape(
            [p0, p1, cur],
            false,
            `${t.arc} ${fmt(arcLen)}`,
            isCollinear
              ? `${t.chord} ${fmt(chord)} · ${fmt(measured.centralAngleDeg)}°`
              : `R ${fmt(radius)} · ${t.chord} ${fmt(chord)} · ${fmt(measured.centralAngleDeg)}°`,
            false,
            sampleLayoutArcCurve(p0, p1, cur),
            true,
          );
        }
      } else if (this._measureTool === 'length' && this._measurePoints.length === 1 && cur) {
        const res = viewer.measureLengthBetweenWorld(this._measurePoints[0]!, cur);
        const val = res.rawLength * scale;
        drawShape(
          [this._measurePoints[0]!, cur],
          false,
          `${t.len} ${fmt(val)}`,
          `ΔX ${fmt(res.rawDx * scale)} · ΔY ${fmt(res.rawDy * scale)} · ${fmt(res.angleDeg)}°`,
          true,
          undefined,
          true,
        );
      } else if (this._measureTool === 'angle' && this._measurePoints.length === 2 && cur) {
        const res = viewer.measureAngleFromPointsWorld(
          this._measurePoints[0]!,
          this._measurePoints[1]!,
          cur,
        );
        drawShape(
          [this._measurePoints[0]!, this._measurePoints[1]!, cur],
          false,
          `${t.ang} ${fmt(res.angleDeg)}°`,
          `${t.supp} ${fmt(res.supplementaryDeg)}°`,
          true,
          undefined,
          true,
        );
      } else if (this._measureTool === 'area' && this._measurePoints.length >= 2 && cur) {
        const pts = [...this._measurePoints, cur];
        const res = viewer.measurePolygonAreaWorld(pts);
        drawShape(
          pts,
          true,
          res ? `${t.area} ${fmt(res.rawArea * scale * scale)}` : undefined,
          res ? `${t.perim} ${fmt(res.rawPerimeter * scale)}` : undefined,
          true,
          undefined,
          true,
        );
      } else {
        drawShape(
          cur ? [...this._measurePoints, cur] : this._measurePoints,
          false,
          undefined,
          undefined,
          cur !== null,
          undefined,
          true,
        );
      }
    }
    this._annEngine?.renderOverlay(ctx);

    if (this._hoverSnap && viewer.getSnapSettings().enabled) {
      const s = viewer.wcsToScreen(this._hoverSnap.x, this._hoverSnap.y);
      const sx = Math.round(s.x) + 0.5;
      const sy = Math.round(s.y) + 0.5;
      const amber = isLight ? '#d97706' : '#f59e0b';
      const halo = isLight ? '#f8f9fa' : this._bgMode === 'gray' ? '#252a32' : '#111318';
      ctx.save();
      ctx.lineJoin = 'miter';
      ctx.lineCap = 'square';
      traceSdkSnapReticle(ctx, this._hoverSnap.kind, sx, sy);
      ctx.strokeStyle = halo;
      ctx.lineWidth = 3.5;
      ctx.stroke();
      traceSdkSnapReticle(ctx, this._hoverSnap.kind, sx, sy);
      ctx.strokeStyle = amber;
      ctx.lineWidth = 1.75;
      ctx.stroke();
      const snapLabel = this._strings.snapKinds[this._hoverSnap.kind];
      if (snapLabel) {
        ctx.font = '500 11px "Inter","Noto Sans SC",system-ui,sans-serif';
        const boxW = Math.ceil((ctx.measureText ? ctx.measureText(snapLabel).width : snapLabel.length * 11) + 12);
        const boxH = 20;
        let bx = Math.round(sx + 12);
        let by = Math.round(sy - boxH - 10);
        if (bx + boxW > width - 8) bx = Math.round(sx - 12 - boxW);
        if (by < 8) by = Math.round(sy + 12);
        ctx.fillStyle = pillBg;
        ctx.strokeStyle = isLight ? '#d8dde6' : this._bgMode === 'gray' ? '#464f5e' : '#2d3340';
        ctx.lineWidth = 1;
        ctx.fillRect(bx, by, boxW, boxH);
        ctx.strokeRect(bx + 0.5, by + 0.5, boxW - 1, boxH - 1);
        ctx.fillStyle = isLight ? '#14171f' : '#f2f4f8';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(snapLabel, bx + boxW * 0.5, by + boxH * 0.5 + 0.5);
      }
      ctx.restore();
    }
  }

  destroy(): void {
    if (this._disposed) return;
    this._disposed = true;
    this._resizeObserver?.disconnect();
    this._resizeObserver = null;
    this._canvasEl.removeEventListener('click', this._handleMeasureClick);
    this._canvasEl.removeEventListener('dblclick', this._handleMeasureDblClick, { capture: true });
    this._canvasEl.removeEventListener('pointermove', this._handleMeasurePointerMove);
    this._canvasEl.removeEventListener('pointerdown', this._handleCanvasPointerDown);
    this._canvasEl.removeEventListener('pointerup', this._handleCanvasPointerEnd);
    this._canvasEl.removeEventListener('pointercancel', this._handleCanvasPointerEnd);
    this._canvasEl.removeEventListener('pointerleave', this._handleCanvasPointerLeave);
    (this._stageEl.ownerDocument ?? document).removeEventListener('keydown', this._handleKeyDown);
    this._hud.dispose();
    this._annEngine.dispose();
    this._tips.dispose();
    this._viewer.dispose();
    this._stageEl.remove();
    this._listeners.clear();
    this._layouts = [];
    this._measurePoints = [];
    this._measureShapes = [];
    this._activeLayout = null;
    this._measureCursor = null;
    this._hoverSnap = null;
  }
}
