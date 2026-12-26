import {
  LAYOUT_FLAG_UCSICON_OFF,
  getCachedWasmModule,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfLayoutMeta,
} from 'xcad-wasm-worker';
import type { CadCamera } from '../camera.js';
import type { CaptureViewportResult } from '../capture.js';
import {
  formatMeasurementCopyText,
  resolveSpaceSourceMm,
  solveThreePointDirectedArc,
  type EvaluatedMeasurement,
  type MeasureSpaceDescriptor,
} from '../measurement.js';
import type { SnapKindName, SnapQueryResult, ViewerSceneSummary } from '../types.js';
import { computeUcsIconGeometry } from '../ucs-icon.js';
import { XCadViewer, type CaptureViewerViewportOptions } from '../viewer.js';
import { clamp, createCapsuleBtn, positionCapsuleEl } from './annotation-popovers.js';
import {
  XCadAnnotationsEngine,
  applyMarkupThemeVars,
  hasSdkKeyboardOwnership,
  isEditableTarget,
  markActiveSdkStage,
} from './annotations-engine.js';
import { XCadSdkHud, createDomBtn, createDomEl } from './hud.js';
import { REMIX_ICON_PATHS, createRemixIconSvg } from './icons.js';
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

export const STANDALONE_SDK_VERSION = '0.1.1';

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
  activeUcsOff: boolean;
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
    return { layouts: [fallback], activeLayout: fallback, activeUcsOff: false };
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
  const activeRaw = raw[activeIdx];
  const activeUcsOff = Boolean(
    activeRaw && ((activeRaw.flags & LAYOUT_FLAG_UCSICON_OFF) !== 0 || activeRaw.ucsIconOff),
  );
  return { layouts, activeLayout: layouts[activeIdx]!, activeUcsOff };
}

function sampleLayoutArcCurve(
  p0: { x: number; y: number },
  p1: { x: number; y: number },
  p2: { x: number; y: number },
): Array<{ x: number; y: number }> {
  const sol = solveThreePointDirectedArc([p0.x, p0.y], [p1.x, p1.y], [p2.x, p2.y]);
  return sol.isCollinear
    ? [p0, p1]
    : sampleAnalyticArcWorld(0, 0, sol.center, sol.radius, sol.startAngleRad, sol.sweepAngleRad);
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

const stripUrlSecrets = (raw: string): string => {
  if (/^(?:https?:)?\/\//i.test(raw)) {
    try {
      const u = new URL(raw, 'https://xcad.invalid');
      return raw.startsWith('//') ? `//${u.host}${u.pathname}` : `${u.origin}${u.pathname}`;
    } catch {
      return raw.replace(/\/\/[^/@\s]+@/, '//').replace(/[?#].*$/, '');
    }
  }
  return raw.replace(/[?#].*$/, '');
};
const sanitizeErrorDetail = (msg: string, ...urls: Array<string | undefined>): string => {
  let out = msg;
  for (const s of urls) {
    if (s) {
      const clean = stripUrlSecrets(s);
      if (clean !== s) out = out.split(s).join(clean);
    }
  }
  return out.replace(/(?:https?:)?\/\/[^\s'"`<>]+/gi, (m) => {
    const trimmed = m.replace(/[):.,;]+$/, '');
    return stripUrlSecrets(trimmed) + m.slice(trimmed.length);
  });
};
const stopAll = (ev: Event): void => {
  ev.stopImmediatePropagation?.();
  ev.stopPropagation?.();
  ev.preventDefault?.();
};
const DEFAULT_SNAP_MASK = 1 | 2 | 4 | 16 | 32;
const SANS_FONT = '"Inter","Noto Sans SC",system-ui,sans-serif';
// [primary, area, warn, halo, pillBg, border, fg, sec] aligned with foundation.css
const MEASURE_THEME: Readonly<
  Record<XCadBackgroundMode, readonly [string, string, string, string, string, string, string, string]>
> = {
  dark: ['#38bdf8', '#2dd4bf', '#fbbf24', '#111318', 'rgba(30,34,43,.96)', '#2d3340', '#f2f4f8', '#9aa3b2'],
  gray: ['#56ccf2', '#4fd1c5', '#fbbf24', '#252a32', 'rgba(52,59,71,.96)', '#464f5e', '#eef1f5', '#a9b2c1'],
  light: ['#0369a1', '#0f766e', '#b45309', '#f8f9fa', 'rgba(255,255,255,.97)', '#d8dde6', '#14171f', '#5c6474'],
};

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

type MeasureRawData =
  | { _kind: 'length'; _space: MeasureSpaceDescriptor; _rawLength: number; _rawDx: number; _rawDy: number; _angleDeg: number }
  | { _kind: 'area'; _space: MeasureSpaceDescriptor; _rawArea: number; _rawPerimeter: number }
  | { _kind: 'coordinate'; _space: MeasureSpaceDescriptor; _rawX: number; _rawY: number }
  | { _kind: 'arc'; _space: MeasureSpaceDescriptor; _rawArcLength: number; _rawRadius: number; _rawChordLength: number; _centralAngleDeg: number }
  | { _kind: 'angle'; _space: MeasureSpaceDescriptor; _angleDeg: number; _supplementaryDeg: number };

interface MeasureOverlayShape {
  _id: string;
  _kind: XCadMeasureResultEvent['kind'];
  _raw: MeasureRawData;
  _pts: Array<{ x: number; y: number }>;
  _lbl: string;
  _primaryFormatted: string;
  _sub?: string;
  _closed?: boolean;
  _curve?: Array<{ x: number; y: number }>;
  _offsetX: number;
  _offsetY: number;
  _rect?: [number, number, number, number];
}

const MEASURE_KIND_LABEL_KEY: Readonly<Record<XCadMeasureResultEvent['kind'], keyof XCadSdkStrings>> = {
  length: 'measureLength',
  area: 'measureArea',
  coordinate: 'measureCoord',
  arc: 'measureArc',
  angle: 'measureAngle',
};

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
  private _activeUcsOff = false;
  private _layouts: XCadLayoutInfo[] = [];
  private _measureAccuracy = 2;
  private _measureProportion = 1;
  private _pendingProportion: number | null = null;
  private _proportionScopeKey = '';
  private _anonRenderSeq = 0;
  private readonly _layoutProportions = new Map<string, number>();
  private _measureTool: XCadMeasureToolKind | null = null;
  private _measurePoints: Array<{ x: number; y: number }> = [];
  private _measureCursor: { x: number; y: number } | null = null;
  private _measureShapes: MeasureOverlayShape[] = [];
  private _measureSeq = 0;
  private _selectedMeasureId: string | null = null;
  private _measureCapsuleEl: HTMLDivElement | null = null;
  private _measureCapsuleIndexEl: HTMLSpanElement | null = null;
  private _measureCapsuleLabelEl: HTMLSpanElement | null = null;
  private _measureCapsuleCopyPathEl: SVGPathElement | null = null;
  private _measureCapsuleCopyTextEl: HTMLSpanElement | null = null;
  private _measureCopyTimer: ReturnType<typeof setTimeout> | null = null;
  private _measureDrag: {
    _id: string;
    _pid: number;
    _sx: number;
    _sy: number;
    _bx: number;
    _by: number;
    _moved: boolean;
    _tgt: EventTarget;
  } | null = null;
  private _suppressMeasureClick = false;
  private _hoverSnap: SnapQueryResult | null = null;
  private readonly _strings: XCadSdkStrings;
  private _renderSeq = 0;
  private _autoTipsEpoch: number | null = null;
  private _resizeObserver: ResizeObserver | null = null;
  private _disposed = false;

  private readonly _canvasEvs: ReadonlyArray<readonly [string, EventListener, boolean?]>;
  private readonly _handleMeasureDragMove: (ev: PointerEvent) => void;
  private readonly _handleMeasureDragEnd: (ev: PointerEvent) => void;
  private readonly _handleKeyDown: (ev: KeyboardEvent) => void;
  private readonly _handleFullscreenChange: () => void;

  constructor(options: XCadSdkOptions) {
    this._options = { ...options };
    this.allowAnnotationModify = Boolean(options.allowAnnotationModify);
    const container = resolveContainer(options);
    const doc = container.ownerDocument ?? document;
    const strings = getSdkStrings(options.language);
    this._strings = strings;

    const stageEl = createDomEl(doc, 'div', 'xcad-sdk-stage', {
      'data-xcad-sdk-version': this.version,
      'data-xcad-theme': this._bgMode,
    });
    applyMarkupThemeVars(stageEl, this._bgMode);
    const canvasEl = createDomEl(doc, 'canvas', 'xcad-sdk-canvas');
    const overlayEl = createDomEl(doc, 'canvas', 'xcad-sdk-overlay');
    stageEl.appendChild(canvasEl);
    stageEl.appendChild(overlayEl);
    container.appendChild(stageEl);
    ensureSdkStylesInjected(stageEl);

    this._stageEl = stageEl;
    this._canvasEl = canvasEl;
    this._overlayEl = overlayEl;
    this._handleMeasureDragMove = (ev) => this._onMeasureDragMove(ev);
    this._handleMeasureDragEnd = (ev) => this._onMeasureDragEnd(ev);
    const cardEvs: ReadonlyArray<readonly [string, EventListener, boolean?]> = [
      ['pointerdown', (ev) => this._onMeasureCardDown(ev as PointerEvent), true],
      ['click', (ev) => this._onMeasureCardClick(ev as MouseEvent), true],
    ];
    for (const [t, f, c] of cardEvs) canvasEl.addEventListener(t, f, c ? { capture: true } : undefined);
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
          if (!self._disposed) self._reevaluateCommittedMeasures();
        }
      },
      get proportion() {
        return self._measureProportion;
      },
      setProportion: (val: number) => {
        if (Number.isFinite(val) && val > 0) {
          this._measureProportion = val;
          const layoutKey = this._getProportionLayoutKey();
          if (layoutKey) {
            this._pendingProportion = null;
            this._layoutProportions.set(layoutKey, val);
          } else {
            this._pendingProportion = val;
          }
          if (!this._disposed) this._reevaluateCommittedMeasures();
        }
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
        if (!this._disposed) this._hud?._setWindowZoomActive(tool === 'zoom-window');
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
        this._hud?._syncAnnotationTool(kind);
      },
      _onStageHintChange: (hintKey) => this._hud?._setAnnotationStageHint(hintKey),
    });
    this._annEngine = annEngine;
    this.annotations = annEngine;

    this._hud = new XCadSdkHud(stageEl, {
      _strings: strings,
      _toolbarHideItems: options.toolbarHideItems ?? {},
      _isHideToolbar: Boolean(options.isHideToolbar),
      _getProportion: () => this._measureProportion,
      _viewer: viewer,
      _ann: annEngine,
      _callbacks: {
        _onPan: () => {
          if (this._disposed) return;
          viewer.setTool('pan');
          this._measureTool = null;
          this._measurePoints = [];
          this._measureCursor = null;
          this._suppressMeasureClick = false;
          annEngine.setActiveTool(null);
          this._redrawOverlay();
        },
        _onFullscreen: () => this._toggleFullscreen(),
        _onCycleBackground: () => this._cycleBackgroundMode(),
        _onSelectMeasureTool: (tool) => {
          this._measureTool = tool;
          this._measurePoints = [];
          this._measureCursor = null;
          this._suppressMeasureClick = false;
          if (tool !== null && viewer.getTool() === 'zoom-window') viewer.setTool('pan');
          this._redrawOverlay();
        },
        _onSetProportion: (val) => this.measures.setProportion(val),
        _onToggleAnnotationsVisible: () => {
          this._annotationsVisible = !this._annotationsVisible;
          annEngine.setVisible(this._annotationsVisible);
          return this._annotationsVisible;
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
          this._hud._setSceneData(this.layers, this._layouts);
        },
        _onToggleAllLayers: (visible) => {
          if (this._disposed) return;
          viewer.setAllLayersVisibility(visible);
          this.emit('switchLayer', { all: true, status: visible });
          this._hud._setSceneData(this.layers, this._layouts);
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

    const endPan = () => stageEl.removeAttribute?.('data-xcad-panning');
    const tailEvs: ReadonlyArray<readonly [string, EventListener, boolean?]> = [
      ['contextmenu', (ev) => this._onCanvasContextMenu(ev as MouseEvent)],
      ['wheel', () => this._hud._closeContextMenu()],
      ['click', (ev) => this._onMeasureClick(ev as MouseEvent)],
      ['dblclick', (ev) => this._onMeasureDblClick(ev as MouseEvent), true],
      ['pointermove', (ev) => this._onMeasurePointerMove(ev as PointerEvent)],
      [
        'pointerdown',
        (ev) => {
          this._hud._closeContextMenu();
          const btn = (ev as PointerEvent).button;
          if (
            !this._disposed &&
            !this._measureDrag &&
            (btn === 1 || (btn === 0 && stageEl.getAttribute('data-xcad-cursor') !== 'crosshair'))
          ) {
            stageEl.setAttribute('data-xcad-panning', '1');
            if (this._hoverSnap) {
              this._setHoverSnap(null);
              this._redrawOverlay();
            }
          }
        },
      ],
      ['pointerup', endPan],
      ['pointercancel', endPan],
      ['lostpointercapture', endPan],
      [
        'pointerleave',
        () => {
          endPan();
          if (!this._measureDrag && canvasEl.style.cursor) canvasEl.style.cursor = '';
          let needRedraw = false;
          if (this._measureTool === 'coordinate' && this._measureCursor) {
            this._measureCursor = null;
            needRedraw = true;
          }
          if (this._hoverSnap) {
            this._setHoverSnap(null);
            needRedraw = true;
          }
          if (needRedraw) this._redrawOverlay();
        },
      ],
    ];
    for (const [t, f, c] of tailEvs) canvasEl.addEventListener(t, f, c ? { capture: true } : undefined);
    this._canvasEvs = [...cardEvs, ...tailEvs];
    this._handleKeyDown = (ev) => {
      if (
        this._disposed ||
        ev.defaultPrevented ||
        ev.repeat ||
        !hasSdkKeyboardOwnership(stageEl, ev.target)
      ) {
        return;
      }
      if (isEditableTarget(ev.target) || isEditableTarget((doc as { activeElement?: EventTarget | null }).activeElement)) {
        return;
      }
      if (ev.key === 'F3') {
        ev.preventDefault?.();
        const next = !viewer.getSnapSettings().enabled;
        viewer.setSnapEnabled(next);
        stageEl.setAttribute('data-xcad-snap', next ? '1' : '0');
        if (!next) this._setHoverSnap(null);
        this._redrawOverlay();
        this._tips.showToast(next ? strings.snapOn : strings.snapOff, 1500);
      } else if (
        (ev.ctrlKey || ev.metaKey) &&
        !ev.altKey &&
        ev.key.toLowerCase() === 'c' &&
        this._selectedMeasureId &&
        !this._measurePoints.length
      ) {
        ev.preventDefault?.();
        this._copySelectedMeasure();
      } else if (
        (ev.key === 'Delete' || ev.key === 'Backspace') &&
        this._selectedMeasureId &&
        !this._measurePoints.length
      ) {
        ev.preventDefault?.();
        this._deleteSelectedMeasure();
      } else if (ev.key === 'Escape' && this._hud._closeContextMenu()) {
        ev.preventDefault?.();
      } else if (ev.key === 'Escape' && this._selectedMeasureId && !this._measurePoints.length) {
        ev.preventDefault?.();
        this._clearMeasureSelection();
      }
    };
    doc.addEventListener('keydown', this._handleKeyDown);
    this._handleFullscreenChange = () => {
      if (!this._disposed) this._hud._setFullscreen(this._isStageFullscreen());
    };
    this._handleFullscreenChange();
    doc.addEventListener('fullscreenchange', this._handleFullscreenChange);

    if (typeof ResizeObserver !== 'undefined') {
      this._resizeObserver = new ResizeObserver(() => {
        if (!this._disposed) {
          this._hud._updateRailAlignment();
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
    const mySeq = ++this._renderSeq;
    this._tips._hideErrorCard();
    const wantAutoTips = options.autoTips ?? this._options.autoRenderTips ?? true;
    const sdkOwnsProgress = this._tips._isManagedProgress(this._autoTipsEpoch);
    const hostOwnsProgress = this._tips.isProgressOpen() && !sdkOwnsProgress;
    if (!wantAutoTips && sdkOwnsProgress) {
      this._autoTipsEpoch = null;
      this._tips.closeProgress();
    }
    const manageTips = wantAutoTips && !hostOwnsProgress;
    const progressLabel = options.progressLabel ?? this._strings.loading;

    const switchedFile =
      options.fileId !== undefined && this._fileId !== null && options.fileId !== this._fileId;
    const nextProportionScopeKey =
      options.fileId !== undefined ? `file:${options.fileId}` : `render:${++this._anonRenderSeq}`;
    this._fileId = options.fileId ?? this._fileId;
    this._measureTool = null;
    this._measurePoints = [];
    this._measureCursor = null;
    this._measureShapes = [];
    this._stopMeasureDrag();
    this._clearMeasureSelection(false);
    this._viewer.setTool('pan');
    this._annEngine.setActiveTool(null);
    if (switchedFile) {
      this._annEngine.clear();
      this._layoutProportions.clear();
    }
    this._hud._resetSceneState();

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
    let myTipsEpoch: number | null = null;
    if (manageTips) {
      myTipsEpoch = this._tips._showManagedProgress(progressLabel, 8);
      this._autoTipsEpoch = myTipsEpoch;
    }
    try {
      const summary = await this._viewer.loadStandaloneXcf(resolvedSource, {
        defaultViewport: options.defaultViewport ?? true,
        ...(headers && Object.keys(headers).length ? { headers } : {}),
        ...(options.signal ? { signal: options.signal } : {}),
        ...(options.fetchImpl ? { fetchImpl: options.fetchImpl } : {}),
        ...(manageTips
          ? {
              onProgress: (p) => {
                if (
                  this._disposed ||
                  this._renderSeq !== mySeq ||
                  !this._tips._isManagedProgress(myTipsEpoch)
                ) {
                  return;
                }
                if (p.phase === 'decode') {
                  myTipsEpoch = this._tips._showManagedProgress(progressLabel, 92);
                  this._autoTipsEpoch = myTipsEpoch;
                } else if (p.phase === 'download') {
                  const pct =
                    p.percent !== null ? Math.round(15 + (p.percent / 82) * 70) : undefined;
                  myTipsEpoch = this._tips._showManagedProgress(progressLabel, pct);
                  this._autoTipsEpoch = myTipsEpoch;
                }
              },
            }
          : {}),
      });
      if (this._disposed || this._renderSeq !== mySeq) return;
      const { layouts, activeLayout, activeUcsOff } = buildLayouts(summary);
      this._layouts = layouts;
      this._activeLayout = activeLayout;
      this._activeUcsOff = activeUcsOff;
      if (this._proportionScopeKey !== nextProportionScopeKey) {
        this._layoutProportions.clear();
        this._proportionScopeKey = nextProportionScopeKey;
      }
      const propKey = this._getProportionLayoutKey();
      if (this._pendingProportion !== null) {
        this._measureProportion = this._pendingProportion;
        if (propKey) this._layoutProportions.set(propKey, this._pendingProportion);
        this._pendingProportion = null;
      } else {
        this._measureProportion = (propKey ? this._layoutProportions.get(propKey) : undefined) ?? 1;
      }
      this._hud._setSceneData(this.layers, layouts);
      this._annEngine.onLayoutChanged();
      this._redrawOverlay();
      if (manageTips && this._tips._isManagedProgress(myTipsEpoch)) {
        this._autoTipsEpoch = null;
        this._tips.closeProgress();
      }
    } catch (err) {
      if (
        !this._disposed &&
        manageTips &&
        this._renderSeq === mySeq &&
        this._tips._isManagedProgress(myTipsEpoch)
      ) {
        this._autoTipsEpoch = null;
        this._tips.closeProgress();
        const isAbort =
          (err instanceof Error && err.name === 'AbortError') || Boolean(options.signal?.aborted);
        if (!isAbort) {
          const detail = sanitizeErrorDetail(
            err instanceof Error ? err.message : String(err),
            typeof resolvedSource === 'string' ? resolvedSource : undefined,
            typeof source === 'string' ? source : undefined,
          );
          if (this._activeLayout === null) {
            this._tips._showErrorCard(this._strings.loadFailed, detail, this._strings.close);
          } else {
            this._tips._showErrorToast(
              detail ? `${this._strings.loadFailed}: ${detail}` : this._strings.loadFailed,
              5000,
            );
          }
        }
      }
      throw err;
    }
  }

  async waitForBackgroundHydration(): Promise<void> {
    if (!this._disposed) await this._viewer.waitForBackgroundHydration();
  }

  async searchText(query: string, opts?: TextSearchOptions): Promise<TextSearchMatch[]> {
    this._assertAlive();
    return this._viewer.searchText(query, opts);
  }

  async screenshot(opts?: CaptureViewerViewportOptions): Promise<CaptureViewportResult> {
    this._assertAlive();
    const resolveEffectiveTheme = (): XCadBackgroundMode =>
      opts?.plotStyle === 'monochrome' || opts?.paperThemeOverride === 'light'
        ? 'light'
        : this._bgMode;
    const merged: CaptureViewerViewportOptions = {
      scope: 'current',
      ...opts,
      ...(opts?.drawMarkups === undefined
        ? {
            drawMarkups: (ctx, _w, _h, capCam) => {
              this._annEngine.renderForCapture(ctx, capCam, resolveEffectiveTheme());
            },
          }
        : {}),
      ...(opts?.drawMeasurements === undefined
        ? {
            drawMeasurements: (ctx, w, h, capCam) => {
              this._drawMeasurementsForCapture(ctx, w, h, capCam, resolveEffectiveTheme());
            },
          }
        : {}),
    };
    return this._viewer.captureViewport(merged);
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

  private _isStageFullscreen(): boolean {
    const doc = this._stageEl.ownerDocument ?? document;
    const rootFs = (this._stageEl.getRootNode?.() as { fullscreenElement?: unknown } | undefined)
      ?.fullscreenElement;
    return (rootFs ?? doc.fullscreenElement) === this._stageEl;
  }

  private _toggleFullscreen(): void {
    const doc = this._stageEl.ownerDocument ?? document;
    if (this._isStageFullscreen()) {
      void doc.exitFullscreen?.().catch(() => {});
    } else if (typeof this._stageEl.requestFullscreen === 'function') {
      void this._stageEl.requestFullscreen().catch(() => {});
    }
  }

  private _emitMeasureResult(ev: XCadMeasureResultEvent): void {
    this.emit('measureResult', ev);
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

  private _fmt(v: number): string {
    return v.toFixed(this._measureAccuracy);
  }

  private _getProportionLayoutKey(): string | null {
    return this._activeLayout ? `${this._proportionScopeKey}::${this._activeLayout.globalName}` : null;
  }

  private _reevaluateCommittedMeasures(): void {
    for (const shape of this._measureShapes) {
      const evRes = this._formatRawMeasure(shape._raw);
      shape._lbl = evRes._lbl;
      shape._primaryFormatted = evRes._primaryFormatted;
      if (evRes._sub) shape._sub = evRes._sub;
      else delete shape._sub;
    }
    this._redrawOverlay();
  }

  private _formatRawMeasure(raw: MeasureRawData): {
    _val: number;
    _formatted: string;
    _primaryFormatted: string;
    _sub?: string;
    _lbl: string;
    _unit: string;
    _detail: Record<string, number>;
  } {
    const s = this._strings;
    const srcMm = resolveSpaceSourceMm(raw._space, this._viewer.getActiveSceneUnitMeta());
    const linScale = srcMm * this._measureProportion;
    const u = 'mm';
    const f = (v: number) => this._fmt(v);
    if (raw._kind === 'length') {
      const val = raw._rawLength * linScale;
      const dx = raw._rawDx * linScale;
      const dy = raw._rawDy * linScale;
      const primaryFormatted = `${f(val)} ${u}`;
      return {
        _val: val,
        _formatted: primaryFormatted,
        _primaryFormatted: primaryFormatted,
        _lbl: `${s.mTitleLen} ${primaryFormatted}`,
        _sub: `ΔX ${f(dx)} ${u} · ΔY ${f(dy)} ${u} · ${s.mTitleAngle} ${f(raw._angleDeg)}°`,
        _unit: u,
        _detail: { dx, dy, angleDeg: raw._angleDeg },
      };
    }
    if (raw._kind === 'angle') {
      const primaryFormatted = `${f(raw._angleDeg)}°`;
      return {
        _val: raw._angleDeg,
        _formatted: primaryFormatted,
        _primaryFormatted: primaryFormatted,
        _lbl: `${s.mTitleAngle} ${primaryFormatted}`,
        _sub: `${s.mTitleSupp} ${f(raw._supplementaryDeg)}°`,
        _unit: '°',
        _detail: { supplementaryDeg: raw._supplementaryDeg },
      };
    }
    if (raw._kind === 'area') {
      const a = raw._rawArea * linScale * linScale;
      const p = raw._rawPerimeter * linScale;
      const primaryFormatted = `${f(a)} ${u}²`;
      return {
        _val: a,
        _formatted: primaryFormatted,
        _primaryFormatted: primaryFormatted,
        _lbl: `${s.mTitleArea} ${primaryFormatted}`,
        _sub: `${s.mTitlePerim} ${f(p)} ${u}`,
        _unit: `${u}²`,
        _detail: { perimeter: p },
      };
    }
    if (raw._kind === 'coordinate') {
      const x = raw._rawX * linScale;
      const y = raw._rawY * linScale;
      const primaryFormatted = `X ${f(x)} ${u} · Y ${f(y)} ${u}`;
      return {
        _val: Math.hypot(x, y),
        _formatted: primaryFormatted,
        _primaryFormatted: primaryFormatted,
        _lbl: `${s.mTitleCoord} ${primaryFormatted}`,
        _unit: u,
        _detail: { x, y },
      };
    }
    const arcLen = raw._rawArcLength * linScale;
    const radius = raw._rawRadius * linScale;
    const chord = raw._rawChordLength * linScale;
    const col = !Number.isFinite(radius) || radius <= 0;
    const primaryFormatted = `${f(arcLen)} ${u}`;
    return {
      _val: arcLen,
      _formatted: primaryFormatted,
      _primaryFormatted: primaryFormatted,
      _lbl: `${s.measureArcLength} ${primaryFormatted}`,
      _sub: this._fmtArcSub(radius, chord, raw._centralAngleDeg, col),
      _unit: u,
      _detail: {
        arcLength: arcLen,
        radius: col ? 0 : radius,
        chordLength: chord,
        totalAngleDeg: raw._centralAngleDeg,
      },
    };
  }

  private _evalMeasure(
    kind: 'length' | 'angle' | 'area' | 'arc',
    pts: ReadonlyArray<{ x: number; y: number }>,
  ): {
    _raw: MeasureRawData;
    _val: number;
    _formatted: string;
    _primaryFormatted: string;
    _detail: Record<string, number>;
    _lbl: string;
    _sub?: string;
    _unit: string;
    _curve?: Array<{ x: number; y: number }>;
  } | null {
    if (kind === 'length') {
      const r = this._viewer.measureLengthBetweenWorld(pts[0]!, pts[1]!);
      const raw: MeasureRawData = {
        _kind: 'length',
        _space: r.space,
        _rawLength: r.rawLength,
        _rawDx: r.rawDx,
        _rawDy: r.rawDy,
        _angleDeg: r.angleDeg,
      };
      return { _raw: raw, ...this._formatRawMeasure(raw) };
    }
    if (kind === 'angle') {
      const r = this._viewer.measureAngleFromPointsWorld(pts[0]!, pts[1]!, pts[2]!);
      const raw: MeasureRawData = {
        _kind: 'angle',
        _space: r.space,
        _angleDeg: r.angleDeg,
        _supplementaryDeg: r.supplementaryDeg,
      };
      return { _raw: raw, ...this._formatRawMeasure(raw) };
    }
    if (kind === 'area') {
      const r = this._viewer.measurePolygonAreaWorld(pts);
      if (!r) return null;
      const raw: MeasureRawData = {
        _kind: 'area',
        _space: r.space,
        _rawArea: r.rawArea,
        _rawPerimeter: r.rawPerimeter,
      };
      return { _raw: raw, ...this._formatRawMeasure(raw) };
    }
    const [p0, p1, p2] = pts as [{ x: number; y: number }, { x: number; y: number }, { x: number; y: number }];
    // Measure via viewer.measureDirectedArcFrom3PointsWorld so scaled paper viewports report true lengths.
    const m = this._viewer.measureDirectedArcFrom3PointsWorld(p0, p1, p2);
    const raw: MeasureRawData = {
      _kind: 'arc',
      _space: m.space,
      _rawArcLength: m.rawArcLength,
      _rawRadius: m.rawRadius,
      _rawChordLength: m.rawChordLength,
      _centralAngleDeg: m.centralAngleDeg,
    };
    return {
      _raw: raw,
      ...this._formatRawMeasure(raw),
      _curve: sampleLayoutArcCurve(p0, p1, p2),
    };
  }

  private _fmtArcSub(r: number, chord: number, deg: number, collinear = false): string {
    const s = this._strings;
    const tail = `${s.measureArcChord} ${this._fmt(chord)} mm · ${s.mTitleAngle} ${this._fmt(deg)}°`;
    return collinear ? tail : `${s.measureArcRadius} ${this._fmt(r)} mm · ${tail}`;
  }

  private _recordMeasure(
    raw: MeasureRawData,
    value: number,
    formatted: string,
    primaryFormatted: string,
    detail: Record<string, number>,
    _lbl: string,
    _sub?: string,
    _pts: Array<{ x: number; y: number }> = [...this._measurePoints],
    unit = 'mm',
    _curve?: Array<{ x: number; y: number }>,
    _closed?: boolean,
  ): void {
    this._measureShapes.push({
      _id: `m-${++this._measureSeq}`,
      _kind: raw._kind,
      _raw: raw,
      _pts,
      _lbl,
      _primaryFormatted: primaryFormatted,
      _offsetX: 0,
      _offsetY: 0,
      ...(_sub ? { _sub } : {}),
      ...(_curve ? { _curve } : {}),
      ...(_closed ? { _closed } : {}),
    });
    this._redrawOverlay();
    this._emitMeasureResult({ kind: raw._kind, value, formatted, unit, detail });
  }

  private _onMeasureClick(ev: MouseEvent): void {
    if (this._disposed || !this._measureTool || this._measureTool === 'setProportion') return;
    const pt = this._pickSnappedWorld(ev);

    if (this._measureTool === 'coordinate') {
      const coord = this._viewer.measureCoordinateAtWorld(pt.x, pt.y);
      const raw: MeasureRawData = {
        _kind: 'coordinate',
        _space: coord.space,
        _rawX: coord.rawX,
        _rawY: coord.rawY,
      };
      const evRes = this._formatRawMeasure(raw);
      this._recordMeasure(
        raw,
        evRes._val,
        evRes._formatted,
        evRes._primaryFormatted,
        evRes._detail,
        evRes._lbl,
        evRes._sub,
        [pt],
        evRes._unit,
      );
      return;
    }

    if (this._measureTool === 'arc') {
      if (!this._measurePoints.length) {
        const analytic = this._viewer.pickAndMeasureArcAtWorld(pt.x, pt.y);
        if (analytic) {
          const raw: MeasureRawData = {
            _kind: 'arc',
            _space: analytic.space,
            _rawArcLength: analytic.rawArcLength,
            _rawRadius: analytic.rawRadius,
            _rawChordLength: analytic.rawChordLength,
            _centralAngleDeg: analytic.centralAngleDeg,
          };
          const evRes = this._formatRawMeasure(raw);
          const cam = this._viewer.getCamera();
          const [p0Rte, p1Rte] = analytic.pointsRte;
          const rRte = p0Rte ? Math.hypot(p0Rte[0] - analytic.centerRte[0], p0Rte[1] - analytic.centerRte[1]) : 0;
          this._hud._setMeasureArcStep(0);
          this._recordMeasure(
            raw,
            evRes._val,
            evRes._formatted,
            evRes._primaryFormatted,
            evRes._detail,
            evRes._lbl,
            evRes._sub,
            p0Rte && p1Rte
              ? [
                  { x: cam.originX + p0Rte[0], y: cam.originY + p0Rte[1] },
                  { x: cam.originX + p1Rte[0], y: cam.originY + p1Rte[1] },
                ]
              : [pt],
            evRes._unit,
            rRte > 1e-9
              ? sampleAnalyticArcWorld(
                  cam.originX,
                  cam.originY,
                  analytic.centerRte,
                  rRte,
                  analytic.startAngleRad,
                  analytic.sweepAngleRad,
                )
              : undefined,
          );
          return;
        }
      }
      this._measurePoints.push(pt);
      if (this._measurePoints.length < 3) {
        this._hud._setMeasureArcStep(this._measurePoints.length);
        this._redrawOverlay();
      } else {
        const pts = [...this._measurePoints];
        this._measurePoints = [];
        this._measureCursor = null;
        this._hud._setMeasureArcStep(0);
        const evRes = this._evalMeasure('arc', pts)!;
        this._recordMeasure(
          evRes._raw,
          evRes._val,
          evRes._formatted,
          evRes._primaryFormatted,
          evRes._detail,
          evRes._lbl,
          evRes._sub,
          pts,
          evRes._unit,
          evRes._curve,
        );
      }
      return;
    }

    if (this._measureTool === 'length' || this._measureTool === 'angle') {
      const need = this._measureTool === 'length' ? 2 : 3;
      this._measurePoints.push(pt);
      if (this._measurePoints.length === need) {
        const pts = [...this._measurePoints];
        this._measurePoints = [];
        this._measureCursor = null;
        const evRes = this._evalMeasure(this._measureTool, pts)!;
        this._recordMeasure(
          evRes._raw,
          evRes._val,
          evRes._formatted,
          evRes._primaryFormatted,
          evRes._detail,
          evRes._lbl,
          evRes._sub,
          pts,
          evRes._unit,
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

  private _commitAreaPolygonMeasure(): boolean {
    if (this._measureTool !== 'area' || this._measurePoints.length < 3) return false;
    const pts = [...this._measurePoints];
    this._measurePoints = [];
    this._measureCursor = null;
    const evRes = this._evalMeasure('area', pts);
    if (evRes) {
      this._recordMeasure(
        evRes._raw,
        evRes._val,
        evRes._formatted,
        evRes._primaryFormatted,
        evRes._detail,
        evRes._lbl,
        evRes._sub,
        pts,
        evRes._unit,
        undefined,
        true,
      );
      return true;
    }
    this._redrawOverlay();
    return false;
  }

  private _onCanvasContextMenu(ev: MouseEvent): void {
    ev.preventDefault();
    if (this._disposed) return;
    if (!this._activeLayout) {
      this._hud._closeContextMenu();
      return;
    }
    markActiveSdkStage(this._stageEl);
    const mode = this._hud._getActiveMode();
    if (mode === 'zoom-window' || this._viewer.getTool() === 'zoom-window') {
      this._hud._enterPanMode();
      return;
    }
    if (mode === 'measures') {
      this._hud._closeContextMenu();
      if (this._measureTool === 'area' && this._measurePoints.length >= 3) {
        this._commitAreaPolygonMeasure();
      } else if (this._measurePoints.length > 0) {
        this._measurePoints = [];
        this._measureCursor = null;
        this._hud._setMeasureArcStep(0);
        this._redrawOverlay();
      } else {
        this._hud._enterPanMode();
      }
      return;
    }
    if (mode === 'annotations') {
      this._hud._closeContextMenu();
      if (!this._annEngine._handleCanvasContextMenu()) this._hud._enterPanMode();
      return;
    }
    const rect = this._stageEl.getBoundingClientRect?.() ?? { left: 0, top: 0 };
    this._hud._openContextMenu(ev.clientX - rect.left, ev.clientY - rect.top);
  }

  private _onMeasureDblClick(ev: MouseEvent): void {
    if (this._disposed || this._measureTool !== 'area' || this._measurePoints.length < 3) return;
    ev.preventDefault();
    ev.stopImmediatePropagation?.();
    this._commitAreaPolygonMeasure();
  }

  private _hitMeasureCard(x: number, y: number): MeasureOverlayShape | null {
    for (let i = this._measureShapes.length - 1; i >= 0; i -= 1) {
      const r = this._measureShapes[i]!._rect;
      if (r && x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]) {
        return this._measureShapes[i]!;
      }
    }
    return null;
  }

  private _bindMeasureDrag(tgt: EventTarget, on: boolean): void {
    const m = on ? 'addEventListener' : 'removeEventListener';
    tgt[m]('pointermove', this._handleMeasureDragMove as EventListener);
    tgt[m]('pointerup', this._handleMeasureDragEnd as EventListener);
    tgt[m]('pointercancel', this._handleMeasureDragEnd as EventListener);
  }

  private _stopMeasureDrag(): void {
    const drag = this._measureDrag;
    if (!drag) return;
    this._measureDrag = null;
    this._bindMeasureDrag(drag._tgt, false);
  }

  private _resetMeasureCopyFeedback(): void {
    if (this._measureCopyTimer !== null) {
      clearTimeout(this._measureCopyTimer);
      this._measureCopyTimer = null;
    }
    if (this._measureCapsuleCopyPathEl) {
      this._measureCapsuleCopyPathEl.setAttribute('d', REMIX_ICON_PATHS.copy);
    }
    if (this._measureCapsuleCopyTextEl) {
      this._measureCapsuleCopyTextEl.textContent = this._strings.measureCopy;
    }
  }

  private _clearMeasureSelection(redraw = true): void {
    this._stopMeasureDrag();
    this._resetMeasureCopyFeedback();
    this._selectedMeasureId = null;
    this._measureCapsuleEl?.remove();
    this._measureCapsuleEl = null;
    this._measureCapsuleIndexEl = null;
    this._measureCapsuleLabelEl = null;
    this._measureCapsuleCopyPathEl = null;
    this._measureCapsuleCopyTextEl = null;
    if (this._canvasEl.style.cursor) this._canvasEl.style.cursor = '';
    if (redraw && !this._disposed) this._redrawOverlay();
  }

  private _buildMeasureCopyText(shape: MeasureOverlayShape, index1Based: number): string {
    const space = shape._raw._space;
    const sourceMmPerUnit = resolveSpaceSourceMm(space, this._viewer.getActiveSceneUnitMeta());
    const evaluated: EvaluatedMeasurement = {
      record: {
        id: shape._id,
        sessionKey: '',
        kind: shape._kind,
        space,
        spaceKey: space.kind === 'viewport' ? `vp:${space.viewportId}` : space.kind,
        calloutOffsetPx: [shape._offsetX, shape._offsetY],
        createdAtMs: 0,
      } as EvaluatedMeasurement['record'],
      unit: 'mm',
      areaUnit: 'mm²',
      precision: this._measureAccuracy,
      calibrationFactor: this._measureProportion,
      sourceMmPerUnit,
      primaryValue: 0,
      primaryFormatted: shape._primaryFormatted,
      primaryLines: [shape._primaryFormatted],
      secondaryFormatted: shape._sub ?? '',
      secondaryLines: shape._sub ? [shape._sub] : [],
      spaceBadge: '',
      spaceScaleBadge: '',
      isTilted3dProjection: space.kind === 'viewport' && space.isTilted3dProjection,
      values: {},
    };
    return formatMeasurementCopyText(evaluated, index1Based);
  }

  private _copySelectedMeasure(): void {
    const targetId = this._selectedMeasureId;
    if (!targetId) return;
    const idx = this._measureShapes.findIndex((s) => s._id === targetId);
    if (idx < 0) return;
    const text = this._buildMeasureCopyText(this._measureShapes[idx]!, idx + 1);
    const clip = typeof navigator !== 'undefined' ? navigator.clipboard : undefined;
    if (!clip || typeof clip.writeText !== 'function') return;
    try {
      void Promise.resolve(clip.writeText(text)).then(
        () => {
          if (this._disposed || this._selectedMeasureId !== targetId) return;
          if (this._measureCopyTimer !== null) clearTimeout(this._measureCopyTimer);
          if (this._measureCapsuleCopyPathEl) {
            this._measureCapsuleCopyPathEl.setAttribute('d', REMIX_ICON_PATHS.check);
          }
          if (this._measureCapsuleCopyTextEl) {
            this._measureCapsuleCopyTextEl.textContent = this._strings.measureCopied;
          }
          this._measureCopyTimer = setTimeout(() => {
            this._measureCopyTimer = null;
            if (!this._disposed) this._resetMeasureCopyFeedback();
          }, 1500);
        },
        () => {
          // Clipboard write rejected — do not display copied feedback.
        },
      );
    } catch {
      // Clipboard write threw synchronously — do not display copied feedback.
    }
  }

  private _deleteSelectedMeasure(): void {
    if (!this._selectedMeasureId) return;
    const idx = this._measureShapes.findIndex((s) => s._id === this._selectedMeasureId);
    if (idx >= 0) this._measureShapes.splice(idx, 1);
    this._clearMeasureSelection();
  }

  private _onMeasureCardDown(ev: PointerEvent): void {
    if (this._disposed || ev.button !== 0) return;
    this._suppressMeasureClick = false;
    const rect = this._canvasEl.getBoundingClientRect();
    const hit = this._hitMeasureCard(ev.clientX - rect.left, ev.clientY - rect.top);
    if (!hit) {
      if (this._selectedMeasureId !== null) this._clearMeasureSelection();
      return;
    }
    stopAll(ev);
    this._suppressMeasureClick = true;
    markActiveSdkStage(this._stageEl);
    this._annEngine?.select(null);
    this._stopMeasureDrag();
    if (this._selectedMeasureId !== hit._id) {
      this._resetMeasureCopyFeedback();
    }
    this._selectedMeasureId = hit._id;
    const doc = this._stageEl.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
    const win = (doc?.defaultView ?? (typeof window !== 'undefined' ? window : doc)) as EventTarget | null;
    if (win) {
      this._measureDrag = {
        _id: hit._id,
        _pid: ev.pointerId,
        _sx: ev.clientX,
        _sy: ev.clientY,
        _bx: hit._offsetX,
        _by: hit._offsetY,
        _moved: false,
        _tgt: win,
      };
      this._bindMeasureDrag(win, true);
    }
    this._canvasEl.style.cursor = 'move';
    this._redrawOverlay();
  }

  private _onMeasureCardClick(ev: MouseEvent): void {
    if (!this._suppressMeasureClick) return;
    this._suppressMeasureClick = false;
    stopAll(ev);
  }

  private _onMeasureDragMove(ev: PointerEvent): void {
    const drag = this._measureDrag;
    if (!drag || this._disposed) return;
    if (ev.pointerId !== undefined && drag._pid !== undefined && ev.pointerId !== drag._pid) return;
    const dx = ev.clientX - drag._sx;
    const dy = ev.clientY - drag._sy;
    if (!drag._moved && Math.hypot(dx, dy) > 3) drag._moved = true;
    if (!drag._moved) return;
    const shape = this._measureShapes.find((s) => s._id === drag._id);
    if (!shape) return;
    shape._offsetX = Math.round(drag._bx + dx);
    shape._offsetY = Math.round(drag._by + dy);
    this._redrawOverlay();
  }

  private _onMeasureDragEnd(ev: PointerEvent): void {
    const drag = this._measureDrag;
    if (!drag) return;
    if (ev.pointerId !== undefined && drag._pid !== undefined && ev.pointerId !== drag._pid) return;
    this._stopMeasureDrag();
    if (!this._disposed) this._redrawOverlay();
  }

  private _syncMeasureCapsule(width: number, height: number): void {
    const selIdx = this._selectedMeasureId
      ? this._measureShapes.findIndex((s) => s._id === this._selectedMeasureId)
      : -1;
    const sel = selIdx >= 0 ? this._measureShapes[selIdx]! : null;
    if (!sel?._rect) {
      this._resetMeasureCopyFeedback();
      this._measureCapsuleEl?.remove();
      this._measureCapsuleEl = null;
      this._measureCapsuleIndexEl = null;
      this._measureCapsuleLabelEl = null;
      this._measureCapsuleCopyPathEl = null;
      this._measureCapsuleCopyTextEl = null;
      if (!sel) this._selectedMeasureId = null;
      return;
    }
    const indexBadge = `M${selIdx + 1}`;
    const kindLabel = String(this._strings[MEASURE_KIND_LABEL_KEY[sel._kind]] || sel._kind);
    let cap = this._measureCapsuleEl;
    if (!cap) {
      const doc = this._stageEl.ownerDocument ?? document;
      const indexEl = createDomEl(
        doc,
        'span',
        'xcad-sdk-cap-index',
        { 'data-xcad-measure-index': indexBadge },
        [indexBadge],
      );
      const labelEl = createDomEl(doc, 'span', 'xcad-sdk-cap-label', undefined, [kindLabel]);
      const sepEl = createDomEl(doc, 'span', 'xcad-sdk-cap-sep', { 'aria-hidden': 'true' });
      const copySvg = createRemixIconSvg(doc, 'copy');
      const copyPathEl = (copySvg.children[0] ?? null) as SVGPathElement | null;
      const copyTextEl = createDomEl(doc, 'span', undefined, undefined, [this._strings.measureCopy]);
      const copyBtn = createDomBtn(
        doc,
        'xcad-sdk-cap-btn',
        { 'data-xcad-measure-action': 'copy' },
        [
          createDomEl(doc, 'span', 'xcad-sdk-cap-ico', { 'aria-hidden': 'true' }, [copySvg]),
          copyTextEl,
        ],
        (ev) => {
          ev.stopPropagation?.();
          this._copySelectedMeasure();
        },
      );
      copyBtn.addEventListener('pointerdown', (ev) => ev.stopPropagation?.());
      const btn = createCapsuleBtn(
        doc,
        'xcad-sdk-cap-btn is-danger',
        'deleteBin',
        this._strings.annDelete,
        'data-xcad-measure-action',
        'delete',
        () => this._deleteSelectedMeasure(),
      );
      cap = createDomEl(
        doc,
        'div',
        'xcad-sdk-ann-capsule',
        { 'data-xcad-measure-capsule': '1', role: 'toolbar', 'aria-label': kindLabel },
        [indexEl, labelEl, sepEl, copyBtn, btn],
      );
      cap.addEventListener('pointerdown', (ev) => ev.stopPropagation?.());
      this._stageEl.appendChild(cap);
      this._measureCapsuleEl = cap;
      this._measureCapsuleIndexEl = indexEl;
      this._measureCapsuleLabelEl = labelEl;
      this._measureCapsuleCopyPathEl = copyPathEl;
      this._measureCapsuleCopyTextEl = copyTextEl;
    } else {
      this._measureCapsuleIndexEl!.textContent = indexBadge;
      this._measureCapsuleIndexEl!.setAttribute('data-xcad-measure-index', indexBadge);
      this._measureCapsuleLabelEl!.textContent = kindLabel;
      cap.setAttribute('aria-label', kindLabel);
    }
    positionCapsuleEl(cap, sel._rect, width, height, 196);
  }

  private _onMeasurePointerMove(ev: PointerEvent): void {
    if (this._disposed) return;
    if (!this._measureDrag && this._measureShapes.length) {
      const rect = this._canvasEl.getBoundingClientRect();
      const cur = this._hitMeasureCard(ev.clientX - rect.left, ev.clientY - rect.top) ? 'move' : '';
      if (this._canvasEl.style.cursor !== cur) this._canvasEl.style.cursor = cur;
    }
    let dirty = false;
    const snapActive =
      this._viewer.getSnapSettings().enabled &&
      this._stageEl.getAttribute('data-xcad-panning') !== '1' &&
      this._hud._isSnapPickingActive();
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
      (!this._measurePoints.length && this._measureTool !== 'coordinate')
    ) {
      if (dirty) this._redrawOverlay();
      return;
    }
    this._measureCursor = this._hoverSnap
      ? { x: this._hoverSnap.x, y: this._hoverSnap.y }
      : this._pickSnappedWorld(ev);
    this._redrawOverlay();
  }

  private _drawMeasureOverlayItem(
    ctx: CanvasRenderingContext2D,
    width: number,
    height: number,
    project: (wx: number, wy: number) => { x: number; y: number },
    theme: XCadBackgroundMode,
    points: ReadonlyArray<{ x: number; y: number }>,
    closed: boolean,
    label?: string,
    subLabel?: string,
    dashed = false,
    curve?: ReadonlyArray<{ x: number; y: number }>,
    isDraft = false,
    shape?: MeasureOverlayShape,
    isCapture = false,
    indexLabel?: string,
  ): void {
    if (!points.length) return;
    const [primaryCol, areaCol, warnCol, haloCol, pillBg, cardBorder, primaryFg, secondaryFg] =
      MEASURE_THEME[theme] ?? MEASURE_THEME.dark;
    const isSelected = Boolean(!isCapture && shape && shape._id === this._selectedMeasureId);
    const shapeColor = isSelected || isDraft ? warnCol : closed ? areaCol : primaryCol;
    const lw = isSelected ? 2.4 : 1.75;
    ctx.save();
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    const trace = curve && curve.length >= 2 ? curve : points;
    if (trace.length >= 2) {
      ctx.beginPath();
      trace.forEach((pt, idx) => {
        const s = project(pt.x, pt.y);
        if (idx === 0) ctx.moveTo(s.x, s.y);
        else ctx.lineTo(s.x, s.y);
      });
      if (closed && trace.length >= 3) {
        ctx.closePath();
        ctx.fillStyle = isDraft ? areaCol : shapeColor;
        ctx.globalAlpha = isSelected ? 0.24 : 0.16;
        ctx.fill();
      }
      if (dashed) ctx.setLineDash?.([5, 4]);
      ctx.strokeStyle = haloCol;
      ctx.lineWidth = lw + 2;
      ctx.globalAlpha = 0.78;
      ctx.stroke();
      ctx.strokeStyle = shapeColor;
      ctx.lineWidth = lw;
      ctx.globalAlpha = 0.96;
      ctx.stroke();
      if (dashed) ctx.setLineDash?.([]);
    }
    ctx.globalAlpha = 1;
    ctx.fillStyle = shapeColor;
    for (const pt of points) {
      const s = project(pt.x, pt.y);
      ctx.beginPath();
      ctx.arc(s.x, s.y, 3.2, 0, Math.PI * 2);
      ctx.fill();
    }
    if (label) {
      const anchor =
        curve && curve.length >= 2
          ? curve[curve.length >> 1]!
          : closed && points.length >= 3
            ? {
                x: points.reduce((a, p) => a + p.x, 0) / points.length,
                y: points.reduce((a, p) => a + p.y, 0) / points.length,
              }
            : points.length === 2
              ? { x: (points[0]!.x + points[1]!.x) * 0.5, y: (points[0]!.y + points[1]!.y) * 0.5 }
              : points[points.length === 3 ? 0 : points.length - 1]!;
      const s = project(anchor.x, anchor.y);
      if (isCapture && (s.x < 0 || s.x > width || s.y < 0 || s.y > height)) {
        ctx.restore();
        return;
      }
      const idxTxt = !isDraft && indexLabel ? indexLabel : '';
      const sp = label.indexOf(' ');
      const kindTxt = sp > 0 ? label.slice(0, sp) : '';
      const valTxt = sp > 0 ? label.slice(sp + 1) : label;
      const fontSec = `400 11px ${SANS_FONT}`;
      const fontPri = `500 12px ${SANS_FONT}`;
      const fontIdx = `500 11px ${SANS_FONT}`;
      const measureW = (txt: string, font: string, fallback: number) => {
        ctx.font = font;
        return ctx.measureText ? ctx.measureText(txt).width : txt.length * fallback;
      };
      const idxW = idxTxt ? measureW(idxTxt, fontIdx, 7) : 0;
      const kw = kindTxt ? measureW(kindTxt, fontSec, 7) : 0;
      const w1 = (idxTxt ? idxW + 6 : 0) + (kindTxt ? kw + 6 : 0) + measureW(valTxt, fontPri, 7.5);
      const w2 = subLabel ? measureW(subLabel, fontSec, 7) : 0;
      const pillW = Math.ceil(Math.max(w1, w2)) + 16;
      const pillH = subLabel ? 40 : 24;
      const sxScale = isCapture ? width / Math.max(1, this._canvasEl.clientWidth || width) : 1;
      const syScale = isCapture ? height / Math.max(1, this._canvasEl.clientHeight || height) : 1;
      const ox = (shape?._offsetX ?? 0) * sxScale;
      const oy = (shape?._offsetY ?? 0) * syScale;
      const rx = clamp(Math.round(s.x - pillW * 0.5 + ox), 6, width - pillW - 6);
      const ry = clamp(Math.round(s.y - pillH - 10 + oy), 6, height - pillH - 6);
      if (shape && !isCapture) shape._rect = [rx, ry, pillW, pillH];
      if (Math.hypot(ox, oy) >= 8) {
        ctx.setLineDash?.([3, 3]);
        ctx.strokeStyle = shapeColor;
        ctx.lineWidth = 1;
        ctx.globalAlpha = 0.72;
        ctx.beginPath();
        ctx.moveTo(s.x, s.y);
        ctx.lineTo(rx + pillW * 0.5, ry + pillH * 0.5);
        ctx.stroke();
        ctx.setLineDash?.([]);
      }
      ctx.globalAlpha = 1;
      ctx.fillStyle = pillBg;
      ctx.strokeStyle = isSelected || isDraft ? warnCol : cardBorder;
      ctx.lineWidth = isSelected || isDraft ? 1.25 : 1;
      ctx.beginPath();
      if (typeof ctx.roundRect === 'function') ctx.roundRect(rx, ry, pillW, pillH, 4);
      else ctx.rect(rx, ry, pillW, pillH);
      ctx.fill();
      ctx.stroke();
      ctx.textAlign = 'left';
      ctx.textBaseline = 'middle';
      const y1 = subLabel ? ry + 12.5 : ry + 12;
      let cursorX = rx + 8;
      if (idxTxt) {
        ctx.font = fontIdx;
        ctx.fillStyle = warnCol;
        ctx.fillText(idxTxt, cursorX, y1);
        cursorX += idxW + 6;
      }
      if (kindTxt) {
        ctx.font = fontSec;
        ctx.fillStyle = secondaryFg;
        ctx.fillText(kindTxt, cursorX, y1);
        cursorX += kw + 6;
      }
      ctx.font = fontPri;
      ctx.fillStyle = primaryFg;
      ctx.fillText(valTxt, cursorX, y1);
      if (subLabel) {
        ctx.font = fontSec;
        ctx.fillStyle = secondaryFg;
        ctx.fillText(subLabel, rx + 8, ry + 28.5);
      }
    }
    ctx.restore();
  }

  private _drawMeasurementsForCapture(
    ctx: CanvasRenderingContext2D,
    width: number,
    height: number,
    camera: CadCamera,
    theme: XCadBackgroundMode,
  ): void {
    const project = (wx: number, wy: number) => {
      const [x, y] = camera.worldToScreen(wx, wy);
      return { x, y };
    };
    this._measureShapes.forEach((shape, idx) => {
      this._drawMeasureOverlayItem(
        ctx,
        width,
        height,
        project,
        theme,
        shape._pts,
        Boolean(shape._closed),
        shape._lbl,
        shape._sub,
        false,
        shape._curve,
        false,
        shape,
        true,
        `M${idx + 1}`,
      );
    });
  }

  private _redrawOverlay(): void {
    if (this._disposed) return;
    if (this._selectedMeasureId && this._annEngine?.getSelectedId()) {
      this._clearMeasureSelection(false);
    }
    const ctx = this._overlayEl.getContext?.('2d');
    if (!ctx) return;
    const width = Math.max(1, Math.round(this._canvasEl.clientWidth || this._canvasEl.width || 1));
    const height = Math.max(1, Math.round(this._canvasEl.clientHeight || this._canvasEl.height || 1));
    if (this._overlayEl.width !== width) this._overlayEl.width = width;
    if (this._overlayEl.height !== height) this._overlayEl.height = height;
    ctx.clearRect(0, 0, width, height);

    const isLight = this._bgMode === 'light';
    const [, , , haloCol, pillBg, cardBorder, primaryFg, secondaryFg] =
      MEASURE_THEME[this._bgMode] ?? MEASURE_THEME.dark;
    const viewer = this._viewer;
    const project = (wx: number, wy: number) => viewer.wcsToScreen(wx, wy);

    const drawShape = (
      points: ReadonlyArray<{ x: number; y: number }>,
      closed: boolean,
      label?: string,
      subLabel?: string,
      dashed = false,
      curve?: ReadonlyArray<{ x: number; y: number }>,
      isDraft = false,
      shape?: MeasureOverlayShape,
      indexLabel?: string,
    ) =>
      this._drawMeasureOverlayItem(
        ctx,
        width,
        height,
        project,
        this._bgMode,
        points,
        closed,
        label,
        subLabel,
        dashed,
        curve,
        isDraft,
        shape,
        false,
        indexLabel,
      );

    this._measureShapes.forEach((shape, idx) => {
      drawShape(
        shape._pts,
        Boolean(shape._closed),
        shape._lbl,
        shape._sub,
        false,
        shape._curve,
        false,
        shape,
        `M${idx + 1}`,
      );
    });
    this._syncMeasureCapsule(width, height);
    if (this._measureTool === 'coordinate' && this._measureCursor && !this._measurePoints.length) {
      const coord = viewer.measureCoordinateAtWorld(this._measureCursor.x, this._measureCursor.y);
      const evRes = this._formatRawMeasure({
        _kind: 'coordinate',
        _space: coord.space,
        _rawX: coord.rawX,
        _rawY: coord.rawY,
      });
      drawShape([this._measureCursor], false, evRes._lbl, evRes._sub, false, undefined, true);
    } else if (this._measurePoints.length > 0) {
      const cur = this._measureCursor;
      const drawDraft = (
        pts: ReadonlyArray<{ x: number; y: number }>,
        closed = false,
        lbl?: string,
        sub?: string,
        dashed = true,
        curve?: ReadonlyArray<{ x: number; y: number }>,
      ) => drawShape(pts, closed, lbl, sub, dashed, curve, true);
      const ptsWithCur = cur ? [...this._measurePoints, cur] : this._measurePoints;
      if (this._measureTool === 'arc' && cur && this._measurePoints.length === 1) {
        const seg = viewer.measureLengthBetweenWorld(this._measurePoints[0]!, cur);
        const srcMm = resolveSpaceSourceMm(seg.space, viewer.getActiveSceneUnitMeta());
        const chord = seg.rawLength * srcMm * this._measureProportion;
        drawDraft(ptsWithCur, false, `${this._strings.measureArcChord} ${this._fmt(chord)} mm`);
      } else if (this._measureTool === 'arc' && cur && this._measurePoints.length === 2) {
        const evRes = this._evalMeasure('arc', ptsWithCur)!;
        drawDraft(this._measurePoints);
        drawDraft(ptsWithCur, false, evRes._lbl, evRes._sub, false, evRes._curve);
      } else if (
        cur &&
        ((this._measureTool === 'length' && this._measurePoints.length === 1) ||
          (this._measureTool === 'angle' && this._measurePoints.length === 2) ||
          (this._measureTool === 'area' && this._measurePoints.length >= 2))
      ) {
        const evRes = this._evalMeasure(this._measureTool, ptsWithCur);
        drawDraft(ptsWithCur, this._measureTool === 'area', evRes?._lbl, evRes?._sub);
      } else {
        drawDraft(ptsWithCur, false, undefined, undefined, cur !== null);
      }
    }
    this._annEngine?.renderOverlay(ctx);

    if (this._activeLayout && !this._activeUcsOff) {
      const ucs = computeUcsIconGeometry({
        isPaper: !this._activeLayout.isModel,
        rotationRad: viewer.getCamera().rotationRad,
        widthPx: width,
        heightPx: height,
      });
      if (ucs) {
        const tracePoly = (pts: ReadonlyArray<readonly [number, number]>) => {
          ctx.moveTo(pts[0]![0], pts[0]![1]);
          for (let i = 1; i < pts.length; i += 1) ctx.lineTo(pts[i]![0], pts[i]![1]);
          ctx.closePath();
        };
        ctx.save();
        ctx.lineCap = 'round';
        ctx.lineJoin = 'miter';
        ctx.lineWidth = 1.35;
        if (ucs.kind === 'paper') {
          const paperCol = isLight ? '#2563eb' : '#60a5fa';
          ctx.beginPath();
          tracePoly(ucs.outerTriangle);
          tracePoly(ucs.innerTriangle);
          ctx.fillStyle = paperCol;
          ctx.globalAlpha = 0.14;
          ctx.fill('evenodd');
          ctx.globalAlpha = 0.96;
          ctx.strokeStyle = paperCol;
          ctx.beginPath();
          tracePoly(ucs.outerTriangle);
          tracePoly(ucs.innerTriangle);
          tracePoly(ucs.cornerSquare);
          ctx.stroke();
        } else {
          ctx.strokeStyle = secondaryFg;
          ctx.globalAlpha = 0.96;
          ctx.beginPath();
          tracePoly(ucs.originSquare);
          for (const ax of [ucs.xAxis, ucs.yAxis]) {
            ctx.moveTo(ax.start[0], ax.start[1]);
            ctx.lineTo(ax.tip[0], ax.tip[1]);
            ctx.moveTo(ax.arrowLeft[0], ax.arrowLeft[1]);
            ctx.lineTo(ax.tip[0], ax.tip[1]);
            ctx.lineTo(ax.arrowRight[0], ax.arrowRight[1]);
          }
          ctx.stroke();
          ctx.fillStyle = primaryFg;
          ctx.font = `500 11px ${SANS_FONT}`;
          ctx.textAlign = 'center';
          ctx.textBaseline = 'middle';
          ctx.fillText('X', ucs.xAxis.labelPos[0], ucs.xAxis.labelPos[1]);
          ctx.fillText('Y', ucs.yAxis.labelPos[0], ucs.yAxis.labelPos[1]);
        }
        ctx.restore();
      }
    }

    if (this._hoverSnap && viewer.getSnapSettings().enabled) {
      const s = viewer.wcsToScreen(this._hoverSnap.x, this._hoverSnap.y);
      const sx = Math.round(s.x) + 0.5;
      const sy = Math.round(s.y) + 0.5;
      const amber = isLight ? '#d97706' : '#f59e0b';
      ctx.save();
      ctx.lineJoin = 'miter';
      ctx.lineCap = 'square';
      traceSdkSnapReticle(ctx, this._hoverSnap.kind, sx, sy);
      ctx.strokeStyle = haloCol;
      ctx.lineWidth = 3.5;
      ctx.stroke();
      traceSdkSnapReticle(ctx, this._hoverSnap.kind, sx, sy);
      ctx.strokeStyle = amber;
      ctx.lineWidth = 1.75;
      ctx.stroke();
      const snapLabel = this._strings.snapKinds[this._hoverSnap.kind];
      if (snapLabel) {
        ctx.font = `500 11px ${SANS_FONT}`;
        const boxW = Math.ceil((ctx.measureText ? ctx.measureText(snapLabel).width : snapLabel.length * 11) + 12);
        const boxH = 20;
        let bx = Math.round(sx + 12);
        let by = Math.round(sy - boxH - 10);
        if (bx + boxW > width - 8) bx = Math.round(sx - 12 - boxW);
        if (by < 8) by = Math.round(sy + 12);
        ctx.fillStyle = pillBg;
        ctx.strokeStyle = cardBorder;
        ctx.lineWidth = 1;
        ctx.fillRect(bx, by, boxW, boxH);
        ctx.strokeRect(bx + 0.5, by + 0.5, boxW - 1, boxH - 1);
        ctx.fillStyle = primaryFg;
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
    this._stopMeasureDrag();
    this._clearMeasureSelection(false);
    this._resizeObserver?.disconnect();
    this._resizeObserver = null;
    for (const [t, f, c] of this._canvasEvs) {
      this._canvasEl.removeEventListener(t, f, c ? { capture: true } : undefined);
    }
    const ownerDoc = this._stageEl.ownerDocument ?? document;
    ownerDoc.removeEventListener('keydown', this._handleKeyDown);
    ownerDoc.removeEventListener('fullscreenchange', this._handleFullscreenChange);
    this._hud.dispose();
    this._annEngine.dispose();
    this._tips.dispose();
    this._viewer.dispose();
    this._stageEl.remove();
    this._listeners.clear();
    this._layouts = [];
    this._measurePoints = [];
    this._measureShapes = [];
    this._layoutProportions.clear();
    this._activeLayout = null;
    this._activeUcsOff = false;
    this._measureCursor = null;
    this._hoverSnap = null;
  }
}
