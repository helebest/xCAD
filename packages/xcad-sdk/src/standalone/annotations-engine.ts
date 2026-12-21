import { WasmMarkupEngine, ensureCoreInitialized, xcad_markup_hit_test } from 'xcad-wasm-worker';
import { buildMarkupParams, isReviewLeaderV2Params } from '../markup/params.js';
import {
  MARKUP_KIND_CODE,
  MARKUP_SEMANTIC_COLORS,
  MARKUP_STROKE_WIDTHS,
  STAMP_PRESETS,
  type MarkupGripHandle,
  type MarkupGripKind,
  type MarkupKind,
  type MarkupReviewRegionShape,
  type MarkupTextBorderStyle,
  type StampPresetId,
} from '../markup/types.js';
import type { XCadViewer } from '../viewer.js';
import {
  DEFAULT_SDK_STAMP_CATALOG,
  XCadAnnotationPopovers,
  type InlineEditorLayout,
} from './annotation-popovers.js';
import type { XCadSdkStrings } from './i18n.js';
import type {
  XCadAnnotationAttachment,
  XCadAnnotationChangeEvent,
  XCadAnnotationEnvelope,
  XCadAnnotationsController,
  XCadBackgroundMode,
  XCadLayoutInfo,
  XCadPhotoPinHooks,
  XCadReviewHookContext,
  XCadReviewHooks,
  XCadStampData,
  XCadStampHooks,
  XCadTextHooks,
} from './types.js';

export const SDK_ANNOTATION_COLORS = MARKUP_SEMANTIC_COLORS;
export const SDK_ANNOTATION_LINE_WIDTHS = MARKUP_STROKE_WIDTHS;

/** Single source of truth for the 8 semantic markup colors across Dark / Light / Eye-Care Gray. */
const THEME_PALETTE: Readonly<Record<XCadBackgroundMode, readonly string[]>> = {
  dark: ['#f87171', '#fbbf24', '#eab308', '#34d399', '#22d3ee', '#60a5fa', '#c084fc', '#f2f4f8'],
  light: ['#dc2626', '#d97706', '#ca8a04', '#059669', '#0891b2', '#2563eb', '#7c3aed', '#14171f'],
  gray: ['#fb7185', '#f5c249', '#facc15', '#4ade80', '#38bdf8', '#60a5fa', '#c084fc', '#eef1f5'],
};

const FALLBACK_PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
const activeStageByDoc = new WeakMap<Document, HTMLElement>();

const getOwnerDoc = (el: HTMLElement): Document | null =>
  el.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
const stopEvent = (ev: Event): void => ev.stopImmediatePropagation?.();

export function applyMarkupThemeVars(stageEl: HTMLElement, mode: XCadBackgroundMode): void {
  const palette = THEME_PALETTE[mode] ?? THEME_PALETTE.dark;
  if (typeof stageEl.style?.setProperty === 'function') {
    for (let i = 0; i < SDK_ANNOTATION_COLORS.length; i += 1) {
      stageEl.style.setProperty(`--m-${SDK_ANNOTATION_COLORS[i]!}`, palette[i]!);
    }
  }
}

function isTargetInsideNode(root: unknown, target: unknown): boolean {
  let cur: unknown = target;
  while (cur && typeof cur === 'object') {
    if (cur === root) return true;
    cur = (cur as { parentNode?: unknown }).parentNode;
  }
  return false;
}

export function markActiveSdkStage(stageEl: HTMLElement): void {
  const doc = getOwnerDoc(stageEl);
  if (doc) activeStageByDoc.set(doc, stageEl);
}

export function releaseSdkStageIfOutside(stageEl: HTMLElement, evTarget?: EventTarget | null): void {
  if (!evTarget || isTargetInsideNode(stageEl, evTarget)) return;
  const doc = getOwnerDoc(stageEl);
  if (doc && activeStageByDoc.get(doc) === stageEl) {
    activeStageByDoc.delete(doc);
  }
}

export function hasSdkKeyboardOwnership(stageEl: HTMLElement, evTarget?: EventTarget | null): boolean {
  if (evTarget && isTargetInsideNode(stageEl, evTarget)) return true;
  const doc = getOwnerDoc(stageEl);
  if (!doc || activeStageByDoc.get(doc) !== stageEl) return false;
  const activeEl = (doc as { activeElement?: unknown }).activeElement;
  if (
    activeEl &&
    activeEl !== (doc as { body?: unknown }).body &&
    activeEl !== (doc as { documentElement?: unknown }).documentElement &&
    !isTargetInsideNode(stageEl, activeEl)
  ) {
    return false;
  }
  if (
    evTarget &&
    evTarget !== doc &&
    evTarget !== (doc as { body?: unknown }).body &&
    evTarget !== (doc as { documentElement?: unknown }).documentElement &&
    !isTargetInsideNode(stageEl, evTarget)
  ) {
    return false;
  }
  return true;
}

export function isStageActiveForDoc(stageEl: HTMLElement, evTarget?: EventTarget | null): boolean {
  if (
    evTarget &&
    typeof evTarget === 'object' &&
    'closest' in evTarget &&
    typeof (evTarget as Element).closest === 'function'
  ) {
    const targetStage = (evTarget as Element).closest('.xcad-sdk-stage');
    if (targetStage && targetStage !== stageEl) return false;
  }
  const doc = getOwnerDoc(stageEl);
  const activeStage = doc ? activeStageByDoc.get(doc) : undefined;
  return !activeStage || activeStage === stageEl;
}

export function clearActiveSdkStage(stageEl: HTMLElement): void {
  const doc = getOwnerDoc(stageEl);
  if (doc && activeStageByDoc.get(doc) === stageEl) activeStageByDoc.delete(doc);
}

/**
 * Proxy-safe deep clone for host envelopes (handles Vue reactive Proxies without DataCloneError).
 */
function safeCloneDeep<T>(value: T): T {
  if (value === null || typeof value !== 'object') return value;
  if (typeof structuredClone === 'function') {
    try {
      return structuredClone(value);
    } catch {
      // Fallback for Proxy / reactive objects or non-cloneable host wrappers.
    }
  }
  if (Array.isArray(value)) {
    return value.map((item) => safeCloneDeep(item)) as unknown as T;
  }
  const cloned: Record<string, unknown> = {};
  for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
    cloned[key] = safeCloneDeep(entry);
  }
  return cloned as T;
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!target || typeof target !== 'object') return false;
  const elem = target as { tagName?: string; isContentEditable?: boolean };
  const tag = (elem.tagName ?? '').toUpperCase();
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || Boolean(elem.isContentEditable);
}

function resolveColorHex(color: string | undefined, theme: XCadBackgroundMode = 'dark'): string {
  const palette = THEME_PALETTE[theme] ?? THEME_PALETTE.dark;
  const idx = color ? (SDK_ANNOTATION_COLORS as readonly string[]).indexOf(color) : 0;
  return idx >= 0 ? palette[idx]! : color!;
}

/** Resolves a zero-based `STAMP_PRESET_CODE` back to its display label. */
function resolveStampLabelFromCode(code: number): string {
  const preset = STAMP_PRESETS.find((item) => item.code === Math.round(code));
  if (preset) {
    return DEFAULT_SDK_STAMP_CATALOG.find((item) => item.id === preset.id)?.label ?? preset.label;
  }
  return DEFAULT_SDK_STAMP_CATALOG[0]?.label ?? '合格';
}

function resolveEnvelopeKind(env: XCadAnnotationEnvelope): MarkupKind {
  const raw = env.content?.kind ?? env.kind;
  return raw && MARKUP_KIND_CODE[raw] ? raw : 'rect';
}

function resolveEnvelopePhotos(env: XCadAnnotationEnvelope): XCadAnnotationAttachment[] {
  const list = env.content?.attachments ?? env.content?.photos;
  return Array.isArray(list) ? list : [];
}

function matchesActiveScene(
  env: XCadAnnotationEnvelope,
  activeLayout: XCadLayoutInfo | null,
  activeFileId: string | null,
): boolean {
  const envFileId = typeof env.fileId === 'string' ? env.fileId.trim() : '';
  if (envFileId && activeFileId && envFileId !== activeFileId) return false;
  if (!activeLayout) return true;
  const globalName = (env.layoutGlobalName ?? env.content?.layoutGlobalName ?? '').trim();
  const handle = (env.layoutHandle ?? env.content?.layoutHandle ?? '').trim();
  const name = (env.layoutName ?? env.content?.layoutName ?? '').trim();
  if (!globalName && !handle && !name) return true;
  if (globalName && globalName.toLowerCase() === activeLayout.globalName.toLowerCase()) return true;
  if (
    handle &&
    activeLayout.handle &&
    activeLayout.handle !== '0' &&
    handle.toUpperCase() === activeLayout.handle.toUpperCase()
  ) {
    return true;
  }
  return Boolean(
    name &&
      (name === activeLayout.nickName ||
        name.toLowerCase() === activeLayout.globalName.toLowerCase()),
  );
}

function computeParamsBbox(params: readonly number[], kind: MarkupKind): [number, number, number, number] {
  if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
    let minX = Math.min(params[4]!, params[6]!);
    let minY = Math.min(params[5]!, params[7]!);
    let maxX = Math.max(params[4]!, params[6]!);
    let maxY = Math.max(params[5]!, params[7]!);
    const shapeCode = Math.round(params[2] ?? 1);
    if ((shapeCode === 5 || shapeCode === 6) && params.length === 12) {
      const cx = params[8]!;
      const cy = params[9]!;
      const rx = Math.abs(params[10]!);
      const ry = Math.abs(params[11]!);
      return [Math.min(minX, cx - rx), Math.min(minY, cy - ry), Math.max(maxX, cx + rx), Math.max(maxY, cy + ry)];
    }
    for (let i = 8; i + 1 < params.length; i += 2) {
      minX = Math.min(minX, params[i]!);
      maxX = Math.max(maxX, params[i]!);
      minY = Math.min(minY, params[i + 1]!);
      maxY = Math.max(maxY, params[i + 1]!);
    }
    return [minX, minY, maxX, maxY];
  }
  if (kind === 'rev-cloud-leader' && params.length >= 7 && params.length < 11) {
    return [
      Math.min(params[3]!, params[5]!),
      Math.min(params[4]!, params[6]!),
      Math.max(params[3]!, params[5]!),
      Math.max(params[4]!, params[6]!),
    ];
  }
  if ((kind === 'circle' || kind === 'photo-pin' || kind === 'stamp') && params.length >= 3) {
    const r = Math.abs(params[2]!);
    return [
      params[0]! - r,
      params[1]! - r,
      params[0]! + r,
      params[1]! + r * (kind === 'photo-pin' ? 2.55 : 1),
    ];
  }
  if (kind === 'ellipse' && params.length >= 4) {
    const rx = Math.abs(params[2]!);
    const ry = Math.abs(params[3]!);
    return [params[0]! - rx, params[1]! - ry, params[0]! + rx, params[1]! + ry];
  }
  const skip =
    kind === 'rev-cloud-rect' ||
    kind === 'rev-cloud-poly' ||
    kind === 'arrow' ||
    kind === 'highlighter' ||
    kind === 'freehand'
      ? 1
      : kind === 'leader-arrow' || kind === 'leader-ortho'
        ? 2
        : kind === 'rev-cloud-leader'
          ? params.length >= 11
            ? 5
            : 3
          : 0;
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;
  const end = kind === 'text' ? Math.min(params.length, 4) : params.length;
  for (let i = skip; i + 1 < end; i += 2) {
    const x = params[i]!;
    const y = params[i + 1]!;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  return Number.isFinite(minX) ? [minX, minY, maxX, maxY] : [0, 0, 0, 0];
}

function cropRegionPng(
  viewer: XCadViewer,
  canvasEl: HTMLCanvasElement,
  stageEl: HTMLElement,
  bbox: [number, number, number, number],
): string {
  try {
    const topLeft = viewer.wcsToScreen(bbox[0], bbox[3]);
    const botRight = viewer.wcsToScreen(bbox[2], bbox[1]);
    const cssW = Math.max(1, canvasEl.clientWidth || canvasEl.width || 1);
    const cssH = Math.max(1, canvasEl.clientHeight || canvasEl.height || 1);
    const scaleX = (canvasEl.width || cssW) / cssW;
    const scaleY = (canvasEl.height || cssH) / cssH;
    const x0 = Math.max(0, Math.floor((Math.min(topLeft.x, botRight.x) - 16) * scaleX));
    const y0 = Math.max(0, Math.floor((Math.min(topLeft.y, botRight.y) - 16) * scaleY));
    const x1 = Math.min(canvasEl.width || cssW, Math.ceil((Math.max(topLeft.x, botRight.x) + 16) * scaleX));
    const y1 = Math.min(canvasEl.height || cssH, Math.ceil((Math.max(topLeft.y, botRight.y) + 16) * scaleY));
    const w = Math.max(1, x1 - x0);
    const h = Math.max(1, y1 - y0);
    const offscreen = (stageEl.ownerDocument ?? document).createElement('canvas');
    offscreen.width = Math.min(640, w);
    offscreen.height = Math.min(480, h);
    const ctx = offscreen.getContext?.('2d');
    if (!ctx || typeof offscreen.toDataURL !== 'function') return FALLBACK_PNG;
    ctx.drawImage(canvasEl, x0, y0, w, h, 0, 0, offscreen.width, offscreen.height);
    const dataUrl = offscreen.toDataURL('image/png');
    return dataUrl.startsWith('data:image/png') ? dataUrl : FALLBACK_PNG;
  } catch {
    return FALLBACK_PNG;
  }
}

const dist2d = (a: readonly [number, number], b: readonly [number, number]): number =>
  Math.hypot(a[0] - b[0], a[1] - b[1]);

const withSavedCtx = (ctx: CanvasRenderingContext2D, drawFn: () => void): void => {
  ctx.save();
  drawFn();
  ctx.restore();
};

function strokeSegments(
  viewer: XCadViewer,
  ctx: CanvasRenderingContext2D,
  segs: Float64Array,
  color: string,
  lineWidth: number,
  dashed: boolean,
  alpha = 1,
): void {
  withSavedCtx(ctx, () => {
    ctx.strokeStyle = color;
    ctx.lineWidth = lineWidth;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    ctx.globalAlpha = alpha;
    if (dashed) ctx.setLineDash([6, 4]);
    ctx.beginPath();
    for (let i = 0; i + 3 < segs.length; i += 4) {
      const a = viewer.wcsToScreen(segs[i]!, segs[i + 1]!);
      const b = viewer.wcsToScreen(segs[i + 2]!, segs[i + 3]!);
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
    }
    ctx.stroke();
  });
}

function drawMultilineLabel(
  ctx: CanvasRenderingContext2D,
  color: string,
  text: string,
  x: number,
  y: number,
  align: CanvasTextAlign = 'left',
  verticalCenter = true,
): void {
  const lines = text.split(/\r?\n/);
  const startY = verticalCenter && lines.length > 1 ? y - (lines.length - 1) * 8.5 : y;
  withSavedCtx(ctx, () => {
    ctx.font = '500 13px sans-serif';
    ctx.fillStyle = color;
    ctx.textAlign = align;
    for (let i = 0; i < lines.length; i += 1) {
      ctx.fillText(lines[i]!, x, startY + i * 17);
    }
  });
}

interface TessellatedMarkup {
  lines: Float64Array;
  fills: Float64Array;
  grips: MarkupGripHandle[];
}

function drawMarkupEntity(
  viewer: XCadViewer,
  ctx: CanvasRenderingContext2D,
  kind: MarkupKind,
  params: readonly number[],
  tess: TessellatedMarkup | null,
  color: string,
  lineWidthPx: number,
  text: string,
  stampTitle: string | undefined,
  attachmentCount: number,
  isSelected: boolean,
  isDraft: boolean,
  suppressTextBox: boolean,
): void {
  const lw = Math.max(1, Math.min(10, lineWidthPx)) + (isSelected ? 0.8 : 0);
  if (tess) {
    if (tess.fills.length >= 6) {
      withSavedCtx(ctx, () => {
        ctx.fillStyle = color;
        ctx.globalAlpha =
          kind === 'highlighter' ? 0.28 : kind === 'text' ? 0.14 : isDraft ? 0.65 : 0.92;
        ctx.beginPath();
        for (let i = 0; i + 5 < tess.fills.length; i += 6) {
          const a = viewer.wcsToScreen(tess.fills[i]!, tess.fills[i + 1]!);
          const b = viewer.wcsToScreen(tess.fills[i + 2]!, tess.fills[i + 3]!);
          const c = viewer.wcsToScreen(tess.fills[i + 4]!, tess.fills[i + 5]!);
          ctx.moveTo(a.x, a.y);
          ctx.lineTo(b.x, b.y);
          ctx.lineTo(c.x, c.y);
          ctx.closePath();
        }
        ctx.fill();
      });
    }
    if (tess.lines.length >= 4 && kind !== 'highlighter') {
      strokeSegments(viewer, ctx, tess.lines, color, lw, isDraft);
    }
  }

  if (kind === 'text' && params.length >= 4) {
    const tl = viewer.wcsToScreen(Math.min(params[0]!, params[2]!), Math.max(params[1]!, params[3]!));
    drawMultilineLabel(ctx, color, text || 'Text', tl.x + 4, tl.y + 14, 'left', false);
  } else if ((kind === 'leader-arrow' || kind === 'leader-ortho') && params.length >= 6 && text) {
    const landX = params[params.length - 2]!;
    const landY = params[params.length - 1]!;
    const tipX = params[2]!;
    const dir = landX >= tipX ? 1 : -1;
    const landScreen = viewer.wcsToScreen(landX, landY);
    drawMultilineLabel(
      ctx,
      color,
      text,
      landScreen.x + dir * 6,
      landScreen.y - 4,
      dir >= 0 ? 'left' : 'right',
    );
  } else if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
    const x0 = Math.min(params[4]!, params[6]!);
    const x1 = Math.max(params[4]!, params[6]!);
    const y0 = Math.min(params[5]!, params[7]!);
    const y1 = Math.max(params[5]!, params[7]!);
    const borderCode = Math.round(params[3] ?? 0);
    const c00 = viewer.wcsToScreen(x0, y0);
    const c10 = viewer.wcsToScreen(x1, y0);
    const c11 = viewer.wcsToScreen(x1, y1);
    const c01 = viewer.wcsToScreen(x0, y1);
    if (!suppressTextBox && (borderCode === 0 || borderCode === 1)) {
      withSavedCtx(ctx, () => {
        ctx.strokeStyle = color;
        ctx.lineWidth = lw;
        ctx.lineJoin = 'round';
        ctx.lineCap = 'round';
        ctx.beginPath();
        ctx.moveTo(c00.x, c00.y);
        ctx.lineTo(c10.x, c10.y);
        if (borderCode === 0) {
          ctx.lineTo(c11.x, c11.y);
          ctx.lineTo(c01.x, c01.y);
          ctx.closePath();
        }
        ctx.stroke();
      });
    }
    if (text) {
      drawMultilineLabel(
        ctx,
        color,
        text,
        (c00.x + c10.x + c11.x + c01.x) * 0.25,
        (c00.y + c10.y + c11.y + c01.y) * 0.25,
        'center',
      );
    }
  } else if (kind === 'rev-cloud-leader' && params.length >= 9 && text) {
    let centerX: number;
    let landX: number;
    let landY: number;
    if (params.length >= 11) {
      landX = params[3]!;
      landY = params[4]!;
      let sumX = 0;
      let count = 0;
      for (let i = 5; i + 1 < params.length; i += 2) {
        sumX += params[i]!;
        count += 1;
      }
      centerX = count > 0 ? sumX / count : landX;
    } else {
      centerX = 0.5 * (params[3]! + params[5]!);
      landX = params[7]!;
      landY = params[8]!;
    }
    const dir = landX >= centerX ? 1 : -1;
    const landScreen = viewer.wcsToScreen(landX, landY);
    drawMultilineLabel(
      ctx,
      color,
      text,
      landScreen.x + dir * 6,
      landScreen.y - 4,
      dir >= 0 ? 'left' : 'right',
    );
  } else if (kind === 'stamp' && params.length >= 5) {
    const center = viewer.wcsToScreen(params[0]!, params[1]!);
    withSavedCtx(ctx, () => {
      ctx.fillStyle = color;
      ctx.font = '600 14px sans-serif';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(stampTitle || text || resolveStampLabelFromCode(params[4]!), center.x, center.y);
    });
  } else if (kind === 'photo-pin' && params.length >= 3) {
    const r = Math.max(1e-4, Math.abs(params[2]!));
    const head = viewer.wcsToScreen(params[0]!, params[1]! + 1.55 * r);
    const radiusPx = Math.max(10, Math.min(28, r * viewer.getCamera().scale));
    withSavedCtx(ctx, () => {
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.4;
      const boxW = Math.max(8, radiusPx * 0.85);
      ctx.strokeRect(head.x - boxW * 0.5, head.y - boxW * 0.34, boxW, boxW * 0.68);
      if (attachmentCount > 0) {
        const badgeX = head.x + radiusPx * 0.75;
        const badgeY = head.y - radiusPx * 0.75;
        ctx.beginPath();
        ctx.arc(badgeX, badgeY, 8, 0, Math.PI * 2);
        ctx.fillStyle = color;
        ctx.fill();
        ctx.fillStyle = '#fff';
        ctx.font = '600 10px sans-serif';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(String(attachmentCount), badgeX, badgeY + 0.5);
      }
      if (text) {
        ctx.fillStyle = color;
        ctx.font = '500 12px sans-serif';
        ctx.fillText(text, head.x + radiusPx + 6, head.y + 4);
      }
    });
  }
}

export interface AnnotationsEngineDeps {
  _stageEl: HTMLElement;
  _canvasEl: HTMLCanvasElement;
  _viewer: XCadViewer;
  _strings: XCadSdkStrings;
  _allowAnnotationModify: boolean;
  _getActiveLayout: () => XCadLayoutInfo | null;
  _getActiveFileId: () => string | null;
  _getThemeMode?: () => XCadBackgroundMode;
  _onAnnotationChange: (ev: XCadAnnotationChangeEvent) => void;
  _requestRedraw: () => void;
  _showToast: (msg: string) => void;
  _onActiveToolChange?: (kind: MarkupKind | null) => void;
  _onStageHintChange?: (hintKey: string | null) => void;
}

interface GripDragState {
  id: string;
  gripId: number;
  origParams: number[];
  previewParams: number[];
}

interface InlineDraftState {
  kind: MarkupKind;
  params: number[];
  regionPts?: Array<[number, number]>;
  regionShape?: MarkupReviewRegionShape;
  borderStyle?: MarkupTextBorderStyle;
  anchorWorld: [number, number];
}

export class XCadAnnotationsEngine implements XCadAnnotationsController {
  private readonly _deps: AnnotationsEngineDeps;
  private _wasmEngine: WasmMarkupEngine | null = null;
  private _gripDrag: GripDragState | null = null;
  private readonly _popovers: XCadAnnotationPopovers;
  private readonly _store: XCadAnnotationEnvelope[] = [];
  private readonly _byId = new Map<string, XCadAnnotationEnvelope>();

  private _visible = true;
  private _activeTool: MarkupKind | null = null;
  private _activeColor: string = SDK_ANNOTATION_COLORS[0] ?? 'red';
  private _activeLineWidth = 2;
  private _reviewShape: MarkupReviewRegionShape = 'rect-cloud';
  private _reviewBorder: MarkupTextBorderStyle = 'all-border';
  private _reviewOptionsExplicit = false;
  private _selectedStamp: XCadStampData | null = null;
  private _selectedId: string | null = null;
  private _idSeq = 0;
  private _flowGen = 0;

  private _draftPoints: Array<[number, number]> = [];
  private _draftCursor: [number, number] | null = null;
  private _freehandPointerId: number | null = null;
  private _cloudDrag: {
    pointerId: number;
    startX: number;
    startY: number;
    moved: boolean;
    isFreehand: boolean;
    points: Array<[number, number]>;
  } | null = null;
  private _pendingCloudLoop: Array<[number, number]> | null = null;
  private _inlineDraft: InlineDraftState | null = null;
  private _gripPointerId: number | null = null;
  private _suppressNextClick = false;
  private _disposed = false;

  private _pendingTextConfirm: ((text: string) => void) | null = null;
  private _pendingReviewConfirm: ((text: string) => void) | null = null;
  private _pendingStampConfirm: ((data: XCadStampData) => void) | null = null;
  private _pendingStampAwaitsHostHook = false;

  canSelectAnnotation?: (item: XCadAnnotationEnvelope) => boolean;
  readonly textHooks: XCadTextHooks;
  readonly reviewHooks: XCadReviewHooks;
  readonly stampHooks: XCadStampHooks;
  readonly photoPinHooks: XCadPhotoPinHooks;

  private readonly _canvasEvents: ReadonlyArray<[string, EventListener]>;
  private readonly _handleActivateStage: () => void;
  private readonly _handleDocInteract: (ev: Event) => void;
  private readonly _handleKeyDown: (ev: KeyboardEvent) => void;

  constructor(deps: AnnotationsEngineDeps) {
    this._deps = deps;
    this._popovers = new XCadAnnotationPopovers(deps._stageEl, deps._strings);
    this.textHooks = { setText: (text) => this._pendingTextConfirm?.(text) };
    this.reviewHooks = { setText: (text) => this._pendingReviewConfirm?.(text) };
    this.stampHooks = { setStampData: (data) => this._pendingStampConfirm?.(data) };
    this.photoPinHooks = {};

    this._handleActivateStage = () => markActiveSdkStage(deps._stageEl);
    this._handleDocInteract = (ev) => releaseSdkStageIfOutside(deps._stageEl, ev.target);
    this._handleKeyDown = (ev) => this._onKeyDown(ev);
    this._canvasEvents = [
      ['pointerdown', (e) => this._onPointerDown(e as PointerEvent)],
      ['pointermove', (e) => this._onPointerMove(e as PointerEvent)],
      ['pointerup', (e) => this._onPointerUp(e as PointerEvent)],
      ['pointercancel', (e) => this._onPointerCancel(e as PointerEvent)],
      ['click', (e) => this._onClick(e as MouseEvent)],
      ['dblclick', (e) => this._onDblClick(e as MouseEvent)],
    ];
    this._bindEvents(true);
    void ensureCoreInitialized().then(() => {
      if (!this._disposed) {
        this._ensureWasmEngine();
        this._redraw();
      }
    });
  }

  private _bindEvents(attach: boolean): void {
    const method = attach ? 'addEventListener' : 'removeEventListener';
    const { _stageEl: stageEl, _canvasEl: canvasEl } = this._deps;
    const captureOpts = { capture: true } as const;
    stageEl[method]('pointerdown', this._handleActivateStage, captureOpts);
    stageEl[method]('focusin', this._handleActivateStage, captureOpts);
    for (const [eventName, handler] of this._canvasEvents) {
      canvasEl[method](eventName, handler, captureOpts);
    }
    const doc = stageEl.ownerDocument ?? document;
    doc[method]('pointerdown', this._handleDocInteract, captureOpts);
    doc[method]('focusin', this._handleDocInteract, captureOpts);
    doc[method]('keydown', this._handleKeyDown as EventListener);
  }

  private _currentWorldScale(): number {
    return Math.max(1e-4, 12 / Math.max(1e-6, this._deps._viewer.getCamera().scale));
  }

  private _buildParams(
    kind: MarkupKind,
    points: ReadonlyArray<readonly [number, number]>,
    extra?: Omit<NonNullable<Parameters<typeof buildMarkupParams>[2]>, 'worldUnitScale'>,
  ): number[] {
    return buildMarkupParams(kind, points, { worldUnitScale: this._currentWorldScale(), ...extra });
  }

  private _redraw(): void {
    this._deps._requestRedraw();
  }

  private _emitHint(hintKey: string | null): void {
    this._deps._onStageHintChange?.(hintKey);
  }

  private _clearSelection(): void {
    this._selectedId = null;
    this._gripDrag = null;
    this._popovers.hideCapsule();
  }

  private _clearDraft(): void {
    this._draftPoints = [];
    this._draftCursor = null;
    this._freehandPointerId = null;
    this._cloudDrag = null;
    this._pendingCloudLoop = null;
    this._inlineDraft = null;
    this._emitHint(null);
  }

  private _cancelPendingFlows(): void {
    this._flowGen += 1;
    this._pendingTextConfirm = null;
    this._pendingReviewConfirm = null;
    this._pendingStampConfirm = null;
    this._pendingStampAwaitsHostHook = false;
    this._inlineDraft = null;
    this._popovers.closeCard();
    this._emitHint(null);
  }

  private _textBoxWcsAround(
    anchorWorld: [number, number],
    boxPx: { widthPx: number; heightPx: number },
  ): [number, number, number, number] {
    const scale = Math.max(1e-6, this._deps._viewer.getCamera().scale);
    const halfW = (boxPx.widthPx * 0.5) / scale;
    const halfH = (boxPx.heightPx * 0.5) / scale;
    return [
      anchorWorld[0] - halfW,
      anchorWorld[1] - halfH,
      anchorWorld[0] + halfW,
      anchorWorld[1] + halfH,
    ];
  }

  private _textBoxWcsTopLeft(
    anchorWorld: [number, number],
    boxPx: { widthPx: number; heightPx: number },
  ): number[] {
    const scale = Math.max(1e-6, this._deps._viewer.getCamera().scale);
    const widthWcs = boxPx.widthPx / scale;
    const heightWcs = boxPx.heightPx / scale;
    // MarkupKind::Text requires >= 5 params ([x0, y0, x1, y1, borderFlag]; 0 = borderless).
    return [anchorWorld[0], anchorWorld[1] - heightWcs, anchorWorld[0] + widthWcs, anchorWorld[1], 0];
  }

  private _ensureWasmEngine(): WasmMarkupEngine | null {
    if (this._disposed) return null;
    if (!this._wasmEngine) {
      try {
        this._wasmEngine = new WasmMarkupEngine();
      } catch {
        return null;
      }
    }
    return this._wasmEngine;
  }

  private _tessellate(kind: MarkupKind, params: readonly number[]): TessellatedMarkup | null {
    const engine = this._ensureWasmEngine();
    const code = MARKUP_KIND_CODE[kind];
    if (!engine || !code || !engine.tessellate(code, new Float64Array(params))) return null;
    const lines = engine.take_lines();
    const fills = engine.take_fills();
    const rawGrips = engine.take_grips();
    const grips: MarkupGripHandle[] = [];
    for (let i = 0; i + 3 < rawGrips.length; i += 4) {
      grips.push({
        x: rawGrips[i]!,
        y: rawGrips[i + 1]!,
        id: Math.round(rawGrips[i + 2]!),
        kind: Math.round(rawGrips[i + 3]!) as MarkupGripKind,
      });
    }
    return { lines, fills, grips };
  }

  get data(): XCadAnnotationEnvelope[] {
    return this._store.map((item) => safeCloneDeep(item));
  }

  show(list: readonly XCadAnnotationEnvelope[]): void {
    // Normalize all items before mutating store so a bad item never wipes existing annotations.
    const normalized = list.map((raw) => this._normalizeEnvelope(raw));
    this._store.length = 0;
    this._byId.clear();
    this._clearSelection();
    this._cancelPendingFlows();
    for (const item of normalized) {
      this._store.push(item);
      this._byId.set(item.localId, item);
    }
    this._redraw();
  }

  showIncrement(item: XCadAnnotationEnvelope): void {
    const normalized = this._normalizeEnvelope(item);
    const idx = this._store.findIndex((existing) => existing.localId === normalized.localId);
    if (idx >= 0) this._store[idx] = normalized;
    else this._store.push(normalized);
    this._byId.set(normalized.localId, normalized);
    this._redraw();
  }

  clear(): void {
    this._store.length = 0;
    this._byId.clear();
    this._clearSelection();
    this._clearDraft();
    this._cancelPendingFlows();
    this._redraw();
  }

  deleteAnnotation(localId: string): boolean {
    const idx = this._store.findIndex(
      (item) => item.localId === localId || item['annotationId'] === localId,
    );
    if (idx < 0) return false;
    const removed = this._store.splice(idx, 1)[0]!;
    this._byId.delete(removed.localId);
    if (this._gripDrag?.id === removed.localId) this._gripDrag = null;
    if (this._selectedId === removed.localId) {
      this._selectedId = null;
      this._popovers.hideCapsule();
    }
    this._redraw();
    return true;
  }

  setVisible(visible: boolean): void {
    this._visible = Boolean(visible);
    if (!this._visible) this._clearSelection();
    this._redraw();
  }

  isVisible(): boolean {
    return this._visible;
  }

  setActiveTool(kind: MarkupKind | null): void {
    if (kind !== null) markActiveSdkStage(this._deps._stageEl);
    this._activeTool = kind;
    this._suppressNextClick = false;
    if (kind !== 'stamp') this._selectedStamp = null;
    this._clearDraft();
    this._cancelPendingFlows();
    this._deps._onActiveToolChange?.(kind);
    this._redraw();
  }

  getActiveTool(): MarkupKind | null {
    return this._activeTool;
  }

  setColor(color: string): void {
    if (typeof color === 'string' && color.trim()) {
      this._activeColor = color.trim();
      if (this._inlineDraft) {
        this._popovers.updateInlineEditorStyle({
          colorHex: resolveColorHex(this._activeColor, this._deps._getThemeMode?.()),
        });
      }
      this._redraw();
    }
  }

  getColor(): string {
    return this._activeColor;
  }

  setLineWidth(px: number): void {
    if (Number.isFinite(px) && px > 0) {
      this._activeLineWidth = Math.max(1, Math.min(12, px));
      this._redraw();
    }
  }

  getLineWidth(): number {
    return this._activeLineWidth;
  }

  setReviewShape(shape: MarkupReviewRegionShape): void {
    this._reviewShape = shape;
    this._reviewOptionsExplicit = true;
    this._redraw();
  }

  getReviewShape(): MarkupReviewRegionShape {
    return this._reviewShape;
  }

  setReviewBorderStyle(style: MarkupTextBorderStyle): void {
    this._reviewBorder = style;
    this._reviewOptionsExplicit = true;
    if (this._inlineDraft?.kind === 'rev-cloud-leader') {
      this._inlineDraft.borderStyle = style;
      const box = this._popovers.updateInlineEditorStyle({ borderStyle: style });
      if (box && this._inlineDraft.regionPts) {
        this._inlineDraft.params = this._buildParams('rev-cloud-leader', this._inlineDraft.regionPts, {
          regionShape: this._inlineDraft.regionShape ?? this._reviewShape,
          borderStyle: style,
          textBoxWcs: this._textBoxWcsAround(this._inlineDraft.anchorWorld, box),
        });
      }
    }
    this._redraw();
  }

  getReviewBorderStyle(): MarkupTextBorderStyle {
    return this._reviewBorder;
  }

  setSelectedStamp(data: XCadStampData | null): void {
    this._selectedStamp = data ? { ...data } : null;
    // Never hijack a pending host `stampHooks.onStampPlaced` callback; only resolve built-in picker flow.
    if (data && this._pendingStampConfirm && !this._pendingStampAwaitsHostHook) {
      const resolveFn = this._pendingStampConfirm;
      this._pendingStampConfirm = null;
      resolveFn(data);
    }
  }

  getSelectedStamp(): XCadStampData | null {
    return this._selectedStamp ? { ...this._selectedStamp } : null;
  }

  getSelectedId(): string | null {
    return this._selectedId;
  }

  private _isSelectionBlocked(env: XCadAnnotationEnvelope): boolean {
    return Boolean(this.canSelectAnnotation && !this.canSelectAnnotation(safeCloneDeep(env)));
  }

  private _isInActiveScene(env: XCadAnnotationEnvelope): boolean {
    return matchesActiveScene(env, this._deps._getActiveLayout(), this._deps._getActiveFileId());
  }

  select(id: string | null): boolean {
    if (id === null) {
      this._clearSelection();
      this._redraw();
      return true;
    }
    const env = this._byId.get(id);
    if (!env || !this._isInActiveScene(env)) return false;
    if (this._isSelectionBlocked(env)) {
      this._clearSelection();
      this._redraw();
      return false;
    }
    markActiveSdkStage(this._deps._stageEl);
    this._selectedId = env.localId;
    this._positionSelectionCapsule(env);
    this._redraw();
    return true;
  }

  onLayoutChanged(): void {
    this._clearDraft();
    this._clearSelection();
    this._cancelPendingFlows();
    this._redraw();
  }

  onThemeChanged(): void {
    if (this._inlineDraft) {
      this._popovers.updateInlineEditorStyle({
        colorHex: resolveColorHex(this._activeColor, this._deps._getThemeMode?.()),
      });
    }
  }

  onCameraChanged(): void {
    if (this._inlineDraft) {
      const screen = this._deps._viewer.wcsToScreen(
        this._inlineDraft.anchorWorld[0],
        this._inlineDraft.anchorWorld[1],
      );
      this._popovers.updateInlineEditorStyle({ anchorPx: [screen.x, screen.y] });
    }
    if (!this._selectedId) return;
    const env = this._byId.get(this._selectedId);
    if (env && this._isInActiveScene(env)) this._positionSelectionCapsule(env);
    else this._popovers.hideCapsule();
  }

  private _mintLocalId(): string {
    return `xcad-ann-${Date.now()}-${++this._idSeq}`;
  }

  private _normalizeEnvelope(raw: XCadAnnotationEnvelope): XCadAnnotationEnvelope {
    const cloned = safeCloneDeep(raw);
    if (!cloned.localId || typeof cloned.localId !== 'string') {
      cloned.localId =
        typeof cloned['annotationId'] === 'string' && cloned['annotationId']
          ? String(cloned['annotationId'])
          : this._mintLocalId();
    }
    if (!cloned.content || typeof cloned.content !== 'object') {
      cloned.content = { kind: cloned.kind ?? 'rect', params: [0, 0, 10, 10] };
    }
    if (!Array.isArray(cloned.content.params)) cloned.content.params = [];
    return cloned;
  }

  _getLastDraftPoint(): { x: number; y: number } | null {
    const last = this._draftPoints[this._draftPoints.length - 1];
    return last ? { x: last[0], y: last[1] } : null;
  }

  private _eventToWorldAndScreen(
    ev: {
      clientX: number;
      clientY: number;
    },
    allowSnap = false,
  ): { world: [number, number]; screen: [number, number] } {
    const rect = this._deps._canvasEl.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    const raw = this._deps._viewer.screenToWcs(sx, sy);
    if (allowSnap) {
      const ref = this._getLastDraftPoint();
      const snap = this._deps._viewer.querySnapAtWorld(
        raw.x,
        raw.y,
        ref ? { basePointWorld: ref } : undefined,
      );
      if (snap) return { world: [snap.x, snap.y], screen: [sx, sy] };
    }
    return { world: [raw.x, raw.y], screen: [sx, sy] };
  }

  private _createEnvelopeAndEmit(
    kind: MarkupKind,
    params: number[],
    extraContent: Partial<XCadAnnotationEnvelope['content']> = {},
    localId?: string,
  ): XCadAnnotationEnvelope {
    const activeLayout = this._deps._getActiveLayout();
    const fileId = this._deps._getActiveFileId();
    const layoutFields = activeLayout
      ? {
          layoutName: activeLayout.nickName,
          layoutGlobalName: activeLayout.globalName,
          layoutHandle: activeLayout.handle,
        }
      : {};
    const envelope: XCadAnnotationEnvelope = {
      localId: localId ?? this._mintLocalId(),
      ...(fileId ? { fileId } : {}),
      kind,
      ...layoutFields,
      content: {
        kind,
        ...layoutFields,
        params: [...params],
        color: this._activeColor,
        lineWidthPx: this._activeLineWidth,
        ...extraContent,
      },
    };
    this._store.push(envelope);
    this._byId.set(envelope.localId, envelope);
    this._redraw();
    this._deps._onAnnotationChange({ action: 'add', data: safeCloneDeep(envelope) });
    return envelope;
  }

  private _deleteInteractive(id: string): boolean {
    const env = this._byId.get(id);
    if (!env || this._isSelectionBlocked(env)) return false;
    const snapshot = safeCloneDeep(env);
    const idx = this._store.findIndex((item) => item.localId === id);
    if (idx >= 0) this._store.splice(idx, 1);
    this._byId.delete(id);
    if (this._gripDrag?.id === id) this._gripDrag = null;
    if (this._selectedId === id) {
      this._selectedId = null;
      this._popovers.hideCapsule();
    }
    this._redraw();
    this._deps._onAnnotationChange({ action: 'delete', data: snapshot });
    return true;
  }

  private _hitTest(
    worldX: number,
    worldY: number,
  ): { id: string; target: 'grip' | 'body'; gripId: number } | null {
    if (!this._visible) return null;
    const tol = Math.max(1e-4, 10 / Math.max(1e-6, this._deps._viewer.getCamera().scale));
    const runHitTest = (env: XCadAnnotationEnvelope): Float64Array | null => {
      const code = MARKUP_KIND_CODE[resolveEnvelopeKind(env)];
      if (!code) return null;
      try {
        return xcad_markup_hit_test(code, new Float64Array(env.content.params), worldX, worldY, tol);
      } catch {
        return null;
      }
    };
    if (this._selectedId) {
      const selected = this._byId.get(this._selectedId);
      if (selected && this._isInActiveScene(selected)) {
        const res = runHitTest(selected);
        if (res && res.length >= 3 && res[0] === 1) {
          return { id: selected.localId, target: 'grip', gripId: Math.round(res[1]!) };
        }
      }
    }
    let best: { id: string; target: 'grip' | 'body'; gripId: number; dist: number } | null = null;
    for (let i = this._store.length - 1; i >= 0; i -= 1) {
      const env = this._store[i]!;
      if (!this._isInActiveScene(env)) continue;
      const res = runHitTest(env);
      if (res !== null) {
        if (res.length >= 3) {
          const target = res[0] === 1 ? 'grip' : 'body';
          const dist = res[2]!;
          if (
            !best ||
            (target === 'grip' && best.target !== 'grip') ||
            (target === best.target && dist < best.dist)
          ) {
            best = {
              id: env.localId,
              target,
              gripId: target === 'grip' ? Math.round(res[1]!) : -1,
              dist,
            };
          }
        }
        continue;
      }
      const [x0, y0, x1, y1] = computeParamsBbox(env.content.params, resolveEnvelopeKind(env));
      if (!best && worldX >= x0 - tol && worldX <= x1 + tol && worldY >= y0 - tol && worldY <= y1 + tol) {
        best = { id: env.localId, target: 'body', gripId: -1, dist: tol };
      }
    }
    return best ? { id: best.id, target: best.target, gripId: best.gripId } : null;
  }

  private _setPointerCapture(pointerId: number, capture: boolean): void {
    try {
      if (capture) this._deps._canvasEl.setPointerCapture?.(pointerId);
      else this._deps._canvasEl.releasePointerCapture?.(pointerId);
    } catch {
      // Synthetic pointer events in tests may not have an active pointerId.
    }
  }

  private _useReviewV2(): boolean {
    return this._reviewOptionsExplicit || typeof this.reviewHooks.onInputText !== 'function';
  }

  private _onPointerDown(ev: PointerEvent): void {
    if (this._disposed || ev.button !== 0) return;
    this._suppressNextClick = false;
    const isReviewOrCloudDrag =
      this._activeTool === 'rev-cloud-poly' ||
      (this._activeTool === 'rev-cloud-leader' && !this._pendingCloudLoop);
    const isFreehandCloud =
      this._activeTool === 'rev-cloud-poly' ||
      this._reviewShape === 'freehand-cloud' ||
      !this._useReviewV2();
    const { world, screen } = this._eventToWorldAndScreen(
      ev,
      isReviewOrCloudDrag && !this._draftPoints.length && !isFreehandCloud,
    );
    if (this._activeTool === 'freehand' || this._activeTool === 'highlighter') {
      stopEvent(ev);
      this._freehandPointerId = ev.pointerId;
      this._setPointerCapture(ev.pointerId, true);
      this._draftPoints = [world];
      this._draftCursor = world;
      this._redraw();
      return;
    }
    if (isReviewOrCloudDrag && !this._draftPoints.length) {
      stopEvent(ev);
      this._setPointerCapture(ev.pointerId, true);
      this._cloudDrag = {
        pointerId: ev.pointerId,
        startX: screen[0],
        startY: screen[1],
        moved: false,
        isFreehand: isFreehandCloud,
        points: [world],
      };
      return;
    }
    if (this._deps._allowAnnotationModify && this._selectedId && !this._activeTool) {
      const hit = this._hitTest(world[0], world[1]);
      if (hit?.id === this._selectedId && hit.target === 'grip') {
        const env = this._byId.get(hit.id);
        if (env && !this._isSelectionBlocked(env)) {
          stopEvent(ev);
          this._gripDrag = {
            id: env.localId,
            gripId: hit.gripId,
            origParams: [...env.content.params],
            previewParams: [...env.content.params],
          };
          this._gripPointerId = ev.pointerId;
          this._setPointerCapture(ev.pointerId, true);
          this._suppressNextClick = true;
          this._redraw();
        }
      }
    }
  }

  private _onPointerMove(ev: PointerEvent): void {
    if (this._disposed) return;
    const snapMove =
      (this._cloudDrag !== null && !this._cloudDrag.isFreehand) ||
      this._gripPointerId !== null ||
      (this._activeTool !== null &&
        this._activeTool !== 'freehand' &&
        this._activeTool !== 'highlighter' &&
        (this._draftPoints.length > 0 || Boolean(this._pendingCloudLoop)));
    const { world, screen } = this._eventToWorldAndScreen(ev, snapMove);
    if (this._cloudDrag && this._cloudDrag.pointerId === ev.pointerId) {
      stopEvent(ev);
      const drag = this._cloudDrag;
      if (!drag.moved && dist2d(screen, [drag.startX, drag.startY]) >= 5) {
        drag.moved = true;
      }
      if (drag.moved) {
        if (drag.isFreehand) {
          const last = drag.points[drag.points.length - 1];
          if (!last || dist2d(world, last) >= this._currentWorldScale() * 0.25) {
            drag.points.push(world);
          }
        }
        this._draftCursor = world;
        this._redraw();
      }
      return;
    }
    if (this._freehandPointerId !== null && this._freehandPointerId === ev.pointerId) {
      stopEvent(ev);
      const last = this._draftPoints[this._draftPoints.length - 1];
      if (!last || dist2d(world, last) > this._currentWorldScale() * 0.15) {
        this._draftPoints.push(world);
      }
      this._draftCursor = world;
      this._redraw();
      return;
    }
    if (this._gripPointerId !== null && this._gripPointerId === ev.pointerId && this._gripDrag) {
      stopEvent(ev);
      const env = this._byId.get(this._gripDrag.id);
      const engine = this._ensureWasmEngine();
      if (env && engine) {
        this._gripDrag.previewParams = Array.from(
          engine.apply_grip_drag(
            MARKUP_KIND_CODE[resolveEnvelopeKind(env)],
            new Float64Array(this._gripDrag.origParams),
            this._gripDrag.gripId,
            world[0],
            world[1],
          ),
        );
      }
      this._redraw();
      return;
    }
    if (this._activeTool && (this._draftPoints.length > 0 || this._pendingCloudLoop)) {
      this._draftCursor = world;
      this._redraw();
    }
  }

  private _onPointerUp(ev: PointerEvent): void {
    if (this._disposed) return;
    if (this._cloudDrag && this._cloudDrag.pointerId === ev.pointerId) {
      stopEvent(ev);
      this._setPointerCapture(ev.pointerId, false);
      const drag = this._cloudDrag;
      this._cloudDrag = null;
      if (!drag.moved) return;
      this._suppressNextClick = true;
      const { world } = this._eventToWorldAndScreen(ev, !drag.isFreehand);
      if (!drag.isFreehand && this._activeTool === 'rev-cloud-leader') {
        const startPt = drag.points[0]!;
        if (dist2d(startPt, world) > 1e-6) {
          this._draftPoints = [startPt, world];
          this._draftCursor = world;
          this._emitHint('rev-cloud-leader:stage2');
        } else {
          this._draftCursor = null;
        }
        this._redraw();
        return;
      }
      const last = drag.points[drag.points.length - 1];
      if (!last || dist2d(world, last) > 1e-6) drag.points.push(world);
      if (drag.points.length >= 3) {
        if (this._activeTool === 'rev-cloud-poly') {
          this._draftCursor = null;
          this._createEnvelopeAndEmit('rev-cloud-poly', this._buildParams('rev-cloud-poly', drag.points));
          return;
        }
        if (this._activeTool === 'rev-cloud-leader') {
          this._pendingCloudLoop = drag.points;
          this._draftCursor = world;
          this._emitHint('rev-cloud-leader:stage2');
          this._redraw();
          return;
        }
      }
      this._draftCursor = null;
      this._redraw();
      return;
    }
    if (this._freehandPointerId !== null && this._freehandPointerId === ev.pointerId) {
      stopEvent(ev);
      this._setPointerCapture(ev.pointerId, false);
      const kind = this._activeTool;
      const pts = [...this._draftPoints];
      this._freehandPointerId = null;
      this._draftCursor = null;
      this._draftPoints = [];
      this._suppressNextClick = true;
      if ((kind === 'freehand' || kind === 'highlighter') && pts.length >= 2) {
        this._createEnvelopeAndEmit(kind, this._buildParams(kind, pts));
      } else {
        this._redraw();
      }
      return;
    }
    if (this._gripPointerId !== null && this._gripPointerId === ev.pointerId) {
      stopEvent(ev);
      this._setPointerCapture(ev.pointerId, false);
      this._gripPointerId = null;
      const drag = this._gripDrag;
      this._gripDrag = null;
      if (drag && this._deps._allowAnnotationModify) {
        const env = this._byId.get(drag.id);
        const changed =
          drag.origParams.length !== drag.previewParams.length ||
          drag.origParams.some((v, idx) => Math.abs(v - (drag.previewParams[idx] ?? 0)) > 1e-9);
        if (env && changed) {
          env.content.params = [...drag.previewParams];
          this._positionSelectionCapsule(env);
          this._redraw();
          this._deps._onAnnotationChange({ action: 'modify', data: safeCloneDeep(env) });
          return;
        }
      }
      this._redraw();
    }
  }

  private _onPointerCancel(ev: PointerEvent): void {
    if (this._disposed) return;
    if (
      this._cloudDrag && this._cloudDrag.pointerId === ev.pointerId ||
      this._freehandPointerId !== null && this._freehandPointerId === ev.pointerId ||
      this._gripPointerId !== null && this._gripPointerId === ev.pointerId
    ) {
      stopEvent(ev);
      this._setPointerCapture(ev.pointerId, false);
      if (this._cloudDrag && this._cloudDrag.pointerId === ev.pointerId) {
        this._cloudDrag = null;
        this._draftCursor = null;
      } else if (this._freehandPointerId !== null && this._freehandPointerId === ev.pointerId) {
        this._freehandPointerId = null;
        this._draftCursor = null;
        this._draftPoints = [];
      } else {
        this._gripPointerId = null;
        this._gripDrag = null;
      }
      this._redraw();
    }
  }

  private _onClick(ev: MouseEvent): void {
    if (this._disposed) return;
    if (this._suppressNextClick) {
      this._suppressNextClick = false;
      return;
    }
    const kind = this._activeTool;
    const { world, screen } = this._eventToWorldAndScreen(
      ev,
      kind !== null && kind !== 'freehand' && kind !== 'highlighter',
    );
    if (!kind) {
      const hit = this._hitTest(world[0], world[1]);
      if (!hit) {
        if (this._selectedId) this.select(null);
        return;
      }
      stopEvent(ev);
      const env = this._byId.get(hit.id);
      if (!env) return;
      if (this._isSelectionBlocked(env)) {
        this.select(null);
        return;
      }
      const alreadySelected = this._selectedId === env.localId;
      this.select(env.localId);
      if (alreadySelected && resolveEnvelopeKind(env) === 'photo-pin') {
        this._inspectEnvelope(env);
      }
      return;
    }
    if (kind === 'freehand' || kind === 'highlighter') return;
    stopEvent(ev);

    if (kind === 'text') {
      this._runTextFlow('text', this._buildParams('text', [world]), world, screen);
      return;
    }
    if (kind === 'stamp') {
      this._runStampFlow(world, screen);
      return;
    }
    if (kind === 'photo-pin') {
      this._runPhotoPinFlow(world, screen);
      return;
    }

    const useReviewV2 = () => this._useReviewV2();

    if (kind === 'rev-cloud-leader' && this._pendingCloudLoop) {
      const loop = this._pendingCloudLoop;
      this._pendingCloudLoop = null;
      this._draftCursor = null;
      this._redraw();
      const params = useReviewV2()
        ? this._buildParams(kind, loop, {
            regionShape: 'freehand-cloud',
            borderStyle: this._reviewBorder,
            textBoxWcs: this._textBoxWcsAround(world, { widthPx: 148, heightPx: 32 }),
          })
        : this._buildParams(kind, [...loop, world]);
      this._runReviewFlow(params, world, screen, {
        regionPts: loop,
        regionShape: 'freehand-cloud',
        isFreehand: true,
      });
      return;
    }

    if (!this._draftPoints.length) {
      this._draftPoints = [world];
      this._draftCursor = world;
      if (kind === 'leader-arrow' || kind === 'leader-ortho') {
        this._emitHint('leader-arrow:stage2');
      } else if (kind === 'rev-cloud-poly') {
        this._emitHint('rev-cloud-poly:draft');
      }
      this._redraw();
      return;
    }

    if (kind === 'polyline' || kind === 'polygon' || kind === 'rev-cloud-poly') {
      if (ev.detail < 2) {
        this._draftPoints.push(world);
        this._draftCursor = world;
        this._redraw();
      }
      return;
    }

    const pts: Array<[number, number]> = [...this._draftPoints, world];
    if (kind === 'rev-cloud-leader') {
      if (pts.length < 3) {
        this._draftPoints = pts;
        this._draftCursor = world;
        this._emitHint('rev-cloud-leader:stage2');
        this._redraw();
        return;
      }
      const regionPts: Array<[number, number]> = [pts[0]!, pts[1]!];
      this._draftPoints = [];
      this._draftCursor = null;
      const params = useReviewV2()
        ? this._buildParams(kind, regionPts, {
            regionShape: this._reviewShape,
            borderStyle: this._reviewBorder,
            textBoxWcs: this._textBoxWcsAround(world, { widthPx: 148, heightPx: 32 }),
          })
        : this._buildParams(kind, pts);
      this._runReviewFlow(params, world, screen, {
        regionPts,
        regionShape: this._reviewShape,
        isFreehand: false,
      });
      return;
    }

    this._draftPoints = [];
    this._draftCursor = null;
    const params = this._buildParams(kind, pts);
    if (kind === 'leader-arrow' || kind === 'leader-ortho') {
      this._runTextFlow(kind, params, world, screen, pts[0]);
      return;
    }
    this._createEnvelopeAndEmit(kind, params);
  }

  private _onDblClick(ev: MouseEvent): void {
    const kind = this._activeTool;
    if (
      this._disposed ||
      !kind ||
      (kind !== 'polyline' && kind !== 'polygon' && kind !== 'rev-cloud-poly') ||
      this._draftPoints.length < (kind === 'polyline' ? 2 : 3)
    ) {
      return;
    }
    ev.preventDefault();
    stopEvent(ev);
    const pts = [...this._draftPoints];
    this._draftPoints = [];
    this._draftCursor = null;
    this._createEnvelopeAndEmit(kind, this._buildParams(kind, pts));
  }

  private _onKeyDown(ev: KeyboardEvent): void {
    if (this._disposed || !isStageActiveForDoc(this._deps._stageEl, ev.target)) return;
    if (ev.key === 'Escape') {
      if (this._popovers.hasOpenLightbox()) {
        this._popovers.closeLightbox();
        return;
      }
      if (this._popovers.hasOpenCard()) {
        if (!this._popovers.cancelOpenCard()) {
          this._cancelPendingFlows();
          this._redraw();
        }
        return;
      }
      if (this._draftPoints.length > 0 || this._pendingCloudLoop || this._cloudDrag) {
        if (this._cloudDrag) {
          this._setPointerCapture(this._cloudDrag.pointerId, false);
          if (this._cloudDrag.moved) this._suppressNextClick = true;
        }
        this._clearDraft();
        this._redraw();
        return;
      }
      if (this._activeTool) {
        this.setActiveTool(null);
        return;
      }
      if (this._selectedId) this.select(null);
      return;
    }
    if ((ev.key === 'Delete' || ev.key === 'Backspace') && this._selectedId) {
      if (
        isEditableTarget(ev.target) ||
        isEditableTarget(this._deps._stageEl.ownerDocument?.activeElement ?? null)
      ) {
        return;
      }
      ev.preventDefault();
      this._deleteInteractive(this._selectedId);
    }
  }

  private _isFlowStale(gen: number): boolean {
    return this._disposed || this._flowGen !== gen;
  }

  private _runTextFlow(
    kind: MarkupKind,
    params: number[],
    worldPos: [number, number],
    screenPos: [number, number],
    leaderStartWorld?: [number, number],
  ): void {
    const localId = this._mintLocalId();
    const gen = ++this._flowGen;
    const hasHostHook = typeof this.textHooks.onInputText === 'function';
    let curParams = [...params];
    let settled = false;

    const cleanup = () => {
      if (this._pendingTextConfirm === confirm) this._pendingTextConfirm = null;
      this._inlineDraft = null;
      this._popovers.closeCard();
    };
    const confirm = (text: string) => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      cleanup();
      this._emitHint(null);
      const trimmed = text.trim();
      // Preserve host hook contract: empty setText('') drops text-only, while inline editor cancels empty.
      if (!trimmed && (!hasHostHook || kind === 'text')) {
        this._redraw();
        return;
      }
      this._createEnvelopeAndEmit(kind, curParams, { text: trimmed }, localId);
    };
    const cancel = () => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      cleanup();
      if ((kind === 'leader-arrow' || kind === 'leader-ortho') && leaderStartWorld) {
        this._draftPoints = [leaderStartWorld];
        this._draftCursor = worldPos;
        this._emitHint('leader-arrow:stage2');
      } else {
        this._emitHint(null);
      }
      this._redraw();
    };

    this._pendingTextConfirm = confirm;
    if (hasHostHook) {
      this.textHooks.onInputText!({
        localId,
        kind,
        worldPos,
        screenPos,
        defaultText: '',
        setText: confirm,
        cancel,
      });
      return;
    }

    const isLeader = kind === 'leader-arrow' || kind === 'leader-ortho';
    this._inlineDraft = { kind, params: [...curParams], anchorWorld: worldPos };
    this._emitHint(isLeader ? 'leader-arrow:stage3' : 'text:editing');
    this._popovers.openInlineTextEditor({
      kind: isLeader ? 'leader' : 'text',
      anchorPx: screenPos,
      align: isLeader
        ? leaderStartWorld && worldPos[0] < leaderStartWorld[0]
          ? 'right'
          : 'left'
        : 'top-left',
      placeholder: isLeader
        ? this._deps._strings.annLeaderPlaceholder
        : this._deps._strings.annTextPlaceholder,
      colorHex: resolveColorHex(this._activeColor, this._deps._getThemeMode?.()),
      borderStyle: isLeader ? 'all-border' : 'no-border',
      onChange: () => this._redraw(),
      onConfirm: (value, box) => {
        if (kind === 'text') {
          const eff = this._deps._viewer.screenToWcs(box.leftPx, box.topPx);
          curParams = this._textBoxWcsTopLeft([eff.x, eff.y], box);
        }
        confirm(value);
      },
      onCancel: cancel,
    });
    this._redraw();
  }

  private _runReviewFlow(
    params: number[],
    worldPos: [number, number],
    screenPos: [number, number],
    meta?: {
      regionPts: Array<[number, number]>;
      regionShape: MarkupReviewRegionShape;
      isFreehand: boolean;
    },
  ): void {
    const localId = this._mintLocalId();
    const gen = ++this._flowGen;
    const bboxWcs = computeParamsBbox(params, 'rev-cloud-leader');
    const screenshotDataUrl = cropRegionPng(
      this._deps._viewer,
      this._deps._canvasEl,
      this._deps._stageEl,
      bboxWcs,
    );
    let curParams = [...params];
    let settled = false;

    const cleanup = () => {
      if (this._pendingReviewConfirm === confirm) this._pendingReviewConfirm = null;
      this._inlineDraft = null;
      this._popovers.closeCard();
    };
    const confirm = (text: string) => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      cleanup();
      this._emitHint(null);
      const trimmed = text.trim();
      if (!trimmed && typeof this.reviewHooks.onInputText !== 'function') {
        this._redraw();
        return;
      }
      this._createEnvelopeAndEmit(
        'rev-cloud-leader',
        curParams,
        { text: trimmed, screenshotDataUrl },
        localId,
      );
    };
    const cancel = () => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      cleanup();
      if (meta) {
        if (meta.isFreehand) this._pendingCloudLoop = meta.regionPts;
        else this._draftPoints = [...meta.regionPts];
        this._draftCursor = worldPos;
        this._emitHint('rev-cloud-leader:stage2');
      } else {
        this._emitHint(null);
      }
      this._redraw();
    };

    this._pendingReviewConfirm = confirm;
    const ctx: XCadReviewHookContext = {
      localId,
      kind: 'rev-cloud-leader',
      worldPos,
      screenPos,
      defaultText: '',
      screenshotDataUrl,
      bboxWcs,
      setText: confirm,
      cancel,
    };
    this.reviewHooks.onScreenshot?.(screenshotDataUrl, ctx);
    if (settled || this._isFlowStale(gen)) return;
    if (typeof this.reviewHooks.onInputText === 'function') {
      this.reviewHooks.onInputText(ctx);
      return;
    }

    const rebuildReviewParams = (box: InlineEditorLayout) => {
      if (!meta) return;
      const effCenter = this._deps._viewer.screenToWcs(box.leftPx, box.topPx);
      curParams = this._buildParams('rev-cloud-leader', meta.regionPts, {
        regionShape: meta.regionShape,
        borderStyle: this._reviewBorder,
        textBoxWcs: this._textBoxWcsAround([effCenter.x, effCenter.y], box),
      });
      if (this._inlineDraft) this._inlineDraft.params = curParams;
    };

    this._inlineDraft = {
      kind: 'rev-cloud-leader',
      params: curParams,
      ...(meta ? { regionPts: meta.regionPts, regionShape: meta.regionShape } : {}),
      borderStyle: this._reviewBorder,
      anchorWorld: worldPos,
    };
    this._emitHint('rev-cloud-leader:stage3');
    const initialBox = this._popovers.openInlineTextEditor({
      kind: 'review',
      anchorPx: screenPos,
      align: 'center',
      placeholder: this._deps._strings.annReviewPlaceholder,
      colorHex: resolveColorHex(this._activeColor, this._deps._getThemeMode?.()),
      borderStyle: this._reviewBorder,
      onChange: (_val, box) => {
        rebuildReviewParams(box);
        this._redraw();
      },
      onConfirm: (val, box) => {
        rebuildReviewParams(box);
        confirm(val);
      },
      onCancel: cancel,
    });
    rebuildReviewParams(initialBox);
    this._redraw();
  }

  private _runStampFlow(worldPos: [number, number], screenPos: [number, number]): void {
    const localId = this._mintLocalId();
    const gen = ++this._flowGen;
    const hasHostHook = typeof this.stampHooks.onStampPlaced === 'function';
    let settled = false;

    const cleanup = () => {
      if (this._pendingStampConfirm === confirm) {
        this._pendingStampConfirm = null;
        this._pendingStampAwaitsHostHook = false;
      }
      this._popovers.closeCard();
    };
    const confirm = (data: XCadStampData) => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      cleanup();
      this._selectedStamp = { ...data };
      const preset: StampPresetId = data.stampPreset ?? 'approved';
      const defaultLabel =
        DEFAULT_SDK_STAMP_CATALOG.find((item) => item.id === preset)?.label ??
        STAMP_PRESETS.find((item) => item.id === preset)?.label ??
        '合格';
      this._createEnvelopeAndEmit(
        'stamp',
        this._buildParams('stamp', [worldPos], { stampPreset: preset }),
        {
          stampPreset: preset,
          stampTitle: data.stampTitle ?? defaultLabel,
          ...(data.stampAuthor ? { stampAuthor: data.stampAuthor } : {}),
          ...(data.stampDate ? { stampDate: data.stampDate } : {}),
          ...(data.color ? { color: data.color } : {}),
        },
        localId,
      );
    };
    const cancel = () => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      cleanup();
    };

    this._pendingStampConfirm = confirm;
    this._pendingStampAwaitsHostHook = hasHostHook;
    if (hasHostHook) {
      this.stampHooks.onStampPlaced!({
        localId,
        worldPos,
        screenPos,
        setStampData: confirm,
        cancel,
      });
      return;
    }
    if (this._selectedStamp) {
      confirm(this._selectedStamp);
      return;
    }
    this._popovers.openStampPicker({
      anchorPx: screenPos,
      catalog: this.stampHooks.catalog ?? DEFAULT_SDK_STAMP_CATALOG,
      onPick: confirm,
      onCancel: cancel,
    });
  }

  private _runPhotoPinFlow(worldPos: [number, number], screenPos: [number, number]): void {
    const localId = this._mintLocalId();
    const gen = ++this._flowGen;
    let settled = false;
    const confirm = (attachments: XCadAnnotationAttachment[], caption?: string) => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      this._createEnvelopeAndEmit(
        'photo-pin',
        this._buildParams('photo-pin', [worldPos]),
        {
          attachments: attachments.map((item) => safeCloneDeep(item)),
          ...(caption ? { text: caption } : {}),
        },
        localId,
      );
    };
    const cancel = () => {
      if (settled || this._isFlowStale(gen)) return;
      settled = true;
      this._popovers.closeCard();
    };
    if (typeof this.photoPinHooks.onSelectPhotos === 'function') {
      this.photoPinHooks.onSelectPhotos({
        localId,
        worldPos,
        screenPos,
        setPhotos: confirm,
        cancel,
      });
      return;
    }
    this._popovers.openPhotoPinPicker({
      anchorPx: screenPos,
      onConfirm: confirm,
      onCancel: cancel,
    });
  }

  private _inspectEnvelope(env: XCadAnnotationEnvelope): void {
    const kind = resolveEnvelopeKind(env);
    if (kind === 'photo-pin') {
      if (typeof this.photoPinHooks.onClickPhotoPin === 'function') {
        this.photoPinHooks.onClickPhotoPin(safeCloneDeep(env));
        return;
      }
      const attachments = resolveEnvelopePhotos(env);
      if (attachments.length > 0) {
        this._popovers.openPhotoLightbox(attachments, 0, env.content.text ?? '');
        return;
      }
    }
    this._deps._showToast(
      env.content.text || env.content.stampTitle || this._deps._strings.annKinds[kind] || kind,
    );
  }

  private _positionSelectionCapsule(env: XCadAnnotationEnvelope): void {
    const kind = resolveEnvelopeKind(env);
    const [x0, , x1, y1] = computeParamsBbox(env.content.params, kind);
    const topCenter = this._deps._viewer.wcsToScreen((x0 + x1) * 0.5, y1);
    this._popovers.showSelectionCapsule({
      anchorPx: [topCenter.x, topCenter.y],
      showInspect:
        kind === 'photo-pin' || Boolean(env.content.text) || Boolean(env.content.stampTitle),
      onInspect: () => this._inspectEnvelope(env),
      onDelete: () => this._deleteInteractive(env.localId),
    });
  }

  renderOverlay(ctx: CanvasRenderingContext2D): void {
    if (this._disposed) return;
    const viewer = this._deps._viewer;
    const theme = this._deps._getThemeMode?.() ?? 'dark';
    const activeHex = resolveColorHex(this._activeColor, theme);
    let selectedGrips: MarkupGripHandle[] | null = null;

    if (this._visible) {
      for (const env of this._store) {
        if (!this._isInActiveScene(env)) continue;
        const kind = resolveEnvelopeKind(env);
        const isSelected = env.localId === this._selectedId;
        const params = this._gripDrag?.id === env.localId ? this._gripDrag.previewParams : env.content.params;
        const tess = this._tessellate(kind, params);
        drawMarkupEntity(
          viewer,
          ctx,
          kind,
          params,
          tess,
          resolveColorHex(env.content.color, theme),
          env.content.lineWidthPx ?? 2,
          env.content.text ?? '',
          env.content.stampTitle,
          resolveEnvelopePhotos(env).length,
          isSelected,
          false,
          false,
        );
        if (isSelected && tess && this._deps._allowAnnotationModify) {
          selectedGrips = tess.grips;
        }
      }
    }

    if (this._inlineDraft && this._inlineDraft.kind !== 'text') {
      drawMarkupEntity(
        viewer,
        ctx,
        this._inlineDraft.kind,
        this._inlineDraft.params,
        this._tessellate(this._inlineDraft.kind, this._inlineDraft.params),
        activeHex,
        this._activeLineWidth,
        '',
        undefined,
        0,
        false,
        false,
        true,
      );
    } else if (this._cloudDrag?.moved && !this._cloudDrag.isFreehand && this._draftCursor) {
      const params = this._buildParams('rev-cloud-leader', [this._cloudDrag.points[0]!, this._draftCursor], {
        regionShape: this._reviewShape,
        borderStyle: this._reviewBorder,
      });
      drawMarkupEntity(
        viewer,
        ctx,
        'rev-cloud-leader',
        params,
        this._tessellate('rev-cloud-leader', params),
        activeHex,
        this._activeLineWidth,
        '',
        undefined,
        0,
        false,
        true,
        false,
      );
    } else if (this._cloudDrag?.moved && this._cloudDrag.points.length >= 2) {
      const pts = this._draftCursor
        ? [...this._cloudDrag.points, this._draftCursor]
        : this._cloudDrag.points;
      const flat = new Float64Array(pts.length * 2);
      for (let i = 0; i < pts.length; i += 1) {
        flat[i * 2] = pts[i]![0];
        flat[i * 2 + 1] = pts[i]![1];
      }
      const lines = this._ensureWasmEngine()?.tessellate_rev_cloud_draft(
        this._currentWorldScale() * 1.4,
        flat,
        false,
      );
      if (lines && lines.length >= 4) {
        strokeSegments(
          viewer,
          ctx,
          lines,
          activeHex,
          Math.max(1, Math.min(10, this._activeLineWidth)),
          false,
          0.88,
        );
      }
    } else if (this._activeTool === 'rev-cloud-leader' && this._pendingCloudLoop) {
      const kind: MarkupKind = this._draftCursor ? 'rev-cloud-leader' : 'rev-cloud-poly';
      const params = this._buildParams(
        kind,
        this._draftCursor ? [...this._pendingCloudLoop, this._draftCursor] : this._pendingCloudLoop,
      );
      drawMarkupEntity(
        viewer,
        ctx,
        kind,
        params,
        this._tessellate(kind, params),
        activeHex,
        this._activeLineWidth,
        '',
        undefined,
        0,
        false,
        true,
        false,
      );
    } else if (this._activeTool && this._draftPoints.length > 0) {
      const pts = this._draftCursor ? [...this._draftPoints, this._draftCursor] : [...this._draftPoints];
      if (pts.length >= 2) {
        const params =
          this._activeTool === 'rev-cloud-leader' && this._useReviewV2()
            ? this._buildParams('rev-cloud-leader', pts.slice(0, 2), {
                regionShape: this._reviewShape,
                borderStyle: this._reviewBorder,
                ...(pts[2]
                  ? { textBoxWcs: this._textBoxWcsAround(pts[2], { widthPx: 120, heightPx: 28 }) }
                  : {}),
              })
            : this._buildParams(this._activeTool, pts, { stampPreset: 'approved' });
        drawMarkupEntity(
          viewer,
          ctx,
          this._activeTool,
          params,
          this._tessellate(this._activeTool, params),
          activeHex,
          this._activeLineWidth,
          '',
          undefined,
          0,
          false,
          true,
          false,
        );
      }
    }

    if (selectedGrips && selectedGrips.length > 0) {
      withSavedCtx(ctx, () => {
        ctx.fillStyle = '#f59e0b';
        ctx.strokeStyle = '#fff';
        ctx.lineWidth = 1.5;
        for (const grip of selectedGrips!) {
          const s = viewer.wcsToScreen(grip.x, grip.y);
          ctx.fillRect(s.x - 4, s.y - 4, 8, 8);
          ctx.strokeRect(s.x - 4, s.y - 4, 8, 8);
        }
      });
    }
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this._cancelPendingFlows();
    clearActiveSdkStage(this._deps._stageEl);
    this._bindEvents(false);
    this._popovers.dispose();
    this._wasmEngine?.free();
    this._wasmEngine = null;
    this._store.length = 0;
    this._byId.clear();
  }
}
