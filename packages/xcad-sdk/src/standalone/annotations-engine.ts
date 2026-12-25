import { WasmMarkupEngine, ensureCoreInitialized, xcad_markup_hit_test } from 'xcad-wasm-worker';
import { buildMarkupParams, isReviewLeaderV2Params } from '../markup/params.js';
import {
  MARKUP_KIND_CODE,
  MARKUP_SEMANTIC_COLORS,
  MARKUP_STROKE_WIDTHS,
  STAMP_PRESET_CODE,
  type MarkupGripHandle,
  type MarkupGripKind,
  type MarkupKind,
  type MarkupReviewRegionShape,
  type MarkupTextBorderStyle,
  type StampPresetId,
} from '../markup/types.js';
import type { CadCamera } from '../camera.js';
import type { XCadViewer } from '../viewer.js';
import {
  DEFAULT_SDK_STAMP_CATALOG,
  XCadAnnotationPopovers,
  clampFontPx,
  getMeasureScratchCtx,
  makeMarkupFont,
  measureMultilineTextPx,
  type InlineEditorLayout,
} from './annotation-popovers.js';
import type { XCadSdkStrings } from './i18n.js';
import type {
  XCadAnnotationAttachment,
  XCadAnnotationChangeEvent,
  XCadAnnotationContent,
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

/** Single source of truth for the 8 semantic markup colors + panel surface across Dark / Light / Eye-Care Gray. */
const THEME_PALETTE: Readonly<Record<XCadBackgroundMode, readonly string[]>> = {
  dark: ['#f87171', '#fbbf24', '#eab308', '#34d399', '#22d3ee', '#60a5fa', '#c084fc', '#f2f4f8', 'rgba(30,34,43,0.88)'],
  light: ['#dc2626', '#d97706', '#ca8a04', '#059669', '#0891b2', '#2563eb', '#7c3aed', '#14171f', 'rgba(255,255,255,0.92)'],
  gray: ['#fb7185', '#f5c249', '#facc15', '#4ade80', '#38bdf8', '#60a5fa', '#c084fc', '#eef1f5', 'rgba(52,59,71,0.88)'],
};

const isFreehandKind = (k: MarkupKind | null): boolean => k === 'freehand' || k === 'highlighter';
const isLeaderKind = (k: MarkupKind | null): boolean => k === 'leader-arrow' || k === 'leader-ortho';
const isPolyKind = (k: MarkupKind | null): boolean =>
  k === 'polyline' || k === 'polygon' || k === 'rev-cloud-poly';
const isTwoPointDragKind = (k: MarkupKind | null): boolean =>
  k === 'arrow' || k === 'line' || k === 'rect' || k === 'ellipse';

interface OverlayProjector {
  wcsToScreen(x: number, y: number): { x: number; y: number };
  getCamera(): { scale: number };
}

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

export function isTargetInsideNode(root: unknown, target: unknown): boolean {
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
  if (evTarget && !isTargetInsideNode(stageEl, evTarget)) clearActiveSdkStage(stageEl);
}

export function hasSdkKeyboardOwnership(stageEl: HTMLElement, evTarget?: EventTarget | null): boolean {
  if (evTarget && isTargetInsideNode(stageEl, evTarget)) return true;
  const doc = getOwnerDoc(stageEl);
  if (!doc || activeStageByDoc.get(doc) !== stageEl) return false;
  const isOther = (n: unknown) =>
    Boolean(n && n !== doc && n !== doc.body && n !== doc.documentElement && !isTargetInsideNode(stageEl, n));
  return !isOther(doc.activeElement) && !isOther(evTarget);
}

export function isStageActiveForDoc(stageEl: HTMLElement, evTarget?: EventTarget | null): boolean {
  const closest = (evTarget as Element | null)?.closest;
  const targetStage = typeof closest === 'function' ? closest.call(evTarget, '.xcad-sdk-stage') : null;
  if (targetStage && targetStage !== stageEl) return false;
  const doc = getOwnerDoc(stageEl);
  const activeStage = doc ? activeStageByDoc.get(doc) : undefined;
  return !activeStage || activeStage === stageEl;
}

export function clearActiveSdkStage(stageEl: HTMLElement): void {
  const doc = getOwnerDoc(stageEl);
  if (doc && activeStageByDoc.get(doc) === stageEl) activeStageByDoc.delete(doc);
}

/** Proxy-safe deep clone for host envelopes (handles Vue reactive Proxies without DataCloneError). */
function safeCloneDeep<T>(value: T): T {
  if (!value || typeof value !== 'object') return value;
  if (Array.isArray(value)) return value.map(safeCloneDeep) as unknown as T;
  const cloned: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    Object.defineProperty(cloned, k, {
      value: safeCloneDeep(v),
      enumerable: true,
      configurable: true,
      writable: true,
    });
  }
  return cloned as T;
}

export function isEditableTarget(target: EventTarget | null | undefined): boolean {
  const el = target as { tagName?: string; type?: string; isContentEditable?: boolean } | null;
  if (!el || typeof el !== 'object') return false;
  const tag = (el.tagName ?? '').toUpperCase();
  return Boolean(
    el.isContentEditable ||
      tag === 'TEXTAREA' ||
      tag === 'SELECT' ||
      (tag === 'INPUT' && !/^(checkbox|radio|range|button|submit|reset)$/i.test(el.type ?? '')),
  );
}

function resolveColorHex(color: string | undefined, theme: XCadBackgroundMode = 'dark'): string {
  const palette = THEME_PALETTE[theme] ?? THEME_PALETTE.dark;
  const idx = color ? (SDK_ANNOTATION_COLORS as readonly string[]).indexOf(color) : 0;
  return idx >= 0 ? palette[idx]! : color!;
}

/** Resolves a zero-based `STAMP_PRESET_CODE` back to its display label. */
function resolveStampLabelFromCode(code: number): string {
  const c = Math.round(code);
  return DEFAULT_SDK_STAMP_CATALOG.find((item) => STAMP_PRESET_CODE[item.id] === c)?.label ?? '合格';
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
  const fid = typeof env.fileId === 'string' ? env.fileId.trim() : '';
  if (fid && activeFileId && fid !== activeFileId) return false;
  if (!activeLayout) return true;
  const eq = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
  const g = (env.layoutGlobalName ?? env.content?.layoutGlobalName ?? '').trim();
  const h = (env.layoutHandle ?? env.content?.layoutHandle ?? '').trim();
  const n = (env.layoutName ?? env.content?.layoutName ?? '').trim();
  if (!g && !h && !n) return true;
  return Boolean(
    (g && eq(g, activeLayout.globalName)) ||
      (h && activeLayout.handle && activeLayout.handle !== '0' && eq(h, activeLayout.handle)) ||
      (n && (n === activeLayout.nickName || eq(n, activeLayout.globalName))),
  );
}

function computeParamsBbox(params: readonly number[], kind: MarkupKind): [number, number, number, number] {
  const scan = (
    start: number,
    end: number,
    minX = Infinity,
    minY = Infinity,
    maxX = -Infinity,
    maxY = -Infinity,
  ): [number, number, number, number] => {
    for (let i = start; i + 1 < end; i += 2) {
      const x = params[i]!;
      const y = params[i + 1]!;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    return Number.isFinite(minX) ? [minX, minY, maxX, maxY] : [0, 0, 0, 0];
  };
  const len = params.length;
  if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
    const [x0, y0, x1, y1] = scan(4, 8);
    const sc = Math.round(params[2] ?? 1);
    if ((sc === 5 || sc === 6) && len === 12) {
      const rx = Math.abs(params[10]!);
      const ry = Math.abs(params[11]!);
      return [Math.min(x0, params[8]! - rx), Math.min(y0, params[9]! - ry), Math.max(x1, params[8]! + rx), Math.max(y1, params[9]! + ry)];
    }
    return scan(8, len, x0, y0, x1, y1);
  }
  if (kind === 'rev-cloud-leader' && len >= 7 && len < 11) return scan(3, 7);
  if ((kind === 'circle' || kind === 'photo-pin' || kind === 'stamp' || kind === 'ellipse') && len >= 3) {
    const rx = Math.abs(params[2]!);
    const ry = kind === 'ellipse' && len >= 4 ? Math.abs(params[3]!) : rx;
    return [params[0]! - rx, params[1]! - ry, params[0]! + rx, params[1]! + ry * (kind === 'photo-pin' ? 2.55 : 1)];
  }
  const skip =
    kind === 'rev-cloud-rect' || kind === 'rev-cloud-poly' || kind === 'arrow' || isFreehandKind(kind)
      ? 1
      : isLeaderKind(kind)
        ? 2
        : kind === 'rev-cloud-leader'
          ? len >= 11 ? 5 : 3
          : 0;
  return scan(skip, kind === 'text' ? Math.min(len, 4) : len);
}

function screenBox(
  viewer: OverlayProjector,
  ax: number,
  ay: number,
  bx: number,
  by: number,
): [left: number, top: number, w: number, h: number] {
  let l = Infinity;
  let r = -Infinity;
  let t = Infinity;
  let b = -Infinity;
  for (const [wx, wy] of [
    [ax, ay],
    [bx, ay],
    [bx, by],
    [ax, by],
  ] as const) {
    const p = viewer.wcsToScreen(wx, wy);
    if (p.x < l) l = p.x;
    if (p.x > r) r = p.x;
    if (p.y < t) t = p.y;
    if (p.y > b) b = p.y;
  }
  return [l, t, Math.max(2, r - l), Math.max(2, b - t)];
}

function clipRect(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number): void {
  if (typeof ctx.rect === 'function' && typeof ctx.clip === 'function') {
    ctx.beginPath();
    ctx.rect(x, y, w, h);
    ctx.clip();
  }
}

function cropRegionPng(
  viewer: XCadViewer,
  canvasEl: HTMLCanvasElement,
  stageEl: HTMLElement,
  bbox: [number, number, number, number],
): string {
  try {
    const [bl, bt, bw, bh] = screenBox(viewer, bbox[0], bbox[1], bbox[2], bbox[3]);
    const cw = canvasEl.width || canvasEl.clientWidth || 1;
    const ch = canvasEl.height || canvasEl.clientHeight || 1;
    const sx = cw / Math.max(1, canvasEl.clientWidth || cw);
    const sy = ch / Math.max(1, canvasEl.clientHeight || ch);
    const x0 = Math.max(0, Math.floor((bl - 16) * sx));
    const y0 = Math.max(0, Math.floor((bt - 16) * sy));
    const w = Math.max(1, Math.min(cw, Math.ceil((bl + bw + 16) * sx)) - x0);
    const h = Math.max(1, Math.min(ch, Math.ceil((bt + bh + 16) * sy)) - y0);
    const off = (stageEl.ownerDocument ?? document).createElement('canvas');
    off.width = Math.min(640, w);
    off.height = Math.min(480, h);
    const ctx = off.getContext?.('2d');
    if (!ctx || typeof off.toDataURL !== 'function') return FALLBACK_PNG;
    ctx.drawImage(canvasEl, x0, y0, w, h, 0, 0, off.width, off.height);
    const url = off.toDataURL('image/png');
    return url.startsWith('data:image/png') ? url : FALLBACK_PNG;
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
  viewer: OverlayProjector,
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

function resolveEffectiveFontPx(
  cameraScale: number,
  content?: XCadAnnotationContent,
  boxHScreen?: number,
  lineCount = 1,
  padded = false,
): number {
  const wth = content?.worldTextHeight;
  if (typeof wth === 'number' && Number.isFinite(wth) && wth > 0) return clampFontPx(wth * cameraScale);
  if (boxHScreen && boxHScreen > 0) {
    const inferred = (boxHScreen - (padded ? 12 : 4)) / (Math.max(1, lineCount) * 1.32);
    if (Number.isFinite(inferred) && inferred >= 6) return clampFontPx(inferred);
  }
  return clampFontPx(content?.fontSizePx || 18);
}

function drawTextLines(
  ctx: CanvasRenderingContext2D,
  lines: readonly string[],
  x: number,
  startY: number,
  step: number,
  fontPx: number,
  color: string,
  align: CanvasTextAlign = 'left',
  baseline?: CanvasTextBaseline,
  maxW?: number,
  minPx = 10,
): void {
  ctx.font = makeMarkupFont(fontPx, 500, minPx);
  ctx.fillStyle = color;
  ctx.textAlign = align;
  if (baseline) ctx.textBaseline = baseline;
  lines.forEach((line, i) => ctx.fillText(line, x, startY + i * step, maxW));
}

function drawMultilineLabel(
  ctx: CanvasRenderingContext2D,
  color: string,
  text: string,
  x: number,
  y: number,
  fontPx: number,
  align: CanvasTextAlign = 'left',
): void {
  const lines = text.split(/\r?\n/);
  const step = Math.max(14, Math.round(fontPx * 1.32));
  withSavedCtx(ctx, () =>
    drawTextLines(ctx, lines, x, y - ((lines.length - 1) * step) * 0.5, step, fontPx, color, align),
  );
}

function drawCalloutBoxAndText(
  ctx: CanvasRenderingContext2D,
  left: number,
  top: number,
  drawW: number,
  drawH: number,
  lines: readonly string[],
  fontPx: number,
  borderStyle: MarkupTextBorderStyle,
  borderColor: string,
  textColor: string,
  surfaceColor: string,
  lineWidth: number,
  fitToBox: boolean,
): void {
  const nb = borderStyle === 'no-border';
  let padX = nb ? 4 : 8;
  let padY = nb ? 2 : 5;
  let effPx = fontPx;
  let m = measureMultilineTextPx(lines, effPx, ctx, fitToBox ? 5 : 10);

  if (fitToBox) {
    padX = Math.min(padX, drawW * 0.12);
    padY = Math.min(padY, drawH * 0.14);
    const ratio = Math.min(
      1,
      Math.max(1, drawW - padX * 2) / Math.max(1, m._w),
      Math.max(1, drawH - padY * 2) / Math.max(1, m._h),
    );
    if (ratio < 0.999) {
      effPx = Math.max(4, Math.floor(fontPx * ratio));
      m = measureMultilineTextPx(lines, effPx, ctx, 5);
      padX = Math.max(1, Math.min(padX, (drawW - m._w) * 0.5));
      padY = Math.max(1, Math.min(padY, (drawH - m._h) * 0.5));
    }
  }

  withSavedCtx(ctx, () => {
    ctx.strokeStyle = borderColor;
    if (borderStyle === 'all-border') {
      ctx.fillStyle = surfaceColor;
      ctx.fillRect(left, top, drawW, drawH);
      ctx.lineWidth = Math.max(1, Math.min(4, lineWidth));
      ctx.strokeRect(left, top, drawW, drawH);
    } else if (borderStyle === 'bottom-border') {
      ctx.lineWidth = Math.max(1.2, Math.min(4, lineWidth));
      ctx.beginPath();
      ctx.moveTo(left, top + drawH);
      ctx.lineTo(left + drawW, top + drawH);
      ctx.stroke();
    }

    if (!fitToBox || (effPx >= 4 && drawH >= 6 && drawW >= 8)) {
      if (fitToBox) clipRect(ctx, left, top, drawW, drawH);
      const step = fitToBox
        ? Math.min(m._lh, Math.max(effPx * 1.15, (drawH - padY * 2) / Math.max(1, lines.length)))
        : m._lh;
      drawTextLines(
        ctx,
        lines,
        left + padX,
        top + drawH * 0.5 - ((lines.length - 1) * step) * 0.5,
        step,
        effPx,
        textColor,
        'left',
        'middle',
        fitToBox ? Math.max(1, drawW - padX * 2) : undefined,
        fitToBox ? 4 : 10,
      );
    }
  });
}

interface TessellatedMarkup {
  _lines: Float64Array;
  _fills: Float64Array;
  _grips: MarkupGripHandle[];
}

function drawMarkupEntity(
  viewer: OverlayProjector,
  ctx: CanvasRenderingContext2D,
  kind: MarkupKind,
  params: readonly number[],
  tess: TessellatedMarkup | null,
  color: string,
  theme: XCadBackgroundMode,
  lineWidthPx: number,
  content: XCadAnnotationContent | undefined,
  attachmentCount: number,
  isSelected: boolean,
  isDraft: boolean,
  suppressTextBox: boolean,
): void {
  const lw = Math.max(1, Math.min(10, lineWidthPx)) + (isSelected ? 0.8 : 0);
  const text = content?.text ?? '';
  const cameraScale = Math.max(1e-6, viewer.getCamera().scale);
  const surfaceColor = (THEME_PALETTE[theme] ?? THEME_PALETTE.dark)[8]!;

  if (tess) {
    if (tess._fills.length >= 6) {
      withSavedCtx(ctx, () => {
        ctx.fillStyle = color;
        ctx.globalAlpha =
          kind === 'highlighter' ? 0.28 : kind === 'text' ? 0.14 : isDraft ? 0.65 : 0.92;
        ctx.beginPath();
        for (let i = 0; i + 5 < tess._fills.length; i += 6) {
          const a = viewer.wcsToScreen(tess._fills[i]!, tess._fills[i + 1]!);
          const b = viewer.wcsToScreen(tess._fills[i + 2]!, tess._fills[i + 3]!);
          const c = viewer.wcsToScreen(tess._fills[i + 4]!, tess._fills[i + 5]!);
          ctx.moveTo(a.x, a.y);
          ctx.lineTo(b.x, b.y);
          ctx.lineTo(c.x, c.y);
          ctx.closePath();
        }
        ctx.fill();
      });
    }
    if (tess._lines.length >= 4 && kind !== 'highlighter') {
      strokeSegments(viewer, ctx, tess._lines, color, lw, isDraft);
    }
  }

  if (kind === 'text' && params.length >= 4) {
    const [boxLeft, boxTop, rawW, rawH] = screenBox(viewer, params[0]!, params[1]!, params[2]!, params[3]!);
    const boxW = Math.max(20, rawW);
    const boxH = Math.max(16, rawH);
    const label = text || 'Text';
    const lines = label.split(/\r?\n/);
    const bordered = (params[4] ?? 0) !== 0;
    const fontPx = resolveEffectiveFontPx(cameraScale, content, boxH, lines.length, bordered);
    const step = Math.max(14, Math.round(fontPx * 1.32));
    withSavedCtx(ctx, () => {
      if (bordered) {
        clipRect(ctx, boxLeft, boxTop, boxW, boxH);
        const fitPx = Math.min(fontPx, Math.max(6, Math.floor((boxH - 4) / (lines.length * 1.15))));
        const fitStep = lines.length > 1 ? Math.max(fitPx, Math.min(step, (boxH - 4) / lines.length)) : 0;
        drawTextLines(
          ctx,
          lines,
          boxLeft + 6,
          boxTop + boxH * 0.5 - ((lines.length - 1) * fitStep) * 0.5,
          fitStep,
          fitPx,
          color,
          'left',
          'middle',
          Math.max(12, boxW - 12),
          6,
        );
      } else {
        const startY = Math.max(
          boxTop + 2 + step * 0.5,
          boxTop + boxH * 0.5 - ((lines.length - 1) * step) * 0.5,
        );
        drawTextLines(ctx, lines, boxLeft + 4, startY, step, fontPx, color, 'left', 'middle');
      }
    });
  } else if (isLeaderKind(kind) && params.length >= 6 && text) {
    const n = params.length;
    const landX = params[n - 2]!;
    const dir = landX >= params[n - 4]! ? 1 : -1;
    const land = viewer.wcsToScreen(landX, params[n - 1]!);
    const fontPx = resolveEffectiveFontPx(cameraScale, content);
    const lines = text.split(/\r?\n/);
    const borderStyle: MarkupTextBorderStyle =
      content?.borderStyle ?? (kind === 'leader-arrow' ? 'all-border' : 'no-border');
    const textColor = content?.textColor
      ? resolveColorHex(content.textColor, theme)
      : kind === 'leader-arrow' && borderStyle !== 'no-border'
        ? resolveColorHex('contrast', theme)
        : color;
    if (borderStyle === 'no-border') {
      drawMultilineLabel(ctx, textColor, text, land.x + dir * 6, land.y - 4, fontPx, dir >= 0 ? 'left' : 'right');
    } else {
      const m = measureMultilineTextPx(lines, fontPx, ctx);
      const bw = m._w + 16;
      const bh = m._h + 10;
      drawCalloutBoxAndText(
        ctx,
        dir >= 0 ? land.x + 4 : land.x - 4 - bw,
        land.y - bh * 0.5,
        bw,
        bh,
        lines,
        fontPx,
        borderStyle,
        color,
        textColor,
        surfaceColor,
        lw,
        false,
      );
    }
  } else if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
    const borderCode = Math.round(params[3] ?? 0);
    const borderStyle: MarkupTextBorderStyle =
      content?.borderStyle ??
      (borderCode === 1 ? 'bottom-border' : borderCode === 2 ? 'no-border' : 'all-border');
    if (!suppressTextBox && (text || borderStyle !== 'no-border')) {
      const [boxLeft, boxTop, boxW, boxH] = screenBox(viewer, params[4]!, params[5]!, params[6]!, params[7]!);
      const lines = text ? text.split(/\r?\n/) : [''];
      drawCalloutBoxAndText(
        ctx,
        boxLeft,
        boxTop,
        boxW,
        boxH,
        lines,
        resolveEffectiveFontPx(cameraScale, content, boxH, lines.length, borderStyle !== 'no-border'),
        borderStyle,
        color,
        resolveColorHex(content?.textColor ?? 'contrast', theme),
        surfaceColor,
        lw,
        true,
      );
    }
  } else if (kind === 'rev-cloud-leader' && params.length >= 9 && text) {
    const isPoly = params.length >= 11;
    const landX = isPoly ? params[3]! : params[7]!;
    const landY = isPoly ? params[4]! : params[8]!;
    let centerX = isPoly ? landX : 0.5 * (params[3]! + params[5]!);
    if (isPoly) {
      let sum = 0;
      let cnt = 0;
      for (let i = 5; i + 1 < params.length; i += 2) {
        sum += params[i]!;
        cnt += 1;
      }
      if (cnt > 0) centerX = sum / cnt;
    }
    const dir = landX >= centerX ? 1 : -1;
    const land = viewer.wcsToScreen(landX, landY);
    drawMultilineLabel(
      ctx,
      color,
      text,
      land.x + dir * 6,
      land.y - 4,
      resolveEffectiveFontPx(cameraScale, content),
      dir >= 0 ? 'left' : 'right',
    );
  } else if (kind === 'stamp' && params.length >= 5) {
    const c = viewer.wcsToScreen(params[0]!, params[1]!);
    withSavedCtx(ctx, () =>
      drawTextLines(ctx, [content?.stampTitle || text || resolveStampLabelFromCode(params[4]!)], c.x, c.y, 0, 14, color, 'center', 'middle'),
    );
  } else if (kind === 'photo-pin' && params.length >= 3) {
    const r = Math.max(1e-4, Math.abs(params[2]!));
    const head = viewer.wcsToScreen(params[0]!, params[1]! + 1.55 * r);
    const rPx = Math.max(10, Math.min(28, r * cameraScale));
    withSavedCtx(ctx, () => {
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.4;
      const bw = Math.max(8, rPx * 0.85);
      ctx.strokeRect(head.x - bw * 0.5, head.y - bw * 0.34, bw, bw * 0.68);
      if (attachmentCount > 0) {
        const bx = head.x + rPx * 0.75;
        const by = head.y - rPx * 0.75;
        ctx.beginPath();
        ctx.arc(bx, by, 8, 0, Math.PI * 2);
        ctx.fillStyle = color;
        ctx.fill();
        drawTextLines(ctx, [String(attachmentCount)], bx, by + 0.5, 0, 10, '#fff', 'center', 'middle');
      }
      if (text) drawTextLines(ctx, [text], head.x + rPx + 6, head.y + 4, 0, 12, color);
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

const GRIP_HALO: Readonly<Record<XCadBackgroundMode, string>> = {
  dark: '#111318',
  light: '#f8f9fa',
  gray: '#252a32',
};

function isHiddenCenterGrip(
  kind: MarkupKind,
  params: readonly number[],
  grip: MarkupGripHandle,
  grips: readonly MarkupGripHandle[],
): boolean {
  if (kind === 'text') return grip.kind === 5;
  if (kind === 'stamp') return grip.id === 0;
  if (kind === 'rev-cloud-leader') {
    return (
      grip.kind === 5 ||
      (isReviewLeaderV2Params(params) && grips.length > 0 && grip.id === grips[grips.length - 1]!.id)
    );
  }
  return false;
}

interface GripDragState {
  _id: string;
  _grip: number;
  _orig: number[];
  _prev: number[];
  _offset: [number, number];
  _startScreen?: [number, number];
  _active: boolean;
}

interface InlineDraftState {
  _kind: MarkupKind;
  _params: number[];
  _pts?: Array<[number, number]>;
  _shape?: MarkupReviewRegionShape;
  _border?: MarkupTextBorderStyle;
  _anchor: [number, number];
  _wth?: number;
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
    _pid: number;
    _sx: number;
    _sy: number;
    _moved: boolean;
    _free: boolean;
    _pts: Array<[number, number]>;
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

  private _scale(): number {
    return Math.max(1e-6, this._deps._viewer.getCamera().scale);
  }

  private _theme(): XCadBackgroundMode {
    return this._deps._getThemeMode?.() ?? 'dark';
  }

  private _hex(c = this._activeColor): string {
    return resolveColorHex(c, this._theme());
  }

  private _currentWorldScale(): number {
    return Math.max(1e-4, 12 / this._scale());
  }

  private _buildParams(
    kind: MarkupKind,
    points: ReadonlyArray<readonly [number, number]>,
    extra?: Omit<NonNullable<Parameters<typeof buildMarkupParams>[2]>, 'worldUnitScale'>,
  ): number[] {
    return buildMarkupParams(kind, points, { worldUnitScale: this._currentWorldScale(), ...extra });
  }

  private _reviewParams(
    pts: ReadonlyArray<readonly [number, number]>,
    textBoxWcs?: [number, number, number, number],
    regionShape = this._reviewShape,
    borderStyle = this._reviewBorder,
  ): number[] {
    return this._buildParams('rev-cloud-leader', pts, {
      regionShape,
      borderStyle,
      ...(textBoxWcs ? { textBoxWcs } : {}),
    });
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
    this._popovers._hideCapsule();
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
    this._popovers._closeCard();
    this._emitHint(null);
  }

  private _textBoxWcsAround(
    anchorWorld: [number, number],
    boxPx: { _w: number; _h: number },
  ): [number, number, number, number] {
    const s = this._scale();
    const hw = (boxPx._w * 0.5) / s;
    const hh = (boxPx._h * 0.5) / s;
    return [anchorWorld[0] - hw, anchorWorld[1] - hh, anchorWorld[0] + hw, anchorWorld[1] + hh];
  }

  private _computeTightTextBoxWcs(
    text: string,
    anchorWorld: [number, number],
    worldTextHeight: number,
    padded: boolean,
    topLeft: boolean,
  ): [number, number, number, number] {
    const s = this._scale();
    const m = measureMultilineTextPx(
      (text.trim() || '审图意见').split(/\r?\n/),
      clampFontPx(worldTextHeight * s),
      getMeasureScratchCtx(this._deps._stageEl.ownerDocument),
    );
    const w = (m._w + (padded ? 20 : 8)) / s;
    const h = (m._h + (padded ? 12 : 4)) / s;
    return topLeft
      ? [anchorWorld[0], anchorWorld[1] - h, anchorWorld[0] + w, anchorWorld[1]]
      : [anchorWorld[0] - w * 0.5, anchorWorld[1] - h * 0.5, anchorWorld[0] + w * 0.5, anchorWorld[1] + h * 0.5];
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
    return { _lines: lines, _fills: fills, _grips: grips };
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
    if (normalized.localId === this._selectedId) {
      if (this._isInActiveScene(normalized)) this._positionSelectionCapsule(normalized);
      else this._clearSelection();
    }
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

  private _removeAt(idx: number): XCadAnnotationEnvelope {
    const removed = this._store.splice(idx, 1)[0]!;
    this._byId.delete(removed.localId);
    if (this._gripDrag?._id === removed.localId) this._gripDrag = null;
    if (this._selectedId === removed.localId) this._clearSelection();
    this._redraw();
    return removed;
  }

  deleteAnnotation(localId: string): boolean {
    const idx = this._store.findIndex(
      (item) => item.localId === localId || item['annotationId'] === localId,
    );
    if (idx < 0) return false;
    this._removeAt(idx);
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
      if (this._inlineDraft) this._popovers._updateInlineEditorStyle({ _color: this._hex() });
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
    const d = this._inlineDraft;
    if (d?._kind === 'rev-cloud-leader') {
      d._border = style;
      const box = this._popovers._updateInlineEditorStyle({ _border: style });
      if (box && d._pts) {
        d._params = this._reviewParams(d._pts, this._textBoxWcsAround(d._anchor, box), d._shape ?? this._reviewShape, style);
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
    const k = this._inlineDraft?._kind;
    if (k) {
      this._popovers._updateInlineEditorStyle({
        _color: this._hex(),
        ...(k === 'rev-cloud-leader' || k === 'leader-arrow' ? { _textColor: this._hex('contrast') } : {}),
      });
    }
  }

  onCameraChanged(): void {
    const d = this._inlineDraft;
    if (d) {
      const s = this._deps._viewer.wcsToScreen(d._anchor[0], d._anchor[1]);
      this._popovers._updateInlineEditorStyle({
        _anchor: [s.x, s.y],
        ...(d._wth ? { _fontPx: d._wth * this._scale() } : {}),
      });
    }
    if (!this._selectedId) return;
    const env = this._byId.get(this._selectedId);
    if (env && this._isInActiveScene(env)) this._positionSelectionCapsule(env);
    else this._popovers._hideCapsule();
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
    ev: { clientX: number; clientY: number },
    allowSnap = false,
  ): [[number, number], [number, number]] {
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
      if (snap) return [[snap.x, snap.y], [sx, sy]];
    }
    return [[raw.x, raw.y], [sx, sy]];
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
    if (idx >= 0) this._removeAt(idx);
    this._deps._onAnnotationChange({ action: 'delete', data: snapshot });
    return true;
  }

  private _hitTest(
    worldX: number,
    worldY: number,
  ): [id: string, isGrip: boolean, gripId: number] | null {
    if (!this._visible) return null;
    const tol = Math.max(1e-4, 10 / this._scale());
    const runHitTest = (env: XCadAnnotationEnvelope): Float64Array | null => {
      const code = MARKUP_KIND_CODE[resolveEnvelopeKind(env)];
      if (!code) return null;
      try {
        return xcad_markup_hit_test(code, new Float64Array(env.content.params), worldX, worldY, tol);
      } catch {
        return null;
      }
    };
    const isHiddenGrip = (env: XCadAnnotationEnvelope, gId: number): boolean => {
      const k = resolveEnvelopeKind(env);
      if (k !== 'text' && k !== 'stamp' && k !== 'rev-cloud-leader') return false;
      const grips = this._tessellate(k, env.content.params)?._grips ?? [];
      const g = grips.find((item) => item.id === gId);
      return Boolean(g && isHiddenCenterGrip(k, env.content.params, g, grips));
    };
    if (this._selectedId) {
      const selected = this._byId.get(this._selectedId);
      if (selected && this._isInActiveScene(selected)) {
        const res = runHitTest(selected);
        if (res && res.length >= 3 && res[0] === 1) {
          const gId = Math.round(res[1]!);
          if (!isHiddenGrip(selected, gId)) {
            return [selected.localId, true, gId];
          }
        }
      }
    }
    let best: [id: string, isGrip: boolean, gripId: number, dist: number] | null = null;
    for (let i = this._store.length - 1; i >= 0; i -= 1) {
      const env = this._store[i]!;
      if (!this._isInActiveScene(env)) continue;
      const res = runHitTest(env);
      if (res !== null) {
        if (res.length >= 3) {
          const isGrip = res[0] === 1;
          const gId = isGrip ? Math.round(res[1]!) : -1;
          if (!isGrip || !isHiddenGrip(env, gId)) {
            const dist = res[2]!;
            if (!best || (isGrip && !best[1]) || (isGrip === best[1] && dist < best[3])) {
              best = [env.localId, isGrip, gId, dist];
            }
            continue;
          }
        } else {
          continue;
        }
      }
      const [x0, y0, x1, y1] = computeParamsBbox(env.content.params, resolveEnvelopeKind(env));
      if (!best && worldX >= x0 - tol && worldX <= x1 + tol && worldY >= y0 - tol && worldY <= y1 + tol) {
        best = [env.localId, false, -1, tol];
      }
    }
    return best ? [best[0], best[1], best[2]] : null;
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
      (this._activeTool === 'rev-cloud-leader' && !this._pendingCloudLoop) ||
      isTwoPointDragKind(this._activeTool);
    const isFreehandCloud =
      this._activeTool === 'rev-cloud-poly' ||
      (this._activeTool === 'rev-cloud-leader' &&
        (this._reviewShape === 'freehand-cloud' || !this._useReviewV2()));
    const [world, screen] = this._eventToWorldAndScreen(
      ev,
      isReviewOrCloudDrag && !this._draftPoints.length && !isFreehandCloud,
    );
    if (isFreehandKind(this._activeTool)) {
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
        _pid: ev.pointerId,
        _sx: screen[0],
        _sy: screen[1],
        _moved: false,
        _free: isFreehandCloud,
        _pts: [world],
      };
      return;
    }
    if (this._visible && this._deps._allowAnnotationModify && this._selectedId && !this._activeTool) {
      const env = this._byId.get(this._selectedId);
      if (env && this._isInActiveScene(env) && !this._isSelectionBlocked(env)) {
        const selKind = resolveEnvelopeKind(env);
        const selParams = env.content.params;
        const hit = this._hitTest(world[0], world[1]);
        const grips = this._tessellate(selKind, selParams)?._grips ?? [];
        const hitGrip =
          hit && hit[0] === this._selectedId && hit[1]
            ? (grips.find((g) => g.id === hit[2]) ?? null)
            : null;
        if (hitGrip && !isHiddenCenterGrip(selKind, selParams, hitGrip, grips)) {
          stopEvent(ev);
          this._gripDrag = {
            _id: env.localId,
            _grip: hitGrip.id,
            _orig: [...selParams],
            _prev: [...selParams],
            _offset: [0, 0],
            _active: true,
          };
          this._gripPointerId = ev.pointerId;
          this._setPointerCapture(ev.pointerId, true);
          this._suppressNextClick = true;
          this._redraw();
        } else if (
          (!hit || hit[0] === this._selectedId) &&
          (selKind === 'text' || selKind === 'stamp' || selKind === 'rev-cloud-leader')
        ) {
          const tol = Math.max(1e-4, 6 / this._scale());
          const inBox = (x0: number, y0: number, x1: number, y1: number) => {
            const [bl, bt, bw, bh] = screenBox(this._deps._viewer, x0, y0, x1, y1);
            return (
              screen[0] >= bl - 6 &&
              screen[0] <= bl + bw + 6 &&
              screen[1] >= bt - 6 &&
              screen[1] <= bt + bh + 6
            );
          };
          let moveGrip: MarkupGripHandle | null = null;
          if (selKind === 'text' && selParams.length >= 4 && inBox(selParams[0]!, selParams[1]!, selParams[2]!, selParams[3]!)) {
            moveGrip = grips.find((g) => g.kind === 5) ?? null;
          } else if (
            selKind === 'stamp' &&
            selParams.length >= 3 &&
            Math.hypot(world[0] - selParams[0]!, world[1] - selParams[1]!) <= Math.abs(selParams[2]!) + tol
          ) {
            moveGrip = grips.find((g) => g.id === 0) ?? null;
          } else if (selKind === 'rev-cloud-leader') {
            if (isReviewLeaderV2Params(selParams) && inBox(selParams[4]!, selParams[5]!, selParams[6]!, selParams[7]!)) {
              moveGrip = grips[grips.length - 1] ?? null;
            } else if (hit && hit[0] === this._selectedId) {
              moveGrip = grips.find((g) => g.kind === 5) ?? null;
            }
          }
          if (moveGrip) {
            stopEvent(ev);
            this._gripDrag = {
              _id: env.localId,
              _grip: moveGrip.id,
              _orig: [...selParams],
              _prev: [...selParams],
              _offset: [moveGrip.x - world[0], moveGrip.y - world[1]],
              _startScreen: screen,
              _active: false,
            };
            this._gripPointerId = ev.pointerId;
            this._setPointerCapture(ev.pointerId, true);
            this._suppressNextClick = true;
          }
        }
      }
    }
  }

  private _onPointerMove(ev: PointerEvent): void {
    if (this._disposed) return;
    const snapMove =
      (this._cloudDrag !== null && !this._cloudDrag._free) ||
      (this._gripPointerId !== null && !this._gripDrag?._startScreen) ||
      (this._activeTool !== null &&
        !isFreehandKind(this._activeTool) &&
        (this._draftPoints.length > 0 || Boolean(this._pendingCloudLoop)));
    const [world, screen] = this._eventToWorldAndScreen(ev, snapMove);
    if (this._cloudDrag && this._cloudDrag._pid === ev.pointerId) {
      stopEvent(ev);
      const drag = this._cloudDrag;
      if (!drag._moved && dist2d(screen, [drag._sx, drag._sy]) >= 5) {
        drag._moved = true;
      }
      if (drag._moved) {
        if (drag._free) {
          const last = drag._pts[drag._pts.length - 1];
          if (!last || dist2d(world, last) >= this._currentWorldScale() * 0.25) {
            drag._pts.push(world);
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
      const drag = this._gripDrag;
      if (!drag._active && drag._startScreen) {
        if (dist2d(screen, drag._startScreen) < 3) return;
        drag._active = true;
      }
      const env = this._byId.get(drag._id);
      const engine = this._ensureWasmEngine();
      if (env && engine) {
        drag._prev = Array.from(
          engine.apply_grip_drag(
            MARKUP_KIND_CODE[resolveEnvelopeKind(env)],
            new Float64Array(drag._orig),
            drag._grip,
            world[0] + drag._offset[0],
            world[1] + drag._offset[1],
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
    if (this._cloudDrag && this._cloudDrag._pid === ev.pointerId) {
      stopEvent(ev);
      this._setPointerCapture(ev.pointerId, false);
      const drag = this._cloudDrag;
      this._cloudDrag = null;
      if (!drag._moved) return;
      this._suppressNextClick = true;
      const [world] = this._eventToWorldAndScreen(ev, !drag._free);
      const minDragDist = 1e-12 / Math.max(1, this._scale());
      if (!drag._free && this._activeTool === 'rev-cloud-leader') {
        const startPt = drag._pts[0]!;
        if (dist2d(startPt, world) > minDragDist) {
          this._draftPoints = [startPt, world];
          this._draftCursor = world;
          this._emitHint('rev-cloud-leader:stage2');
        } else {
          this._draftCursor = null;
        }
        this._redraw();
        return;
      }
      if (!drag._free && isTwoPointDragKind(this._activeTool)) {
        const startPt = drag._pts[0]!;
        this._draftCursor = null;
        if (dist2d(startPt, world) > minDragDist) {
          this._createEnvelopeAndEmit(
            this._activeTool!,
            this._buildParams(this._activeTool!, [startPt, world]),
          );
        } else {
          this._redraw();
        }
        return;
      }
      const last = drag._pts[drag._pts.length - 1];
      if (!last || dist2d(world, last) > 1e-6) drag._pts.push(world);
      if (drag._pts.length >= 3) {
        if (this._activeTool === 'rev-cloud-poly') {
          this._draftCursor = null;
          this._createEnvelopeAndEmit('rev-cloud-poly', this._buildParams('rev-cloud-poly', drag._pts));
          return;
        }
        if (this._activeTool === 'rev-cloud-leader') {
          this._pendingCloudLoop = drag._pts;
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
      if (isFreehandKind(kind) && pts.length >= 2) {
        this._createEnvelopeAndEmit(kind!, this._buildParams(kind!, pts));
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
      if (drag && drag._active && this._deps._allowAnnotationModify) {
        const env = this._byId.get(drag._id);
        const changed =
          drag._orig.length !== drag._prev.length ||
          drag._orig.some((v, idx) => Math.abs(v - (drag._prev[idx] ?? 0)) > 1e-9);
        if (env && changed) {
          env.content.params = [...drag._prev];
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
    const pid = ev.pointerId;
    const isCloud = this._cloudDrag?._pid === pid;
    const isFree = this._freehandPointerId === pid;
    const isGrip = this._gripPointerId === pid;
    if (!isCloud && !isFree && !isGrip) return;
    stopEvent(ev);
    this._setPointerCapture(pid, false);
    if (isCloud) {
      this._cloudDrag = null;
      this._draftCursor = null;
    } else if (isFree) {
      this._freehandPointerId = null;
      this._draftCursor = null;
      this._draftPoints = [];
    } else {
      this._gripPointerId = null;
      this._gripDrag = null;
    }
    this._redraw();
  }

  private _onClick(ev: MouseEvent): void {
    if (this._disposed) return;
    if (this._suppressNextClick) {
      this._suppressNextClick = false;
      return;
    }
    const kind = this._activeTool;
    const [world, screen] = this._eventToWorldAndScreen(ev, kind !== null && !isFreehandKind(kind));
    if (!kind) {
      const hit = this._hitTest(world[0], world[1]);
      if (!hit) {
        if (this._selectedId) this.select(null);
        return;
      }
      stopEvent(ev);
      const env = this._byId.get(hit[0]);
      if (!env) return;
      if (this._isSelectionBlocked(env)) {
        this.select(null);
        return;
      }
      const already = this._selectedId === env.localId;
      this.select(env.localId);
      if (already && resolveEnvelopeKind(env) === 'photo-pin') this._inspectEnvelope(env);
      return;
    }
    if (isFreehandKind(kind)) return;
    stopEvent(ev);

    if (kind === 'text') return this._runTextFlow('text', this._buildParams('text', [world]), world, screen);
    if (kind === 'stamp') return this._runStampFlow(world, screen);
    if (kind === 'photo-pin') return this._runPhotoPinFlow(world, screen);

    if (kind === 'rev-cloud-leader' && this._pendingCloudLoop) {
      const loop = this._pendingCloudLoop;
      this._pendingCloudLoop = null;
      this._draftCursor = null;
      this._redraw();
      const params = this._useReviewV2()
        ? this._reviewParams(loop, this._textBoxWcsAround(world, { _w: 148, _h: 32 }), 'freehand-cloud')
        : this._buildParams(kind, [...loop, world]);
      this._runReviewFlow(params, world, screen, {
        _regionPts: loop,
        _regionShape: 'freehand-cloud',
        _isFreehand: true,
      });
      return;
    }

    if (isPolyKind(kind) && ev.detail >= 2) return;

    if (!this._draftPoints.length) {
      this._draftPoints = [world];
      this._draftCursor = world;
      if (isLeaderKind(kind)) this._emitHint('leader-arrow:stage2');
      else if (kind === 'rev-cloud-poly') this._emitHint('rev-cloud-poly:draft');
      this._redraw();
      return;
    }

    if (isPolyKind(kind)) {
      if (ev.detail < 2) {
        if (kind === 'rev-cloud-poly' && this._draftPoints.length >= 3) {
          const first = this._draftPoints[0]!;
          const firstScreen = this._deps._viewer.wcsToScreen(first[0], first[1]);
          if (dist2d(screen, [firstScreen.x, firstScreen.y]) <= 10) {
            const pts = [...this._draftPoints];
            this._draftPoints = [];
            this._draftCursor = null;
            this._emitHint(null);
            this._createEnvelopeAndEmit(kind, this._buildParams(kind, pts));
            return;
          }
        }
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
      const params = this._useReviewV2()
        ? this._reviewParams(regionPts, this._textBoxWcsAround(world, { _w: 148, _h: 32 }))
        : this._buildParams(kind, pts);
      this._runReviewFlow(params, world, screen, {
        _regionPts: regionPts,
        _regionShape: this._reviewShape,
        _isFreehand: false,
      });
      return;
    }

    this._draftPoints = [];
    this._draftCursor = null;
    const params = this._buildParams(kind, pts);
    if (isLeaderKind(kind)) return this._runTextFlow(kind, params, world, screen, pts[0]);
    this._createEnvelopeAndEmit(kind, params);
  }

  private _onDblClick(ev: MouseEvent): void {
    const kind = this._activeTool;
    if (
      this._disposed ||
      !isPolyKind(kind) ||
      this._draftPoints.length < (kind === 'polyline' ? 2 : 3)
    ) {
      return;
    }
    ev.preventDefault();
    stopEvent(ev);
    const pts = [...this._draftPoints];
    this._draftPoints = [];
    this._draftCursor = null;
    this._emitHint(null);
    this._createEnvelopeAndEmit(kind!, this._buildParams(kind!, pts));
  }

  private _dismissDraftOrCard(commitPoly: boolean): boolean {
    if (this._popovers._hasOpenLightbox()) {
      this._popovers._closeLightbox();
      return true;
    }
    if (this._popovers._hasOpenCard()) {
      if (!this._popovers._cancelOpenCard()) {
        this._cancelPendingFlows();
        this._redraw();
      }
      return true;
    }
    if (this._draftPoints.length > 0 || this._pendingCloudLoop || this._cloudDrag) {
      if (
        commitPoly &&
        !this._cloudDrag &&
        isPolyKind(this._activeTool) &&
        this._draftPoints.length >= (this._activeTool === 'polyline' ? 2 : 3)
      ) {
        const pts = [...this._draftPoints];
        this._clearDraft();
        this._createEnvelopeAndEmit(this._activeTool!, this._buildParams(this._activeTool!, pts));
        return true;
      }
      if (this._cloudDrag) {
        this._setPointerCapture(this._cloudDrag._pid, false);
        if (this._cloudDrag._moved) this._suppressNextClick = true;
      }
      this._clearDraft();
      this._redraw();
      return true;
    }
    return false;
  }

  _handleCanvasContextMenu(): boolean {
    return !this._disposed && this._dismissDraftOrCard(true);
  }

  private _onKeyDown(ev: KeyboardEvent): void {
    if (this._disposed || ev.defaultPrevented || !isStageActiveForDoc(this._deps._stageEl, ev.target)) return;
    if (ev.key === 'Escape') {
      if (this._dismissDraftOrCard(false)) return;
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

  private _beginFlow(): [string, () => boolean] {
    const localId = this._mintLocalId();
    const gen = ++this._flowGen;
    let settled = false;
    return [
      localId,
      () => {
        if (settled || this._isFlowStale(gen)) return false;
        settled = true;
        return true;
      },
    ];
  }

  private _runTextFlow(
    kind: MarkupKind,
    params: number[],
    worldPos: [number, number],
    screenPos: [number, number],
    leaderStartWorld?: [number, number],
  ): void {
    const [localId, settle] = this._beginFlow();
    const hasHostHook = typeof this.textHooks.onInputText === 'function';
    const worldTextHeight = 18 / this._scale();
    let curParams = [...params];
    let inlineAnchor: [number, number] | null = null;

    const cleanup = () => {
      if (this._pendingTextConfirm === confirm) this._pendingTextConfirm = null;
      this._inlineDraft = null;
      this._popovers._closeCard();
    };
    const confirm = (text: string) => {
      if (!settle()) return;
      cleanup();
      this._emitHint(null);
      const trimmed = text.trim();
      // Preserve host hook contract: empty setText('') drops text-only, while inline editor cancels empty.
      if (!trimmed && (!hasHostHook || kind === 'text')) {
        this._redraw();
        return;
      }
      if (kind === 'text') {
        const tb = this._computeTightTextBoxWcs(trimmed, inlineAnchor ?? worldPos, worldTextHeight, false, true);
        curParams = [tb[0], tb[1], tb[2], tb[3], 0];
      }
      this._createEnvelopeAndEmit(
        kind,
        curParams,
        {
          text: trimmed,
          worldTextHeight,
          fontSizePx: 18,
          ...(kind === 'leader-arrow'
            ? { borderStyle: 'all-border' as const, textColor: 'contrast' }
            : kind === 'leader-ortho'
              ? { borderStyle: 'no-border' as const }
              : {}),
        },
        localId,
      );
    };
    const cancel = () => {
      if (!settle()) return;
      cleanup();
      if (isLeaderKind(kind) && leaderStartWorld) {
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

    const isLeader = isLeaderKind(kind);
    this._inlineDraft = { _kind: kind, _params: [...curParams], _anchor: worldPos, _wth: worldTextHeight };
    this._emitHint(isLeader ? 'leader-arrow:stage3' : 'text:editing');
    this._popovers._openInlineTextEditor({
      _kind: isLeader ? 'leader' : 'text',
      _anchor: screenPos,
      _align: isLeader
        ? leaderStartWorld && worldPos[0] < leaderStartWorld[0]
          ? 'right'
          : 'left'
        : 'top-left',
      _placeholder: isLeader
        ? this._deps._strings.annLeaderPlaceholder
        : this._deps._strings.annTextPlaceholder,
      _color: this._hex(),
      ...(kind === 'leader-arrow' ? { _textColor: this._hex('contrast') } : {}),
      _border: isLeader ? 'all-border' : 'no-border',
      _fontPx: 18,
      _onChange: () => this._redraw(),
      _onConfirm: (value, box) => {
        if (kind === 'text') {
          const eff = this._deps._viewer.screenToWcs(box._l, box._t);
          inlineAnchor = [eff.x, eff.y];
        }
        confirm(value);
      },
      _onCancel: cancel,
    });
    this._redraw();
  }

  private _runReviewFlow(
    params: number[],
    worldPos: [number, number],
    screenPos: [number, number],
    meta?: {
      _regionPts: Array<[number, number]>;
      _regionShape: MarkupReviewRegionShape;
      _isFreehand: boolean;
    },
  ): void {
    const [localId, settle] = this._beginFlow();
    const gen = this._flowGen;
    const worldTextHeight = 18 / this._scale();
    const bboxWcs = computeParamsBbox(params, 'rev-cloud-leader');
    const screenshotDataUrl = cropRegionPng(
      this._deps._viewer,
      this._deps._canvasEl,
      this._deps._stageEl,
      bboxWcs,
    );
    let curParams = [...params];

    const cleanup = () => {
      if (this._pendingReviewConfirm === confirm) this._pendingReviewConfirm = null;
      this._inlineDraft = null;
      this._popovers._closeCard();
    };
    const confirm = (text: string) => {
      if (!settle()) return;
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
        {
          text: trimmed,
          screenshotDataUrl,
          worldTextHeight,
          fontSizePx: 18,
          ...(isReviewLeaderV2Params(curParams)
            ? { borderStyle: this._reviewBorder, textColor: 'contrast' }
            : {}),
        },
        localId,
      );
    };
    const cancel = () => {
      if (!settle()) return;
      cleanup();
      if (meta) {
        if (meta._isFreehand) this._pendingCloudLoop = meta._regionPts;
        else this._draftPoints = [...meta._regionPts];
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
    if (this._pendingReviewConfirm !== confirm || this._isFlowStale(gen)) return;
    if (typeof this.reviewHooks.onInputText === 'function') {
      this.reviewHooks.onInputText(ctx);
      return;
    }

    const rebuildReviewParams = (box: InlineEditorLayout, finalText?: string) => {
      if (!meta) return;
      const effCenter = this._deps._viewer.screenToWcs(box._l, box._t);
      const tb =
        finalText !== undefined
          ? this._computeTightTextBoxWcs(
              finalText,
              [effCenter.x, effCenter.y],
              worldTextHeight,
              this._reviewBorder !== 'no-border',
              false,
            )
          : this._textBoxWcsAround([effCenter.x, effCenter.y], box);
      curParams = this._reviewParams(meta._regionPts, tb, meta._regionShape);
      if (this._inlineDraft) this._inlineDraft._params = curParams;
    };

    this._inlineDraft = {
      _kind: 'rev-cloud-leader',
      _params: curParams,
      ...(meta ? { _pts: meta._regionPts, _shape: meta._regionShape } : {}),
      _border: this._reviewBorder,
      _anchor: worldPos,
      _wth: worldTextHeight,
    };
    this._emitHint('rev-cloud-leader:stage3');
    const initialBox = this._popovers._openInlineTextEditor({
      _kind: 'review',
      _anchor: screenPos,
      _align: 'center',
      _placeholder: this._deps._strings.annReviewPlaceholder,
      _color: this._hex(),
      _textColor: this._hex('contrast'),
      _border: this._reviewBorder,
      _fontPx: 18,
      _onChange: (_val, box) => {
        rebuildReviewParams(box);
        this._redraw();
      },
      _onConfirm: (val, box) => {
        rebuildReviewParams(box, val);
        confirm(val);
      },
      _onCancel: cancel,
    });
    rebuildReviewParams(initialBox);
    this._redraw();
  }

  private _runStampFlow(worldPos: [number, number], screenPos: [number, number]): void {
    const [localId, settle] = this._beginFlow();
    const hasHostHook = typeof this.stampHooks.onStampPlaced === 'function';

    const cleanup = () => {
      if (this._pendingStampConfirm === confirm) {
        this._pendingStampConfirm = null;
        this._pendingStampAwaitsHostHook = false;
      }
      this._popovers._closeCard();
    };
    const confirm = (data: XCadStampData) => {
      if (!settle()) return;
      cleanup();
      this._selectedStamp = { ...data };
      const preset: StampPresetId = data.stampPreset ?? 'approved';
      const defaultLabel = DEFAULT_SDK_STAMP_CATALOG.find((item) => item.id === preset)?.label ?? '合格';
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
      if (settle()) cleanup();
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
    this._popovers._openStampPicker({
      _anchor: screenPos,
      _catalog: this.stampHooks.catalog ?? DEFAULT_SDK_STAMP_CATALOG,
      _onPick: confirm,
      _onCancel: cancel,
    });
  }

  private _runPhotoPinFlow(worldPos: [number, number], screenPos: [number, number]): void {
    const [localId, settle] = this._beginFlow();
    const confirm = (attachments: XCadAnnotationAttachment[], caption?: string) => {
      if (!settle()) return;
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
      if (settle()) this._popovers._closeCard();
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
    this._popovers._openPhotoPinPicker({
      _anchor: screenPos,
      _onConfirm: confirm,
      _onCancel: cancel,
    });
  }

  private _inspectEnvelope(env: XCadAnnotationEnvelope): void {
    if (resolveEnvelopeKind(env) !== 'photo-pin') return;
    if (typeof this.photoPinHooks.onClickPhotoPin === 'function') {
      this.photoPinHooks.onClickPhotoPin(safeCloneDeep(env));
      return;
    }
    const attachments = resolveEnvelopePhotos(env);
    if (attachments.length > 0) {
      this._popovers._openPhotoLightbox(attachments, 0, env.content.text ?? '');
    }
  }

  private _positionSelectionCapsule(env: XCadAnnotationEnvelope): void {
    const kind = resolveEnvelopeKind(env);
    const [x0, y0, x1, y1] = computeParamsBbox(env.content.params, kind);
    const showViewPhoto =
      kind === 'photo-pin' &&
      (typeof this.photoPinHooks.onClickPhotoPin === 'function' ||
        resolveEnvelopePhotos(env).length > 0);
    this._popovers._showSelectionCapsule({
      _screenBox: screenBox(this._deps._viewer, x0, y0, x1, y1),
      _kindLabel: this._deps._strings.annKinds[kind] || kind,
      _showViewPhoto: showViewPhoto,
      _onInspect: () => this._inspectEnvelope(env),
      _onDelete: () => this._deleteInteractive(env.localId),
    });
  }

  renderOverlay(ctx: CanvasRenderingContext2D): void {
    if (this._disposed) return;
    const viewer = this._deps._viewer;
    const theme = this._theme();
    const activeHex = this._hex();
    let selectedInfo: {
      _kind: MarkupKind;
      _params: readonly number[];
      _grips: MarkupGripHandle[];
    } | null = null;

    if (this._visible) {
      for (const env of this._store) {
        if (!this._isInActiveScene(env)) continue;
        const kind = resolveEnvelopeKind(env);
        const isSelected = env.localId === this._selectedId;
        const params = this._gripDrag?._id === env.localId ? this._gripDrag._prev : env.content.params;
        const tess = this._tessellate(kind, params);
        drawMarkupEntity(
          viewer,
          ctx,
          kind,
          params,
          tess,
          resolveColorHex(env.content.color, theme),
          theme,
          env.content.lineWidthPx ?? 2,
          env.content,
          resolveEnvelopePhotos(env).length,
          isSelected,
          false,
          false,
        );
        if (isSelected && tess && this._deps._allowAnnotationModify) {
          selectedInfo = { _kind: kind, _params: params, _grips: tess._grips };
        }
      }
    }

    const drawDraft = (kind: MarkupKind, params: number[], isDraft = true, suppress = false) =>
      drawMarkupEntity(
        viewer,
        ctx,
        kind,
        params,
        this._tessellate(kind, params),
        activeHex,
        theme,
        this._activeLineWidth,
        undefined,
        0,
        false,
        isDraft,
        suppress,
      );

    if (this._inlineDraft && this._inlineDraft._kind !== 'text') {
      drawDraft(this._inlineDraft._kind, this._inlineDraft._params, false, true);
    } else if (this._cloudDrag?._moved && !this._cloudDrag._free && this._draftCursor) {
      if (this._activeTool === 'rev-cloud-leader') {
        drawDraft('rev-cloud-leader', this._reviewParams([this._cloudDrag._pts[0]!, this._draftCursor]));
      } else if (isTwoPointDragKind(this._activeTool)) {
        drawDraft(
          this._activeTool!,
          this._buildParams(this._activeTool!, [this._cloudDrag._pts[0]!, this._draftCursor]),
        );
      }
    } else if (this._cloudDrag?._moved && this._cloudDrag._pts.length >= 2) {
      const pts = this._draftCursor
        ? [...this._cloudDrag._pts, this._draftCursor]
        : this._cloudDrag._pts;
      const lines = this._ensureWasmEngine()?.tessellate_rev_cloud_draft(
        this._currentWorldScale() * 1.4,
        Float64Array.from(pts.flat()),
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
      drawDraft(
        kind,
        this._buildParams(
          kind,
          this._draftCursor ? [...this._pendingCloudLoop, this._draftCursor] : this._pendingCloudLoop,
        ),
      );
    } else if (this._activeTool && this._draftPoints.length > 0) {
      const pts = this._draftCursor ? [...this._draftPoints, this._draftCursor] : [...this._draftPoints];
      if (pts.length >= 2) {
        const params =
          this._activeTool === 'rev-cloud-leader' && this._useReviewV2()
            ? this._reviewParams(
                pts.slice(0, 2),
                pts[2] ? this._textBoxWcsAround(pts[2], { _w: 120, _h: 28 }) : undefined,
              )
            : this._buildParams(this._activeTool, pts, { stampPreset: 'approved' });
        drawDraft(this._activeTool, params);
      }
    }

    if (selectedInfo && selectedInfo._grips.length > 0) {
      const { _kind, _params, _grips } = selectedInfo;
      withSavedCtx(ctx, () => {
        ctx.fillStyle = resolveColorHex('blue', theme);
        ctx.strokeStyle = GRIP_HALO[theme] ?? GRIP_HALO.dark;
        ctx.lineWidth = 1.6;
        for (const grip of _grips) {
          if (isHiddenCenterGrip(_kind, _params, grip, _grips)) continue;
          const s = viewer.wcsToScreen(grip.x, grip.y);
          if (grip.kind === 3 || grip.kind === 4 || grip.kind === 5) {
            ctx.beginPath();
            ctx.arc(s.x, s.y, 4.5, 0, Math.PI * 2);
            ctx.fill();
            ctx.stroke();
          } else {
            ctx.fillRect(s.x - 4, s.y - 4, 8, 8);
            ctx.strokeRect(s.x - 4, s.y - 4, 8, 8);
          }
        }
      });
    }
  }

  renderForCapture(
    ctx: CanvasRenderingContext2D,
    camera: CadCamera,
    themeOverride?: XCadBackgroundMode,
  ): void {
    if (this._disposed || !this._visible) return;
    const theme = themeOverride ?? this._theme();
    const projector: OverlayProjector = {
      wcsToScreen: (wx, wy) => {
        const [x, y] = camera.worldToScreen(wx, wy);
        return { x, y };
      },
      getCamera: () => camera,
    };
    for (const env of this._store) {
      if (!this._isInActiveScene(env)) continue;
      const kind = resolveEnvelopeKind(env);
      const params = env.content.params;
      drawMarkupEntity(
        projector,
        ctx,
        kind,
        params,
        this._tessellate(kind, params),
        resolveColorHex(env.content.color, theme),
        theme,
        env.content.lineWidthPx ?? 2,
        env.content,
        resolveEnvelopePhotos(env).length,
        false,
        false,
        false,
      );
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
